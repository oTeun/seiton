//! Dev tool: fill a data directory with a realistic local list, using AniList's public search
//! (no account needed). Entries are created through `Store::apply_edit`, so they sit in the
//! update queue exactly like edits made offline.
//!
//! ```text
//! cargo run -p seiton-sync --example seed -- <data-dir>
//! cargo run -p seiton -- --data-dir <data-dir>
//! ```

use seiton_anilist::{Client, ClientConfig, SearchParams};
use seiton_core::{FuzzyDate, ListEntry, ListStatus};
use seiton_store::{DataDirs, Store};

const TITLES: &[(&str, ListStatus, u32, u8)] = &[
    ("Sousou no Frieren", ListStatus::Current, 18, 100),
    ("Dandadan", ListStatus::Current, 9, 90),
    ("Kusuriya no Hitorigoto", ListStatus::Current, 12, 85),
    ("Spy x Family", ListStatus::Current, 5, 80),
    ("Bocchi the Rock", ListStatus::Completed, 12, 90),
    ("Cyberpunk Edgerunners", ListStatus::Completed, 10, 90),
    ("Mob Psycho 100 III", ListStatus::Completed, 12, 80),
    ("Oshi no Ko", ListStatus::Completed, 11, 80),
    ("Look Back", ListStatus::Completed, 1, 90),
    ("Violet Evergarden", ListStatus::Completed, 13, 95),
    ("Vinland Saga Season 2", ListStatus::Paused, 7, 0),
    ("Chainsaw Man", ListStatus::Paused, 4, 0),
    ("Kaiju No. 8", ListStatus::Dropped, 4, 50),
    ("Dungeon Meshi", ListStatus::Planning, 0, 0),
    ("Blue Lock", ListStatus::Planning, 0, 0),
    ("Mushoku Tensei", ListStatus::Planning, 0, 0),
    ("Jujutsu Kaisen", ListStatus::Repeating, 3, 85),
];

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let dir = std::env::args().nth(1).expect("usage: seed <data-dir>");
    let dirs = DataDirs::at(dir);
    dirs.ensure().expect("data dir");
    let store = Store::open(dirs.db_path()).expect("store");
    let client = Client::new(ClientConfig::default()).expect("client");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    for (i, (title, status, progress, score)) in TITLES.iter().enumerate() {
        let page = match client
            .search(&SearchParams {
                text: Some((*title).into()),
                per_page: 1,
                ..Default::default()
            })
            .await
        {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{title}: {e}");
                continue;
            }
        };
        let Some(anime) = page.items.into_iter().next() else {
            eprintln!("{title}: no result");
            continue;
        };
        store.upsert_anime(&anime, now).expect("upsert");
        let mut e = ListEntry::new(anime.id);
        e.status = *status;
        e.progress = anime
            .total_episodes()
            .map_or(*progress, |t| (*progress).min(t));
        e.score = *score;
        if *progress > 0 {
            e.started_at = FuzzyDate::new(2024, 1 + (i % 12) as u8, 1 + (i % 27) as u8);
        }
        store
            .apply_edit(anime.id, &e, now - (i as i64) * 3600)
            .expect("edit");
        println!("{} -> {}", title, anime.title_safe());
    }
    println!("queued edits: {}", store.queue_len().unwrap());
}
