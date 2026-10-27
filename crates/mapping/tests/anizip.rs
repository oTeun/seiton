use seiton_mapping::{AniZipProvider, AnimeMapping, MappingError, MappingProvider};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const FRIEREN: &str = include_str!("fixtures/anizip_frieren.json");
const S2: &str = include_str!("fixtures/anizip_s2.json");

/// One-shot local HTTP server; returns (base url, captured request line receiver).
async fn serve(
    status: &'static str,
    body: &'static str,
) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let h = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = s.read(&mut buf).await.unwrap();
        let req = String::from_utf8_lossy(&buf[..n]).to_string();
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(resp.as_bytes()).await.unwrap();
        req.lines().next().unwrap_or("").to_owned()
    });
    (base, h)
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

#[test]
fn parses_fixture_and_helpers() {
    let m = AnimeMapping::from_json(FRIEREN).unwrap();
    assert_eq!(m.episode_count, 28);
    assert_eq!(m.special_count, 1);
    assert_eq!(m.main_episode_count(), 28);
    assert_eq!(m.offset(), 0);
    assert_eq!(m.mappings.anilist_id, Some(154587));
    assert_eq!(m.mappings.anidb_id, Some(17617));
    assert_eq!(m.mappings.mal_id, Some(52991));
    assert_eq!(m.mappings.thetvdb_id, Some(424536));
    assert_eq!(m.mappings.themoviedb_id.as_deref(), Some("209867"));
    let e1 = m.episode(1).unwrap();
    assert_eq!(e1.anidb_eid, 269135);
    assert_eq!(e1.tvdb_id, 9482301);
    assert_eq!(e1.air_date.as_deref(), Some("2023-09-29"));
    assert_eq!(e1.best_title(), Some("The Journey's End"));
    assert_eq!(e1.description(), Some("Frieren reflects."));
    let sp = m.special(1).unwrap();
    assert_eq!(sp.season_number, 0);
    assert_eq!(sp.length, 5);
    let nums: Vec<u32> = m.main_episodes().iter().map(|(n, _)| *n).collect();
    assert_eq!(nums, vec![1, 2, 10]);
}

#[test]
fn offset_and_lenient_ids() {
    let m = AnimeMapping::from_json(S2).unwrap();
    assert_eq!(m.offset(), 12);
    assert_eq!(m.mappings.anilist_id, Some(2001));
    assert_eq!(m.mappings.mal_id, None);
    assert_eq!(m.mappings.themoviedb_id.as_deref(), Some("5"));
    // Missing or zero absolute number -> 0.
    assert_eq!(AnimeMapping::default().offset(), 0);
    let z = AnimeMapping::from_json(r#"{"episodes":{"1":{"absoluteEpisodeNumber":0}}}"#).unwrap();
    assert_eq!(z.offset(), 0);
}

#[test]
fn null_titles_keep_the_rest_of_the_document() {
    // AniZip sends `"en": null` for episodes that have not aired (#143).
    let m = AnimeMapping::from_json(
        r#"{"titles":{"en":"Show","ja":null},"episodeCount":2,"episodes":{
            "1":{"title":{"en":"First","ja":null},"airdate":"2024-01-05","airDate":"2024-01-05","length":24},
            "2":{"title":{"en":null},"length":24}}}"#,
    )
    .unwrap();
    assert_eq!(m.titles.get("en").map(String::as_str), Some("Show"));
    assert!(!m.titles.contains_key("ja"));
    let e1 = m.episode(1).unwrap();
    assert_eq!(e1.best_title(), Some("First"));
    assert_eq!(e1.air_date.as_deref(), Some("2024-01-05"));
    assert_eq!(e1.length, 24);
    assert_eq!(m.episode(2).unwrap().best_title(), None);
}

#[test]
fn one_malformed_episode_keeps_the_others() {
    let m =
        AnimeMapping::from_json(r#"{"episodes":{"1":{"title":{"en":"Fine"}},"2":"bad","3":7}}"#)
            .unwrap();
    assert_eq!(m.episode(1).unwrap().best_title(), Some("Fine"));
    assert!(m.episode(2).is_none());
    assert!(m.episode(3).is_none());
}

#[tokio::test]
async fn provider_fetches_and_keeps_raw() {
    let (base, req) = serve("200 OK", FRIEREN).await;
    let p = AniZipProvider::new(client(), format!("{base}/"));
    let got = p.fetch(154587).await.unwrap();
    assert_eq!(got.raw_json, FRIEREN);
    assert_eq!(got.mapping.episode_count, 28);
    assert!(
        req.await
            .unwrap()
            .starts_with("GET /v1/episodes?anilist_id=154587 ")
    );
}

#[tokio::test]
async fn provider_errors() {
    let (base, _h) = serve("404 Not Found", "{}").await;
    let p = AniZipProvider::new(client(), base);
    assert!(matches!(p.fetch(1).await, Err(MappingError::NotFound(1))));

    let (base, _h) = serve("500 Internal Server Error", "oops").await;
    let p = AniZipProvider::new(client(), base);
    assert!(matches!(p.fetch(1).await, Err(MappingError::Http(500))));

    let (base, _h) = serve("200 OK", "not json").await;
    let p = AniZipProvider::new(client(), base);
    assert!(matches!(p.fetch(1).await, Err(MappingError::Parse(_))));

    // Nothing listening: offline.
    let p = AniZipProvider::new(client(), "http://127.0.0.1:1");
    assert!(matches!(p.fetch(1).await, Err(MappingError::Offline(_))));
}

/// Live AniZip: One Piece has unaired episodes with `null` titles (#143).
#[tokio::test]
#[ignore = "network"]
async fn anizip_alive() {
    let p = AniZipProvider::with_client(reqwest::Client::new());
    let f = p.fetch(21).await.unwrap();
    assert!(f.mapping.main_episode_count() > 1000);
    assert!(f.mapping.episode(1).and_then(|e| e.best_title()).is_some());
}

#[test]
fn a_refetch_without_tvdb_keeps_the_stills_it_had() {
    // AniZip at times answers with only AniDB data: no TVDB id, episodes without stills.
    let old = AnimeMapping::from_json(FRIEREN).unwrap();
    let mut new = AnimeMapping::from_json(
        r#"{"episodes":{"1":{"episode":"1","anidbEid":1,"airdate":"2023-09-29",
            "title":{"en":null}}},"episodeCount":1,"mappings":{"anilist_id":154587}}"#,
    )
    .unwrap();
    assert!(new.episode(1).unwrap().image.is_none());
    new.keep_known(&old);
    let e = new.episode(1).unwrap();
    assert_eq!(e.image, old.episode(1).unwrap().image);
    assert!(e.image.is_some());
    assert_eq!(e.best_title(), old.episode(1).unwrap().best_title());
    assert_eq!(new.mappings.thetvdb_id, old.mappings.thetvdb_id);
    assert_eq!(new.mappings.anilist_id, Some(154587));
    // Episodes only the old copy had stay, and the count does not shrink.
    let (last, _) = *old.main_episodes().last().unwrap();
    assert!(last > 1 && new.episode(last).is_some());
    assert_eq!(new.main_episode_count(), 28);
    // What the refetch does have wins.
    let mut fresh = old.clone();
    fresh.episodes.get_mut("1").unwrap().image = Some("https://x/new.jpg".into());
    fresh.keep_known(&old);
    assert_eq!(
        fresh.episode(1).unwrap().image.as_deref(),
        Some("https://x/new.jpg")
    );
}
