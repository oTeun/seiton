//! What a search for one episode really finds, per kind of show. Not run by default:
//! `SOURCES=nyaa cargo test -p seiton-torrent --test releases_live -- --ignored --nocapture`
//! (`SHOWS=aoashi` for one of them, `NAMES=1` lists what was found).

use seiton_core::{
    AiringStatus, Anime, AnimeId, FuzzyDate, ListEntry, MediaFormat, Relation, RelationType, Titles,
};
use seiton_store::Store;
use seiton_torrent::pick::{Pick, Want, Wishes, pick};
use seiton_torrent::search::SmartSearchOptions;
use seiton_torrent::{
    ReqwestHttp, SearchRequest, SearchResponse, ServiceConfig, SystemClock, SystemLauncher,
    TorrentService,
};
use std::sync::Arc;
use std::time::Duration;

/// A show with the seasons before it, as AniList names them: `(romaji, english, episodes)`.
struct Show {
    key: &'static str,
    seasons: &'static [(&'static str, &'static str, u32)],
    /// Synonyms of the first season.
    synonyms: &'static [&'static str],
    episode: u32,
    /// Episodes before this season.
    offset: u32,
    /// TVDB season and episode.
    tvdb: (u32, u32),
    /// AniDB id of the episode, for the search by id; 0 is not known.
    anidb: u32,
}

const SHOWS: &[Show] = &[
    Show {
        key: "frieren",
        seasons: &[("Sousou no Frieren", "Frieren: Beyond Journey's End", 28)],
        synonyms: &["Frieren at the Funeral"],
        episode: 5,
        offset: 0,
        tvdb: (1, 5),
        anidb: 271708,
    },
    Show {
        key: "black torch",
        seasons: &[("BLACK TORCH", "BLACK TORCH", 12)],
        synonyms: &[],
        episode: 10,
        offset: 0,
        tvdb: (1, 10),
        anidb: 0,
    },
    Show {
        key: "aoashi",
        seasons: &[("Aoashi", "Aoashi", 24), ("Aoashi 2nd Season", "", 12)],
        synonyms: &["Ao Ashi"],
        episode: 12,
        offset: 24,
        tvdb: (2, 12),
        anidb: 0,
    },
    Show {
        key: "black clover",
        seasons: &[
            ("Black Clover", "Black Clover", 170),
            ("Black Clover 2nd Season", "Black Clover Season 2", 13),
        ],
        synonyms: &[],
        episode: 12,
        offset: 170,
        tvdb: (2, 12),
        anidb: 0,
    },
    Show {
        key: "mushoku",
        seasons: &[
            (
                "Mushoku Tensei: Isekai Ittara Honki Dasu",
                "Mushoku Tensei: Jobless Reincarnation",
                11,
            ),
            (
                "Mushoku Tensei II: Isekai Ittara Honki Dasu",
                "Mushoku Tensei: Jobless Reincarnation Season 2",
                12,
            ),
            (
                "Mushoku Tensei III: Isekai Ittara Honki Dasu",
                "Mushoku Tensei: Jobless Reincarnation Season 3",
                14,
            ),
        ],
        synonyms: &[],
        episode: 8,
        offset: 48,
        tvdb: (3, 8),
        anidb: 0,
    },
    Show {
        key: "shingeki",
        seasons: &[
            ("Shingeki no Kyojin", "Attack on Titan", 25),
            (
                "Shingeki no Kyojin Season 2",
                "Attack on Titan Season 2",
                12,
            ),
            (
                "Shingeki no Kyojin Season 3",
                "Attack on Titan Season 3",
                12,
            ),
            (
                "Shingeki no Kyojin Season 3 Part 2",
                "Attack on Titan Season 3 Part 2",
                10,
            ),
        ],
        synonyms: &["SnK", "AoT"],
        episode: 5,
        offset: 49,
        tvdb: (3, 17),
        anidb: 0,
    },
    Show {
        key: "one piece",
        seasons: &[("ONE PIECE", "ONE PIECE", 0)],
        synonyms: &["OP"],
        episode: 1120,
        offset: 0,
        tvdb: (22, 32),
        anidb: 0,
    },
    Show {
        key: "bleach",
        seasons: &[
            ("BLEACH", "Bleach", 366),
            (
                "BLEACH: Sennen Kessen-hen",
                "BLEACH: Thousand-Year Blood War",
                13,
            ),
            (
                "BLEACH: Sennen Kessen-hen - Ketsubetsu-tan",
                "BLEACH: Thousand-Year Blood War - The Separation",
                13,
            ),
        ],
        synonyms: &[],
        episode: 4,
        offset: 13,
        tvdb: (17, 17),
        anidb: 0,
    },
    Show {
        key: "nhk",
        seasons: &[("NHK ni Youkoso!", "Welcome to the N.H.K.", 24)],
        synonyms: &[],
        episode: 5,
        offset: 0,
        tvdb: (1, 5),
        anidb: 51928,
    },
];

/// The show in a store of its own; returns the season that is searched for.
fn put(store: &Store, show: &Show, anidb: u32) -> AnimeId {
    let count = show.seasons.len() as u32;
    let relation = |n: u32, relation_type| Relation {
        relation_type,
        id: AnimeId(n),
        format: Some(MediaFormat::Tv),
        status: Some(AiringStatus::Finished),
        title: String::new(),
    };
    for (n, (romaji, english, episodes)) in (1..).zip(show.seasons) {
        let mut relations = Vec::new();
        if n > 1 {
            relations.push(relation(n - 1, RelationType::Prequel));
        }
        if n < count {
            relations.push(relation(n + 1, RelationType::Sequel));
        }
        let anime = Anime {
            id: AnimeId(n),
            titles: Titles {
                romaji: romaji.to_string(),
                english: english.to_string(),
                ..Default::default()
            },
            synonyms: (if n == 1 { show.synonyms } else { &[] })
                .iter()
                .map(|s| s.to_string())
                .collect(),
            episodes: Some(*episodes).filter(|n| *n > 0),
            format: Some(MediaFormat::Tv),
            status: Some(AiringStatus::Finished),
            start_date: FuzzyDate::new(2000 + n as u16, 1, 1),
            relations,
            ..Default::default()
        };
        store.upsert_anime(&anime, 0).unwrap();
    }
    let episode = |n: u32| {
        let (season, at) = show.tvdb;
        serde_json::json!({
            "episodeNumber": (at + n).saturating_sub(show.episode), "seasonNumber": season,
            "absoluteEpisodeNumber": show.offset + n,
            "anidbEid": if n == show.episode { anidb } else { 0 },
        })
    };
    let mapping = serde_json::json!({
        "episodes": {"1": episode(1), (show.episode.to_string()): episode(show.episode)},
        "episodeCount": show.seasons[show.seasons.len() - 1].2,
        "mappings": {},
    });
    store.mapping_put(AnimeId(count), &mapping, 0).unwrap();
    let entry = ListEntry::new(AnimeId(count));
    store.replace_list_from_server(&[entry]).unwrap();
    AnimeId(count)
}

fn service(store: Store, dir: &std::path::Path) -> TorrentService {
    let client = reqwest::Client::builder()
        .user_agent(concat!("Seiton/", env!("CARGO_PKG_VERSION")))
        .gzip(true)
        .build()
        .unwrap();
    let http = Arc::new(ReqwestHttp(client));
    let config = ServiceConfig {
        data_dir: dir.to_path_buf(),
        ..Default::default()
    };
    TorrentService::new(
        store,
        http.clone(),
        http,
        Arc::new(SystemLauncher),
        Arc::new(SystemClock),
        config,
    )
    .unwrap()
    .0
}

fn chosen(var: &str, default: &str) -> Vec<String> {
    let list = std::env::var(var).unwrap_or_else(|_| default.into());
    list.split(',').map(str::to_string).collect()
}

async fn find(
    svc: &TorrentService,
    id: AnimeId,
    source: &str,
    options: SmartSearchOptions,
) -> SearchResponse {
    let request = SearchRequest {
        media_id: id,
        providers: vec![source.into()],
        smart: true,
        options,
        fresh: true,
    };
    let found = svc.search_torrents(request).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    found.unwrap_or_else(|e| {
        println!("{source}: {e}");
        SearchResponse::default()
    })
}

#[tokio::test]
#[ignore = "searches the real sites"]
async fn what_a_search_finds() {
    let shows = chosen("SHOWS", "");
    println!("certain/maybe/all  seeders known/.torrent");
    for source in chosen("SOURCES", "nyaa,animetosho") {
        for show in SHOWS {
            if !shows[0].is_empty() && !shows.iter().any(|s| s == show.key) {
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open_in_memory().unwrap();
            let id = put(&store, show, 0);
            let svc = service(store, dir.path());
            let options = SmartSearchOptions {
                episode_number: show.episode,
                ..Default::default()
            };
            let found = find(&svc, id, &source, options).await;
            let want = Want::Episode(show.episode);
            let list = &found.torrents;
            let count = |f: &dyn Fn(&seiton_torrent::search::TorrentPreview) -> bool| {
                list.iter().filter(|t| f(t)).count()
            };
            println!(
                "{:>3}/{:>3}/{:>3}  {:>3}/{:>3}  {source} {} {}{}: {}",
                count(&|t| want.is(t)),
                count(&|t| !want.is(t) && want.maybe(t)),
                list.len(),
                count(&|t| t.torrent.seeders >= 0),
                count(&|t| t.torrent.item.link.starts_with("http")),
                show.key,
                show.episode,
                if found.broadened { " (title only)" } else { "" },
                found.query,
            );
            if std::env::var("NAMES").is_ok() {
                for t in list {
                    let mark = if want.is(t) {
                        "certain"
                    } else if want.maybe(t) {
                        "maybe"
                    } else {
                        "-"
                    };
                    println!("    {mark:<8}{:>5} {}", t.torrent.seeders, t.torrent.name);
                }
            }
            if let Pick::Take(ix) = pick(list, want, &Wishes::default()) {
                println!("      takes {}", list[ix].torrent.name);
            }
        }
    }
}

/// The file lists of what AnimeTosho finds: small `.torrent` files, nothing is downloaded.
#[tokio::test]
#[ignore = "asks the real site"]
async fn the_episodes_in_a_torrent() {
    for key in ["nhk", "frieren", "black torch", "aoashi"] {
        let show = SHOWS.iter().find(|s| s.key == key).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let id = put(&store, show, show.anidb);
        let svc = service(store, dir.path());
        for batch in [false, true] {
            let options = SmartSearchOptions {
                episode_number: show.episode,
                batch,
                ..Default::default()
            };
            let found = find(&svc, id, "animetosho", options).await;
            let list = &found.torrents;
            let by_id = list.iter().filter(|t| t.torrent.confirmed).count();
            let to_see: Vec<_> = list.iter().filter(|t| t.needs_file_inspection()).collect();
            println!(
                "{key} batch={batch}: {} found, {by_id} confirmed, {} to look into",
                list.len(),
                to_see.len()
            );
            for t in to_see.iter().take(3) {
                let t = &t.torrent;
                let seen = svc
                    .inspect_torrent_episodes(id, &t.info_hash, &t.item.link)
                    .await;
                println!("    {seen:?}  {}", t.name);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}
