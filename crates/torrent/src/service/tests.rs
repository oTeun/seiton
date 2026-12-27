//! Service tests against scripted HTTP and launcher fakes on tokio's paused clock.

use super::*;
use crate::download::{DownloadOrigin, DownloadState};
use crate::model::TorrentItem;
use crate::net::fake::{FakeHttp, FakeLauncher, resp};
use crate::net::{HttpError, HttpRequest, HttpResponse};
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

/// Decisions 21: a new install contacts no torrent site until the user chooses one.
#[tokio::test(start_paused = true)]
async fn nothing_is_contacted_until_a_site_is_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let web = http();
    let (svc, _rx) = unconfigured_service(
        store(),
        web.clone(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    svc.startup();
    assert!(svc.search_source().is_none());
    let want = crate::pick::Want::Episode(12);
    // Nothing picked: the app opens Find torrents.
    assert_eq!(svc.download_episode(FRIEREN, want).await, Ok(false));
    assert!(web.requests().is_empty());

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

    svc.download_release(FRIEREN, crate::pick::Want::Episode(12), &double(12));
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
    svc.download_results(&[batch], Some(FRIEREN), None, None, false);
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
    assert_eq!(next(), hour);
    tokio::time::advance(Duration::from_secs(100 * 3600)).await;
    svc.run_followed().await;
    assert_eq!(next(), 127 * hour);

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
    assert_eq!(next(), 2047 * hour);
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
            } else if req.url.contains("animetosho.org") {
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
    assert!(urls[0].contains("nyaa.si") && urls[1].contains("animetosho.org"));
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
    assert!(urls[0].contains("q=%28%22sousou%20frieren%22"), "{urls:#?}");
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
    svc.download_results(
        &[found(t)],
        None,
        Some(dir.join("dl")),
        Some(crate::download::FileSelection::Deselect(vec![1])),
        false,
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
    svc.download_results(&[found(t)], None, None, None, false);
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
    svc.download_results(&[found(t)], None, Some(dir.path().join("dl")), None, false);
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
    let queued = svc.enqueue(req_q, svc.now()).unwrap();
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
        svc.enqueue(req, svc.now()).unwrap()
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
    let id = svc.enqueue(req, svc.now()).unwrap();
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
            self.svc.enqueue(req, self.svc.now()).expect("queued")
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
            b.svc.download_results(
                &[super::found(found)],
                media,
                folder,
                episodes(1..=2),
                false,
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
            Ok(JobStep::AwaitFiles)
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
        let id = b.svc.enqueue(job, b.svc.now()).unwrap();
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
                    Ok(JobStep::AwaitFiles) => false,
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
        let id = b.svc.enqueue(job, b.svc.now()).unwrap();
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
