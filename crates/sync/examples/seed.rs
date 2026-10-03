//! Dev tool: fill a data directory with a realistic local list, using AniList's public search
//! (no account needed). Entries are created through `Store::apply_edit`, so they sit in the
//! update queue exactly like edits made offline.
//!
//! ```text
//! cargo run -p seiton-sync --example seed -- <data-dir>
//! cargo run -p seiton -- --data-dir <data-dir>
//! ```
//!
//! `seed -- <data-dir> --bulk 1000` adds the 1000 most popular anime with mixed statuses
//! (for the performance budget: startup time and memory with a large list).

use seiton_anilist::{Client, ClientConfig, SearchParams, Sort, SortKey};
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args
        .first()
        .cloned()
        .expect("usage: seed <data-dir> [--bulk N]");
    let bulk: Option<usize> = args
        .iter()
        .position(|a| a == "--bulk")
        .and_then(|i| args.get(i + 1))
        .and_then(|n| n.parse().ok());
    let dirs = DataDirs::at(dir);
    dirs.ensure().expect("data dir");
    let store = Store::open(dirs.db_path()).expect("store");
    let client = Client::new(ClientConfig::default()).expect("client");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    if let Some(n) = bulk {
        seed_bulk(&client, &store, n, now).await;
        println!("queued edits: {}", store.queue_len().unwrap());
        return;
    }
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

async fn seed_bulk(client: &Client, store: &Store, n: usize, now: i64) {
    const STATUSES: [ListStatus; 6] = [
        ListStatus::Completed,
        ListStatus::Completed,
        ListStatus::Completed,
        ListStatus::Planning,
        ListStatus::Current,
        ListStatus::Dropped,
    ];
    let mut added = 0;
    for page in 1.. {
        if added >= n {
            break;
        }
        let result = client
            .search(&SearchParams {
                sort: Some(Sort::new(SortKey::Popularity, true)),
                page,
                per_page: 50,
                ..Default::default()
            })
            .await;
        let items = match result {
            Ok(p) if !p.items.is_empty() => p.items,
            Ok(_) => break,
            Err(e) => {
                eprintln!("page {page}: {e}; retrying in 30 s");
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                continue;
            }
        };
        for anime in items {
            if added >= n {
                break;
            }
            store.upsert_anime(&anime, now).expect("upsert");
            let status = STATUSES[added % STATUSES.len()];
            let mut e = ListEntry::new(anime.id);
            e.status = status;
            let total = anime.total_episodes().unwrap_or(12);
            e.progress = match status {
                ListStatus::Completed => total,
                ListStatus::Planning => 0,
                _ => (added as u32 % total.max(1)).min(total),
            };
            e.score = if status == ListStatus::Completed {
                50 + (added % 50) as u8
            } else {
                0
            };
            store
                .apply_edit(anime.id, &e, now - added as i64 * 60)
                .expect("edit");
            added += 1;
        }
        println!("{added} entries");
        // Stay well under AniList's rate limit.
        tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    }
}
