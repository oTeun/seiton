//! Service tests against scripted HTTP and launcher fakes on tokio's paused clock.

use super::*;
use crate::download::{DownloadOrigin, DownloadState};
use crate::model::TorrentItem;
use crate::net::fake::{FakeHttp, FakeLauncher, resp};
use crate::net::{HttpError, HttpRequest, HttpResponse};
use crate::search::ProviderTorrent;
use crate::settings::ClientKind;
use seiton_core::{
    AiringStatus, Anime, AnimeId, FuzzyDate, ListEntry, ListStatus, MediaFormat, Titles,
};

const NYAA: &str = include_str!("../../tests/fixtures/nyaa.xml");
const TORRENT: &str = "d4:infod6:lengthi10e4:name5:a.mkvee";

/// What the user does, once, while something else is under way.
type Hook = std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>;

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
    let (svc, rx) = unconfigured_service(store, http, launcher, dir);
    // These tests run against the Nyaa fixture; a new install has no site to search on (see
    // `nothing_is_contacted_until_a_site_is_chosen`).
    let mut s = svc.settings();
    s.discovery.search_source_id = "nyaa".into();
    svc.set_settings(s);
    drain(&rx);
    (svc, rx)
}

fn unconfigured_service(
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

fn found(torrent: crate::search::ProviderTorrent) -> TorrentPreview {
    TorrentPreview {
        torrent,
        episode: None,
        range: None,
        episodes: Vec::new(),
    }
}

/// When the service wakes next, apart from the look at the Schedule after a change.
fn wake_at(svc: &TorrentService) -> Option<i64> {
    svc.state().followed_at = None;
    svc.next_wake()
}

fn drain(rx: &async_channel::Receiver<TorrentEvent>) -> Vec<TorrentEvent> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

/// Decisions 21: a fresh install defaults to AnimeTosho, keeps automatic downloads off, and
/// contacts no torrent site on start until the user asks for one. A deleted chosen source is not
/// silently replaced by another.
#[tokio::test(start_paused = true)]
async fn fresh_install_contacts_no_site_on_start_and_keeps_deleted_source_empty() {
    let dir = tempfile::tempdir().unwrap();
    let web = http();
    let st = store();
    // Put an aired episode on the list so automatic downloads would search if enabled.
    st.airing_refresh(
        &[seiton_store::AiringRow {
            anime_id: FRIEREN,
            episode: 12,
            airing_at: NOW - 3600,
        }],
        &[FRIEREN],
        NOW - 7 * 86_400,
        NOW,
    )
    .unwrap();
    let (svc, _rx) = unconfigured_service(
        st,
        web.clone(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    svc.startup();
    svc.tick().await;
    assert_eq!(svc.search_source().map(|s| s.id), Some("animetosho".into()));
    assert!(!svc.settings().automatic.enabled);
    assert!(web.requests().is_empty());

    // A chosen custom source that was deleted is not silently replaced by another.
    let custom = crate::model::FeedSource {
        id: "custom:gone".into(),
        name: "Gone".into(),
        kind: Some(crate::model::SourceKind::Generic),
        latest_url: "https://gone.example/rss".into(),
        search_url: Some("https://gone.example/rss?q=%title%".into()),
        enabled: true,
        builtin: false,
        position: 99,
    };
    svc.save_source(custom.clone());
    let mut s = svc.settings();
    s.discovery.search_source_id = custom.id.clone();
    svc.set_settings(s);
    assert_eq!(svc.search_source().map(|s| s.id), Some(custom.id.clone()));
    svc.delete_source(&custom.id);
    assert!(svc.search_source().is_none());
    let want = crate::pick::Want::Episode(12);
    assert_eq!(svc.download_episode(FRIEREN, want).await, Ok(false));
    assert!(web.requests().is_empty());

    // Picking a live source lets an explicit download search.
    let mut s = svc.settings();
    s.discovery.search_source_id = "nyaa".into();
    svc.set_settings(s);
    assert_eq!(svc.download_episode(FRIEREN, want).await, Ok(true));
    assert!(!web.requests().is_empty());
}

/// The external application: the `.torrent` is saved and opened with it.
#[tokio::test(start_paused = true)]
async fn an_external_app_gets_the_torrent_file() {
    let dir = tempfile::tempdir().unwrap();
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, _rx) = service(store(), http(), launcher.clone(), dir.path());
    let mut s = svc.settings();
    s.download.client = ClientKind::External;
    svc.set_settings(s);
    svc.startup();
    let want = crate::pick::Want::Episode(12);
    assert_eq!(svc.download_episode(FRIEREN, want).await, Ok(true));
    svc.process_downloads().await;
    let d = &svc.downloads()[0];
    assert_eq!(d.state, DownloadState::HandedOff, "{:?}", d.last_error);
    let calls = launcher.calls.lock().unwrap().clone();
    assert_eq!(calls[0].0, "open");
    assert!(calls[0].1[0].ends_with(".torrent"));
}

/// A `.torrent` that is gone: its magnet is the same torrent.
#[tokio::test(start_paused = true)]
async fn an_external_app_gets_the_magnet_when_the_file_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let launcher = Arc::new(FakeLauncher::default());
    let web = Arc::new(FakeHttp::with(Box::new(|req: &HttpRequest| {
        let gone = req.url.contains(".torrent");
        Some(resp(if gone { 404 } else { 200 }, &[], NYAA))
    })));
    let (svc, _rx) = service(store(), web, launcher.clone(), dir.path());
    let mut s = svc.settings();
    s.download.client = ClientKind::External;
    svc.set_settings(s);
    svc.startup();
    let want = crate::pick::Want::Episode(12);
    assert_eq!(svc.download_episode(FRIEREN, want).await, Ok(true));
    svc.process_downloads().await;
    let d = &svc.downloads()[0];
    assert_eq!(d.state, DownloadState::HandedOff, "{:?}", d.last_error);
    let calls = launcher.calls.lock().unwrap().clone();
    assert!(calls[0].1[0].starts_with("magnet:"), "{calls:?}");
}

/// 7.6: the highest episode a search finds of an anime raises its released-episode hint, and
/// nothing lowers it.
#[tokio::test(start_paused = true)]
async fn a_search_raises_the_released_episode() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    assert_eq!(svc.released_episode(FRIEREN), None);
    svc.search_torrents(SearchRequest {
        media_id: FRIEREN,
        ..Default::default()
    })
    .await
    .unwrap();
    assert_eq!(svc.released_episode_hints(), HashMap::from([(FRIEREN, 12)]));

    let anime = svc.anime_view(FRIEREN).unwrap();
    let up_to = |high| TorrentPreview {
        range: Some((1, high)),
        ..found(Default::default())
    };
    // An episode the anime does not have was misread.
    svc.note_released(&anime, &[up_to(5), up_to(99)]);
    assert_eq!(svc.released_episode(FRIEREN), Some(12));
    svc.note_released(&anime, &[up_to(13), up_to(99)]);
    assert_eq!(svc.released_episode(FRIEREN), Some(13));
}

/// Settings > Clear cache: the searches go; the queue and the `.torrent` file of a download stay.
#[tokio::test(start_paused = true)]
async fn clearing_the_cache_keeps_the_queue_and_torrent_files() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let mut s = svc.settings();
    s.download.client = ClientKind::External;
    svc.set_settings(s);
    svc.startup();
    let want = crate::pick::Want::Episode(12);
    assert_eq!(svc.download_episode(FRIEREN, want).await, Ok(true));
    svc.process_downloads().await;
    let downloads = svc.downloads();
    let file = downloads[0].torrent_file.clone().unwrap();
    assert!(svc.cache_bytes() > 0);

    svc.clear_cache();
    assert_eq!(svc.cache_bytes(), 0);
    assert_eq!(svc.downloads(), downloads);
    assert!(file.is_file());
}

const FRIEREN: AnimeId = AnimeId(154587);
/// "Now" of the test clock.
const NOW: i64 = 1_711_800_000;

fn airs(store: &Store, rows: &[(u32, i64)]) {
    let rows: Vec<_> = rows
        .iter()
        .map(|&(episode, airing_at)| seiton_store::AiringRow {
            anime_id: FRIEREN,
            episode,
            airing_at,
        })
        .collect();
    store
        .airing_refresh(&rows, &[FRIEREN], NOW - 7 * 86_400, NOW)
        .unwrap();
}

/// Automatic downloads on, with Frieren on the Schedule since a day ago.
fn following(
    store: &Store,
    http: Arc<FakeHttp>,
    dir: &std::path::Path,
) -> (TorrentService, async_channel::Receiver<TorrentEvent>) {
    let (svc, rx) = service(store.clone(), http, Arc::new(FakeLauncher::default()), dir);
    let mut s = svc.settings();
    s.download.client = ClientKind::External;
    s.automatic.enabled = true;
    s.automatic.filters_migrated = true;
    svc.set_settings(s);
    svc.edit_show(FRIEREN, |show| show.since = Some(NOW - 86_400));
    svc.startup();
    drain(&rx);
    (svc, rx)
}

fn choice(svc: &TorrentService, episode: u32) -> Option<crate::follow::EpisodeState> {
    let tracked = svc.db().tracked().unwrap();
    tracked.get(&(FRIEREN, episode)).map(|t| t.state)
}

/// #438: an episode on the Schedule downloads at its air time, once.
#[tokio::test(start_paused = true)]
async fn an_episode_downloads_when_it_airs() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    airs(&st, &[(12, NOW + 600), (13, NOW + 7 * 86_400)]);
    let web = http();
    let (svc, rx) = following(&st, web.clone(), dir.path());
    let found = dir.path().join("Anime").join("Frieren");
    std::fs::create_dir_all(&found).unwrap();
    svc.set_library(LibraryInfo {
        folders: HashMap::from([(FRIEREN, found.clone())]),
        ..Default::default()
    });
    svc.run_followed().await;
    assert!(svc.downloads().is_empty());
    assert!(web.requests().is_empty(), "nothing is out yet");
    assert_eq!(svc.state().followed_at, Some(NOW + 600));

    tokio::time::advance(Duration::from_secs(600)).await;
    drain(&rx);
    svc.run_followed().await;
    let d = svc.downloads().remove(0);
    assert_eq!(
        (d.origin, d.media_id, d.episode),
        (DownloadOrigin::FilterAuto, Some(FRIEREN), Some((12, 12)))
    );
    assert_eq!(d.destination.as_deref(), Some(found.as_path()));
    assert!(
        drain(&rx)
            .iter()
            .any(|e| matches!(e, TorrentEvent::Notify(n)
        if n.title == "New episode downloading" && n.body == "Sousou no Frieren \u{b7} 12"))
    );
    assert_eq!(svc.state().followed_at, Some(NOW + 7 * 86_400));

    // Cancelled, failed or removed: it does not come back (#432).
    svc.cancel_download(d.id);
    svc.run_followed().await;
    assert_eq!(svc.downloads().len(), 1);
    let failed = crate::download::DownloadRequest {
        state: DownloadState::Failed,
        ..d.clone()
    };
    svc.db().update_download(&failed, NOW).unwrap();
    svc.run_followed().await;
    assert_eq!(svc.downloads().len(), 1);
    svc.remove_download(d.id);
    svc.run_followed().await;
    assert!(svc.downloads().is_empty());
}

/// #432: a double episode is each of its two, and neither is searched for again.
#[tokio::test(start_paused = true)]
async fn a_double_episode_is_both() {
    use crate::follow::EpisodeState;
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    airs(&st, &[(12, NOW - 60), (13, NOW - 60)]);
    let (svc, _rx) = following(&st, http(), dir.path());
    let anime = svc.anime_view(FRIEREN).unwrap();
    let double = |wanted| {
        let torrent = crate::search::ProviderTorrent {
            name: "[A] Sousou no Frieren - 12-13 [1080p]".into(),
            seeders: 9,
            ..Default::default()
        };
        let req = SearchRequest {
            media_id: FRIEREN,
            providers: vec!["nyaa".into()],
            smart: true,
            options: crate::search::SmartSearchOptions {
                episode_number: wanted,
                ..Default::default()
            },
            fresh: true,
        };
        let media = crate::search::SearchMedia::default();
        svc.previews(vec![torrent], &media, &anime, &req).remove(0)
    };
    for n in [12, 13] {
        let want = crate::pick::Want::Episode(n);
        assert!(want.is(&double(n)), "episode {n}");
    }
    assert!(!crate::pick::Want::Episode(14).is(&double(14)));

    let _ =
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(12), &double(12), true);
    assert_eq!(svc.downloads()[0].episode, Some((12, 13)));
    assert_eq!(choice(&svc, 13), Some(EpisodeState::Taken));
    svc.run_followed().await;
    assert_eq!(svc.downloads().len(), 1);
}

/// #432: what Find torrents downloads is not downloaded again by itself, also when it was
/// removed afterwards.
#[tokio::test(start_paused = true)]
async fn found_torrents_count_for_automatic_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    airs(&st, &[(12, NOW - 60)]);
    let (svc, _rx) = following(&st, http(), dir.path());
    let batch = TorrentPreview {
        range: Some((1, 28)),
        ..found(crate::search::ProviderTorrent {
            name: "[A] Sousou no Frieren [Batch]".into(),
            ..Default::default()
        })
    };
    let _ = svc.download_results_checked(&[batch], Some(FRIEREN), None, None, None, false, true);
    assert_eq!(svc.downloads()[0].episode, Some((1, 28)));
    svc.run_followed().await;
    assert_eq!(svc.downloads().len(), 1);
    svc.remove_download(svc.downloads()[0].id);
    svc.run_followed().await;
    assert!(svc.downloads().is_empty());
}

/// #432: the folder saved for an anime was renamed: downloads go to where the library finds
/// its files now, not to a new folder.
#[tokio::test(start_paused = true)]
async fn a_renamed_folder_is_followed() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    let lib = dir.path().join("Anime");
    let (old, new) = (lib.join("Frieren"), lib.join("Sousou no Frieren (2023)"));
    std::fs::create_dir_all(&old).unwrap();
    let mut u = st.get_anime_user(FRIEREN).unwrap().unwrap_or_default();
    u.folder = old.to_string_lossy().into_owned();
    st.set_anime_user(FRIEREN, &u).unwrap();
    let (svc, _rx) = service(st, http(), Arc::new(FakeLauncher::default()), dir.path());
    let library = |found: &std::path::Path| LibraryInfo {
        folders: HashMap::from([(FRIEREN, found.to_path_buf())]),
        roots: vec![lib.clone()],
        ..Default::default()
    };
    let goes = || svc.destination(svc.anime_view(FRIEREN).as_ref(), "");
    svc.set_library(library(&new));
    assert_eq!(goes(), Some((old.clone(), false)), "what the user set wins");
    std::fs::rename(&old, &new).unwrap();
    assert_eq!(goes(), Some((new.clone(), false)));
    // Its drive is away: wait for it, whatever else the library has of the show.
    std::fs::rename(&lib, dir.path().join("away")).unwrap();
    let other = dir.path().join("Other");
    std::fs::create_dir_all(&other).unwrap();
    svc.set_library(library(&other));
    assert_eq!(goes(), Some((old, false)));
}

/// #432: another application may save elsewhere: a folder that was not made does not become
/// the anime's.
#[test]
fn only_an_existing_folder_becomes_the_animes() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let folder = dir.path().join("Frieren");
    let job = crate::download::DownloadRequest {
        media_id: Some(FRIEREN),
        destination: Some(folder.clone()),
        assign_folder: true,
        ..Default::default()
    };
    let saved = || {
        let user = svc.db().store().get_anime_user(FRIEREN).unwrap();
        user.unwrap_or_default().folder
    };
    svc.on_handed_off(&job);
    assert_eq!(saved(), "");
    assert!(drain(&rx).is_empty());
    std::fs::create_dir_all(&folder).unwrap();
    svc.on_handed_off(&job);
    assert_eq!(saved(), folder.to_string_lossy());
    assert_eq!(drain(&rx), [TorrentEvent::AnimeFolderSet(FRIEREN)]);
    // Already set: nothing written or emitted again.
    svc.on_handed_off(&job);
    assert!(drain(&rx).is_empty());
}

/// #438: off, or not on the Schedule: nothing is searched for. Coming on it starts now, not
/// with the episodes of the past week.
#[tokio::test(start_paused = true)]
async fn only_what_is_on_the_schedule_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    airs(&st, &[(12, NOW - 60)]);
    let web = http();
    let (svc, _rx) = following(&st, web.clone(), dir.path());
    let since = || svc.shows()[&FRIEREN].since;

    let set = |f: &dyn Fn(&mut crate::settings::AutomaticSettings)| {
        let mut s = svc.settings();
        f(&mut s.automatic);
        svc.set_settings(s);
    };
    set(&|a| a.enabled = false);
    svc.run_followed().await;
    assert_eq!(since(), None);
    set(&|a| a.enabled = true);
    svc.run_followed().await;
    assert_eq!(since(), Some(NOW), "not what aired while they were off");

    set(&|a| a.hidden_statuses = vec![ListStatus::Current]);
    svc.run_followed().await;
    assert_eq!(since(), None, "hidden on the Schedule");
    set(&|a| a.hidden_statuses.clear());
    svc.run_followed().await;
    assert_eq!(since(), Some(NOW));

    // One show switched off, and on again.
    svc.edit_show(FRIEREN, |s| {
        s.since = Some(NOW - 86_400);
        s.downloads = false;
    });
    svc.run_followed().await;
    svc.edit_show(FRIEREN, |s| s.downloads = true);
    assert_eq!(since(), Some(NOW));
    svc.run_followed().await;

    // An adult show, with those not shown.
    let mut a = st.get_anime(FRIEREN).unwrap().unwrap();
    a.is_adult = true;
    st.upsert_anime(&a, NOW).unwrap();
    svc.list_changed();
    svc.run_followed().await;
    assert_eq!(since(), None);
    let mut c = svc.state().config.clone();
    c.show_adult = true;
    svc.set_config(c);
    svc.run_followed().await;
    assert_eq!(since(), Some(NOW));

    assert!(web.requests().is_empty() && svc.downloads().is_empty());
}

/// #435, #438: the Schedule shows what a finished show aired, and days long ago. Neither
/// downloads.
#[tokio::test(start_paused = true)]
async fn the_schedules_past_downloads_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    let week = 7 * 86_400;
    airs(&st, &[(12, NOW - 60)]);
    let old = |episode, airing_at| seiton_store::AiringRow {
        anime_id: FRIEREN,
        episode,
        airing_at,
    };
    let rows = [old(10, NOW - 3 * week), old(11, NOW - 2 * week)];
    st.airing_add_past(&rows, &[FRIEREN], 0, NOW - 4 * week, NOW - week)
        .unwrap();
    let mut e = ListEntry::new(FRIEREN);
    e.status = ListStatus::Completed;
    st.replace_list_from_server(&[e.clone()]).unwrap();
    let web = http();
    let (svc, _rx) = following(&st, web.clone(), dir.path());
    svc.run_followed().await;
    assert_eq!(svc.shows()[&FRIEREN].since, None, "a finished show");

    // On the Schedule for months: still only what the refresh covers.
    e.status = ListStatus::Current;
    e.progress = 12;
    st.replace_list_from_server(&[e]).unwrap();
    svc.edit_show(FRIEREN, |show| show.since = Some(NOW - 10 * week));
    svc.run_followed().await;
    assert!(svc.shows()[&FRIEREN].since.is_some());
    assert!(web.requests().is_empty() && svc.downloads().is_empty());
}

/// #438: out, but not from the wanted group. It is looked for again, and after a while the
/// user is asked; choosing the group downloads it.
#[tokio::test(start_paused = true)]
async fn a_release_that_does_not_fit_waits_for_the_user() {
    use crate::follow::EpisodeState;
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    airs(&st, &[(12, NOW - 60)]);
    let (svc, _rx) = following(&st, http(), dir.path());
    svc.edit_show(FRIEREN, |s| s.wishes.groups = vec!["SubsPlease".into()]);
    svc.run_followed().await;
    assert!(svc.downloads().is_empty());
    assert_eq!(choice(&svc, 12), Some(EpisodeState::Choose));
    assert_eq!(svc.state().followed_at, Some(NOW + 900), "it may be slower");
    assert!(svc.needs_choice().is_empty());
    tokio::time::advance(Duration::from_secs(6 * 3600)).await;
    svc.run_followed().await;
    assert_eq!(svc.needs_choice(), [(FRIEREN, 12)]);

    svc.edit_show(FRIEREN, |s| s.wishes.groups = vec!["Erai-raws".into()]);
    svc.run_followed().await;
    assert_eq!(svc.downloads().len(), 1);
    assert_eq!(choice(&svc, 12), Some(EpisodeState::Taken));
    assert!(svc.needs_choice().is_empty());
}

/// #438: a film waits for its home release for a year. A restart does not search again, new
/// wishes do, and a site that does not answer costs none of its few searches.
#[tokio::test(start_paused = true)]
async fn a_film_is_searched_for_months() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    let mut a = st.get_anime(FRIEREN).unwrap().unwrap();
    (a.format, a.episodes) = (Some(MediaFormat::Movie), Some(1));
    st.upsert_anime(&a, NOW).unwrap();
    let mut e = ListEntry::new(FRIEREN);
    e.status = ListStatus::Planning;
    st.replace_list_from_server(&[e]).unwrap();
    airs(&st, &[(1, NOW - 60)]);
    let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let web = Arc::new(FakeHttp::with(Box::new({
        let down = down.clone();
        move |_: &HttpRequest| {
            let down = down.load(std::sync::atomic::Ordering::SeqCst);
            (!down).then(|| resp(200, &[], "<rss><channel></channel></rss>"))
        }
    })));
    let (svc, _rx) = following(&st, web.clone(), dir.path());
    let hour = 3600;
    let next = || svc.state().followed_at.unwrap() - (NOW - 60);
    svc.run_followed().await;
    assert_eq!(next(), 12 * hour);
    tokio::time::advance(Duration::from_secs(100 * 3600)).await;
    svc.run_followed().await;
    assert_eq!(next() / hour, 108);

    let searches = web.requests().len();
    svc.startup();
    svc.run_followed().await;
    assert_eq!(web.requests().len(), searches);

    tokio::time::advance(Duration::from_secs(1000 * 3600)).await;
    down.store(true, std::sync::atomic::Ordering::SeqCst);
    svc.run_followed().await;
    assert_eq!(next(), 1106 * hour + 60);
    down.store(false, std::sync::atomic::Ordering::SeqCst);
    tokio::time::advance(Duration::from_secs(6 * 3600)).await;
    svc.run_followed().await;
    assert_eq!(next() / hour, 1171);
}

/// #438: a click takes the release an automatic download would, with those switched off too.
#[tokio::test(start_paused = true)]
async fn a_click_downloads_an_episode() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let click = |n| svc.download_episode(FRIEREN, crate::pick::Want::Episode(n));
    assert_eq!(click(13).await, Ok(false));
    assert!(svc.downloads().is_empty());
    assert_eq!(click(12).await, Ok(true));
    let d = svc.downloads().remove(0);
    assert_eq!(
        (d.origin, d.episode),
        (DownloadOrigin::Search, Some((12, 12)))
    );
    svc.edit_show(FRIEREN, |s| s.wishes.quality = "720p".into());
    assert_eq!(click(12).await, Ok(false));
}

/// #438: the update downloads nothing that the filters did not download before.
#[tokio::test(start_paused = true)]
async fn filters_are_carried_over_once() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    airs(&st, &[(12, NOW - 60)]);
    let plan = AnimeId(1);
    st.upsert_anime(
        &Anime {
            id: plan,
            ..Default::default()
        },
        0,
    )
    .unwrap();
    let mut e = ListEntry::new(plan);
    e.status = ListStatus::Planning;
    let watching = st.get_entry(FRIEREN).unwrap().unwrap();
    st.replace_list_from_server(&[watching, e]).unwrap();
    let start = |enabled: bool| {
        let (svc, _rx) = service(
            st.clone(),
            http(),
            Arc::new(FakeLauncher::default()),
            dir.path(),
        );
        let mut s = svc.settings();
        s.automatic.enabled = enabled;
        svc.set_settings(s);
        svc
    };
    let svc = start(true);
    use crate::filter::{Condition, Element, Operator};
    let mut filters = crate::filter::default_filters();
    filters.retain(|f| f.name != "Select airing in Planning");
    filters.push(crate::filter::Filter {
        name: "Small files".into(),
        conditions: vec![Condition::new(
            Element::FileSize,
            Operator::IsGreaterThan,
            "2 GB",
        )],
        ..Default::default()
    });
    svc.db().replace_filters(&filters).unwrap();
    svc.startup();
    let shows = svc.shows();
    assert_eq!(shows[&FRIEREN].since, Some(NOW - 86_400));
    assert!(shows[&FRIEREN].downloads && !shows[&plan].downloads);
    assert_eq!(svc.rules_notice().unwrap().dropped, ["Small files"]);

    // Once: what the user changes after it stays.
    svc.edit_show(plan, |s| s.downloads = true);
    svc.dismiss_rules_notice();
    let again = start(true);
    again.startup();
    assert!(again.shows()[&plan].downloads);
    assert!(again.rules_notice().is_none());

    // Off before the update, off after it.
    let mut s = again.settings();
    s.automatic.filters_migrated = false;
    s.automatic.enabled = false;
    again.set_settings(s);
    again.startup();
    again.run_followed().await;
    assert!(!again.settings().automatic.enabled && again.rules_notice().is_none());
    assert!(again.shows().values().all(|s| s.since.is_none()));
    assert!(again.downloads().is_empty());
}

/// #432: a download waits for a disconnected drive, and does not go to another one.
#[tokio::test(start_paused = true)]
async fn a_disconnected_drive_is_waited_for() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    let (drive, other) = (dir.path().join("Drive"), dir.path().join("Other"));
    std::fs::create_dir_all(&other).unwrap();
    let mut u = st.get_anime_user(FRIEREN).unwrap().unwrap_or_default();
    u.folder = drive.join("Frieren").to_string_lossy().into_owned();
    st.set_anime_user(FRIEREN, &u).unwrap();
    let (svc, _rx) = service(st, http(), Arc::new(FakeLauncher::default()), dir.path());
    let mut s = svc.settings();
    s.download.client = ClientKind::External;
    svc.set_settings(s);
    svc.set_library(LibraryInfo {
        roots: vec![other, drive.clone()],
        ..Default::default()
    });
    let want = crate::pick::Want::Episode(12);
    assert_eq!(svc.download_episode(FRIEREN, want).await, Ok(true));
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!(d.destination, Some(drive.join("Frieren")));
    assert_eq!((d.state, d.attempts), (DownloadState::Queued, 0));
    assert!(d.last_error.unwrap().contains("is not connected"));
    assert!(!drive.exists());

    std::fs::create_dir_all(&drive).unwrap();
    tokio::time::advance(Duration::from_secs(60)).await;
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!((d.state, d.last_error), (DownloadState::HandedOff, None));
}

/// #165: the auto-downloader's rules become Torrent preferences once, its switch carries over
/// to automatic downloads, and a notice says what happened.
#[tokio::test(start_paused = true)]
async fn auto_downloader_rules_become_preferences() {
    let dir = tempfile::tempdir().unwrap();
    let store = store();
    store
        .kv_set(
            "torrent.settings",
            r#"{"autodl":{"enabled":true},"automatic":{"migrated":true}}"#,
        )
        .unwrap();
    let (svc, _rx) = service(
        store.clone(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    svc.db()
        .store()
        .write(|tx| {
            tx.execute(
                "INSERT INTO autodl_profile(id, name, global) VALUES (1, 'p', 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO autodl_rule(media_id, destination, release_groups, resolutions,
                   comparison_title, created_at, updated_at)
                 VALUES (154587, 'D:/Frieren', '[\"Erai-raws\"]', '[\"1080p\"]', 'x', 1, 1)",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    svc.startup();
    let found = crate::prefs::find(&svc.db().filters().unwrap(), FRIEREN);
    assert_eq!(found.prefs.group, "Erai-raws");
    assert_eq!(found.prefs.resolution, "1080p");
    assert_eq!(found.prefs.new_episodes, crate::prefs::NewEpisodes::Always);
    let filters = svc.db().filters().unwrap();
    assert_eq!(
        filters[found.index.unwrap()].name,
        "[Show] Sousou no Frieren"
    );
    let s = svc.settings();
    assert!(s.automatic.enabled && s.automatic.rules_migrated);
    let notice = svc.rules_notice().unwrap();
    assert_eq!(notice.converted, ["Sousou no Frieren"]);
    assert!(notice.turned_on);
    svc.dismiss_rules_notice();
    assert!(svc.rules_notice().is_none());

    // Once only: a restart does not convert again.
    svc.db().replace_filters(&[]).unwrap();
    let (again, _rx) = service(store, http(), Arc::new(FakeLauncher::default()), dir.path());
    again.startup();
    assert!(
        crate::prefs::find(&again.db().filters().unwrap(), FRIEREN)
            .index
            .is_none()
    );
    assert!(again.rules_notice().is_none());
}

/// #254: the views read by id, for clicks on the UI thread, are those of the full lookup.
#[test]
fn views_read_by_id_match_the_full_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let id = AnimeId(154587);
    let user = seiton_core::AnimeUserSettings {
        display_title: "Frieren".into(),
        ..Default::default()
    };
    svc.db().store().set_anime_user(id, &user).unwrap();
    let prefs = crate::repo::AnimePrefs {
        search_title: "Frieren S1".into(),
        use_first_synonym: false,
    };
    svc.db().set_anime_prefs(id, &prefs).unwrap();
    svc.set_library(LibraryInfo {
        folders: HashMap::from([(id, PathBuf::from("/anime/Frieren"))]),
        ..Default::default()
    });
    let full = svc.anime_lookup().anime.remove(&id).unwrap();
    assert_eq!(full.preferred_title, "Frieren");
    assert_eq!(full.last_watched, 11);
    let one = svc.anime_view(id).unwrap();
    assert_eq!(format!("{one:?}"), format!("{full:?}"));
    let batch = svc.anime_views(&[id]).anime.remove(&id).unwrap();
    assert_eq!(format!("{batch:?}"), format!("{full:?}"));
    assert!(svc.anime_views(&[]).anime.is_empty());
    assert!(svc.anime_view(AnimeId(1)).is_none());
}

/// A filter list that cannot be read is left alone: the next start tries again to take the
/// rules and the filters along.
#[tokio::test(start_paused = true)]
async fn unreadable_filters_are_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let store = store();
    let (svc, _rx) = service(
        store.clone(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO autodl_rule(media_id, destination, release_groups, resolutions,
                   comparison_title, created_at, updated_at)
                 VALUES (154587, '', '[\"Erai-raws\"]', '[\"1080p\"]', 'x', 1, 1)",
                [],
            )?;
            // A name that is not text fails the read.
            tx.execute(
                "INSERT INTO torrent_filter(position, name, action, match_mode, option)
                 VALUES (0, x'ff', 'discard', 'all', 'default')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(svc.db().filters().is_err());
    svc.startup();
    let count: i64 = store
        .read(|c| Ok(c.query_row("SELECT COUNT(*) FROM torrent_filter", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(count, 1);
    let s = svc.settings();
    assert!(!s.automatic.rules_migrated && !s.automatic.filters_migrated);

    store
        .write(|tx| Ok(tx.execute("UPDATE torrent_filter SET name = 'Mine'", [])?))
        .unwrap();
    svc.startup();
    let filters = svc.db().filters().unwrap();
    assert_eq!(filters.len(), 2);
    assert!(filters.iter().any(|f| f.name == "Mine"));
    let s = svc.settings();
    assert!(s.automatic.rules_migrated && s.automatic.filters_migrated);
    assert_eq!(svc.shows()[&FRIEREN].wishes.groups, ["Erai-raws"]);
}

/// A new install starts with no filters and nothing switched off.
#[test]
fn a_new_install_carries_nothing_over() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    svc.startup();
    assert!(svc.db().filters().unwrap().is_empty());
    assert!(svc.settings().automatic.filters_migrated);
    assert_eq!(svc.settings().automatic.wishes, Default::default());
    assert!(svc.shows().values().all(|s| s.downloads));
    assert!(svc.rules_notice().is_none());
}

/// The loop looks at the Schedule by itself, and ends when the app closes.
#[tokio::test(start_paused = true)]
async fn run_loop_shuts_down() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    airs(&st, &[(12, NOW + 600)]);
    let (svc, _rx) = following(&st, http(), dir.path());
    let runner = svc.clone();
    let h = tokio::spawn(async move { runner.run().await });
    tokio::time::sleep(Duration::from_secs(590)).await;
    assert!(svc.downloads().is_empty());
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(svc.downloads().len(), 1);
    svc.shutdown();
    h.await.unwrap();
}

/// A torrent site that answers after ten (virtual) minutes.
struct SlowHttp(Arc<FakeHttp>);

impl Http for SlowHttp {
    fn send(&self, req: HttpRequest) -> crate::net::BoxFuture<'_, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            tokio::time::sleep(Duration::from_secs(600)).await;
            self.0.send(req).await
        })
    }
}

/// 2.3: closing the app interrupts a search for the Schedule instead of waiting for the site.
#[tokio::test(start_paused = true)]
async fn shutdown_interrupts_a_search() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    airs(&st, &[(12, NOW - 60)]);
    drop(following(&st, http(), dir.path()));
    let (svc, _rx) = TorrentService::new(
        st,
        Arc::new(SlowHttp(http())),
        Arc::new(FakeHttp::default()),
        Arc::new(FakeLauncher::default()),
        Arc::new(TokioClock::new(NOW)),
        ServiceConfig {
            data_dir: dir.path().to_path_buf(),
            ..Default::default()
        },
    )
    .unwrap();
    svc.startup();
    let started = tokio::time::Instant::now();
    let runner = svc.clone();
    let pass = tokio::spawn(async move { runner.tick().await });
    tokio::time::sleep(Duration::from_secs(1)).await;
    svc.shutdown();
    pass.await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(60));
    assert!(svc.downloads().is_empty());
}

#[tokio::test]
async fn api_client_is_cached_until_its_settings_change() {
    // #6: the Transmission protocol is negotiated once, not on every call.
    let dir = tempfile::tempdir().unwrap();
    let local = Arc::new(FakeHttp::default());
    let (svc, _rx) = TorrentService::new(
        store(),
        http(),
        local.clone(),
        Arc::new(FakeLauncher::default()),
        Arc::new(TokioClock::new(1_711_800_000)),
        ServiceConfig {
            data_dir: dir.path().to_path_buf(),
            ..Default::default()
        },
    )
    .unwrap();
    let mut s = svc.settings();
    s.download.client = ClientKind::Transmission;
    svc.set_settings(s.clone());
    let session =
        r#"{"result":"success","arguments":{"version":"4.1.0","rpc-version-semver":"6.0.0"}}"#;
    let list = r#"{"jsonrpc":"2.0","result":{"torrents":[]},"id":1}"#;
    let methods = |from: usize| -> Vec<String> {
        local.requests()[from..]
            .iter()
            .map(|r| {
                let v: serde_json::Value =
                    serde_json::from_slice(r.body.as_ref().unwrap()).unwrap();
                v["method"].as_str().unwrap_or_default().to_string()
            })
            .collect()
    };
    for body in [session, list, list] {
        local.push(resp(200, &[], body));
    }
    assert_eq!(
        svc.transfers(ClientKind::Transmission).await,
        Ok(Some(Vec::new()))
    );
    assert_eq!(
        svc.transfers(ClientKind::Transmission).await,
        Ok(Some(Vec::new()))
    );
    assert_eq!(methods(0), ["session-get", "torrent_get", "torrent_get"]);

    // A new password: a new client that negotiates again.
    for body in [session, list] {
        local.push(resp(200, &[], body));
    }
    svc.set_client_secrets(ClientSecrets {
        transmission_password: "pw".into(),
        ..Default::default()
    });
    assert_eq!(
        svc.transfers(ClientKind::Transmission).await,
        Ok(Some(Vec::new()))
    );
    assert_eq!(methods(3), ["session-get", "torrent_get"]);

    // Changed client settings: again a new client.
    for body in [session, list] {
        local.push(resp(200, &[], body));
    }
    s.clients.transmission.port = 9092;
    svc.set_settings(s);
    assert_eq!(
        svc.transfers(ClientKind::Transmission).await,
        Ok(Some(Vec::new()))
    );
    assert_eq!(methods(5), ["session-get", "torrent_get"]);
    assert!(local.requests()[5].url.contains(":9092/"));
}

/// The drawer's providers are separate sites: they are asked at the same time, and the merge
/// still sees them in the order picked.
#[tokio::test(start_paused = true)]
async fn providers_are_searched_side_by_side() {
    const EMPTY: &str = "<rss version=\"2.0\"><channel><title>Tosho</title></channel></rss>";
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeHttp {
        delay: Duration::from_secs(2),
        ..FakeHttp::with(Box::new(|req: &HttpRequest| {
            if req.url.contains("nyaa.si") {
                Some(resp(200, &[], NYAA))
            } else if req.url.contains("animetosho.net") {
                Some(resp(200, &[], EMPTY))
            } else {
                None
            }
        }))
    });
    let (svc, _rx) = service(
        store(),
        fake.clone(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let req = SearchRequest {
        media_id: AnimeId(154587),
        providers: vec!["nyaa".into(), "animetosho".into()],
        smart: false,
        options: SmartSearchOptions::default(),
        fresh: true,
    };
    let start = tokio::time::Instant::now();
    let r = svc.search_torrents(req).await.unwrap();
    assert_eq!(
        start.elapsed(),
        Duration::from_secs(2),
        "one round trip, not two"
    );
    assert_eq!(r.torrents.len(), 1);
    let urls: Vec<String> = fake.requests().into_iter().map(|r| r.url).collect();
    assert_eq!(urls.len(), 2, "{urls:#?}");
    assert!(urls[0].contains("nyaa.si") && urls[1].contains("animetosho.net"));
}

/// A smart search that finds nothing is retried once as the plain title search, flagged
/// `broadened` (issue #50).
#[tokio::test(start_paused = true)]
async fn smart_search_falls_back_to_plain_search() {
    const EMPTY: &str = "<rss version=\"2.0\"><channel><title>Nyaa</title></channel></rss>";
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeHttp::with(Box::new(|req: &HttpRequest| {
        if req.url.contains("q=Sousou%20no%20Frieren") {
            Some(resp(200, &[], NYAA))
        } else if req.url.contains("nyaa.si") {
            Some(resp(200, &[], EMPTY))
        } else {
            None
        }
    })));
    let (svc, _rx) = service(
        store(),
        fake.clone(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let req = SearchRequest {
        media_id: AnimeId(154587),
        providers: vec!["nyaa".into()],
        smart: true,
        options: SmartSearchOptions {
            episode_number: 12,
            ..Default::default()
        },
        fresh: true,
    };
    let r = svc.search_torrents(req.clone()).await.unwrap();
    assert!(r.broadened);
    assert_eq!(r.torrents.len(), 1);
    let urls: Vec<String> = fake
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.url.clone())
        .collect();
    assert_eq!(urls.len(), 2, "{urls:#?}");
    assert!(urls[0].contains("q=%28sousou%20frieren%29"), "{urls:#?}");
    // The drawer shows the plain query that ran, not the smart one.
    assert_eq!(r.query, "Sousou no Frieren");
    // A broadened result keeps the 1-minute TTL of a smart search without previews (12.3).
    let cached = SearchRequest {
        fresh: false,
        ..req.clone()
    };
    tokio::time::advance(Duration::from_secs(30)).await;
    svc.search_torrents(cached.clone()).await.unwrap();
    assert_eq!(fake.requests.lock().unwrap().len(), 2);
    tokio::time::advance(Duration::from_secs(31)).await;
    svc.search_torrents(cached).await.unwrap();
    assert_eq!(fake.requests.lock().unwrap().len(), 4);

    // The smart query itself finds results: no fallback.
    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let r = svc.search_torrents(req).await.unwrap();
    assert!(!r.broadened);
    assert_eq!(r.torrents.len(), 1);
}

/// AnimeTosho's answer: releases with these names, each on the site as `N.torrent`.
fn tosho(titles: &[&str]) -> String {
    let items: Vec<serde_json::Value> = titles
        .iter()
        .enumerate()
        .map(|(n, t)| {
            serde_json::json!({
                "title": t, "link": format!("https://animetosho.net/view/{n}"),
                "torrent_url": format!("https://storage.animetosho.net/{n}.torrent"),
                "info_hash": format!("{n:040x}"), "total_size": 1, "seeders": 5,
            })
        })
        .collect();
    serde_json::Value::from(items).to_string()
}

/// The app's part: fetches the mapping of the anime into the store.
fn fetch_mapping(svc: &TorrentService, store: &Store) {
    let store = store.clone();
    svc.set_mapping_fetch(Arc::new(move |id| {
        let store = store.clone();
        Box::pin(async move {
            let mapping = serde_json::json!({
                "episodes": {"12": {
                    "episodeNumber": 12, "seasonNumber": 1,
                    "absoluteEpisodeNumber": 12, "anidbEid": 274441,
                }},
                "episodeCount": 28,
                "mappings": {"anidb_id": 17617, "thetvdb_id": 424536},
            });
            store.mapping_put(id, &mapping, 0).unwrap();
        })
    }));
}

fn episode_search(provider: &str) -> SearchRequest {
    SearchRequest {
        media_id: AnimeId(154587),
        providers: vec![provider.into()],
        smart: true,
        options: SmartSearchOptions {
            episode_number: 12,
            ..Default::default()
        },
        fresh: true,
    }
}

/// #460: AnimeTosho is asked for the episode by its id. The name of a result only has a veto.
#[tokio::test(start_paused = true)]
async fn animetosho_is_searched_by_episode_id() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeHttp::with(Box::new(|req: &HttpRequest| {
        let body = tosho(&[
            "[G] Sousou no Frieren - 12 (1080p)",
            "[G] Zzyzx Quux - 40 (1080p)",
            "[G] Sousou no Frieren - 04 (1080p)",
            "[G] Zzyzx Quux (01-28) (1080p)",
        ]);
        req.url
            .contains("eid=274441")
            .then(|| resp(200, &[], &body))
    })));
    let store = store();
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, _rx) = service(store.clone(), fake.clone(), launcher, dir.path());
    fetch_mapping(&svc, &store);
    let r = svc
        .search_torrents(episode_search("animetosho"))
        .await
        .unwrap();
    let urls: Vec<String> = fake.requests().into_iter().map(|r| r.url).collect();
    assert_eq!(urls, ["https://feed.animetosho.net/json?eid=274441"]);
    let of = |name: &str| {
        let p = r.torrents.iter().find(|p| p.torrent.name.contains(name));
        let p = p.unwrap();
        (p.torrent.confirmed, p.episode, p.range)
    };
    assert_eq!(of("Frieren - 12"), (true, Some(12), Some((12, 12))));
    // Nothing in the name can be placed: the site knows.
    assert_eq!(of("Quux - 40"), (true, Some(12), Some((12, 12))));
    // Clearly another episode, filed wrongly.
    let wrong = of("Frieren - 04");
    assert!(!wrong.0 && wrong.2 == Some((4, 4)), "{wrong:?}");
    // More than the one episode.
    assert_eq!(of("(01-28)"), (false, None, None));
}

/// Without results for the id, and where an id says nothing, the title is searched.
#[tokio::test(start_paused = true)]
async fn the_title_is_searched_when_the_episode_id_finds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeHttp::with(Box::new(|req: &HttpRequest| {
        if req.url.contains("eid=") {
            // The site fails on it: not a failed search.
            return Some(resp(500, &[], ""));
        }
        let body = tosho(&[
            "[G] Sousou no Frieren - 12 (1080p)",
            "[G] Zzyzx Quux - 40 (1080p)",
        ]);
        Some(resp(200, &[], &body))
    })));
    let store = store();
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, _rx) = service(store.clone(), fake.clone(), launcher, dir.path());
    let by_id = |from: usize| -> Vec<bool> {
        let requests = fake.requests();
        let urls = requests[from..].iter().map(|r| &r.url);
        urls.map(|u| u.contains("eid=")).collect()
    };
    // No mapping yet.
    let req = episode_search("animetosho");
    svc.search_torrents(req.clone()).await.unwrap();
    assert_eq!(by_id(0), [false]);

    fetch_mapping(&svc, &store);
    let r = svc.search_torrents(req.clone()).await.unwrap();
    assert_eq!(by_id(1), [true, false]);
    // Found by title, so a name that cannot be placed stays unconfirmed.
    let confirmed: Vec<_> = r.torrents.iter().filter(|p| p.torrent.confirmed).collect();
    assert_eq!(confirmed.len(), 1);
    assert!(confirmed[0].torrent.name.contains("Frieren - 12"));

    // A batch, and a title the user typed.
    let mut batch = req.clone();
    batch.options.batch = true;
    svc.search_torrents(batch).await.unwrap();
    let mut typed = req;
    typed.options.query = "Frieren".into();
    svc.search_torrents(typed).await.unwrap();
    assert_eq!(by_id(3), [false, false]);
}

/// A later season that is not cached: its releases have nearly the name of the first one, and
/// one of those must not download for it.
#[tokio::test(start_paused = true)]
async fn another_season_is_never_taken() {
    let dir = tempfile::tempdir().unwrap();
    let found = Arc::new(std::sync::Mutex::new(vec![
        "[SubsPlease] Sousou no Frieren S2 - 12 (1080p)",
        "[Erai-raws] Sousou no Frieren 2nd Season - 12 [1080p]",
    ]));
    let web = Arc::new(FakeHttp::with(Box::new({
        let found = found.clone();
        move |_: &HttpRequest| Some(resp(200, &[], &tosho(&found.lock().unwrap())))
    })));
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, _rx) = service(store(), web, launcher, dir.path());
    let mut s = svc.settings();
    s.discovery.search_source_id = "animetosho".into();
    svc.set_settings(s);
    let want = crate::pick::Want::Episode(12);
    assert_eq!(svc.releases(FRIEREN, want).await, Ok(vec![]));
    assert_eq!(svc.download_episode(FRIEREN, want).await, Ok(false));

    // Neither when the site files it wrongly, or its files are read.
    let r = svc.search_torrents(episode_search("animetosho")).await;
    let mut t = r.unwrap().torrents.remove(0);
    t.apply_file_episodes(vec![12], 1, 12);
    assert!(!want.is(&t));

    found.lock().unwrap().push("[X] Frieren - S01E12 [1080p]");
    found
        .lock()
        .unwrap()
        .push("[SubsPlease] Sousou no Frieren - 12 (1080p)");
    tokio::time::advance(Duration::from_secs(3600)).await;
    let list = svc.releases(FRIEREN, want).await.unwrap();
    assert_eq!(list.len(), 2, "{list:#?}");
    assert_eq!(svc.download_episode(FRIEREN, want).await, Ok(true));
}

/// The season before is cached with the anime: its other spelling finds and places releases.
#[tokio::test(start_paused = true)]
async fn a_later_season_knows_the_spellings_of_the_first() {
    use seiton_core::{Relation, RelationType};
    let dir = tempfile::tempdir().unwrap();
    let store = store();
    let to = |id: u32, relation_type, format| Relation {
        relation_type,
        id: AnimeId(id),
        format: Some(format),
        status: None,
        title: "Aoashi".into(),
    };
    let anime = |id: u32, romaji: &str, format, relations| Anime {
        id: AnimeId(id),
        titles: Titles {
            romaji: romaji.into(),
            ..Default::default()
        },
        episodes: Some(12),
        format: Some(format),
        relations,
        ..Default::default()
    };
    let (tv, film) = (MediaFormat::Tv, MediaFormat::Movie);
    let mut first = anime(1, "Aoashi", tv, vec![]);
    first.synonyms = vec!["Ao Ashi".into()];
    let between = anime(
        2,
        "Aoashi Movie",
        film,
        vec![to(1, RelationType::Prequel, tv)],
    );
    let second = vec![
        to(2, RelationType::Prequel, film),
        to(9, RelationType::Adaptation, tv),
    ];
    let second = anime(3, "Aoashi 2nd Season", tv, second);
    for a in [&first, &between, &second] {
        store.upsert_anime(a, 0).unwrap();
    }
    let web = Arc::new(FakeHttp::with(Box::new(|_: &HttpRequest| {
        let names = [
            "[SubsPlease] Ao Ashi S2 - 10 (1080p)",
            "[SubsPlease] Aoashi - 10 (1080p)",
        ];
        Some(resp(200, &[], &tosho(&names)))
    })));
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, _rx) = service(store.clone(), web.clone(), launcher, dir.path());
    let media = |id| crate::lookup::search_media(&store, &svc.anime_view(AnimeId(id)).unwrap(), 10);
    let m = media(3);
    assert!(m.prequel && m.has_related);
    assert_eq!(m.earlier, ["Aoashi", "Ao Ashi"]);
    // A film before the first season is no season.
    let m = media(2);
    assert_eq!((m.prequel, m.earlier.len()), (true, 2));
    assert!(!media(1).prequel);

    let req = SearchRequest {
        media_id: AnimeId(3),
        options: SmartSearchOptions {
            episode_number: 10,
            ..Default::default()
        },
        ..episode_search("animetosho")
    };
    let r = svc.search_torrents(req).await.unwrap();
    let sure: Vec<bool> = r.torrents.iter().map(|t| t.torrent.confirmed).collect();
    assert_eq!(sure, [true, false]);
    let url = &web.requests()[0].url;
    assert!(
        url.contains("%28%28aoashi%29%20%7C%20%28%22ao%20ashi%22%29%29"),
        "{url}"
    );
}

/// Another season or episode goes below what can be the right one, however many seed it.
#[tokio::test(start_paused = true)]
async fn other_seasons_go_last() {
    let dir = tempfile::tempdir().unwrap();
    let web = Arc::new(FakeHttp::with(Box::new(|_: &HttpRequest| {
        let names = [
            "[A] Sousou no Frieren S02E12 (1080p)",
            "[A] Sousou no Frieren - 12 (1080p)",
            "[B] Sousou no Frieren - 12 (1080p)",
        ];
        let mut items: Vec<serde_json::Value> = serde_json::from_str(&tosho(&names)).unwrap();
        items[0]["seeders"] = 900.into();
        items[2]["seeders"] = 50.into();
        Some(resp(200, &[], &serde_json::Value::from(items).to_string()))
    })));
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, _rx) = service(store(), web, launcher, dir.path());
    let r = svc
        .search_torrents(episode_search("animetosho"))
        .await
        .unwrap();
    let rows: Vec<_> = r
        .torrents
        .iter()
        .map(|t| (t.torrent.seeders, t.torrent.other))
        .collect();
    assert_eq!(rows, [(50, false), (5, false), (900, true)]);
}

/// The star keeps what the release was, and comes off as a whole.
#[tokio::test(start_paused = true)]
async fn the_star_keeps_the_kind() {
    let dir = tempfile::tempdir().unwrap();
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, _rx) = service(store(), http(), launcher, dir.path());
    let t = ProviderTorrent {
        name: "[Erai-raws] Sousou no Frieren - 05 [1080p CR WEBRip HEVC AAC]".into(),
        ..Default::default()
    };
    svc.prefer_like(FRIEREN, &t);
    let w = svc.wishes(FRIEREN);
    assert_eq!(
        (w.groups[0].as_str(), w.quality.as_str()),
        ("Erai-raws", "1080p")
    );
    assert_eq!(
        (w.kind.codec.as_str(), w.kind.source.as_str()),
        ("HEVC", "CR")
    );
    // Only on this one of the two kinds the group makes.
    let avc = ProviderTorrent {
        name: "[Erai-raws] Sousou no Frieren - 05 [1080p CR WEB-DL AVC AAC]".into(),
        ..Default::default()
    };
    let on = || {
        let w = &svc.shows()[&FRIEREN].wishes;
        (w.starred(&t), w.starred(&avc))
    };
    assert_eq!(on(), (true, false));
    svc.prefer_release(FRIEREN, "", "");
    assert_eq!(svc.shows()[&FRIEREN].wishes, Default::default());
    assert_eq!(on(), (false, false));
    // One from before kinds is on both, and comes off both.
    svc.prefer_release(FRIEREN, "Erai-raws", "1080p");
    assert_eq!(on(), (true, true));
    svc.prefer_release(FRIEREN, "", "");
    assert_eq!(on(), (false, false));
}

/// NekoBT files releases under the TVDB series; the episode is part of the name.
#[tokio::test(start_paused = true)]
async fn nekobt_is_searched_by_series_too() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeHttp::with(Box::new(|_: &HttpRequest| {
        Some(resp(200, &[], "<rss><channel></channel></rss>"))
    })));
    let store = store();
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, _rx) = service(store.clone(), fake.clone(), launcher, dir.path());
    fetch_mapping(&svc, &store);
    svc.search_torrents(episode_search("nekobt")).await.unwrap();
    let urls: Vec<String> = fake.requests().into_iter().map(|r| r.url).collect();
    assert_eq!(
        urls[0],
        "https://nekobt.to/api/torznab/api?t=tvsearch&limit=100&tvdbid=424536&q=S01E12"
    );
    assert!(urls[1].contains("t=search"), "{urls:#?}");
}

/// A mapping that does not come in time does not hold up the search.
#[tokio::test(start_paused = true)]
async fn a_search_does_not_wait_forever_for_the_mapping() {
    let dir = tempfile::tempdir().unwrap();
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, _rx) = service(store(), http(), launcher, dir.path());
    svc.set_mapping_fetch(Arc::new(|_| Box::pin(std::future::pending())));
    let r = svc.search_torrents(episode_search("nyaa")).await.unwrap();
    assert_eq!(r.torrents.len(), 1);
}

/// #172: a download goes to the folder the library scan found for the anime, else to a
/// new folder in the first library folder, never silently to the client's default.
#[tokio::test(start_paused = true)]
async fn downloads_go_to_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    svc.startup();
    let id = FRIEREN;
    let want = crate::pick::Want::Episode(12);
    let lib = dir.path().join("Anime");
    let found = lib.join("Frieren");
    std::fs::create_dir_all(&found).unwrap();

    // Scan-found folder, nothing set by hand on the anime page.
    svc.set_library(LibraryInfo {
        folders: HashMap::from([(id, found.clone())]),
        roots: vec![lib.clone()],
        ..Default::default()
    });
    assert_eq!(svc.download_episode(id, want).await, Ok(true));
    let d = &svc.downloads()[0];
    assert_eq!(d.destination.as_deref(), Some(found.as_path()));
    assert!(!d.assign_folder);
    svc.remove_download(d.id);

    // No folder yet: a subfolder of the first library folder that becomes the anime's.
    svc.set_library(LibraryInfo {
        roots: vec![lib.clone()],
        ..Default::default()
    });
    assert_eq!(svc.download_episode(id, want).await, Ok(true));
    let d = &svc.downloads()[0];
    assert_eq!(
        d.destination.as_deref(),
        Some(lib.join("Sousou no Frieren").as_path())
    );
    assert!(d.assign_folder);
    let view = svc.anime_view(id);
    assert_eq!(
        svc.destination(view.as_ref(), ""),
        Some((lib.join("Sousou no Frieren"), true)),
        "the Find torrents drawer suggests the same"
    );
}

/// A scripted qBittorrent Web UI (#256). `up`: it answers at all; `files_after`: how many file
/// list requests come back empty first (metadata still loading); `on_request`: runs once while
/// the next request is being answered (a click during the request).
#[derive(Default)]
struct FakeQbit {
    up: std::sync::atomic::AtomicBool,
    files_after: std::sync::atomic::AtomicUsize,
    on_request: Hook,
    /// The same, when a torrent is added.
    on_add: Hook,
}

fn qbit_service(
    dir: &std::path::Path,
) -> (
    TorrentService,
    async_channel::Receiver<TorrentEvent>,
    Arc<FakeQbit>,
    Arc<FakeHttp>,
    Arc<FakeLauncher>,
) {
    use std::sync::atomic::Ordering::SeqCst;
    let qbit = Arc::new(FakeQbit::default());
    qbit.up.store(true, SeqCst);
    let q = qbit.clone();
    let local = Arc::new(FakeHttp::with(Box::new(move |req: &HttpRequest| {
        let mut hooks = vec![q.on_request.lock().unwrap().take()];
        if req.url.contains("/torrents/add") {
            hooks.push(q.on_add.lock().unwrap().take());
        }
        hooks.into_iter().flatten().for_each(|hook| hook());
        if !q.up.load(SeqCst) {
            return None;
        }
        let body = if req.url.contains("/app/version") {
            "v5.0.0"
        } else if req.url.contains("/torrents/files") {
            let left = q.files_after.load(SeqCst);
            if left > 0 {
                q.files_after.store(left - 1, SeqCst);
                "[]"
            } else {
                r#"[{"index":0,"name":"A/01.mkv","size":1},{"index":1,"name":"A/02.mkv","size":1}]"#
            }
        } else {
            "Ok."
        };
        Some(resp(200, &[], body))
    })));
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, rx) = TorrentService::new(
        store(),
        http(),
        local.clone(),
        launcher.clone(),
        Arc::new(TokioClock::new(1_711_800_000)),
        ServiceConfig {
            data_dir: dir.to_path_buf(),
            ..Default::default()
        },
    )
    .unwrap();
    let mut s = svc.settings();
    s.download.client = ClientKind::QBittorrent;
    svc.set_settings(s);
    drain(&rx);
    (svc, rx, qbit, local, launcher)
}

/// One magnet download with a file selection ("deselect file 1").
fn queue_magnet(svc: &TorrentService, dir: &std::path::Path) {
    let hash = "0123456789abcdef0123456789abcdef01234567";
    let t = crate::search::ProviderTorrent {
        item: TorrentItem {
            title: "[Group] A - 01-02".into(),
            link: format!("magnet:?xt=urn:btih:{hash}"),
            magnet: Some(format!("magnet:?xt=urn:btih:{hash}")),
            info_hash: Some(hash.into()),
            source_id: "nyaa".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let _ = svc.download_results_checked(
        &[found(t)],
        None,
        Some(dir.join("dl")),
        Some(crate::download::FileSelection::Deselect(vec![1])),
        None,
        false,
        true,
    );
}

fn paths(local: &FakeHttp, from: usize) -> Vec<String> {
    local.requests()[from..]
        .iter()
        .map(|r| {
            let path = r.url.split("/api/v2").nth(1).unwrap_or_default();
            path.split('?').next().unwrap_or_default().to_string()
        })
        .collect()
}

/// #256: a magnet whose metadata is still loading does not hold the service loop. The job
/// waits in `AwaitingFiles` and is looked at once per pass.
#[tokio::test(start_paused = true)]
async fn file_selection_waits_across_passes() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, rx, qbit, local, _launcher) = qbit_service(dir.path());
    qbit.files_after.store(2, SeqCst);
    queue_magnet(&svc, dir.path());
    drain(&rx);

    let before = tokio::time::Instant::now();
    svc.process_downloads().await;
    assert_eq!(before.elapsed(), Duration::ZERO, "the pass does not sleep");
    let d = svc.downloads().remove(0);
    assert_eq!(d.state, DownloadState::AwaitingFiles, "{:?}", d.last_error);
    assert_eq!(d.attempts, 0);
    assert_eq!(
        paths(&local, 0),
        [
            "/auth/login",
            "/app/version",
            "/torrents/add",
            "/torrents/files"
        ]
    );
    // The loop comes back in a second, and anything else can run before that.
    assert_eq!(wake_at(&svc), Some(svc.now() + 1));
    // A second request for the same torrent is still a duplicate.
    queue_magnet(&svc, dir.path());
    assert_eq!(svc.downloads().len(), 1);
    drain(&rx);

    // Still no files: one more look, nothing for the list to redraw.
    tokio::time::advance(Duration::from_secs(1)).await;
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::AwaitingFiles);
    assert_eq!(paths(&local, 4), ["/torrents/files"]);
    assert!(drain(&rx).is_empty());

    // The files are there: pause, deselect, resume, done.
    tokio::time::advance(Duration::from_secs(1)).await;
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!(d.state, DownloadState::HandedOff, "{:?}", d.last_error);
    assert_eq!(
        paths(&local, 5),
        [
            "/torrents/files",
            "/torrents/pause",
            "/torrents/filePrio",
            "/torrents/resume"
        ]
    );
    let prio = &local.requests()[7];
    assert!(
        String::from_utf8_lossy(prio.body.as_ref().unwrap()).contains("id=1&priority=0"),
        "{prio:?}"
    );
    assert!(
        drain(&rx)
            .iter()
            .any(|e| matches!(e, TorrentEvent::DownloadFinished { ok: true, .. }))
    );
    // No download left to come back for.
    assert_eq!(svc.inner.db.next_download_due().unwrap(), None);
}

/// #256: the wait for the file list still ends after two minutes, with the torrent removed
/// from the client; a cancelled job is not looked at again.
#[tokio::test(start_paused = true)]
async fn file_selection_times_out_and_can_be_cancelled() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit, local, _launcher) = qbit_service(dir.path());
    qbit.files_after.store(usize::MAX, SeqCst);
    queue_magnet(&svc, dir.path());
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::AwaitingFiles);

    tokio::time::advance(Duration::from_secs(119)).await;
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::AwaitingFiles);
    tokio::time::advance(Duration::from_secs(1)).await;
    let seen = local.requests().len();
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!(d.state, DownloadState::Failed);
    assert_eq!(
        d.last_error.as_deref(),
        Some("Timed out waiting for torrent files.")
    );
    assert_eq!(paths(&local, seen), ["/torrents/files", "/torrents/delete"]);

    // Cancelling while it waits.
    svc.remove_download(d.id);
    queue_magnet(&svc, dir.path());
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!(d.state, DownloadState::AwaitingFiles);
    svc.cancel_download(d.id);
    tokio::time::advance(Duration::from_secs(5)).await;
    let seen = local.requests().len();
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::Cancelled);
    assert_eq!(local.requests().len(), seen);
    // No download left to come back for.
    assert_eq!(svc.inner.db.next_download_due().unwrap(), None);
}

/// #256, #285: starting the client does not hold the loop for 30 s either. The job is asked
/// again each second without counting attempts. A client that stays away is waited for, not
/// failed, and is not started again by itself; "Start qBittorrent" starts it.
#[tokio::test(start_paused = true)]
async fn client_start_is_awaited_across_passes() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, rx, qbit, _local, launcher) = qbit_service(dir.path());
    let mut s = svc.settings();
    s.clients.qbittorrent.path = "qbittorrent".into();
    svc.set_settings(s);
    qbit.up.store(false, SeqCst);
    queue_magnet(&svc, dir.path());
    drain(&rx);
    let spawns = || launcher.calls.lock().unwrap().len();

    let before = tokio::time::Instant::now();
    svc.process_downloads().await;
    assert_eq!(before.elapsed(), Duration::ZERO, "the pass does not sleep");
    let d = svc.downloads().remove(0);
    assert_eq!((d.state, d.attempts), (DownloadState::Queued, 0));
    assert_eq!(d.last_error, None);
    assert_eq!(spawns(), 1);
    assert_eq!(wake_at(&svc), Some(svc.now() + 1));
    let wait = svc.client_wait().unwrap();
    assert!(wait.starting && wait.can_start);
    assert_eq!((wait.client, wait.jobs), (ClientKind::QBittorrent, 1));

    // Still starting: asked again, not started again.
    tokio::time::advance(Duration::from_secs(10)).await;
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].attempts, 0);
    assert_eq!(spawns(), 1);

    // It never comes up: the download waits for it, with no attempt counted and no error, and
    // one notification says so.
    tokio::time::advance(Duration::from_secs(20)).await;
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!((d.state, d.attempts), (DownloadState::Queued, 0));
    assert_eq!(d.last_error, None);
    let events = drain(&rx);
    assert!(
        events.iter().any(|e| matches!(e, TorrentEvent::Notify(n)
            if n.title == "1 download waiting for qBittorrent")),
        "{events:?}"
    );
    assert!(events.contains(&TorrentEvent::ClientWaitChanged));
    let wait = svc.client_wait().unwrap();
    assert!(!wait.starting && wait.can_start);
    assert_eq!(wake_at(&svc), Some(svc.now() + 30));

    // The slow timer asks again, without starting it again by itself.
    tokio::time::advance(Duration::from_secs(30)).await;
    svc.process_downloads().await;
    assert_eq!(spawns(), 1);
    assert_eq!(svc.downloads()[0].state, DownloadState::Queued);

    // "Start qBittorrent" starts it and asks at once; this time it answers.
    assert_eq!(svc.start_client(ClientKind::QBittorrent), Ok(()));
    assert_eq!(spawns(), 2);
    assert!(svc.client_wait().unwrap().starting);
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::Queued);
    qbit.up.store(true, SeqCst);
    tokio::time::advance(Duration::from_secs(1)).await;
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!(d.state, DownloadState::HandedOff, "{:?}", d.last_error);
    assert_eq!(spawns(), 2);
    assert_eq!(svc.client_wait(), None);
}

/// A magnet without a file selection, told apart by `n`.
fn queue_plain_magnet(svc: &TorrentService, n: u8) {
    let hash = format!("{n:02x}").repeat(20);
    let t = crate::search::ProviderTorrent {
        item: TorrentItem {
            title: format!("[Group] A - {n:02}"),
            link: format!("magnet:?xt=urn:btih:{hash}"),
            magnet: Some(format!("magnet:?xt=urn:btih:{hash}")),
            info_hash: Some(hash),
            source_id: "nyaa".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let _ = svc.download_results_checked(&[found(t)], None, None, None, None, false, true);
}

/// "Retry in 9m" on a card: a click does not wait out the time.
#[tokio::test(start_paused = true)]
async fn retry_tries_a_waiting_download_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, _rx) = service(store(), http(), launcher.clone(), dir.path());
    // The built-in client would want a download folder first.
    let mut s = svc.settings();
    s.download.client = ClientKind::External;
    svc.set_settings(s);
    queue_plain_magnet(&svc, 1);
    let mut d = svc.downloads().remove(0);
    d.attempts = 2;
    d.last_error = Some("Server returned HTTP 503.".into());
    d.next_attempt_at = Some(svc.now() + 600);
    svc.db().update_download(&d, svc.now()).unwrap();
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::Queued);
    assert!(launcher.calls.lock().unwrap().is_empty(), "backing off");

    svc.retry_download(d.id);
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!(d.state, DownloadState::HandedOff, "{:?}", d.last_error);
    assert_eq!(launcher.calls.lock().unwrap().len(), 1);
}

/// #285: a closed client is a normal state. With "start the client" off the downloads wait,
/// the client is asked once per pass however many wait, nothing ever fails, and they go on
/// by themselves when it answers.
#[tokio::test(start_paused = true)]
async fn closed_client_is_waited_for_not_failed() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, rx, qbit, local, launcher) = qbit_service(dir.path());
    let mut s = svc.settings();
    s.download.start_client = false;
    svc.set_settings(s);
    qbit.up.store(false, SeqCst);
    for n in 1..=3 {
        queue_plain_magnet(&svc, n);
    }
    drain(&rx);

    for pass in 0..40 {
        let seen = local.requests().len();
        svc.process_downloads().await;
        assert_eq!(
            local.requests().len() - seen,
            1,
            "one request in pass {pass}"
        );
        for d in svc.downloads() {
            assert_eq!((d.state, d.attempts), (DownloadState::Queued, 0));
            assert_eq!(d.last_error, None);
        }
        tokio::time::advance(Duration::from_secs(30)).await;
    }
    assert!(launcher.calls.lock().unwrap().is_empty());
    let notified = drain(&rx)
        .into_iter()
        .filter(|e| matches!(e, TorrentEvent::Notify(_)))
        .count();
    assert_eq!(notified, 1, "one notification per wait");
    let wait = svc.client_wait().unwrap();
    assert_eq!(
        (wait.jobs, wait.starting, wait.can_start),
        (3, false, false)
    );
    // Nothing to start it with.
    assert!(svc.start_client(ClientKind::QBittorrent).is_err());

    // A later pass after the client comes up hands them all off.
    qbit.up.store(true, SeqCst);
    svc.process_downloads().await;
    assert!(
        svc.downloads()
            .iter()
            .all(|d| d.state == DownloadState::HandedOff)
    );
    assert_eq!(svc.client_wait(), None);
}

/// #285: the app's own probe reaching the client makes the waiting downloads due at once.
#[tokio::test(start_paused = true)]
async fn app_probe_wakes_waiting_downloads() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit, _local, _launcher) = qbit_service(dir.path());
    qbit.up.store(false, SeqCst);
    queue_plain_magnet(&svc, 1);
    svc.process_downloads().await;
    assert_eq!(wake_at(&svc), Some(svc.now() + 30));
    qbit.up.store(true, SeqCst);
    svc.client_reachable(ClientKind::QBittorrent);
    assert_eq!(wake_at(&svc), Some(svc.now()));
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::HandedOff);
}

/// #285: with the setting on (the default) and an executable found on the computer, a
/// download that finds the client closed starts it once and goes on when it answers.
#[tokio::test(start_paused = true)]
async fn found_client_is_started_when_a_download_needs_it() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit, _local, launcher) = qbit_service(dir.path());
    *launcher.found.lock().unwrap() = Some(PathBuf::from("/opt/qbittorrent"));
    assert_eq!(
        svc.found_client(ClientKind::QBittorrent),
        Some(PathBuf::from("/opt/qbittorrent"))
    );
    qbit.up.store(false, SeqCst);
    queue_plain_magnet(&svc, 1);
    queue_plain_magnet(&svc, 2);
    svc.process_downloads().await;
    let calls = launcher.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "started once for both");
    assert_eq!(calls[0].0, "/opt/qbittorrent");
    assert!(svc.client_wait().unwrap().starting);

    qbit.up.store(true, SeqCst);
    tokio::time::advance(Duration::from_secs(1)).await;
    svc.process_downloads().await;
    assert!(
        svc.downloads()
            .iter()
            .all(|d| d.state == DownloadState::HandedOff)
    );
    assert_eq!(launcher.calls.lock().unwrap().len(), 1);
}

/// #285: a job waiting for its file list does not use up its two minutes while the client
/// is closed; the wait starts over when it answers.
#[tokio::test(start_paused = true)]
async fn file_list_wait_pauses_while_the_client_is_closed() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit, _local, _launcher) = qbit_service(dir.path());
    qbit.files_after.store(usize::MAX, SeqCst);
    queue_magnet(&svc, dir.path());
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::AwaitingFiles);

    qbit.up.store(false, SeqCst);
    for _ in 0..10 {
        tokio::time::advance(Duration::from_secs(30)).await;
        svc.process_downloads().await;
        let d = svc.downloads().remove(0);
        assert_eq!(d.state, DownloadState::AwaitingFiles, "{:?}", d.last_error);
        assert_eq!(d.attempts, 0);
    }
    assert!(svc.client_wait().is_some());

    // Back after five minutes: still a fresh two minutes for the file list.
    qbit.up.store(true, SeqCst);
    tokio::time::advance(Duration::from_secs(30)).await;
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::AwaitingFiles);
    tokio::time::advance(Duration::from_secs(60)).await;
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::AwaitingFiles);
    qbit.files_after.store(0, SeqCst);
    tokio::time::advance(Duration::from_secs(1)).await;
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!(d.state, DownloadState::HandedOff, "{:?}", d.last_error);
}

/// #285: with "Start downloads: When I press Start" every new download is held, the drawer's
/// and the feed's alike; held downloads block duplicates, are never processed, survive a
/// restart and a switch back to "Right away"; Start, Start all and Hold move them.
#[tokio::test(start_paused = true)]
async fn manual_queue_holds_downloads_until_started() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, rx, _qbit, local, _launcher) = qbit_service(dir.path());
    let mut s = svc.settings();
    s.download.queue_start = crate::settings::QueueStart::Manual;
    svc.set_settings(s);
    assert!(svc.queue_held());
    queue_plain_magnet(&svc, 1);
    queue_plain_magnet(&svc, 2);
    queue_plain_magnet(&svc, 1);
    let downloads = svc.downloads();
    assert_eq!(downloads.len(), 2, "a held download is already queued");
    assert!(downloads.iter().all(|d| d.state == DownloadState::Held));
    assert!(drain(&rx).contains(&TorrentEvent::DownloadsChanged));

    svc.process_downloads().await;
    assert!(local.requests().is_empty(), "nothing is sent");
    assert_eq!(wake_at(&svc), None);

    // A restart leaves them held, and so does switching back to "Right away".
    let reopened = crate::repo::TorrentDb::open(svc.db().store().clone()).unwrap();
    assert!(
        reopened
            .downloads()
            .unwrap()
            .iter()
            .all(|d| d.state == DownloadState::Held)
    );
    let mut s = svc.settings();
    s.download.queue_start = crate::settings::QueueStart::Immediately;
    svc.set_settings(s);
    svc.process_downloads().await;
    assert!(local.requests().is_empty());
    assert!(
        svc.downloads()
            .iter()
            .all(|d| d.state == DownloadState::Held)
    );

    // Start one: it goes; the other stays.
    let (first, second) = (downloads[0].id, downloads[1].id);
    svc.start_download(first);
    svc.process_downloads().await;
    let state = |id: i64| svc.inner.db.download(id).unwrap().unwrap().state;
    assert_eq!(state(first), DownloadState::HandedOff);
    assert_eq!(state(second), DownloadState::Held);

    // Hold works on a queued job only; Start all starts the rest.
    svc.hold_download(first);
    assert_eq!(state(first), DownloadState::HandedOff);
    queue_plain_magnet(&svc, 3);
    let third = svc.downloads().last().unwrap().id;
    assert_eq!(state(third), DownloadState::Queued);
    svc.hold_download(third);
    assert_eq!(state(third), DownloadState::Held);
    svc.start_held_downloads();
    assert_eq!(state(second), DownloadState::Queued);
    assert_eq!(state(third), DownloadState::Queued);
    svc.process_downloads().await;
    assert!(
        svc.downloads()
            .iter()
            .all(|d| d.state == DownloadState::HandedOff)
    );
}

/// #285: "Hold" pressed while the queue asks the client for that job wins: the job is not
/// sent, and a closed client does not put it back in the queue either.
#[tokio::test(start_paused = true)]
async fn hold_while_the_client_is_asked_stays_held() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit, local, _launcher) = qbit_service(dir.path());
    let mut s = svc.settings();
    s.download.start_client = false;
    svc.set_settings(s);
    let state = |id: i64| svc.inner.db.download(id).unwrap().unwrap().state;
    for up in [true, false] {
        qbit.up.store(up, SeqCst);
        queue_plain_magnet(&svc, if up { 1 } else { 2 });
        let id = svc.downloads().last().unwrap().id;
        let hold = svc.clone();
        *qbit.on_request.lock().unwrap() = Some(Box::new(move || hold.hold_download(id)));
        svc.process_downloads().await;
        assert_eq!(state(id), DownloadState::Held, "client up: {up}");
    }
    assert!(
        !local
            .requests()
            .iter()
            .any(|r| r.url.contains("/torrents/add")),
        "nothing was sent"
    );
}

/// A job cancelled, removed or retried while the client gets its torrent stays as the user left
/// it, and the torrent goes again.
#[tokio::test(start_paused = true)]
async fn cancel_while_the_torrent_is_added_takes_it_back() {
    type Act = fn(&TorrentService, i64);
    let retry: Act = |s, id| {
        s.cancel_download(id);
        s.retry_download(id);
    };
    // What the user does, the row after it, and how often the torrent is added.
    let cases: [(Act, Option<DownloadState>, usize); 3] = [
        (
            |s, id| s.cancel_download(id),
            Some(DownloadState::Cancelled),
            1,
        ),
        (|s, id| s.remove_download(id), None, 1),
        (retry, Some(DownloadState::HandedOff), 2),
    ];
    for selection in [false, true] {
        for (act, left, adds) in cases {
            let dir = tempfile::tempdir().unwrap();
            let (svc, rx, qbit, local, _launcher) = qbit_service(dir.path());
            if selection {
                queue_magnet(&svc, dir.path());
            } else {
                queue_plain_magnet(&svc, 1);
            }
            let id = svc.downloads()[0].id;
            let user = svc.clone();
            *qbit.on_add.lock().unwrap() = Some(Box::new(move || act(&user, id)));
            drain(&rx);
            svc.process_downloads().await;
            let state = svc.downloads().first().map(|d| d.state);
            assert_eq!(state, left, "selection: {selection}");
            let paths = paths(&local, 0);
            let count = |path: &str| paths.iter().filter(|p| *p == path).count();
            // The second run of a retried job is not taken back.
            assert_eq!(count("/torrents/delete"), 1, "{paths:?}");
            assert_eq!(count("/torrents/add"), adds);
            let finished = drain(&rx)
                .iter()
                .filter(|e| matches!(e, TorrentEvent::DownloadFinished { .. }))
                .count();
            assert_eq!(finished, adds - 1);
        }
    }
}

/// #285: with the queue starting on a button, automatic downloads are held too, and the
/// notification says they were added to the queue.
#[tokio::test(start_paused = true)]
async fn manual_queue_holds_automatic_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    airs(&st, &[(12, NOW - 60)]);
    let (svc, rx) = following(&st, http(), dir.path());
    let mut s = svc.settings();
    s.download.queue_start = crate::settings::QueueStart::Manual;
    svc.set_settings(s);
    svc.run_followed().await;
    let downloads = svc.downloads();
    assert_eq!(downloads.len(), 1);
    assert_eq!(downloads[0].state, DownloadState::Held);
    let events = drain(&rx);
    assert!(
        events.iter().any(|e| matches!(e, TorrentEvent::Notify(n)
            if n.title == "New episode added to the queue")),
        "{events:?}"
    );
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::Held);
}

/// #256: a job cancelled while it waited for its file list and retried later gets a new two
/// minutes, not the deadline of the first wait.
#[tokio::test(start_paused = true)]
async fn retried_file_selection_waits_again() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit, _local, _launcher) = qbit_service(dir.path());
    qbit.files_after.store(usize::MAX, SeqCst);
    queue_magnet(&svc, dir.path());
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!(d.state, DownloadState::AwaitingFiles);
    svc.cancel_download(d.id);

    tokio::time::advance(Duration::from_secs(300)).await;
    svc.retry_download(d.id);
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!(d.state, DownloadState::AwaitingFiles, "{:?}", d.last_error);
}

/// #256, #285: jobs for two closed clients each start their client once and then wait for it;
/// they do not start both clients again on every pass, and nothing counts an attempt. Each
/// client is started again by itself only after the ten-minute limit.
#[tokio::test(start_paused = true)]
async fn two_starting_clients_keep_their_own_wait() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, rx, qbit, _local, launcher) = qbit_service(dir.path());
    let mut s = svc.settings();
    s.clients.qbittorrent.path = "qbittorrent".into();
    s.clients.transmission.path = "transmission".into();
    svc.set_settings(s);
    // Already in qBittorrent waiting for its file list, so switching clients leaves it there.
    qbit.files_after.store(usize::MAX, SeqCst);
    queue_magnet(&svc, dir.path());
    svc.process_downloads().await;
    assert_eq!(svc.downloads()[0].state, DownloadState::AwaitingFiles);
    qbit.up.store(false, SeqCst);
    tokio::time::advance(Duration::from_secs(1)).await;
    let mut s = svc.settings();
    s.download.client = ClientKind::Transmission;
    svc.set_settings(s);
    let hash = "89abcdef0123456789abcdef0123456789abcdef";
    let t = crate::search::ProviderTorrent {
        item: TorrentItem {
            title: "[Group] B - 01".into(),
            link: format!("magnet:?xt=urn:btih:{hash}"),
            magnet: Some(format!("magnet:?xt=urn:btih:{hash}")),
            info_hash: Some(hash.into()),
            source_id: "nyaa".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let _ = svc.download_results_checked(
        &[found(t)],
        None,
        Some(dir.path().join("dl")),
        None,
        None,
        false,
        true,
    );
    drain(&rx);
    let spawns = || launcher.calls.lock().unwrap().len();
    let jobs = || {
        svc.downloads()
            .iter()
            .map(|d| (d.client, d.state, d.attempts))
            .collect::<Vec<_>>()
    };

    svc.process_downloads().await;
    assert_eq!(spawns(), 2);
    let mut asked = 0;
    // Every second for almost ten minutes, as a loop woken by anything would.
    for _ in 0..(super::downloads::CLIENT_RESTART_SECS - 1) {
        tokio::time::advance(Duration::from_secs(1)).await;
        if wake_at(&svc).is_some_and(|at| at <= svc.now()) {
            asked += 1;
        }
        svc.process_downloads().await;
    }
    assert_eq!(spawns(), 2, "each client is started once");
    // Asked each second while starting, then on the slow timer: no loop.
    assert!(asked < 2 * 30 + 2 * 20, "asked {asked} times");
    let mut j = jobs();
    j.sort_by_key(|j| j.0 == ClientKind::Transmission);
    assert_eq!(
        j,
        [
            (ClientKind::QBittorrent, DownloadState::AwaitingFiles, 0),
            (ClientKind::Transmission, DownloadState::Queued, 0)
        ]
    );
    assert!(svc.downloads().iter().all(|d| d.last_error.is_none()));
    // The selected client's wait is the one shown.
    assert_eq!(svc.client_wait().unwrap().client, ClientKind::Transmission);
    let notified = drain(&rx)
        .into_iter()
        .filter(|e| matches!(e, TorrentEvent::Notify(_)))
        .count();
    assert_eq!(notified, 2, "one notification per client");

    // Past the limit each is started once more by itself.
    for _ in 0..31 {
        tokio::time::advance(Duration::from_secs(1)).await;
        svc.process_downloads().await;
    }
    assert_eq!(spawns(), 4);

    // One client answering ends its own wait only.
    svc.client_answered(ClientKind::QBittorrent);
    assert!(
        svc.state()
            .client_down
            .contains_key(&ClientKind::Transmission)
    );
}

/// Waiting downloads (`queued`, `held`) follow a client switch (and leftovers follow at startup),
/// retrying a failed download uses the selected client, and anything already at the old client
/// stays there.
#[cfg(feature = "builtin-client")]
#[tokio::test(start_paused = true)]
async fn waiting_and_retried_downloads_follow_the_selected_client() {
    use crate::download::DownloadRequest;
    use std::sync::atomic::Ordering::SeqCst;

    let dir = tempfile::tempdir().unwrap();
    let default_folder = dir.path().join("Downloads");
    let (svc, rx, qbit, local, _launcher) = qbit_service(dir.path());
    svc.set_config(ServiceConfig {
        data_dir: dir.path().to_path_buf(),
        default_folder: Some(default_folder.clone()),
        ..Default::default()
    });
    let mut s = svc.settings();
    s.download.start_client = false;
    svc.set_settings(s);

    // 1. One download already handed off to qBittorrent stays on qBittorrent.
    queue_plain_magnet(&svc, 1);
    svc.process_downloads().await;
    let handed_off = svc.downloads()[0].id;
    assert_eq!(
        svc.db().download(handed_off).unwrap().unwrap().state,
        DownloadState::HandedOff
    );

    // 2. A queued download (without a destination) waits for closed qBittorrent.
    qbit.up.store(false, SeqCst);
    let hash_q = "0000000000000000000000000000000000000002";
    let mut req_q = DownloadRequest::from_item(
        &TorrentItem {
            title: "Queued show - 02".into(),
            link: format!("magnet:?xt=urn:btih:{hash_q}"),
            magnet: Some(format!("magnet:?xt=urn:btih:{hash_q}")),
            info_hash: Some(hash_q.into()),
            ..Default::default()
        },
        None,
        None,
        DownloadOrigin::Manual,
    );
    req_q.client = ClientKind::QBittorrent;
    let queued = svc.db().insert_download(&req_q, svc.now()).unwrap();
    svc.process_downloads().await;
    assert!(
        svc.db()
            .download(queued)
            .unwrap()
            .unwrap()
            .next_attempt_at
            .is_some()
    );

    // 3. A held download made while qBittorrent was selected.
    let mut s = svc.settings();
    s.download.queue_start = crate::settings::QueueStart::Manual;
    svc.set_settings(s);
    queue_plain_magnet(&svc, 3);
    let held = svc.downloads().last().unwrap().id;
    assert_eq!(
        svc.db().download(held).unwrap().unwrap().state,
        DownloadState::Held
    );

    // 4. A failed download on qBittorrent.
    queue_plain_magnet(&svc, 4);
    let failed = svc.downloads().last().unwrap().id;
    let mut f = svc.db().download(failed).unwrap().unwrap();
    f.state = DownloadState::Failed;
    f.last_error = Some("old error".into());
    svc.db().update_download(&f, svc.now()).unwrap();

    // Switch to built-in: queued and held move right away (with retry time cleared), handed-off
    // and failed stay on qBittorrent until failed is retried.
    let qbit_adds_before = paths(&local, 0)
        .iter()
        .filter(|p| *p == "/torrents/add")
        .count();
    drain(&rx);
    let mut s = svc.settings();
    s.download.client = ClientKind::Builtin;
    svc.set_settings(s);
    assert!(drain(&rx).contains(&TorrentEvent::DownloadsChanged));

    let dl = |id| svc.db().download(id).unwrap().unwrap();
    assert_eq!(dl(handed_off).client, ClientKind::QBittorrent);
    assert_eq!(dl(queued).client, ClientKind::Builtin);
    assert_eq!(dl(queued).next_attempt_at, None);
    assert_eq!(dl(held).client, ClientKind::Builtin);
    assert_eq!(dl(failed).client, ClientKind::QBittorrent);
    assert!(svc.client_wait().is_none());

    // Queued starts immediately on built-in and gets its default folder.
    svc.process_downloads().await;
    assert_eq!(dl(queued).state, DownloadState::HandedOff);
    let builtin_q = svc.db().builtin_torrent(hash_q).unwrap().unwrap();
    assert_eq!(builtin_q.folder, default_folder);

    // Starting the held download and retrying the failed download both use built-in.
    svc.start_download(held);
    svc.retry_download(failed);
    assert_eq!(dl(failed).client, ClientKind::Builtin);
    svc.process_downloads().await;
    assert_eq!(dl(held).state, DownloadState::HandedOff);
    assert_eq!(dl(failed).state, DownloadState::HandedOff);
    let qbit_adds_after = paths(&local, 0)
        .iter()
        .filter(|p| *p == "/torrents/add")
        .count();
    assert_eq!(qbit_adds_after, qbit_adds_before);

    // Leftovers from an older run (already saved with another client) move once at startup.
    let insert_old = |n: u32, state: DownloadState, next: Option<i64>| {
        let hash = format!("{n:040x}");
        let mut req = DownloadRequest::from_item(
            &TorrentItem {
                title: format!("Leftover - {n}"),
                link: format!("magnet:?xt=urn:btih:{hash}"),
                magnet: Some(format!("magnet:?xt=urn:btih:{hash}")),
                info_hash: Some(hash),
                ..Default::default()
            },
            None,
            None,
            DownloadOrigin::Manual,
        );
        req.client = ClientKind::QBittorrent;
        req.state = state;
        let id = svc.db().enqueue_download(&req, svc.now()).unwrap().unwrap();
        if let Some(at) = next {
            let mut row = dl(id);
            row.next_attempt_at = Some(at);
            svc.db().update_download(&row, svc.now()).unwrap();
        }
        id
    };
    let old_queued = insert_old(5, DownloadState::Queued, Some(svc.now() + 300));
    let old_held = insert_old(6, DownloadState::Held, None);
    let old_awaiting = insert_old(7, DownloadState::Queued, None);
    let mut aw = dl(old_awaiting);
    aw.state = DownloadState::AwaitingFiles;
    svc.db().update_download(&aw, svc.now()).unwrap();

    svc.startup();
    assert_eq!(dl(old_queued).client, ClientKind::Builtin);
    assert_eq!(dl(old_queued).next_attempt_at, None);
    assert_eq!(dl(old_held).client, ClientKind::Builtin);
    assert_eq!(dl(old_awaiting).client, ClientKind::QBittorrent);
    assert_eq!(dl(handed_off).client, ClientKind::QBittorrent);

    svc.close().await;
}

/// Switching clients while `process_downloads` is waiting on the old client (whether it then
/// answers or is unreachable) or while a `Fetching` job fails and returns to `Queued` moves the
/// download straight to the new client with no wait left from the old one.
#[cfg(feature = "builtin-client")]
#[tokio::test(start_paused = true)]
async fn client_switch_while_asking_old_client_moves_download_to_new_client() {
    use std::sync::atomic::Ordering::SeqCst;

    // 1 & 2: switching to Built-in while `client_ready(qBittorrent).await` is waiting, both when
    // qBittorrent is closed and when it answers.
    for up in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (svc, _rx, qbit, local, _launcher) = qbit_service(dir.path());
        svc.set_config(ServiceConfig {
            data_dir: dir.path().to_path_buf(),
            default_folder: Some(dir.path().join("Downloads")),
            ..Default::default()
        });
        let mut s = svc.settings();
        s.download.start_client = false;
        svc.set_settings(s);
        qbit.up.store(up, SeqCst);

        queue_plain_magnet(&svc, 1);
        let id = svc.downloads()[0].id;
        let switch = svc.clone();
        *qbit.on_request.lock().unwrap() = Some(Box::new(move || {
            let mut s = switch.settings();
            s.download.client = ClientKind::Builtin;
            switch.set_settings(s);
        }));

        svc.process_downloads().await;
        let d = svc.db().download(id).unwrap().unwrap();
        assert_eq!(d.client, ClientKind::Builtin, "client up: {up}");
        assert_eq!(d.state, DownloadState::HandedOff, "client up: {up}");
        assert_eq!(d.next_attempt_at, None, "client up: {up}");
        assert!(
            !local
                .requests()
                .iter()
                .any(|r| r.url.contains("/torrents/add")),
            "nothing was sent to qBittorrent (up: {up})"
        );
        assert!(svc.client_wait().is_none(), "client up: {up}");
        assert_eq!(svc.db().builtin_torrents().unwrap().len(), 1);
        svc.close().await;
    }

    // 3: a job already in `Fetching` whose add fails (qBittorrent went down mid-add) returns to
    // `Queued`; if the user switched to Built-in meanwhile, it moves to Built-in with no wait.
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit, _local, _launcher) = qbit_service(dir.path());
    svc.set_config(ServiceConfig {
        data_dir: dir.path().to_path_buf(),
        default_folder: Some(dir.path().join("Downloads")),
        ..Default::default()
    });
    let mut s = svc.settings();
    s.download.start_client = false;
    svc.set_settings(s);
    queue_plain_magnet(&svc, 3);
    let id = svc.downloads()[0].id;
    let switch = svc.clone();
    let down = qbit.clone();
    *qbit.on_add.lock().unwrap() = Some(Box::new(move || {
        down.up.store(false, SeqCst);
        let mut s = switch.settings();
        s.download.client = ClientKind::Builtin;
        switch.set_settings(s);
    }));
    svc.process_downloads().await;
    let d = svc.db().download(id).unwrap().unwrap();
    assert_eq!(d.client, ClientKind::Builtin);
    assert_eq!(d.state, DownloadState::HandedOff, "{:?}", d.last_error);
    assert_eq!(d.next_attempt_at, None);
    assert!(svc.client_wait().is_none());
    assert_eq!(svc.db().builtin_torrents().unwrap().len(), 1);
    svc.close().await;
}

/// Without a user-chosen folder, files indexed on a disconnected library drive still keep that
/// folder as the destination (waiting for the drive) even when a second library folder is online.
#[tokio::test(start_paused = true)]
async fn missing_library_drive_waits_even_without_user_folder() {
    let dir = tempfile::tempdir().unwrap();
    let missing_root = dir.path().join("DisconnectedDrive");
    let missing_folder = missing_root.join("Sousou no Frieren");
    let online_root = dir.path().join("OnlineLibrary");
    std::fs::create_dir_all(&online_root).unwrap();

    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let mut s = svc.settings();
    s.download.client = ClientKind::External;
    svc.set_settings(s);
    // No user folder set; the library index reports the anime's files on the missing drive.
    assert!(
        svc.db()
            .store()
            .get_anime_user(FRIEREN)
            .unwrap()
            .unwrap_or_default()
            .folder
            .is_empty()
    );
    svc.set_library(LibraryInfo {
        folders: HashMap::from([(FRIEREN, missing_folder.clone())]),
        roots: vec![missing_root.clone(), online_root],
        ..Default::default()
    });

    assert_eq!(
        svc.destination(svc.anime_view(FRIEREN).as_ref(), ""),
        Some((missing_folder.clone(), false))
    );
    let want = crate::pick::Want::Episode(12);
    assert_eq!(svc.download_episode(FRIEREN, want).await, Ok(true));
    svc.process_downloads().await;
    let d = svc.downloads().remove(0);
    assert_eq!(d.destination, Some(missing_folder));
    assert_eq!(d.state, DownloadState::Queued);
    assert!(
        d.last_error
            .as_deref()
            .is_some_and(|e| e.contains("is not connected")),
        "{:?}",
        d.last_error
    );
}

/// #361: the built-in client is always there, so a download goes to it without a wait, and its
/// queue row ends as done, also when the torrent was complete before the row was handed off.
#[cfg(feature = "builtin-client")]
#[tokio::test(start_paused = true)]
async fn built_in_client_takes_downloads_and_finishes_their_rows() {
    use crate::download::DownloadRequest;
    let dir = tempfile::tempdir().unwrap();
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, rx) = service(store(), http(), launcher.clone(), dir.path());
    let mut s = svc.settings();
    s.download.client = ClientKind::Builtin;
    svc.set_settings(s);
    let hash = "0123456789abcdef0123456789abcdef01234567";
    let download = || {
        let item = TorrentItem {
            title: "Sousou no Frieren - 12".into(),
            magnet: Some(format!("magnet:?xt=urn:btih:{}", hash.to_uppercase())),
            ..Default::default()
        };
        let mut req = DownloadRequest::from_item(&item, None, None, DownloadOrigin::Manual);
        req.client = ClientKind::Builtin;
        req.destination = Some(dir.path().join("anime"));
        svc.db().insert_download(&req, svc.now()).unwrap()
    };
    let state = |id| svc.db().download(id).unwrap().unwrap().state;

    let first = download();
    svc.tick().await;
    assert_eq!(state(first), DownloadState::HandedOff);
    assert!(svc.client_wait().is_none());
    let transfers = svc.builtin_transfers().unwrap();
    assert_eq!(transfers[0].hash, hash);

    // The engine has it completely.
    svc.db()
        .edit_builtin_torrent(hash, |t| t.done_at = Some(1))
        .unwrap();
    drain(&rx);
    let second = download();
    svc.tick().await;
    assert_eq!(state(first), DownloadState::Done);
    assert_eq!(state(second), DownloadState::Done);
    assert!(drain(&rx).contains(&TorrentEvent::DownloadsChanged));
    // Nothing runs, so closing does not wait.
    svc.close().await;
}

/// #392: with a proxy that cannot be used, a `.torrent` for the built-in client is not fetched.
/// The download waits, and goes on as soon as the proxy is right.
#[cfg(feature = "builtin-client")]
#[tokio::test(start_paused = true)]
async fn a_download_waits_for_the_proxy_of_the_built_in_client() {
    use crate::download::DownloadRequest;
    use crate::settings::BuiltinProxyKind;
    let dir = tempfile::tempdir().unwrap();
    let torrent = "d4:infod6:lengthi1e4:name5:a.mkv12:piece lengthi16384e6:pieces20:\
                   xxxxxxxxxxxxxxxxxxxxee";
    let web = Arc::new(FakeHttp::with(Box::new(move |_: &HttpRequest| {
        Some(resp(200, &[], torrent))
    })));
    let (svc, rx) = service(
        store(),
        web.clone(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    svc.set_proxy(&Default::default());
    let choose = |kind| {
        let mut s = svc.settings();
        s.download.client = ClientKind::Builtin;
        s.clients.builtin.proxy.kind = kind;
        svc.set_settings(s);
    };
    choose(BuiltinProxyKind::Socks5);
    let download = || {
        let item = TorrentItem {
            title: "Sousou no Frieren - 12".into(),
            link: "https://nyaa.si/download/1234567.torrent".into(),
            ..Default::default()
        };
        let mut req = DownloadRequest::from_item(&item, None, None, DownloadOrigin::Manual);
        req.client = ClientKind::Builtin;
        req.destination = Some(dir.path().join("anime"));
        svc.db().insert_download(&req, svc.now()).unwrap()
    };
    let ids = [download(), download()];
    drain(&rx);
    svc.process_downloads().await;
    let why = "The proxy is incomplete.";
    for id in ids {
        let d = svc.db().download(id).unwrap().unwrap();
        assert_eq!((d.state, d.attempts), (DownloadState::Queued, 0));
        assert_eq!(d.last_error.as_deref(), Some(why));
    }
    assert!(web.requests().is_empty());
    assert_eq!(svc.builtin_error().as_deref(), Some(why));
    svc.remove_download(ids[0]);
    assert_eq!(svc.builtin_error().as_deref(), Some(why));
    svc.remove_download(ids[1]);
    assert_eq!(svc.builtin_error(), None);
    let ids = [download(), download()];
    svc.process_downloads().await;
    let told = |e: &TorrentEvent| matches!(e, TorrentEvent::Notify(n) if n.body.contains(why));
    // Once for each time it starts to wait.
    assert_eq!(drain(&rx).iter().filter(|e| told(e)).count(), 2);

    choose(BuiltinProxyKind::App);
    svc.process_downloads().await;
    assert_eq!(web.requests().len(), 2);
    for id in ids {
        let d = svc.db().download(id).unwrap().unwrap();
        assert_eq!((d.state, d.last_error), (DownloadState::HandedOff, None));
    }
    assert_eq!(svc.builtin_error(), None);
    svc.close().await;
}

/// #361: without a library or a download folder (a new install) the built-in client saves to
/// its default folder.
#[cfg(feature = "builtin-client")]
#[tokio::test(start_paused = true)]
async fn built_in_client_has_a_default_folder() {
    use crate::download::DownloadRequest;
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let folder = dir.path().join("Downloads");
    svc.set_config(ServiceConfig {
        data_dir: dir.path().to_path_buf(),
        default_folder: Some(folder.clone()),
        ..Default::default()
    });
    let hash = "0123456789abcdef0123456789abcdef01234567";
    let item = TorrentItem {
        title: "Sousou no Frieren - 12".into(),
        magnet: Some(format!("magnet:?xt=urn:btih:{hash}")),
        ..Default::default()
    };
    let mut req = DownloadRequest::from_item(&item, None, None, DownloadOrigin::Manual);
    req.client = ClientKind::Builtin;
    let id = svc.db().insert_download(&req, svc.now()).unwrap();
    svc.tick().await;
    let job = svc.db().download(id).unwrap().unwrap();
    assert_eq!(job.state, DownloadState::HandedOff, "{:?}", job.last_error);
    let added = svc.db().builtin_torrents().unwrap();
    assert_eq!(added[0].folder, folder);
    assert!(folder.is_dir());
    svc.close().await;
}

/// #438: every torrent of the built-in client is on the Torrents page, also one whose download
/// an earlier version forgot. It says nothing about episodes, and Remove takes both away.
#[cfg(feature = "builtin-client")]
#[tokio::test(start_paused = true)]
async fn a_built_in_torrent_without_a_download_gets_one() {
    use crate::repo::BuiltinTorrent;
    use crate::service::TransferAction;
    let dir = tempfile::tempdir().unwrap();
    let (svc, rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let hash = |c: char| c.to_string().repeat(40);
    let torrent = |c, done_at| BuiltinTorrent {
        hash: hash(c),
        name: format!("Frieren {c}"),
        folder: "/anime".into(),
        media_id: Some(FRIEREN),
        added_at: 5,
        done_at,
        ..Default::default()
    };
    let nothing_chosen = BuiltinTorrent {
        unwanted: vec![u32::MAX],
        ..torrent('d', None)
    };
    for t in [
        torrent('a', None),
        torrent('b', Some(9)),
        torrent('c', None),
        nothing_chosen,
    ] {
        svc.db().add_builtin_torrent(&t, None).unwrap();
    }
    // Of these two only the first still says something about its torrent.
    let download = |c, state| {
        let req = crate::download::DownloadRequest {
            link: format!("https://nyaa.si/{c}"),
            info_hash: Some(hash(c).to_uppercase()),
            client: ClientKind::Builtin,
            ..Default::default()
        };
        let id = svc.db().enqueue_download(&req, 1).unwrap().unwrap();
        let mut d = svc.db().download(id).unwrap().unwrap();
        d.state = state;
        svc.db().update_download(&d, NOW).unwrap();
        id
    };
    let known = download('c', DownloadState::HandedOff);
    let cancelled = download('a', DownloadState::Cancelled);
    drain(&rx);

    // A second start adds nothing.
    for _ in 0..2 {
        svc.startup();
        let mut all = svc.downloads();
        all.sort_by_key(|d| d.id);
        let ids: Vec<i64> = all.iter().map(|d| d.id).take(2).collect();
        assert_eq!(ids, [known, cancelled]);
        let new: Vec<_> = all[2..]
            .iter()
            .map(|d| (d.info_hash.clone().unwrap(), d.state))
            .collect();
        assert_eq!(
            new,
            [
                (hash('a'), DownloadState::HandedOff),
                (hash('b'), DownloadState::Done)
            ]
        );
        let d = &all[2];
        assert_eq!(
            (d.title.as_str(), d.client),
            ("Frieren a", ClientKind::Builtin)
        );
        assert_eq!(d.destination.as_deref(), Some("/anime".as_ref()));
        assert_eq!((d.media_id, d.episode), (Some(FRIEREN), None));
        assert!(!d.assign_folder && !d.add_to_list);
    }
    let events = drain(&rx);
    assert!(events.contains(&TorrentEvent::DownloadsChanged));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TorrentEvent::Notify(_) | TorrentEvent::Error(_)))
    );

    // What the Torrents page does for Remove.
    let id = svc.downloads().iter().map(|d| d.id).max().unwrap();
    svc.transfer_action(ClientKind::Builtin, vec![hash('b')], TransferAction::Remove)
        .await
        .unwrap();
    svc.remove_download(id);
    svc.startup();
    let left = svc.downloads();
    assert!(left.iter().all(|d| d.info_hash != Some(hash('b'))));
    assert!(svc.db().builtin_torrent(&hash('b')).unwrap().is_none());
}

/// Torrents of the built-in client go on after another client was selected, so they stay listed
/// and can still be stopped (15.4), next to whatever the selected client answers.
#[cfg(feature = "builtin-client")]
#[tokio::test]
async fn built_in_transfers_stay_within_reach_after_a_switch() {
    let dir = tempfile::tempdir().unwrap();
    let local = Arc::new(FakeHttp::default());
    let (svc, _rx) = TorrentService::new(
        store(),
        http(),
        local.clone(),
        Arc::new(FakeLauncher::default()),
        Arc::new(TokioClock::new(1_711_800_000)),
        ServiceConfig {
            data_dir: dir.path().to_path_buf(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(svc.builtin_transfers(), Ok(Vec::new()));
    let hash = "0123456789abcdef0123456789abcdef01234567";
    let row = crate::repo::BuiltinTorrent {
        hash: hash.into(),
        name: "Frieren".into(),
        ..Default::default()
    };
    svc.db().add_builtin_torrent(&row, None).unwrap();
    let select = |client| {
        let mut s = svc.settings();
        s.download.client = client;
        svc.set_settings(s);
    };
    let builtin = || {
        let list = svc.builtin_transfers().unwrap();
        list.into_iter()
            .map(|t| (t.hash, t.status))
            .collect::<Vec<_>>()
    };
    use crate::clients::TorrentStatus::{Downloading, Paused};

    // An external application has no list of its own.
    select(ClientKind::External);
    assert_eq!(svc.transfers(ClientKind::External).await, Ok(None));
    assert_eq!(builtin(), [(hash.to_string(), Downloading)]);

    // Nothing answers: the error stays, and so do the built-in rows.
    select(ClientKind::Transmission);
    assert!(svc.transfers(ClientKind::Transmission).await.is_err());
    assert_eq!(builtin(), [(hash.to_string(), Downloading)]);

    // The same torrent in both clients: each action reaches only the client it names.
    let asked = local.requests().len();
    svc.transfer_action(
        ClientKind::Builtin,
        vec![hash.into()],
        TransferAction::Pause,
    )
    .await
    .unwrap();
    assert_eq!(builtin(), [(hash.to_string(), Paused)]);
    assert_eq!(local.requests().len(), asked);

    for body in [
        r#"{"result":"success","arguments":{"version":"4.1.0","rpc-version-semver":"6.0.0"}}"#,
        r#"{"jsonrpc":"2.0","result":{},"id":1}"#,
    ] {
        local.push(resp(200, &[], body));
    }
    svc.transfer_action(
        ClientKind::Transmission,
        vec![hash.into()],
        TransferAction::Remove,
    )
    .await
    .unwrap();
    let sent = local.requests().last().unwrap().body.clone().unwrap();
    let sent: serde_json::Value = serde_json::from_slice(&sent).unwrap();
    assert_eq!(sent["method"], "torrent_remove");
    assert_eq!(sent["params"]["ids"][0], hash);
    assert_eq!(builtin(), [(hash.to_string(), Paused)]);

    svc.transfer_action(
        ClientKind::Builtin,
        vec![hash.into()],
        TransferAction::Remove,
    )
    .await
    .unwrap();
    assert!(builtin().is_empty());
}

/// More of a batch the built-in client already has.
#[cfg(feature = "builtin-client")]
mod batch {
    use super::*;
    use crate::download::{DownloadRequest, FileSelection};
    use crate::repo::BuiltinTorrent;
    use crate::service::downloads::JobStep;

    /// The queue and the built-in client's rows around a batch of six episodes. The engine does not
    /// run: the tests say what it has.
    struct Batch {
        svc: TorrentService,
        launcher: Arc<FakeLauncher>,
        /// Runs once, when the `.torrent` is fetched.
        on_fetch: Arc<Hook>,
        dir: tempfile::TempDir,
        hash: String,
        link: String,
    }

    impl Batch {
        fn new() -> Batch {
            let file = |n: u32| {
                let name = format!("Sousou no Frieren - {n:02}.mkv");
                format!("d6:lengthi1e4:pathl{}:{name}ee", name.len())
            };
            let files: String = (1..=6).map(file).collect();
            let (name, pieces) = ("17:Sousou no Frieren", "x".repeat(20));
            let torrent = format!(
                "d4:infod5:filesl{files}e4:name{name}12:piece lengthi16384e6:pieces20:{pieces}ee"
            );
            let hash = crate::magnet::parse_torrent(torrent.as_bytes())
                .unwrap()
                .info_hash;
            let on_fetch = Arc::<Hook>::default();
            let hook = on_fetch.clone();
            let http = FakeHttp::with(Box::new(move |_: &HttpRequest| {
                let hook = hook.lock().unwrap().take();
                if let Some(hook) = hook {
                    hook();
                }
                let headers = [("Content-Type", "application/x-bittorrent")];
                Some(resp(200, &headers, &torrent))
            }));
            let dir = tempfile::tempdir().unwrap();
            let launcher = Arc::new(FakeLauncher::default());
            let (svc, _) = service(store(), Arc::new(http), launcher.clone(), dir.path());
            svc.set_proxy(&Default::default());
            let mut s = svc.settings();
            s.download.client = ClientKind::Builtin;
            svc.set_settings(s);
            Batch {
                svc,
                launcher,
                on_fetch,
                dir,
                hash,
                link: "https://nyaa.si/download/1.torrent".into(),
            }
        }

        /// Queue the batch; returns the id of its row.
        fn queue(&self, selection: Option<FileSelection>) -> i64 {
            let item = TorrentItem {
                title: "Sousou no Frieren".into(),
                link: self.link.clone(),
                source_id: "nyaa".into(),
                ..Default::default()
            };
            let mut req = DownloadRequest::from_item(
                &item,
                Some(AnimeId(154587)),
                None,
                DownloadOrigin::Search,
            );
            req.client = ClientKind::Builtin;
            req.destination = Some(self.folder());
            req.file_selection = selection;
            self.svc
                .db()
                .insert_download(&req, self.svc.now())
                .expect("queued")
        }

        async fn ask(&self, selection: Option<FileSelection>) -> i64 {
            let id = self.queue(selection);
            self.svc.process_downloads().await;
            id
        }

        fn folder(&self) -> PathBuf {
            self.dir.path().join("anime")
        }

        fn state(&self, id: i64) -> DownloadState {
            self.svc.db().download(id).unwrap().unwrap().state
        }

        fn row(&self) -> Option<BuiltinTorrent> {
            self.svc.db().builtin_torrent(&self.hash).unwrap()
        }

        /// The episodes that are wanted, and the ones of them that are not complete.
        fn wanted(&self) -> (Vec<u32>, Vec<u32>) {
            let t = self.row().unwrap();
            let wanted: Vec<u32> = (1..=6).filter(|n| !t.unwanted.contains(&(n - 1))).collect();
            let left = |n: &u32| {
                t.unfinished
                    .iter()
                    .any(|p| p.ends_with(&format!("{n:02}.mkv")))
            };
            (wanted.clone(), wanted.into_iter().filter(left).collect())
        }

        /// The engine has everything that is wanted.
        fn complete(&self) {
            for n in self.wanted().0 {
                let path = self.row().unwrap().output;
                std::fs::create_dir_all(&path).unwrap();
                std::fs::write(path.join(format!("Sousou no Frieren - {n:02}.mkv")), "x").unwrap();
            }
            let edit = |t: &mut BuiltinTorrent| {
                t.unfinished.clear();
                t.done_at = Some(1);
            };
            self.svc
                .db()
                .edit_builtin_torrent(&self.hash, edit)
                .unwrap();
            self.svc.inner.builtin.finish_downloads();
        }
    }

    /// #415: playing the episode of a preload takes that release without a search, and so does
    /// "Resume", also when downloads start by hand.
    #[tokio::test]
    async fn a_preload_becomes_the_download_of_its_episode() {
        for resume in [false, true] {
            preload_becomes_download(resume).await;
        }
    }

    async fn preload_becomes_download(resume: bool) {
        let b = Batch::new();
        let id = AnimeId(154587);
        let item = TorrentItem {
            title: "[Group] Sousou no Frieren - 03".into(),
            link: b.link.clone(),
            source_id: "nyaa".into(),
            ..Default::default()
        };
        let release = crate::search::TorrentPreview {
            torrent: crate::search::ProviderTorrent {
                name: item.title.clone(),
                item: item.clone(),
                ..Default::default()
            },
            episode: Some(3),
            range: Some((3, 3)),
            episodes: Vec::new(),
        };
        let mut job =
            DownloadRequest::from_item(&item, Some(id), Some((3, 3)), DownloadOrigin::Search);
        job.client = ClientKind::Builtin;
        job.destination = Some(b.folder());
        // Not when the episode got a download in the meantime.
        let late = (b
            .svc
            .preload_release(&mut job.clone(), 3, release.clone(), || true))
        .await;
        assert_eq!((late, b.row()), (Ok(false), None));

        let added = (b
            .svc
            .preload_release(&mut job, 3, release.clone(), || false))
        .await;
        assert_eq!(added, Ok(true));
        assert!(b.row().unwrap().preload.is_some());
        b.svc.adopt_builtin_torrents();
        assert!(b.svc.downloads().is_empty());
        assert_eq!(b.svc.preloaded_release(id, 3), Some(release));
        assert_eq!(b.svc.preload_episode(id, 3).await, Ok(true));

        b.svc.set_config(ServiceConfig {
            data_dir: b.dir.path().to_path_buf(),
            default_folder: Some(b.folder()),
            ..Default::default()
        });
        let mut settings = b.svc.settings();
        settings.download.queue_start = crate::settings::QueueStart::Manual;
        b.svc.set_settings(settings);
        if resume {
            let hashes = vec![b.hash.clone()];
            let done = (b.svc)
                .transfer_action(ClientKind::Builtin, hashes, TransferAction::Resume)
                .await;
            assert_eq!(done, Ok(()));
        } else {
            let started = b.svc.search_and_start_stream(id, 3).await;
            assert!(
                matches!(started, Ok(crate::service::StreamSearchOutcome::Started(_))),
                "{started:?}"
            );
        }
        b.svc.process_downloads().await;
        assert_eq!(b.svc.downloads().len(), 1);
        assert!(b.row().unwrap().preload.is_none());
        assert_eq!(b.svc.preload_episode(id, 3).await, Ok(false));
    }

    fn episodes(eps: impl IntoIterator<Item = u32>) -> Option<FileSelection> {
        Some(FileSelection::Episodes(eps.into_iter().collect()))
    }

    /// Episodes chosen from a batch the built-in client already has come next to the earlier ones.
    #[tokio::test(start_paused = true)]
    async fn more_episodes_of_a_batch_join_the_first_ones() {
        let b = Batch::new();
        let first = b.ask(episodes(1..=3)).await;
        assert_eq!(b.state(first), DownloadState::HandedOff);
        assert_eq!(b.wanted().0, [1, 2, 3]);
        b.complete();
        assert_eq!(b.state(first), DownloadState::Done);
        // Seeded enough.
        let stop = |t: &mut BuiltinTorrent| t.paused = true;
        b.svc.db().edit_builtin_torrent(&b.hash, stop).unwrap();

        let second = b.ask(episodes(4..=5)).await;
        assert_eq!(b.state(second), DownloadState::HandedOff);
        assert_eq!(b.wanted(), (vec![1, 2, 3, 4, 5], vec![4, 5]));
        let t = b.row().unwrap();
        assert!(!t.paused && t.done_at.is_none());
        b.complete();
        assert_eq!(b.state(second), DownloadState::Done);

        // What is there already is done at once, and a stopped torrent stays stopped.
        b.svc.db().edit_builtin_torrent(&b.hash, stop).unwrap();
        let again = b
            .ask(Some(FileSelection::Deselect(vec![1, 2, 3, 4, 5])))
            .await;
        assert_eq!(b.state(again), DownloadState::Done);
        assert_eq!(b.wanted(), (vec![1, 2, 3, 4, 5], vec![]));
        assert!(b.row().unwrap().paused);

        // The whole torrent is all of it.
        let whole = b.ask(None).await;
        assert_eq!(b.state(whole), DownloadState::HandedOff);
        assert_eq!(b.wanted(), (vec![1, 2, 3, 4, 5, 6], vec![6]));
        b.complete();
        assert_eq!(b.state(whole), DownloadState::Done);
        b.svc.close().await;
    }

    /// The torrent itself knows its anime: the queue rows can be cleared, and Find torrents gives
    /// them no episode.
    #[tokio::test(start_paused = true)]
    async fn a_torrent_keeps_its_anime() {
        let b = Batch::new();
        let find = |link: &str, media| {
            let found = crate::search::ProviderTorrent {
                item: TorrentItem {
                    title: "Sousou no Frieren".into(),
                    link: link.into(),
                    source_id: "nyaa".into(),
                    ..Default::default()
                },
                ..Default::default()
            };
            let folder = Some(b.folder());
            let _ = b.svc.download_results_checked(
                &[super::found(found)],
                media,
                folder,
                episodes(1..=2),
                None,
                false,
                true,
            );
        };
        find(&b.link, Some(AnimeId(154587)));
        b.svc.process_downloads().await;
        for job in b.svc.downloads() {
            assert_eq!(job.state, DownloadState::HandedOff);
            b.svc.remove_download(job.id);
        }
        assert_eq!(b.row().unwrap().media_id, Some(AnimeId(154587)));
        // Again, not identified this time.
        find(&b.link, None);
        b.svc.process_downloads().await;
        assert_eq!(b.row().unwrap().media_id, Some(AnimeId(154587)));
        b.svc.close().await;
    }

    /// Only what is asked for comes back of the episodes the user moved away or deleted.
    #[tokio::test(start_paused = true)]
    async fn moved_episodes_stay_away_when_others_are_chosen() {
        let b = Batch::new();
        b.ask(episodes(1..=3)).await;
        b.complete();
        let batch = b.row().unwrap().output;
        for n in [1, 2] {
            std::fs::remove_file(batch.join(format!("Sousou no Frieren - {n:02}.mkv"))).unwrap();
        }
        let second = b.ask(episodes([2, 4])).await;
        assert_eq!(b.state(second), DownloadState::HandedOff);
        assert_eq!(b.wanted(), (vec![2, 3, 4], vec![2, 4]));
        b.svc.close().await;
    }

    /// A choice that cannot be made takes a new torrent along, never one from an earlier download.
    #[tokio::test(start_paused = true)]
    async fn a_failed_choice_keeps_an_earlier_torrent() {
        let b = Batch::new();
        let failed = b.ask(episodes([99])).await;
        assert_eq!(b.state(failed), DownloadState::Failed);
        assert_eq!(b.row(), None);

        let b = Batch::new();
        b.ask(episodes(1..=3)).await;
        let before = b.row();
        let failed = b.ask(episodes([99])).await;
        assert_eq!(b.state(failed), DownloadState::Failed);
        assert_eq!(b.row(), before);
        b.svc.close().await;
    }

    /// Seiton closed between the add and the choice: the job adds its own torrent again.
    #[tokio::test(start_paused = true)]
    async fn an_interrupted_choice_is_made_after_a_restart() {
        let b = Batch::new();
        let id = b.queue(episodes(1..=3));
        let mut job = b.svc.db().download(id).unwrap().unwrap();
        assert!(matches!(
            b.svc.run_job(&mut job).await,
            Ok(JobStep::AwaitFiles { added: true })
        ));
        assert_eq!(b.wanted().0, [] as [u32; 0]);
        b.svc.process_downloads().await;
        assert_eq!(b.state(id), DownloadState::HandedOff);
        assert_eq!(b.wanted().0, [1, 2, 3]);
        b.svc.close().await;
    }

    /// A magnet has no files until its metadata is there; nothing of it is downloaded before the
    /// choice, and nothing is left of it when the download is cancelled first.
    #[tokio::test(start_paused = true)]
    async fn a_magnet_waits_for_the_choice() {
        let queue = || {
            let mut b = Batch::new();
            b.link = format!("magnet:?xt=urn:btih:{}", b.hash);
            let id = b.queue(episodes(1..=3));
            let mut job = b.svc.db().download(id).unwrap().unwrap();
            job.magnet = Some(b.link.clone());
            b.svc.db().update_download(&job, b.svc.now()).unwrap();
            (b, id)
        };
        let (b, id) = queue();
        b.svc.process_downloads().await;
        assert_eq!(b.state(id), DownloadState::AwaitingFiles);
        b.svc.cancel_download(id);
        assert_eq!(b.row(), None);

        let (b, id) = queue();
        b.svc.process_downloads().await;
        assert!(b.row().is_some());
        tokio::time::advance(Duration::from_secs(1)).await;
        b.svc.process_downloads().await;
        // The two minutes start at the first look.
        tokio::time::advance(Duration::from_secs(121)).await;
        b.svc.process_downloads().await;
        assert_eq!(b.state(id), DownloadState::Failed);
        assert_eq!(b.row(), None);
        b.svc.close().await;
    }

    /// Nothing is added for a job that was cancelled or removed while its `.torrent` was fetched.
    #[tokio::test(start_paused = true)]
    async fn cancel_while_fetching_adds_nothing() {
        for selection in [None, episodes(1..=3)] {
            for remove in [false, true] {
                let b = Batch::new();
                let id = b.queue(selection.clone());
                let user = b.svc.clone();
                *b.on_fetch.lock().unwrap() = Some(Box::new(move || {
                    user.cancel_download(id);
                    if remove {
                        user.remove_download(id);
                    }
                }));
                b.svc.process_downloads().await;
                let states: Vec<_> = b.svc.downloads().iter().map(|d| d.state).collect();
                let left = [DownloadState::Cancelled];
                assert_eq!(states, left[usize::from(remove)..]);
                assert_eq!(b.row(), None);
            }
        }

        // Retried at once: the first run does not end the second.
        let b = Batch::new();
        let id = b.queue(episodes(1..=3));
        let user = b.svc.clone();
        *b.on_fetch.lock().unwrap() = Some(Box::new(move || {
            user.cancel_download(id);
            user.retry_download(id);
        }));
        b.svc.process_downloads().await;
        assert_eq!(b.state(id), DownloadState::HandedOff);
        assert_eq!(b.wanted().0, [1, 2, 3]);

        // An external program cannot take it back, so it must not get it.
        let b = Batch::new();
        let mut job = b.svc.db().download(b.queue(None)).unwrap().unwrap();
        b.svc.remove_download(job.id);
        job.client = ClientKind::External;
        let id = b.svc.db().insert_download(&job, b.svc.now()).unwrap();
        let user = b.svc.clone();
        *b.on_fetch.lock().unwrap() = Some(Box::new(move || user.cancel_download(id)));
        b.svc.process_downloads().await;
        assert_eq!(b.state(id), DownloadState::Cancelled);
        assert!(b.launcher.calls.lock().unwrap().is_empty());
    }

    /// Cancelled after the add: a new torrent goes again, an earlier job's stays.
    #[tokio::test(start_paused = true)]
    async fn only_a_new_torrent_is_taken_back() {
        for selection in [None, episodes([4])] {
            for earlier in [false, true] {
                let b = Batch::new();
                if earlier {
                    b.ask(episodes(1..=3)).await;
                }
                let id = b.queue(selection.clone());
                let mut job = b.svc.db().download(id).unwrap().unwrap();
                let added = match b.svc.run_job(&mut job).await {
                    Ok(JobStep::Done { added, .. }) => added,
                    Ok(JobStep::AwaitFiles { .. }) => false,
                    _ => panic!("not added"),
                };
                assert!(b.row().is_some());
                b.svc.cancel_download(id);
                b.svc.take_back(&job, added).await;
                assert_eq!(b.row().is_some(), earlier, "{selection:?}");
            }
        }
    }

    /// The engine takes the last hash of a magnet and the feed can name another one: the queue row
    /// follows the torrent.
    #[tokio::test(start_paused = true)]
    async fn the_queue_row_has_the_hash_of_the_torrent() {
        let mut b = Batch::new();
        let other = "f".repeat(40);
        b.link = format!(
            "magnet:?xt=urn:btih:{other}&xt=urn:btih:{}",
            b.hash.to_uppercase()
        );
        let mut job = b.svc.db().download(b.queue(None)).unwrap().unwrap();
        b.svc.remove_download(job.id);
        job.magnet = Some(b.link.clone());
        job.info_hash = Some(other);
        let id = b.svc.db().insert_download(&job, b.svc.now()).unwrap();
        b.svc.process_downloads().await;
        assert_eq!(b.state(id), DownloadState::HandedOff);
        let done = |t: &mut BuiltinTorrent| t.done_at = Some(1);
        let row = b.svc.db().edit_builtin_torrent(&b.hash, done).unwrap();
        assert!(row.is_some());
        b.svc.inner.builtin.finish_downloads();
        assert_eq!(b.state(id), DownloadState::Done);
    }

    /// Seiton ended between the add and the choice, and nobody is left to choose.
    #[tokio::test(start_paused = true)]
    async fn a_torrent_nobody_chooses_from_goes_at_the_start() {
        let b = Batch::new();
        let id = b.queue(episodes(1..=3));
        let mut job = b.svc.db().download(id).unwrap().unwrap();
        assert!(b.svc.run_job(&mut job).await.is_ok());
        job.state = DownloadState::AwaitingFiles;
        b.svc.db().update_download(&job, b.svc.now()).unwrap();
        b.svc.startup();
        assert!(b.row().is_some());
        b.svc.db().delete_download(id).unwrap();
        b.svc.startup();
        assert_eq!(b.row(), None);

        // One with files is not touched.
        let b = Batch::new();
        let id = b.ask(episodes(1..=3)).await;
        b.svc.db().delete_download(id).unwrap();
        b.svc.startup();
        assert!(b.row().is_some());
    }
}

/// Helper: build a TorrentPreview for episode range `range` with a distinct `hash` and `link`.
fn preview_release(title: &str, hash: &str, range: Option<(u32, u32)>) -> TorrentPreview {
    let link = format!("magnet:?xt=urn:btih:{hash}");
    TorrentPreview {
        torrent: crate::search::ProviderTorrent {
            name: title.into(),
            info_hash: hash.into(),
            item: TorrentItem {
                title: title.into(),
                link: link.clone(),
                magnet: Some(link),
                info_hash: Some(hash.into()),
                source_id: "nyaa".into(),
                ..Default::default()
            },
            ..Default::default()
        },
        episode: range.map(|(a, _)| a),
        range,
        episodes: Vec::new(),
    }
}

struct TrackedTorrent {
    hash: String,
    progress: f64,
    files: Vec<String>,
    state: Option<String>,
}

/// Pretend qBittorrent that tracks active torrents and records `/torrents/delete` calls.
struct TrackedQbit {
    up: std::sync::atomic::AtomicBool,
    torrents: std::sync::Mutex<Vec<TrackedTorrent>>,
    deleted: std::sync::Mutex<Vec<(String, bool)>>,
}

impl TrackedQbit {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            up: std::sync::atomic::AtomicBool::new(true),
            torrents: std::sync::Mutex::new(Vec::new()),
            deleted: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn set_progress(&self, hash: &str, progress: f64) {
        let mut t = self.torrents.lock().unwrap();
        if let Some(entry) = t.iter_mut().find(|e| e.hash.eq_ignore_ascii_case(hash)) {
            entry.progress = progress;
        } else {
            t.push(TrackedTorrent {
                hash: hash.to_lowercase(),
                progress,
                files: Vec::new(),
                state: None,
            });
        }
    }

    fn set_state(&self, hash: &str, state: &str) {
        let mut t = self.torrents.lock().unwrap();
        if let Some(entry) = t.iter_mut().find(|e| e.hash.eq_ignore_ascii_case(hash)) {
            entry.state = Some(state.to_string());
        } else {
            t.push(TrackedTorrent {
                hash: hash.to_lowercase(),
                progress: 0.5,
                files: Vec::new(),
                state: Some(state.to_string()),
            });
        }
    }

    fn set_files(&self, hash: &str, files: Vec<String>) {
        let mut t = self.torrents.lock().unwrap();
        if let Some(entry) = t.iter_mut().find(|e| e.hash.eq_ignore_ascii_case(hash)) {
            entry.files = files;
        } else {
            t.push(TrackedTorrent {
                hash: hash.to_lowercase(),
                progress: 0.2,
                files,
                state: None,
            });
        }
    }
}

fn tracked_qbit_service_on(
    st: Store,
    dir: &std::path::Path,
    web: Arc<FakeHttp>,
    qbit: Arc<TrackedQbit>,
) -> (
    TorrentService,
    async_channel::Receiver<TorrentEvent>,
    Arc<TrackedQbit>,
) {
    use std::sync::atomic::Ordering::SeqCst;
    let q = qbit.clone();
    let local = Arc::new(FakeHttp::with(Box::new(move |req: &HttpRequest| {
        if !q.up.load(SeqCst) {
            return None;
        }
        if req.url.contains("/torrents/properties") {
            let hash = req.url.split("hash=").nth(1).unwrap_or("");
            let exists = q
                .torrents
                .lock()
                .unwrap()
                .iter()
                .any(|e| e.hash.eq_ignore_ascii_case(hash));
            return Some(if exists {
                resp(200, &[], "{}")
            } else {
                resp(404, &[], "")
            });
        }
        let body = if req.url.contains("/app/version") {
            "v5.0.0".to_string()
        } else if req.url.contains("/torrents/add") {
            let raw = String::from_utf8_lossy(req.body.as_deref().unwrap_or(&[]));
            if let Some(magnet) = raw.lines().find(|l| l.starts_with("magnet:"))
                && let Some(hash) = crate::magnet::extract_info_hash(magnet.trim())
            {
                let mut t = q.torrents.lock().unwrap();
                if t.iter().any(|e| e.hash.eq_ignore_ascii_case(&hash)) {
                    return Some(resp(200, &[], "Fails."));
                }
                t.push(TrackedTorrent {
                    hash,
                    progress: 0.25,
                    files: Vec::new(),
                    state: None,
                });
            }
            "Ok.".to_string()
        } else if req.url.contains("/torrents/info") {
            let list: Vec<serde_json::Value> = q
                .torrents
                .lock()
                .unwrap()
                .iter()
                .map(|e| {
                    let state = e.state.as_deref().unwrap_or(if e.progress >= 1.0 {
                        "uploading"
                    } else {
                        "downloading"
                    });
                    serde_json::json!({
                        "hash": e.hash,
                        "name": "Torrent",
                        "size": 1000,
                        "progress": e.progress,
                        "dlspeed": 0,
                        "upspeed": 0,
                        "eta": 0,
                        "num_seeds": 1,
                        "state": state,
                        "content_path": ""
                    })
                })
                .collect();
            serde_json::to_string(&list).unwrap()
        } else if req.url.contains("/torrents/files") {
            let hash = req.url.split("hash=").nth(1).unwrap_or("");
            let files: Vec<serde_json::Value> = q
                .torrents
                .lock()
                .unwrap()
                .iter()
                .find(|e| e.hash.eq_ignore_ascii_case(hash))
                .map(|e| {
                    e.files
                        .iter()
                        .enumerate()
                        .map(|(i, name)| serde_json::json!({"index": i, "name": name, "size": 10}))
                        .collect()
                })
                .unwrap_or_default();
            serde_json::to_string(&files).unwrap()
        } else if req.url.contains("/torrents/delete") {
            let raw = String::from_utf8_lossy(req.body.as_deref().unwrap_or(&[]));
            let delete_files = raw.contains("deleteFiles=true");
            let hashes_part = raw
                .split("hashes=")
                .nth(1)
                .and_then(|s| s.split('&').next())
                .unwrap_or("");
            for h in hashes_part.split('|').filter(|s| !s.is_empty()) {
                q.deleted
                    .lock()
                    .unwrap()
                    .push((h.to_lowercase(), delete_files));
                q.torrents
                    .lock()
                    .unwrap()
                    .retain(|e| !e.hash.eq_ignore_ascii_case(h));
            }
            "Ok.".to_string()
        } else {
            "Ok.".to_string()
        };
        Some(resp(200, &[], &body))
    })));
    let (svc, rx) = TorrentService::new(
        st,
        web,
        local,
        Arc::new(FakeLauncher::default()),
        Arc::new(TokioClock::new(NOW)),
        ServiceConfig {
            data_dir: dir.to_path_buf(),
            ..Default::default()
        },
    )
    .unwrap();
    let mut s = svc.settings();
    s.discovery.search_source_id = "nyaa".into();
    s.download.client = ClientKind::QBittorrent;
    s.download.start_client = false;
    svc.set_settings(s);
    drain(&rx);
    (svc, rx, qbit)
}

fn tracked_qbit_service(
    dir: &std::path::Path,
    web: Arc<FakeHttp>,
) -> (
    TorrentService,
    async_channel::Receiver<TorrentEvent>,
    Arc<TrackedQbit>,
) {
    tracked_qbit_service_on(store(), dir, web, TrackedQbit::new())
}

/// Gap B: click-search re-checks after its search finishes; if another pick arrived (or the
/// episode came on disk) meanwhile, it adds nothing.
#[tokio::test(start_paused = true)]
async fn click_search_skips_when_pick_or_file_arrives_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let hook: Arc<Hook> = Arc::default();
    let h = hook.clone();
    let web = Arc::new(FakeHttp::with(Box::new(move |req: &HttpRequest| {
        if let Some(f) = h.lock().unwrap().take() {
            f();
        }
        req.url
            .contains("nyaa.si")
            .then(|| resp(200, &[("ETag", "e1")], NYAA))
    })));
    let (svc, _rx, _qbit) = tracked_qbit_service(dir.path(), web);

    let manual = preview_release(
        "[Manual] Sousou no Frieren - 12",
        &"a".repeat(40),
        Some((12, 12)),
    );
    let svc2 = svc.clone();
    let m2 = manual.clone();
    *hook.lock().unwrap() = Some(Box::new(move || {
        let _ = svc2.download_release_checked(FRIEREN, crate::pick::Want::Episode(12), &m2, true);
    }));

    assert_eq!(
        svc.download_episode(FRIEREN, crate::pick::Want::Episode(12))
            .await,
        Ok(true)
    );
    let jobs = svc.downloads();
    assert_eq!(jobs.len(), 1, "click-search must not add a second download");
    assert_eq!(jobs[0].info_hash.as_deref(), Some("a".repeat(40).as_str()));

    // Episode came on disk during the search: adds nothing either.
    let dir2 = tempfile::tempdir().unwrap();
    let hook2: Arc<Hook> = Arc::default();
    let h2 = hook2.clone();
    let web2 = Arc::new(FakeHttp::with(Box::new(move |req: &HttpRequest| {
        if let Some(f) = h2.lock().unwrap().take() {
            f();
        }
        req.url
            .contains("nyaa.si")
            .then(|| resp(200, &[("ETag", "e1")], NYAA))
    })));
    let (svc_disk, _rx, _qbit) = tracked_qbit_service(dir2.path(), web2);
    let svc3 = svc_disk.clone();
    *hook2.lock().unwrap() = Some(Box::new(move || {
        let mut lib = LibraryInfo::default();
        lib.available.insert(FRIEREN, [12].into());
        svc3.set_library(lib);
    }));
    assert_eq!(
        svc_disk
            .download_episode(FRIEREN, crate::pick::Want::Episode(12))
            .await,
        Ok(true)
    );
    assert!(svc_disk.downloads().is_empty());
}

/// Gaps D, F, G: replacing while waiting, on hold, failed, or downloading saves the new one
/// first, cancels the old one, and removes an unfinished client torrent with its files.
/// Finished downloads, wider batches, and torrents Seiton did not start are never replaced.
#[tokio::test(start_paused = true)]
async fn replacing_covers_unfinished_same_episode_and_never_touches_finished_batch_or_adopted() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit) = tracked_qbit_service(dir.path(), http());
    let want5 = crate::pick::Want::Episode(5);
    let h1 = "1".repeat(40);
    let h2 = "2".repeat(40);
    let h3 = "3".repeat(40);
    let h4 = "4".repeat(40);
    let h5 = "5".repeat(40);
    let h6 = "6".repeat(40);

    // 1. Replace while waiting (Queued).
    let r1 = preview_release("[A] Sousou no Frieren - 05", &h1, Some((5, 5)));
    let r2 = preview_release("[B] Sousou no Frieren - 05", &h2, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, want5, &r1, false),
        DownloadResult::Queued(1)
    );
    // Without allow_replace: refuses and changes nothing.
    assert_eq!(
        svc.download_release_checked(FRIEREN, want5, &r2, false),
        DownloadResult::NeedsConfirmReplace
    );
    assert_eq!(svc.downloads().len(), 1);
    assert_eq!(
        svc.download_release_checked(FRIEREN, want5, &r2, true),
        DownloadResult::Queued(1)
    );
    let dls = svc.downloads();
    assert_eq!(dls[0].state, DownloadState::Cancelled);
    assert_eq!(dls[1].state, DownloadState::Queued);
    assert_eq!(dls[1].info_hash.as_deref(), Some(h2.as_str()));

    // 2. Replace while on hold (Held).
    svc.hold_download(dls[1].id);
    assert_eq!(
        svc.db().download(dls[1].id).unwrap().unwrap().state,
        DownloadState::Held
    );
    let r3 = preview_release("[C] Sousou no Frieren - 05", &h3, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, want5, &r3, true),
        DownloadResult::Queued(1)
    );
    assert_eq!(
        svc.db().download(dls[1].id).unwrap().unwrap().state,
        DownloadState::Cancelled
    );

    // 3. Replace while failed.
    let id3 = svc.downloads().last().unwrap().id;
    let mut row3 = svc.db().download(id3).unwrap().unwrap();
    row3.state = DownloadState::Failed;
    row3.last_error = Some("404".into());
    svc.db().update_download(&row3, NOW).unwrap();
    let r4 = preview_release("[D] Sousou no Frieren - 05", &h4, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, want5, &r4, true),
        DownloadResult::Queued(1)
    );
    assert_eq!(
        svc.db().download(id3).unwrap().unwrap().state,
        DownloadState::Cancelled
    );

    // 4. Replace while actively downloading in qBittorrent (progress 0.25):
    //    new one saved and handed off, old one cancelled AND removed from qBit with files.
    svc.process_downloads().await;
    let id4 = svc.downloads().last().unwrap().id;
    assert_eq!(
        svc.db().download(id4).unwrap().unwrap().state,
        DownloadState::HandedOff
    );
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    let r5 = preview_release("[E] Sousou no Frieren - 05", &h5, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, want5, &r5, true),
        DownloadResult::Queued(1)
    );
    assert_eq!(
        svc.db().download(id4).unwrap().unwrap().state,
        DownloadState::Cancelled
    );
    svc.process_downloads().await;
    assert_eq!(
        *qbit.deleted.lock().unwrap(),
        vec![(h4.clone(), true)],
        "old unfinished torrent must be deleted with its files"
    );

    // 5. Finished download (100% in qBittorrent): NEVER replaced, NEVER deleted.
    qbit.deleted.lock().unwrap().clear();
    qbit.set_progress(&h5, 1.0);
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    let id5 = svc.downloads().last().unwrap().id;
    let r6 = preview_release("[F] Sousou no Frieren - 05", &h6, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, want5, &r6, false),
        DownloadResult::Queued(1),
        "finished download is not replaceable so allow_replace=false succeeds as Add"
    );
    svc.process_downloads().await;
    assert_ne!(
        svc.db().download(id5).unwrap().unwrap().state,
        DownloadState::Cancelled
    );
    assert!(qbit.deleted.lock().unwrap().is_empty());

    // 6. Client offline while replacing an unfinished download: new one is STILL saved and
    //    old row is cancelled (not blocked).
    let id6 = svc.downloads().last().unwrap().id;
    qbit.set_progress(&h6, 0.4);
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    qbit.up.store(false, SeqCst);
    let h7 = "7".repeat(40);
    let r7 = preview_release("[G] Sousou no Frieren - 05", &h7, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, want5, &r7, true),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    assert_eq!(
        svc.db().download(id6).unwrap().unwrap().state,
        DownloadState::Cancelled
    );
    let d7 = svc.downloads().last().unwrap().clone();
    assert_eq!(d7.info_hash.as_deref(), Some(h7.as_str()));
    assert_eq!(d7.state, DownloadState::Queued);

    // 7. A torrent Seiton did NOT start (Adopted) is never replaced and never removed,
    //    even if it has the exact same episodes.
    qbit.up.store(true, SeqCst);
    qbit.deleted.lock().unwrap().clear();
    let adopted_hash = "8".repeat(40);
    qbit.set_progress(&adopted_hash, 0.3);
    let mut adopted_req = crate::download::DownloadRequest {
        origin: DownloadOrigin::Adopted,
        title: "[User] Sousou no Frieren - 07".into(),
        link: format!("magnet:?xt=urn:btih:{adopted_hash}"),
        info_hash: Some(adopted_hash.clone()),
        media_id: Some(FRIEREN),
        episode: Some((7, 7)),
        client: ClientKind::QBittorrent,
        state: DownloadState::HandedOff,
        ..Default::default()
    };
    let adopted_id = svc.db().insert_download(&adopted_req, NOW).unwrap();
    adopted_req.id = adopted_id;
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    let r8 = preview_release(
        "[New] Sousou no Frieren - 07",
        &"9".repeat(40),
        Some((7, 7)),
    );
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(7), &r8, false),
        DownloadResult::Queued(1),
        "adopted download must not trigger replacement"
    );
    svc.process_downloads().await;
    assert_eq!(
        svc.db().download(adopted_id).unwrap().unwrap().state,
        DownloadState::HandedOff
    );
    assert!(
        !qbit
            .deleted
            .lock()
            .unwrap()
            .iter()
            .any(|(h, _)| h == &adopted_hash),
        "adopted torrent must never be removed from the client"
    );
}

/// A wider batch is never replaced by picking one episode of it, and torrents ticked together
/// never replace each other.
#[tokio::test(start_paused = true)]
async fn batch_is_not_replaced_by_single_episode_and_ticked_together_coexist() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, _qbit) = tracked_qbit_service(dir.path(), http());
    let batch = preview_release(
        "[Batch] Sousou no Frieren 01-12",
        &"b".repeat(40),
        Some((1, 12)),
    );
    let _ = svc.download_results_checked(&[batch], Some(FRIEREN), None, None, None, false, true);
    let batch_id = svc.downloads()[0].id;

    let ep5 = preview_release(
        "[Single] Sousou no Frieren - 05",
        &"c".repeat(40),
        Some((5, 5)),
    );
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(5), &ep5, false),
        DownloadResult::Queued(1)
    );
    assert_eq!(
        svc.db().download(batch_id).unwrap().unwrap().state,
        DownloadState::Queued,
        "batch must not be cancelled when a single episode is picked"
    );

    // Two torrents for the same episode ticked together never replace each other.
    let a = preview_release(
        "[One] Sousou no Frieren - 09",
        &"d".repeat(40),
        Some((9, 9)),
    );
    let b = preview_release(
        "[Two] Sousou no Frieren - 09",
        &"e".repeat(40),
        Some((9, 9)),
    );
    assert_eq!(
        svc.download_results_checked(&[a, b], Some(FRIEREN), None, None, None, false, false),
        DownloadResult::Queued(2)
    );
    let ep9: Vec<_> = svc
        .downloads()
        .into_iter()
        .filter(|d| d.covers_episode(9) && d.episode == Some((9, 9)))
        .collect();
    assert_eq!(ep9.len(), 2);
    assert!(ep9.iter().all(|d| d.state == DownloadState::Queued));
}

/// Gap E: picking the same release that is on hold starts it when downloads start by themselves.
#[tokio::test(start_paused = true)]
async fn picking_same_held_release_starts_it_when_queue_runs_automatically() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, _qbit) = tracked_qbit_service(dir.path(), http());
    let mut s = svc.settings();
    s.download.queue_start = crate::settings::QueueStart::Manual;
    svc.set_settings(s);

    let r = preview_release("[A] Sousou no Frieren - 06", &"a".repeat(40), Some((6, 6)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(6), &r, false),
        DownloadResult::Queued(1)
    );
    let id = svc.downloads()[0].id;
    assert_eq!(
        svc.db().download(id).unwrap().unwrap().state,
        DownloadState::Held
    );

    // Still manual: stays held.
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(6), &r, false),
        DownloadResult::AlreadyActive
    );
    assert_eq!(
        svc.db().download(id).unwrap().unwrap().state,
        DownloadState::Held
    );

    // Switched back to automatic start: picking the same release starts it (no duplicate row).
    let mut s = svc.settings();
    s.download.queue_start = crate::settings::QueueStart::Immediately;
    svc.set_settings(s);
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(6), &r, false),
        DownloadResult::Queued(1)
    );
    assert_eq!(svc.downloads().len(), 1);
    assert_eq!(
        svc.db().download(id).unwrap().unwrap().state,
        DownloadState::Queued
    );
}

/// Gaps A, L, M: an unnumbered batch stops automatic search once its files are known, and
/// chosen files (with holes like 1, 5, 6) only mark those episodes.
#[tokio::test(start_paused = true)]
async fn unnumbered_batch_and_chosen_files_with_holes() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit) = tracked_qbit_service(dir.path(), http());
    let mut s = svc.settings();
    s.automatic.enabled = true;
    s.automatic.filters_migrated = true;
    svc.set_settings(s);
    svc.edit_show(FRIEREN, |show| show.since = Some(NOW - 86_400));
    airs(svc.db().store(), &[(12, NOW - 600), (13, NOW - 600)]);

    // 1. Unnumbered batch (no range in title): after hand-off + file list discovery, ep 12 is
    //    recorded and automatic search skips ep 12 while still wanting ep 13.
    let hash = "f".repeat(40);
    let batch = preview_release("[Group] Sousou no Frieren Season 1 [BD]", &hash, None);
    let _ = svc.download_results_checked(&[batch], Some(FRIEREN), None, None, None, false, true);
    assert_eq!(svc.downloads()[0].episodes_list(), Vec::<u32>::new());
    svc.process_downloads().await;
    qbit.set_files(
        &hash,
        vec![
            "Sousou no Frieren - 12.mkv".into(),
            "Sousou no Frieren - NCOP.mkv".into(),
        ],
    );
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    let d = svc.downloads().remove(0);
    assert_eq!(d.episodes_list(), vec![12]);
    let wanted_eps: Vec<u32> = svc.followed().into_iter().map(|w| w.episode).collect();
    assert_eq!(
        wanted_eps,
        vec![13],
        "ep 12 must stop being searched automatically"
    );

    // 2. Chosen files with holes [1, 5, 6]: round-trips through SQLite, covers only 1, 5, 6.
    let hash2 = "e".repeat(40);
    let batch2 = preview_release("[Group] Sousou no Frieren 01-12", &hash2, Some((1, 12)));
    svc.download_results_checked(
        &[batch2],
        Some(FRIEREN),
        None,
        Some(crate::download::FileSelection::Episodes(vec![1, 5, 6])),
        None,
        false,
        false,
    );
    let saved = svc
        .downloads()
        .into_iter()
        .find(|d| d.info_hash.as_deref() == Some(hash2.as_str()))
        .unwrap();
    assert_eq!(saved.episodes_list(), vec![1, 5, 6]);
    assert!(saved.covers_episode(1));
    assert!(!saved.covers_episode(2));
    assert!(saved.covers_episode(5));
    assert!(saved.covers_episode(6));
}

/// Gap H + Point 2: choosing a release clears `needs_choice` immediately even offline;
/// `followed_episodes` reflects window open, offline, and 7-day give-up without polling.
#[tokio::test(start_paused = true)]
async fn choices_clear_offline_and_followed_episodes_track_window_and_give_up() {
    let dir = tempfile::tempdir().unwrap();
    let empty_web = Arc::new(FakeHttp::with(Box::new(|req: &HttpRequest| {
        req.url
            .contains("nyaa.si")
            .then(|| resp(200, &[], "<rss><channel></channel></rss>"))
    })));
    let (svc, _rx, _qbit) = tracked_qbit_service(dir.path(), empty_web);
    let mut s = svc.settings();
    s.automatic.enabled = true;
    s.automatic.filters_migrated = true;
    svc.set_settings(s);
    svc.edit_show(FRIEREN, |show| show.since = Some(NOW - 86_400));
    airs(svc.db().store(), &[(12, NOW - 3600)]);

    svc.startup();
    svc.tick().await;
    assert_eq!(svc.followed_episodes(), vec![(FRIEREN, 12, 12)]);

    // Going offline clears followed_episodes immediately.
    svc.set_online(false);
    assert!(svc.followed_episodes().is_empty());
    svc.set_online(true);
    svc.tick().await;
    assert_eq!(svc.followed_episodes(), vec![(FRIEREN, 12, 12)]);

    // Seed a Choose state past PATIENCE_SECS, then go offline and pick a release: choice clears
    // immediately without waiting to be online.
    svc.db()
        .track_episodes(
            FRIEREN,
            &[12],
            crate::follow::Tracked {
                state: crate::follow::EpisodeState::Choose,
                next_at: NOW + 3600,
            },
            NOW,
        )
        .unwrap();
    tokio::time::advance(Duration::from_secs(6 * 3600)).await;
    svc.run_followed().await;
    assert_eq!(svc.needs_choice(), vec![(FRIEREN, 12)]);
    assert!(svc.followed_episodes().is_empty());

    svc.set_online(false);
    let pick = preview_release(
        "[Pick] Sousou no Frieren - 12",
        &"9".repeat(40),
        Some((12, 12)),
    );
    let _ = svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(12), &pick, true);
    assert!(
        svc.needs_choice().is_empty(),
        "choice cleared offline at once"
    );

    // A second episode aired at NOW + 6h gives up after 7 days: next_wake wakes right at give-up.
    let aired2 = svc.now();
    airs(svc.db().store(), &[(14, aired2)]);
    svc.set_online(true);
    svc.tick().await;
    assert_eq!(svc.followed_episodes(), vec![(FRIEREN, 14, 14)]);
    tokio::time::advance(Duration::from_secs(crate::follow::GIVE_UP_SECS as u64)).await;
    svc.tick().await;
    assert!(
        svc.followed_episodes().is_empty(),
        "must leave followed_episodes once 7-day give-up passes"
    );
}

/// 7b point 1: a torrent already in the client before Seiton (`AlreadyExists`) is never removed
/// from the client when its Seiton job is replaced.
#[tokio::test(start_paused = true)]
async fn replacing_preexisting_client_torrent_keeps_user_torrent() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit) = tracked_qbit_service(dir.path(), http());
    let h_pre = "a".repeat(40);
    let h_new = "b".repeat(40);
    // User already had this torrent in qBittorrent before Seiton touched it.
    qbit.set_progress(&h_pre, 0.4);

    let r1 = preview_release("[A] Sousou no Frieren - 05", &h_pre, Some((5, 5)));
    let r2 = preview_release("[B] Sousou no Frieren - 05", &h_new, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(5), &r1, false),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();

    // Replacing cancels Seiton's job and queues the new one, but must NOT delete h_pre from qBit.
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(5), &r2, true),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();

    assert!(
        qbit.deleted.lock().unwrap().is_empty(),
        "pre-existing torrent must never be removed from the client"
    );
    assert!(
        qbit.torrents
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.hash == h_pre),
        "pre-existing torrent must stay in the client"
    );
    assert!(
        qbit.torrents
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.hash == h_new),
        "new torrent must be added"
    );
}

/// 7b point 2: replacing one episode's job that shares a batch torrent hash with another
/// non-cancelled job must not remove the shared torrent from the client.
#[tokio::test(start_paused = true)]
async fn replacing_job_sharing_hash_with_another_job_keeps_torrent() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit) = tracked_qbit_service(dir.path(), http());
    let h_batch = "c".repeat(40);
    let h_new = "d".repeat(40);

    // Job 1: batch torrent picked for episode 5.
    let batch5 = preview_release("[Batch] Sousou no Frieren - 05", &h_batch, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(5), &batch5, false),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;

    // Job 2: same batch torrent picked for episode 6.
    let batch6 = preview_release("[Batch] Sousou no Frieren - 06", &h_batch, Some((6, 6)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(6), &batch6, false),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();

    // Replace episode 5 with another release: ep 6 still uses h_batch, so h_batch must stay!
    let alt5 = preview_release("[Alt] Sousou no Frieren - 05", &h_new, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(5), &alt5, true),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();

    assert!(
        qbit.deleted.lock().unwrap().is_empty(),
        "torrent still used by episode 6 must not be removed"
    );
    assert!(
        qbit.torrents
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.hash == h_batch)
    );
}

/// 7b point 3: a torrent being checked or moved (e.g. checkingDL / checkingUP / checkingResumeData
/// / moving) with progress < 1.0 must NOT be removed; once checking finishes, a finished one stays
/// and a truly unfinished one is removed.
#[tokio::test(start_paused = true)]
async fn checking_torrent_is_deferred_not_removed_prematurely() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx, qbit) = tracked_qbit_service(dir.path(), http());

    // Case A: torrent is in checkingDL at 0.5, then finishes checking as uploading 1.0 -> NEVER removed.
    let h1 = "1".repeat(40);
    let h2 = "2".repeat(40);
    let r1 = preview_release("[A] Sousou no Frieren - 05", &h1, Some((5, 5)));
    let r2 = preview_release("[B] Sousou no Frieren - 05", &h2, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(5), &r1, false),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    qbit.set_progress(&h1, 0.5);
    qbit.set_state(&h1, "checkingDL");
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();

    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(5), &r2, true),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    assert!(
        qbit.deleted.lock().unwrap().is_empty(),
        "checkingDL torrent must not be removed while checking"
    );

    // Recheck completes: torrent was actually finished (100% uploading).
    qbit.set_progress(&h1, 1.0);
    qbit.set_state(&h1, "stalledUP");
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    assert!(
        qbit.deleted.lock().unwrap().is_empty(),
        "finished torrent after recheck must stay"
    );

    // Case B: torrent is in checkingResumeData at 0.3, then settles into downloading 0.3 -> removed then.
    let h3 = "3".repeat(40);
    let h4 = "4".repeat(40);
    let r3 = preview_release("[C] Sousou no Frieren - 06", &h3, Some((6, 6)));
    let r4 = preview_release("[D] Sousou no Frieren - 06", &h4, Some((6, 6)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(6), &r3, false),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    qbit.set_progress(&h3, 0.3);
    qbit.set_state(&h3, "checkingResumeData");
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();

    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(6), &r4, true),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    assert!(
        qbit.deleted.lock().unwrap().is_empty(),
        "checkingResumeData torrent must not be removed while checking"
    );

    qbit.set_state(&h3, "downloading");
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    assert_eq!(
        *qbit.deleted.lock().unwrap(),
        vec![(h3.clone(), true)],
        "once confirmed unfinished, deferred removal must run"
    );
}

/// 7b point 4: pending removal persists across client offline and app restart, runs once the
/// client answers again, and never holds up downloads.
#[tokio::test(start_paused = true)]
async fn pending_removal_survives_offline_and_restart() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    let qbit = TrackedQbit::new();
    let (svc, _rx, _) = tracked_qbit_service_on(st.clone(), dir.path(), http(), qbit.clone());

    let h1 = "e".repeat(40);
    let h2 = "f".repeat(40);
    let r1 = preview_release("[A] Sousou no Frieren - 05", &h1, Some((5, 5)));
    let r2 = preview_release("[B] Sousou no Frieren - 05", &h2, Some((5, 5)));
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(5), &r1, false),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();

    // Client goes offline; user replaces h1 with h2.
    qbit.up.store(false, SeqCst);
    assert_eq!(
        svc.download_release_checked(FRIEREN, crate::pick::Want::Episode(5), &r2, true),
        DownloadResult::Queued(1)
    );
    svc.process_downloads().await;
    assert!(qbit.deleted.lock().unwrap().is_empty());

    // Simulate app restart with a fresh TorrentService on the same SQLite store.
    drop(svc);
    let (svc2, _rx2, _) = tracked_qbit_service_on(st.clone(), dir.path(), http(), qbit.clone());
    // Client comes back online and is polled: old torrent h1 is removed with files.
    qbit.up.store(true, SeqCst);
    let _ = svc2.transfers(ClientKind::QBittorrent).await.unwrap();
    assert_eq!(
        *qbit.deleted.lock().unwrap(),
        vec![(h1.clone(), true)],
        "pending removal must survive restart and run once the client answers"
    );
}

/// 7b point 5: when automatic search finds a release that `enqueue_release` skips (e.g. same
/// torrent already running with unknown episodes), it must advance `next_at` like NotOut instead
/// of leaving the episode due in the past and looping forever.
#[tokio::test(start_paused = true)]
async fn automatic_search_skip_advances_next_time_without_looping() {
    let dir = tempfile::tempdir().unwrap();
    let web = Arc::new(FakeHttp::with(Box::new(|req: &HttpRequest| {
        req.url
            .contains("nyaa.si")
            .then(|| resp(200, &[("ETag", "e1")], NYAA))
    })));
    let (svc, _rx, qbit) = tracked_qbit_service(dir.path(), web);
    let mut s = svc.settings();
    s.automatic.enabled = true;
    s.automatic.filters_migrated = true;
    svc.set_settings(s);
    svc.edit_show(FRIEREN, |show| show.since = Some(NOW - 86_400));
    airs(svc.db().store(), &[(12, NOW - 600)]);

    // NYAA's Frieren ep 12 hash is already running with unknown episodes (e.g. unnumbered batch).
    let hash = "0123456789abcdef0123456789abcdef01234567";
    qbit.set_progress(hash, 0.3);
    let running = crate::download::DownloadRequest {
        origin: DownloadOrigin::Manual,
        title: "[SubsPlease] Sousou no Frieren".into(),
        link: "https://nyaa.si/download/1.torrent".into(),
        info_hash: Some(hash.into()),
        media_id: Some(FRIEREN),
        episode: None,
        client: ClientKind::QBittorrent,
        state: DownloadState::Queued,
        ..Default::default()
    };
    let id = svc.db().insert_download(&running, NOW - 100).unwrap();
    let mut row = svc.db().download(id).unwrap().unwrap();
    row.state = DownloadState::HandedOff;
    svc.db().update_download(&row, NOW - 100).unwrap();
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();

    svc.run_followed().await;

    let tracked = svc.db().tracked().unwrap();
    let entry = tracked
        .get(&(FRIEREN, 12))
        .expect("skipped automatic search must record next check time");
    assert!(
        entry.next_at > NOW,
        "next_at must be in the future, got {} <= {}",
        entry.next_at,
        NOW
    );
    assert!(
        svc.next_wake().is_none_or(|t| t > NOW),
        "next_wake must not stay due at or before NOW"
    );
}

/// 7b point 6: click-search must download whenever the card offered Download (after an external
/// handoff, an unpolled client, or a finished download whose file was deleted), while still
/// skipping if a newer download arrived during the search.
#[tokio::test(start_paused = true)]
async fn click_search_downloads_after_external_or_finished_and_skips_new_arrival() {
    let dir = tempfile::tempdir().unwrap();
    let web = Arc::new(FakeHttp::with(Box::new(|req: &HttpRequest| {
        req.url
            .contains("nyaa.si")
            .then(|| resp(200, &[("ETag", "e1")], NYAA))
    })));
    let (svc, _rx, _qbit) = tracked_qbit_service(dir.path(), web);

    // 1. Previous External download for ep 12: click-search must still add a download.
    let ext = crate::download::DownloadRequest {
        origin: DownloadOrigin::Manual,
        title: "[Old] Sousou no Frieren - 12".into(),
        link: "https://nyaa.si/download/old.torrent".into(),
        info_hash: Some("1".repeat(40)),
        media_id: Some(FRIEREN),
        episode: Some((12, 12)),
        client: ClientKind::External,
        state: DownloadState::Queued,
        ..Default::default()
    };
    let ext_id = svc.db().insert_download(&ext, NOW - 3600).unwrap();
    let mut ext_row = svc.db().download(ext_id).unwrap().unwrap();
    ext_row.state = DownloadState::HandedOff;
    svc.db().update_download(&ext_row, NOW - 3600).unwrap();

    assert_eq!(
        svc.download_episode(FRIEREN, crate::pick::Want::Episode(12))
            .await,
        Ok(true)
    );
    assert_eq!(
        svc.downloads().len(),
        2,
        "click-search must add a download after an old External handoff"
    );

    // 2. Previous Done download (file deleted, torrent removed): click-search must download again.
    let mut second = svc.downloads().pop().unwrap();
    second.state = DownloadState::Done;
    svc.db().update_download(&second, NOW - 100).unwrap();
    assert_eq!(
        svc.download_episode(FRIEREN, crate::pick::Want::Episode(12))
            .await,
        Ok(true)
    );
    assert_eq!(
        svc.downloads().len(),
        3,
        "click-search must add a download after a previous Done download whose file is gone"
    );

    // 3. Previous HandedOff to qBit before client was asked (Unknown): click-search must download.
    let mut third = svc.downloads().pop().unwrap();
    third.state = DownloadState::HandedOff;
    svc.db().update_download(&third, NOW - 100).unwrap();
    assert_eq!(
        svc.download_episode(FRIEREN, crate::pick::Want::Episode(12))
            .await,
        Ok(true)
    );
    assert_eq!(
        svc.downloads().len(),
        4,
        "click-search must add a download when old HandedOff client was not asked yet"
    );

    // 4. An External download inserted *during* the search still stops the click-search.
    let dir2 = tempfile::tempdir().unwrap();
    let hook: Arc<Hook> = Arc::default();
    let h = hook.clone();
    let web2 = Arc::new(FakeHttp::with(Box::new(move |req: &HttpRequest| {
        if let Some(f) = h.lock().unwrap().take() {
            f();
        }
        req.url
            .contains("nyaa.si")
            .then(|| resp(200, &[("ETag", "e1")], NYAA))
    })));
    let (svc2, _rx2, _qbit2) = tracked_qbit_service(dir2.path(), web2);
    let svc2_clone = svc2.clone();
    *hook.lock().unwrap() = Some(Box::new(move || {
        let mut s = svc2_clone.settings();
        s.download.client = ClientKind::External;
        svc2_clone.set_settings(s);
        let r = preview_release(
            "[Ext] Sousou no Frieren - 12",
            &"9".repeat(40),
            Some((12, 12)),
        );
        svc2_clone.download_release_checked(FRIEREN, crate::pick::Want::Episode(12), &r, false);
        let id = svc2_clone.downloads()[0].id;
        let mut row = svc2_clone.db().download(id).unwrap().unwrap();
        row.state = DownloadState::HandedOff;
        svc2_clone.db().update_download(&row, NOW).unwrap();
    }));
    assert_eq!(
        svc2.download_episode(FRIEREN, crate::pick::Want::Episode(12))
            .await,
        Ok(true)
    );
    assert_eq!(
        svc2.downloads().len(),
        1,
        "a download started during the click-search must still stop it"
    );
}

/// 7b point 8: an unnumbered torrent whose files have no episode numbers (only extras) is asked
/// for its file list at most once per session.
#[tokio::test(start_paused = true)]
async fn unknown_episodes_with_only_extras_are_checked_once_per_session() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let dir = tempfile::tempdir().unwrap();
    let files_calls = Arc::new(AtomicUsize::new(0));
    let calls = files_calls.clone();
    let hash = "7".repeat(40);
    let h_req = hash.clone();
    let local = Arc::new(FakeHttp::with(Box::new(move |req: &HttpRequest| {
        if req.url.contains("/app/version") {
            Some(resp(200, &[], "v5.0.0"))
        } else if req.url.contains("/torrents/info") {
            let list = serde_json::json!([{
                "hash": h_req,
                "name": "Extras",
                "size": 1000,
                "progress": 0.5,
                "dlspeed": 0,
                "upspeed": 0,
                "eta": 0,
                "num_seeds": 1,
                "state": "downloading",
                "content_path": ""
            }]);
            Some(resp(200, &[], &list.to_string()))
        } else if req.url.contains("/torrents/files") {
            calls.fetch_add(1, SeqCst);
            let files = serde_json::json!([
                {"index": 0, "name": "NCOP.mkv", "size": 10},
                {"index": 1, "name": "Menu.mkv", "size": 10}
            ]);
            Some(resp(200, &[], &files.to_string()))
        } else {
            Some(resp(200, &[], "Ok."))
        }
    })));
    let (svc, _rx) = TorrentService::new(
        store(),
        http(),
        local,
        Arc::new(FakeLauncher::default()),
        Arc::new(TokioClock::new(NOW)),
        ServiceConfig {
            data_dir: dir.path().to_path_buf(),
            ..Default::default()
        },
    )
    .unwrap();
    let mut s = svc.settings();
    s.download.client = ClientKind::QBittorrent;
    svc.set_settings(s);

    let req = crate::download::DownloadRequest {
        origin: DownloadOrigin::Manual,
        title: "[Group] Sousou no Frieren Extras".into(),
        link: format!("magnet:?xt=urn:btih:{hash}"),
        info_hash: Some(hash.clone()),
        media_id: Some(FRIEREN),
        episode: None,
        client: ClientKind::QBittorrent,
        state: DownloadState::Queued,
        ..Default::default()
    };
    let id = svc.db().insert_download(&req, NOW).unwrap();
    let mut row = svc.db().download(id).unwrap().unwrap();
    row.state = DownloadState::HandedOff;
    svc.db().update_download(&row, NOW).unwrap();

    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    let _ = svc.transfers(ClientKind::QBittorrent).await.unwrap();
    assert_eq!(
        files_calls.load(SeqCst),
        1,
        "client.files() must be called only once per torrent per session when files have no episodes"
    );
}

#[cfg(feature = "builtin-client")]
#[tokio::test(start_paused = true)]
async fn builtin_pending_removal_deletes_errored_partial_unless_missing_or_drive_away() {
    let dir = tempfile::tempdir().unwrap();
    let online_drive = dir.path().join("online");
    let offline_drive = dir.path().join("offline");
    std::fs::create_dir_all(&online_drive).unwrap();

    let (svc, _rx) = TorrentService::new(
        store(),
        http(),
        http(),
        Arc::new(FakeLauncher::default()),
        Arc::new(TokioClock::new(NOW)),
        ServiceConfig {
            data_dir: dir.path().to_path_buf(),
            ..Default::default()
        },
    )
    .unwrap();
    let mut s = svc.settings();
    s.download.client = ClientKind::Builtin;
    svc.set_settings(s);
    svc.set_library(LibraryInfo {
        roots: vec![online_drive.clone(), offline_drive.clone()],
        ..Default::default()
    });

    let h = |c: char| c.to_string().repeat(40);
    let mk = |c: char, folder: &std::path::Path, error: Option<&str>| crate::repo::BuiltinTorrent {
        hash: h(c),
        name: format!("Show {c}"),
        folder: folder.to_path_buf(),
        size: 1000,
        have: 620,
        error: error.map(str::to_string),
        ..Default::default()
    };

    // a: disk full at 62% on online drive -> must be removed.
    // b: files missing at 62% on online drive -> must wait (defer).
    // c: disk full at 62% on disconnected drive -> must wait (defer).
    for (c, folder, err) in [
        (
            'a',
            online_drive.join("ShowA"),
            Some("No space left on device"),
        ),
        (
            'b',
            online_drive.join("ShowB"),
            Some("The files were moved or deleted."),
        ),
        (
            'c',
            offline_drive.join("ShowC"),
            Some("No space left on device"),
        ),
    ] {
        let t = mk(c, &folder, err);
        svc.db().add_builtin_torrent(&t, None).unwrap();
        svc.db()
            .add_pending_removal(ClientKind::Builtin, &t.hash)
            .unwrap();
    }

    svc.drain_builtin_pending_removals().await;

    assert!(
        svc.db().builtin_torrent(&h('a')).unwrap().is_none(),
        "errored partial on online drive must be removed"
    );
    assert!(
        svc.db().builtin_torrent(&h('b')).unwrap().is_some(),
        "files missing must keep waiting"
    );
    assert!(
        svc.db().builtin_torrent(&h('c')).unwrap().is_some(),
        "disconnected drive must keep waiting"
    );
    let pending: Vec<String> = svc
        .db()
        .pending_removals(Some(ClientKind::Builtin))
        .unwrap()
        .into_iter()
        .map(|(_, hash)| hash)
        .collect();
    assert_eq!(pending, vec![h('b'), h('c')]);
}

/// Build minimal valid bencoded `.torrent` bytes with root folder `root` and relative paths.
fn bencoded_torrent(root: &str, paths: &[&str]) -> Vec<u8> {
    let bstr = |s: &str| format!("{}:{s}", s.len());
    let mut files = String::new();
    for p in paths {
        let segs: String = p.split('/').map(bstr).collect();
        files.push_str(&format!("d6:lengthi100e4:pathl{segs}ee"));
    }
    let pieces = "0".repeat(20);
    format!(
        "d4:infod5:filesl{files}e4:name{}12:piece lengthi16384e6:pieces20:{pieces}ee",
        bstr(root)
    )
    .into_bytes()
}

/// Broadened search still runs `preview()`, so season releases get `is_batch` and metadata;
/// inspecting `.torrent` files wins over the title (1-12 -> 1-13), caches by info hash so the
/// second run makes zero HTTP requests, and `clear_cache()` removes it.
#[tokio::test(start_paused = true)]
async fn inspect_torrent_files_overrides_title_uses_cache_and_clears() {
    let dir = tempfile::tempdir().unwrap();
    let files_13: Vec<String> = (1..=13)
        .map(|n| format!("[Group] Sousou no Frieren - {n:02} (1080p).mkv"))
        .collect();
    let refs: Vec<&str> = files_13.iter().map(String::as_str).collect();
    let torrent_bytes = bencoded_torrent("[Group] Sousou no Frieren (01-12)", &refs);
    let meta = crate::magnet::parse_torrent(&torrent_bytes).unwrap();
    let hash = meta.info_hash.clone();
    let rss = format!(
        "<rss version=\"2.0\" xmlns:nyaa=\"https://nyaa.si/xmlns/nyaa\"><channel>\
         <title>Nyaa</title><link>https://nyaa.si/</link>\
         <item><title>[Group] Sousou no Frieren (01-12) (1080p)</title>\
         <link>https://nyaa.si/download/1.torrent</link>\
         <nyaa:infoHash>{hash}</nyaa:infoHash>\
         <nyaa:seeders>50</nyaa:seeders><nyaa:size>10 GiB</nyaa:size></item>\
         <item><title>[Group] Sousou no Frieren S1 (1080p)</title>\
         <link>https://nyaa.si/download/2.torrent</link>\
         <nyaa:infoHash>{:040x}</nyaa:infoHash>\
         <nyaa:seeders>40</nyaa:seeders><nyaa:size>12 GiB</nyaa:size></item>\
         </channel></rss>",
        2u32
    );
    let empty = "<rss version=\"2.0\"><channel><title>Nyaa</title></channel></rss>";
    let tb = torrent_bytes.clone();
    let fake = Arc::new(FakeHttp::with(Box::new(move |req: &HttpRequest| {
        if req.url.ends_with("/1.torrent") {
            Some(Ok(HttpResponse {
                status: 200,
                headers: vec![("content-type".into(), "application/x-bittorrent".into())],
                body: tb.clone(),
            }))
        } else if req.url.ends_with("/2.torrent") {
            // Simulate 404 / error: must silently keep the title answer.
            Some(resp(404, &[], "not found"))
        } else if req.url.contains("q=Sousou%20no%20Frieren") {
            Some(resp(200, &[], &rss))
        } else {
            Some(resp(200, &[], empty))
        }
    })));
    let (svc, _rx) = service(
        store(),
        fake.clone(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let req = SearchRequest {
        media_id: FRIEREN,
        providers: vec!["nyaa".into()],
        smart: true,
        options: SmartSearchOptions {
            episode_number: 12,
            ..Default::default()
        },
        fresh: true,
    };
    let mut r = svc.search_torrents(req.clone()).await.unwrap();
    assert!(r.broadened);
    assert_eq!(r.torrents.len(), 2);
    // Broadened search still detects both as batches from their titles!
    assert!(r.torrents[0].torrent.is_batch);
    assert_eq!(r.torrents[0].range, Some((1, 12)));
    assert!(r.torrents[1].torrent.is_batch);
    assert_eq!(r.torrents[1].range, None);

    let before_reqs = fake.requests().len();
    let rate_limited = svc.inspect_previews(FRIEREN, 0, &mut r.torrents).await;
    assert!(!rate_limited);
    assert_eq!(fake.requests().len(), before_reqs + 2);
    // Row 0: title said 1-12, files said 1-13 -> files win!
    assert_eq!(r.torrents[0].episodes, (1..=13).collect::<Vec<_>>());
    assert_eq!(r.torrents[0].range, Some((1, 13)));
    assert!(r.torrents[0].torrent.is_batch);
    // Row 1: 404 -> silently keeps title answer (is_batch = true, no episodes).
    assert!(r.torrents[1].episodes.is_empty());
    assert!(r.torrents[1].torrent.is_batch);

    // Cache is used the second time: zero HTTP requests for /1.torrent!
    let reqs_after_first = fake.requests().len();
    let cached = svc
        .inspect_torrent_episodes(FRIEREN, &hash, "https://nyaa.si/download/1.torrent")
        .await;
    assert_eq!(
        cached,
        crate::InspectOutcome::Resolved {
            episodes: (1..=13).collect(),
            video_count: 13,
            from_cache: true,
        }
    );
    assert_eq!(fake.requests().len(), reqs_after_first);

    // A fresh search immediately picks up the cached file list inside previews().
    let r2 = svc.search_torrents(req).await.unwrap();
    assert_eq!(r2.torrents[0].episodes, (1..=13).collect::<Vec<_>>());
    assert_eq!(r2.torrents[0].range, Some((1, 13)));

    // Cache bytes include the file-list cache and clear_cache() empties it.
    assert!(svc.cache_bytes() > 0);
    svc.clear_cache();
    assert_eq!(svc.cache_bytes(), 0);
    assert!(svc.db().cached_torrent_files(&hash).unwrap().is_none());
}

/// HTTP 429 stops inspecting remaining rows and leaves their title answers untouched.
#[tokio::test(start_paused = true)]
async fn inspect_stops_on_429() {
    let dir = tempfile::tempdir().unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls_cb = calls.clone();
    let fake = Arc::new(FakeHttp::with(Box::new(move |req: &HttpRequest| {
        if req.url.ends_with(".torrent") {
            calls_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(resp(429, &[], "Too Many Requests"))
        } else {
            None
        }
    })));
    let (svc, _rx) = service(store(), fake, Arc::new(FakeLauncher::default()), dir.path());
    let mut rows: Vec<TorrentPreview> = (1..=6)
        .map(|i| TorrentPreview {
            torrent: crate::search::ProviderTorrent {
                name: format!("[G] Sousou no Frieren Batch {i}"),
                info_hash: format!("{i:040x}"),
                is_batch: true,
                item: TorrentItem {
                    link: format!("https://nyaa.si/download/{i}.torrent"),
                    ..Default::default()
                },
                ..Default::default()
            },
            episode: None,
            range: Some((1, 12)),
            episodes: Vec::new(),
        })
        .collect();
    let rate_limited = svc.inspect_previews(FRIEREN, 0, &mut rows).await;
    assert!(rate_limited);
    // Only the first batch (at most INSPECT_CONCURRENCY = 2) was attempted; rows 3..6 were never
    // requested, and all rows kept their title answers.
    assert!(calls.load(std::sync::atomic::Ordering::SeqCst) <= crate::INSPECT_CONCURRENCY);
    for row in &rows {
        assert_eq!(row.range, Some((1, 12)));
        assert!(row.episodes.is_empty());
    }
}
