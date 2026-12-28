use super::*;
use crate::migrations::{self, Migration};
use crate::settings::*;
use seiton_core::{
    Anime, AnimeId, AnimeUserSettings, DirtyFields, EntryPatch, ListEntry, ListStatus,
};

const A: AnimeId = AnimeId(1);

fn store() -> Store {
    Store::open_in_memory().unwrap()
}

fn watching(id: AnimeId, progress: u32) -> ListEntry {
    let mut e = ListEntry::new(id);
    e.status = ListStatus::Current;
    e.progress = progress;
    e
}

/// Store with entry `A` already synced (remote id set, no queue).
fn synced(progress: u32) -> Store {
    let s = store();
    let mut e = watching(A, progress);
    e.remote_id = Some(seiton_core::EntryId(99));
    s.replace_list_from_server(&[e]).unwrap();
    s
}

#[test]
fn migrations_apply_in_order_and_are_idempotent() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    let ms = [
        Migration {
            version: 1,
            name: "a",
            sql: "CREATE TABLE t1(x);",
        },
        Migration {
            version: 2,
            name: "b",
            sql: "CREATE TABLE t2(x);",
        },
    ];
    assert_eq!(migrations::run(&mut conn, &ms[..1]).unwrap(), 1);
    assert_eq!(migrations::run(&mut conn, &ms).unwrap(), 2);
    assert_eq!(migrations::run(&mut conn, &ms).unwrap(), 2);
    conn.execute("INSERT INTO t2 VALUES (1)", []).unwrap();
    // Database newer than the build is refused.
    assert!(matches!(
        migrations::run(&mut conn, &ms[..1]),
        Err(StoreError::NewerSchema {
            found: 2,
            supported: 1
        })
    ));
    // A failing migration rolls back and reports.
    let bad = [
        ms[0],
        ms[1],
        Migration {
            version: 3,
            name: "c",
            sql: "CREATE TABLE t3(x); BOGUS;",
        },
    ];
    assert!(migrations::run(&mut conn, &bad).is_err());
    assert_eq!(migrations::current_version(&conn).unwrap(), 2);
    assert!(conn.prepare("SELECT * FROM t3").is_err());
}

#[test]
fn file_store_persists_and_uses_readers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db").join("s.sqlite");
    {
        let s = Store::open(&path).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest_version());
        s.apply_edit(A, &watching(A, 1), 100).unwrap();
        assert_eq!(s.get_entry(A).unwrap().unwrap().progress, 1);
        s.kv_set("k", "v").unwrap();
    }
    let s = Store::open(&path).unwrap();
    assert_eq!(s.queue_len().unwrap(), 1);
    assert_eq!(s.kv_get("k").unwrap().as_deref(), Some("v"));
    assert_eq!(s.kv_get("nope").unwrap(), None);
}

#[test]
fn edit_appends_history_and_queue_add() {
    let s = store();
    let out = s.apply_edit(A, &watching(A, 1), 100).unwrap();
    assert_eq!(out.action, Some(QueueAction::Add));
    assert!(
        out.dirty
            .contains(DirtyFields::STATUS | DirtyFields::PROGRESS)
    );
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(q.action, QueueAction::Add);
    assert_eq!(q.next_attempt_at, 100 + SETTLE_SECS);
    assert_eq!(q.dirty, q.patch.dirty());
    let h = s.history_list(10).unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].kind, HistoryKind::Add);
    assert_eq!(h[0].episode, Some(1));
    // No-op edit changes nothing.
    let out = s.apply_edit(A, &watching(A, 1), 101).unwrap();
    assert!(out.patch.is_empty());
    assert_eq!(s.history_list(10).unwrap().len(), 1);
}

#[test]
fn edits_merge_into_pending_item() {
    let s = synced(1);
    s.apply_edit(A, &watching(A, 2), 100).unwrap();
    let mut e = watching(A, 3);
    e.score = 80;
    s.apply_edit(A, &e, 105).unwrap();
    assert_eq!(s.queue_len().unwrap(), 1);
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(q.action, QueueAction::Update);
    assert_eq!(q.patch.progress, Some(3));
    assert_eq!(q.patch.score, Some(80));
    assert_eq!(q.dirty, DirtyFields::PROGRESS | DirtyFields::SCORE);
    assert_eq!(q.created_at, 100);
    assert_eq!(q.updated_at, 105);
    assert_eq!(s.history_list(10).unwrap().len(), 2);
    // Settle: not due until 10 s after the last edit.
    assert!(s.queue_next_due(114).unwrap().is_none());
    assert!(s.queue_next_due(115).unwrap().is_some());
}

#[test]
fn add_then_delete_collapses() {
    let s = store();
    s.apply_edit(A, &watching(A, 1), 100).unwrap();
    let mut del = watching(A, 1);
    del.pending_delete = true;
    let out = s.apply_edit(A, &del, 101).unwrap();
    assert!(out.collapsed);
    assert_eq!(s.queue_len().unwrap(), 0);
    assert!(s.get_entry(A).unwrap().is_none());
}

#[test]
fn delete_supersedes_pending_update_and_can_be_readded() {
    let s = synced(1);
    s.apply_edit(A, &watching(A, 2), 100).unwrap();
    let mut del = watching(A, 2);
    del.pending_delete = true;
    let out = s.apply_edit(A, &del, 101).unwrap();
    assert_eq!(out.action, Some(QueueAction::Delete));
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(q.action, QueueAction::Delete);
    assert!(q.patch.is_empty());
    assert!(s.get_entry(A).unwrap().unwrap().pending_delete);
    // Re-add before the delete is sent: becomes an update carrying the full entry.
    let out = s.apply_edit(A, &watching(A, 5), 102).unwrap();
    assert_eq!(out.action, Some(QueueAction::Update));
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(q.action, QueueAction::Update);
    assert_eq!(q.patch.progress, Some(5));
    assert!(q.patch.status.is_some());
    let e = s.get_entry(A).unwrap().unwrap();
    assert!(!e.pending_delete);
    assert!(e.remote_id.is_some());
}

#[test]
fn delete_completes_and_removes_entry() {
    let s = synced(1);
    let mut del = watching(A, 1);
    del.pending_delete = true;
    s.apply_edit(A, &del, 100).unwrap();
    let item = s.queue_next_due(200).unwrap().unwrap();
    let sent = s.queue_mark_in_flight(item.id).unwrap();
    assert!(s.queue_next_due(200).unwrap().is_none());
    let out = s.queue_complete(sent.id, &sent.patch).unwrap();
    assert!(out.removed);
    assert!(s.get_entry(A).unwrap().is_none());
    assert_eq!(s.queue_len().unwrap(), 0);
}

#[test]
fn readd_while_delete_in_flight_becomes_add() {
    let s = synced(1);
    let mut del = watching(A, 1);
    del.pending_delete = true;
    s.apply_edit(A, &del, 100).unwrap();
    let sent = s
        .queue_mark_in_flight(s.queue_item(A).unwrap().unwrap().id)
        .unwrap();
    s.apply_edit(A, &watching(A, 4), 101).unwrap();
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(q.action, QueueAction::Add);
    assert!(s.get_entry(A).unwrap().unwrap().remote_id.is_none());
    let out = s.queue_complete(sent.id, &sent.patch).unwrap();
    assert!(!out.removed);
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(q.action, QueueAction::Add);
    assert!(!q.in_flight);
    assert_eq!(s.get_entry(A).unwrap().unwrap().progress, 4);
}

#[test]
fn complete_only_clears_fields_not_reedited() {
    let s = synced(1);
    let mut e = watching(A, 2);
    e.score = 70;
    s.apply_edit(A, &e, 100).unwrap();
    let id = s.queue_item(A).unwrap().unwrap().id;
    let sent = s.queue_mark_in_flight(id).unwrap();
    // Edit progress again while in flight; score untouched.
    s.apply_edit(A, &watching(A, 3).tap(|x| x.score = 70), 101)
        .unwrap();
    let mut server = watching(A, 2);
    server.score = 70;
    server.remote_id = Some(seiton_core::EntryId(99));
    let out = s
        .queue_complete_with_entry(id, &sent.patch, Some(&server))
        .unwrap();
    assert!(!out.removed);
    assert_eq!(out.remaining, DirtyFields::PROGRESS);
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(
        q.patch,
        EntryPatch {
            progress: Some(3),
            ..Default::default()
        }
    );
    assert!(!q.in_flight);
    assert_eq!(q.attempts, 0);
    // Local keeps the newer progress.
    assert_eq!(s.get_entry(A).unwrap().unwrap().progress, 3);
    // Second round completes cleanly.
    let sent2 = s.queue_mark_in_flight(id).unwrap();
    assert!(s.queue_complete(id, &sent2.patch).unwrap().removed);
    assert_eq!(s.queue_len().unwrap(), 0);
}

#[test]
fn complete_add_adopts_remote_id_and_second_edit_becomes_update() {
    let s = store();
    s.apply_edit(A, &watching(A, 1), 100).unwrap();
    let id = s.queue_item(A).unwrap().unwrap().id;
    let sent = s.queue_mark_in_flight(id).unwrap();
    s.apply_edit(A, &watching(A, 2), 101).unwrap();
    let mut server = watching(A, 1);
    server.remote_id = Some(seiton_core::EntryId(5));
    s.queue_complete_with_entry(id, &sent.patch, Some(&server))
        .unwrap();
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(q.action, QueueAction::Update);
    let e = s.get_entry(A).unwrap().unwrap();
    assert_eq!(e.remote_id, Some(seiton_core::EntryId(5)));
    assert_eq!(e.progress, 2);
}

#[test]
fn fail_records_error_and_retry() {
    let s = synced(1);
    s.apply_edit(A, &watching(A, 2), 100).unwrap();
    let id = s.queue_item(A).unwrap().unwrap().id;
    s.queue_mark_in_flight(id).unwrap();
    s.queue_fail(id, "boom", 100 + RETRY_SECS).unwrap();
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(
        (q.attempts, q.last_error.as_deref(), q.in_flight),
        (1, Some("boom"), false)
    );
    assert!(s.queue_next_due(200).unwrap().is_none());
    assert!(s.queue_next_due(400).unwrap().is_some());
    assert!(s.queue_fail(9999, "x", 0).is_err());
}

#[test]
fn postpone_waits_without_recording_a_failure() {
    let s = synced(1);
    s.apply_edit(A, &watching(A, 2), 100).unwrap();
    let id = s.queue_item(A).unwrap().unwrap().id;
    s.queue_mark_in_flight(id).unwrap();
    s.queue_fail(id, "boom", 100).unwrap();
    s.queue_mark_in_flight(id).unwrap();
    s.queue_postpone(id, 300).unwrap();
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(
        (q.attempts, q.last_error.as_deref(), q.in_flight),
        (1, None, false)
    );
    assert!(s.queue_next_due(200).unwrap().is_none());
    assert!(s.queue_next_due(300).unwrap().is_some());
    assert!(s.queue_postpone(9999, 0).is_err());
}

#[test]
fn queue_orders_oldest_first_and_clear_is_explicit() {
    let s = store();
    for (i, id) in [3u32, 1, 2].into_iter().enumerate() {
        s.apply_edit(AnimeId(id), &watching(AnimeId(id), 1), 100 + i as i64)
            .unwrap();
    }
    let ids: Vec<u32> = s
        .queue_list()
        .unwrap()
        .iter()
        .map(|q| q.anime_id.0)
        .collect();
    assert_eq!(ids, [3, 1, 2]);
    assert_eq!(
        s.queue_next_due(1000).unwrap().unwrap().anime_id,
        AnimeId(3)
    );
    // Cache clearing never touches the queue.
    s.clear_caches().unwrap();
    assert_eq!(s.queue_len().unwrap(), 3);
    assert_eq!(s.queue_clear().unwrap(), 3);
    assert_eq!(s.queue_len().unwrap(), 0);
}

#[test]
fn in_flight_reset_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sqlite");
    {
        let s = Store::open(&path).unwrap();
        s.apply_edit(A, &watching(A, 1), 100).unwrap();
        s.queue_mark_in_flight(s.queue_item(A).unwrap().unwrap().id)
            .unwrap();
    }
    let s = Store::open(&path).unwrap();
    assert!(!s.queue_item(A).unwrap().unwrap().in_flight);
    assert!(s.queue_next_due(1000).unwrap().is_some());
}

#[test]
fn server_merge_keeps_queued_and_prunes_missing() {
    let s = store();
    let mk = |id: u32, p: u32| {
        let mut e = watching(AnimeId(id), p);
        e.remote_id = Some(seiton_core::EntryId(id as u64));
        e
    };
    s.replace_list_from_server(&[mk(1, 1), mk(2, 1), mk(3, 1), mk(4, 1)])
        .unwrap();
    // 2 has a pending local edit, 3 is queued for deletion, 4 gets pruned.
    s.apply_edit(AnimeId(2), &watching(AnimeId(2), 9), 100)
        .unwrap();
    let mut del = watching(AnimeId(3), 1);
    del.pending_delete = true;
    s.apply_edit(AnimeId(3), &del, 100).unwrap();
    let stats = s
        .replace_list_from_server(&[mk(1, 5), mk(2, 5), mk(5, 2)])
        .unwrap();
    assert_eq!(
        stats,
        ServerMergeStats {
            upserted: 2,
            kept_local: 1,
            pruned: 1,
            reverted: 0,
        }
    );
    let p = |id: u32| s.get_entry(AnimeId(id)).unwrap().map(|e| e.progress);
    assert_eq!(p(1), Some(5));
    assert_eq!(p(2), Some(9)); // local kept
    assert!(s.get_entry(AnimeId(3)).unwrap().unwrap().pending_delete); // queued: not pruned
    assert_eq!(p(4), None);
    assert_eq!(p(5), Some(2));
}

#[test]
fn invalidate_skips_queued() {
    let s = synced(1);
    s.upsert_anime(&Anime::new(A), 10).unwrap();
    s.apply_edit(A, &watching(A, 2), 100).unwrap();
    assert!(!s.invalidate_anime(A).unwrap());
    assert!(s.get_anime(A).unwrap().is_some());
    s.queue_clear().unwrap();
    assert!(s.invalidate_anime(A).unwrap());
    assert!(s.get_anime(A).unwrap().is_none());
}

#[test]
fn anime_roundtrip_and_ttl() {
    let s = store();
    let mut fin = Anime::new(AnimeId(10));
    fin.status = Some(seiton_core::AiringStatus::Finished);
    fin.titles.romaji = "Finished".into();
    let mut air = Anime::new(AnimeId(11));
    air.status = Some(seiton_core::AiringStatus::Releasing);
    s.upsert_animes(&[fin.clone(), air], 1000).unwrap();
    let got = s.get_anime(AnimeId(10)).unwrap().unwrap();
    assert_eq!(got.titles.romaji, "Finished");
    assert_eq!(got.fetched_at, 1000);
    let ttls = CacheTtls::default();
    assert!(s.stale_anime_ids(1000 + 3599, &ttls).unwrap().is_empty());
    assert_eq!(
        s.stale_anime_ids(1000 + 3600, &ttls).unwrap(),
        [AnimeId(11)]
    );
    let week = 7 * 24 * 3600;
    assert_eq!(s.stale_anime_ids(1000 + week, &ttls).unwrap().len(), 2);
    assert!(is_stale(0, 10, 5));
    assert!(!is_stale(100, 10, 109));
    assert!(is_stale(100, 10, 110));
    assert_eq!(
        s.get_animes(&[AnimeId(11), AnimeId(99), AnimeId(10)])
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn get_animes_keeps_the_order_asked_for() {
    let s = store();
    // More than SQLite allows as separate query variables (32766).
    let all: Vec<Anime> = (1..=40_000).map(|id| Anime::new(AnimeId(id))).collect();
    s.upsert_animes(&all[..3], 7).unwrap();
    let ids = |ids: &[AnimeId]| -> Vec<u32> {
        let found = s.get_animes(ids).unwrap();
        assert!(found.iter().all(|a| a.fetched_at == 7));
        found.iter().map(|a| a.id.0).collect()
    };
    let many: Vec<AnimeId> = all.iter().rev().map(|a| a.id).collect();
    assert_eq!(ids(&many), [3, 2, 1]);
    assert_eq!(ids(&[AnimeId(2), AnimeId(1), AnimeId(2)]), [2, 1]);
    assert!(ids(&[]).is_empty());
}

#[test]
fn card_media_never_overwrite_cached_metadata() {
    // #242: the "show all" schedule stores card-sized media; a full row must survive it.
    let s = store();
    let mut full = Anime::new(AnimeId(20));
    full.titles.romaji = "Full".into();
    full.description = "Synopsis".into();
    s.upsert_anime(&full, 1000).unwrap();
    let mut card = Anime::new(AnimeId(20));
    card.titles.romaji = "Card".into();
    let mut new = Anime::new(AnimeId(21));
    new.titles.romaji = "New".into();
    s.insert_missing_animes(&[card, new]).unwrap();
    let got = s.get_anime(AnimeId(20)).unwrap().unwrap();
    assert_eq!(got.description, "Synopsis");
    assert_eq!(got.titles.romaji, "Full");
    assert_eq!(got.fetched_at, 1000, "not re-stamped by a partial block");
    let got = s.get_anime(AnimeId(21)).unwrap().unwrap();
    assert_eq!(got.titles.romaji, "New");
    assert_eq!(got.fetched_at, 0, "card-only rows read as never fetched");
}

#[test]
fn anime_user_settings() {
    let s = store();
    let u = AnimeUserSettings {
        display_title: "T".into(),
        synonyms: vec!["a".into(), "b".into()],
        folder: "/x".into(),
    };
    s.set_anime_user(A, &u).unwrap();
    assert_eq!(s.get_anime_user(A).unwrap(), Some(u));
    s.set_anime_user(A, &AnimeUserSettings::default()).unwrap();
    assert_eq!(s.get_anime_user(A).unwrap(), None);
}

#[test]
fn caches_and_clear_per_kind() {
    let s = store();
    s.search_cache_put("naruto", &[AnimeId(2), AnimeId(1)], 50)
        .unwrap();
    assert_eq!(
        s.search_cache_get("naruto").unwrap().unwrap().ids,
        [AnimeId(2), AnimeId(1)]
    );
    s.airing_refresh(
        &[
            AiringRow {
                anime_id: A,
                episode: 3,
                airing_at: 200,
            },
            AiringRow {
                anime_id: AnimeId(2),
                episode: 1,
                airing_at: 100,
            },
        ],
        &[A, AnimeId(2)],
        0,
        60,
    )
    .unwrap();
    assert_eq!(s.airing_between(0, 150).unwrap().len(), 1);
    assert_eq!(s.airing_fetched_at().unwrap(), Some(60));
    s.mapping_put(A, &serde_json::json!({"a": 1}), 70).unwrap();
    assert_eq!(s.mapping_get(A).unwrap().unwrap().data["a"], 1);
    s.image_put(&ImageMeta {
        url: "u".into(),
        path: "/p".into(),
        bytes: 123,
        etag: Some("e".into()),
        fetched_at: 5,
        ..Default::default()
    })
    .unwrap();
    s.image_mark_failed("u", 9).unwrap();
    let m = s.image_get("u").unwrap().unwrap();
    assert_eq!(
        (m.bytes, m.failed_at, m.etag.as_deref()),
        (123, Some(9), Some("e"))
    );
    s.upsert_anime(&Anime::new(A), 1).unwrap();
    s.apply_edit(A, &watching(A, 1), 1).unwrap();

    // The images, the search and the two airing rows; not the metadata the list needs.
    let mapping = r#"{"a":1}"#.len() as u64;
    let search = s.cache_bytes().unwrap() - 123 - 2 * 24 - mapping;
    assert!((1..100).contains(&search), "{search}");

    assert_eq!(
        s.clear_cache(CacheKind::Images).unwrap(),
        [std::path::PathBuf::from("/p")]
    );
    assert!(s.image_get("u").unwrap().is_none());
    s.clear_cache(CacheKind::Search).unwrap();
    s.clear_cache(CacheKind::Schedule).unwrap();
    s.clear_cache(CacheKind::Mapping).unwrap();
    assert!(s.search_cache_get("naruto").unwrap().is_none());
    assert!(s.mapping_get(A).unwrap().is_none());
    assert_eq!(s.airing_fetched_at().unwrap(), None);
    // Queued anime metadata survives a metadata clear; entries and queue untouched.
    s.clear_cache(CacheKind::Metadata).unwrap();
    assert!(s.get_anime(A).unwrap().is_some());
    assert_eq!(s.cache_bytes().unwrap(), 0);
    assert_eq!(s.history_list(5).unwrap().len(), 1);
    assert_eq!(s.queue_len().unwrap(), 1);
    assert!(s.get_entry(A).unwrap().is_some());
}

/// #435: a refresh replaces the days it fetched and what is ahead. Older days stay, and loading
/// them does not make the schedule look refreshed.
#[test]
fn a_schedule_refresh_keeps_older_days() {
    const B: AnimeId = AnimeId(2);
    let s = store();
    let row = |anime_id, episode, airing_at| AiringRow {
        anime_id,
        episode,
        airing_at,
    };
    let cached = |s: &Store| -> Vec<(u32, u32)> {
        let rows = s.airing_between(i64::MIN, i64::MAX).unwrap();
        rows.iter().map(|r| (r.anime_id.0, r.episode)).collect()
    };
    let rows = [
        row(B, 1, 900),
        row(A, 2, 950),
        row(A, 3, 1500),
        row(B, 2, 1600),
    ];
    s.airing_refresh(&rows, &[A, B], 800, 1000).unwrap();
    s.airing_add_past(&[row(A, 1, 100)], &[A], 0, 0, 500)
        .unwrap();
    assert_eq!(s.airing_fetched_at().unwrap(), Some(1000));
    assert_eq!(cached(&s), [(1, 1), (2, 1), (1, 2), (1, 3), (2, 2)]);

    // B was finished: not asked for again. What it had ahead goes, what aired stays. A's
    // episode moved.
    let rows = [row(A, 2, 1100), row(A, 3, 1800)];
    s.airing_refresh(&rows, &[A], 900, 1050).unwrap();
    assert_eq!(cached(&s), [(1, 1), (2, 1), (1, 2), (1, 3)]);

    // What was asked of the past: one more anime, later, does not make the rest newer.
    s.airing_add_past(&[], &[B], 0, 0, 700).unwrap();
    let past = &s.airing_past().unwrap()[&0];
    assert_eq!((past.until, past.ids.len()), (500, 2));
    s.airing_add_past(&[], &[A, B], 0, 0, 800).unwrap();
    assert_eq!(s.airing_past().unwrap()[&0].until, 800);
    s.clear_cache(CacheKind::Schedule).unwrap();
    assert!(s.airing_past().unwrap().is_empty() && cached(&s).is_empty());
}

/// Clear cache drops only anime that neither the list, the history nor a queued edit names:
/// offline their titles could not be fetched again.
#[test]
fn clearing_the_caches_keeps_anime_in_use() {
    let s = store();
    let (listed, removed, unused, on_disk) = (AnimeId(1), AnimeId(2), AnimeId(3), AnimeId(4));
    for id in [listed, removed, unused, on_disk] {
        s.upsert_anime(&Anime::new(id), 1).unwrap();
    }
    for id in [listed, removed] {
        s.apply_edit(id, &watching(id, 1), 1).unwrap();
    }
    s.queue_clear().unwrap();
    s.write(|tx| Ok(tx.execute("DELETE FROM list_entry WHERE anime_id = 2", [])?))
        .unwrap();
    let history = s.history_list(5).unwrap();
    assert!(history.iter().any(|h| h.anime_id == removed));
    // An unrecognized file has no anime; it must not keep every other one.
    for (path, media_id) in [("/a/1.mkv", Some(on_disk)), ("/a/unknown.mkv", None)] {
        s.local_file_put(&LocalFileRow {
            path: path.into(),
            media_id,
            ..Default::default()
        })
        .unwrap();
    }

    assert!(s.cache_bytes().unwrap() > 0);
    s.clear_caches().unwrap();
    assert_eq!(s.cache_bytes().unwrap(), 0);
    assert!(s.get_anime(listed).unwrap().is_some());
    assert!(s.get_anime(removed).unwrap().is_some());
    assert!(s.get_anime(on_disk).unwrap().is_some());
    assert!(s.get_anime(unused).unwrap().is_none());
    assert_eq!(s.history_list(5).unwrap(), history);
}

#[test]
fn local_files() {
    let s = store();
    let f = LocalFileRow {
        path: "/a/b.mkv".into(),
        parsed: serde_json::json!({"title": "b"}),
        kind: "main".into(),
        mtime: 5,
        size: 10,
        ..Default::default()
    };
    s.local_file_put(&f).unwrap();
    assert_eq!(s.local_file_get("/a/b.mkv").unwrap().unwrap(), f);
    assert!(
        s.local_file_set_match("/a/b.mkv", Some(A), Some(3))
            .unwrap()
    );
    let g = s.local_file_get("/a/b.mkv").unwrap().unwrap();
    assert!(g.locked);
    assert_eq!(g.media_id, Some(A));
    assert_eq!(s.local_files_for_media(A).unwrap().len(), 1);
    // #241: a file read as an opening that the user calls episode 2 is a main episode; an
    // unknown path changes nothing, and clearing the match clears the lock and the kind.
    s.local_file_put(&LocalFileRow {
        path: "/a/op.mkv".into(),
        kind: "nc".into(),
        media_id: Some(A),
        ignored: true,
        ..Default::default()
    })
    .unwrap();
    assert!(
        s.local_file_set_match("/a/op.mkv", Some(A), Some(2))
            .unwrap()
    );
    let op = s.local_file_get("/a/op.mkv").unwrap().unwrap();
    assert_eq!(
        (op.kind.as_str(), op.episode, op.locked, op.ignored),
        ("main", Some(2), true, false)
    );
    assert!(
        !s.local_file_set_match("/a/none.mkv", Some(A), Some(1))
            .unwrap()
    );
    // #430: a double episode keeps its first one until the match is changed.
    let first = || {
        s.local_file_get("/a/op.mkv")
            .unwrap()
            .unwrap()
            .first_episode
    };
    s.local_file_set_episodes("/a/op.mkv", Some(A), Some(1), Some(2))
        .unwrap();
    assert_eq!(first(), Some(1));
    s.local_file_action("/a/op.mkv", FileAction::Unmatch)
        .unwrap();
    assert_eq!(first(), None);
    s.local_file_set_match("/a/op.mkv", None, None).unwrap();
    let op = s.local_file_get("/a/op.mkv").unwrap().unwrap();
    assert!(op.media_id.is_none() && op.kind.is_empty() && !op.locked);
    s.local_file_delete("/a/op.mkv").unwrap();
    s.local_file_set_ignored("/a/b.mkv", true).unwrap();
    assert!(s.local_file_get("/a/b.mkv").unwrap().unwrap().ignored);
    s.local_file_delete("/a/b.mkv").unwrap();
    assert!(s.local_files().unwrap().is_empty());
}

#[test]
fn history_ops() {
    let s = store();
    s.apply_edit(A, &watching(A, 1), 100).unwrap();
    s.apply_edit(A, &watching(A, 2), 200).unwrap();
    s.apply_edit(A, &watching(A, 3), 300).unwrap();
    let h = s.history_list(10).unwrap();
    assert_eq!(h[0].episode, Some(3));
    assert_eq!(s.history_recent_anime(5).unwrap(), [A]);
    // A merged run removes all its rows at once; an unknown id deletes nothing.
    assert_eq!(s.history_remove(&[h[0].id, h[1].id, -1]).unwrap(), 2);
    assert_eq!(s.history_list(10).unwrap().len(), h.len() - 2);
    assert_eq!(s.history_remove(&[]).unwrap(), 0);
    assert_eq!(s.history_clear().unwrap(), h.len() - 2);
}

#[test]
fn settings_defaults_and_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sub").join("settings.json");
    // Missing file -> defaults.
    let mut s = Settings::load(&path).unwrap();
    assert_eq!(s, Settings::default());
    assert_eq!(s.recognition.percent_threshold, 85);
    assert!(s.account.sync_enabled);
    s.account.username = "me".into();
    s.library.folders.push("/anime".into());
    s.mpv.extra_args = vec!["--fs".into()];
    s.proxy = ProxySettings {
        kind: ProxyKind::Socks5,
        host: "h".into(),
        port: 1080,
        ..Default::default()
    };
    s.save(&path).unwrap();
    assert!(!path.with_extension("json.tmp").exists());
    assert_eq!(Settings::load(&path).unwrap(), s);
    assert_eq!(s.proxy.url().as_deref(), Some("socks5://h:1080"));
}

/// #249: the proxy password is a secret. It is never written to settings.json, but a file
/// from an older version that has one is still read, so the app can move it to the keyring,
/// and kept until it has moved.
#[test]
fn proxy_password_is_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let s = Settings {
        proxy: ProxySettings {
            kind: ProxyKind::Http,
            host: "h".into(),
            port: 8080,
            username: "me".into(),
            password: "hunter2".into(),
            legacy_password: String::new(),
        },
        ..Default::default()
    };
    assert!(!format!("{s:?}").contains("hunter2"));
    s.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        !text.contains("hunter2") && !text.contains("password"),
        "{text}"
    );
    let loaded = Settings::load(&path).unwrap();
    assert_eq!(loaded.proxy.username, "me");
    assert_eq!(loaded.proxy.password, "");

    // A file from before #249.
    let legacy = text.replace("\"username\"", "\"password\": \"hunter2\", \"username\"");
    assert_ne!(legacy, text);
    std::fs::write(&path, legacy).unwrap();
    let mut loaded = Settings::load(&path).unwrap();
    assert_eq!(loaded.proxy.legacy_password, "hunter2");
    assert_eq!(loaded.proxy.password, "");
    // Not moved yet (no keyring): a save keeps it.
    loaded.proxy.password = "hunter2".into();
    loaded.save(&path).unwrap();
    assert_eq!(Settings::load(&path).unwrap(), {
        let mut back = loaded.clone();
        back.proxy.password.clear();
        back
    });
    // Moved: the next save drops it.
    loaded.proxy.legacy_password.clear();
    loaded.save(&path).unwrap();
    assert!(!std::fs::read_to_string(&path).unwrap().contains("password"));

    // Files before #249 always had the field, mostly empty: nothing to move.
    let empty = text.replace("\"username\"", "\"password\": \"\", \"username\"");
    std::fs::write(&path, empty).unwrap();
    let p = Settings::load(&path).unwrap().proxy;
    assert_eq!((p.password.as_str(), p.legacy_password.as_str()), ("", ""));
}

#[test]
fn settings_fill_missing_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{"recognition":{"percent_threshold":60},"account":{"username":"x"},"unknown":1}"#,
    )
    .unwrap();
    let s = Settings::load(&path).unwrap();
    assert_eq!(s.recognition.percent_threshold, 60);
    assert!(s.recognition.detection_enabled);
    assert_eq!(s.account.username, "x");
    assert!(s.account.sync_enabled);
    assert_eq!(s.mpv.ipc_name, "seiton-mpv");
    // Corrupt file is an error, not silent defaults.
    std::fs::write(&path, "{nope").unwrap();
    assert!(Settings::load(&path).is_err());
}

#[test]
fn removed_list_settings_are_ignored_in_old_files() {
    // The removed click actions (#104) and external links are ignored in old files.
    let parsed: Settings = serde_json::from_str(
        r#"{"list":{"double_click":"open_folder","middle_click":"nothing","external_links":"Foo|https://foo.test"}}"#,
    )
    .unwrap();
    assert_eq!(
        parsed,
        Settings {
            version: 0,
            ..Default::default()
        }
    );
}

/// The settings the Settings clean-up removed: an old file keeps loading, keeps its other values
/// and loses the keys at the next save.
#[test]
fn removed_settings_are_ignored_in_old_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
            "version": 2,
            "cache": {"metadata_airing_secs": 60, "images_secs": 60},
            "library": {
                "folders": ["/anime"], "scan_at_startup": false, "rescan_minutes": 0,
                "highlight_available": false, "float_available": true,
                "progress_available": false, "progress_aired": false, "watch_folders": false
            },
            "recognition": {
                "poll_interval_secs": 60, "show_on_recognized": true,
                "show_on_not_recognized": true, "notify_format": "%file%",
                "notify_recognized": true
            },
            "mpv": {"ipc_name": "mine"}
        }"#,
    )
    .unwrap();
    let s = Settings::load(&path).unwrap();
    let mut expected = Settings::default();
    expected.library.folders = vec!["/anime".into()];
    expected.library.watch_folders = false;
    expected.recognition.notify_recognized = true;
    expected.mpv.ipc_name = "mine".into();
    assert_eq!(s, expected);
    s.save(&path).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    for key in [
        "cache",
        "rescan_minutes",
        "float_available",
        "notify_format",
    ] {
        assert!(!saved.contains(key), "{key}");
    }
}

/// Browse took over from the Search and Seasons pages: an old file keeps loading, Browse starts
/// with its own defaults, and the old keys go at the next save.
#[test]
fn search_and_seasons_become_browse_in_old_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    std::fs::write(
        &path,
        r#"{
            "last_page": "seasons",
            "seasons": {
                "season": "FALL 2024", "group_by": "type", "sort_by": "score", "view": "details",
                "query": {"year": 2024, "season": "FALL", "genres": ["Drama"]},
                "columns": [{"id": "score", "width": 80, "visible": true}]
            },
            "search": {"view_mode": "table", "year": 2024, "season": "FALL", "tags": ["Isekai"]},
            "recent_searches": ["frieren"],
            "card_sizes": {"list": 0, "search": 1, "seasons": 2}
        }"#,
    )
    .unwrap();
    let s = Session::load(&path).unwrap();
    assert_eq!(s.browse, BrowseViewState::default());
    assert_eq!(
        s.card_sizes,
        [("browse".into(), 2), ("list".into(), 0)].into()
    );
    s.save(&path).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    for key in [
        "\"search\":",
        "\"seasons\":",
        "recent_searches",
        "2024",
        "Drama",
        "Isekai",
    ] {
        assert!(!saved.contains(key), "{key}");
    }
}

#[test]
fn session_roundtrip_and_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let dirs = DataDirs::resolve(Some(dir.path())).unwrap();
    dirs.ensure().unwrap();
    let mut s = Session::load(&dirs.session_path()).unwrap();
    s.list.sort_column = "score".into();
    s.list.view_mode = ViewMode::Cards;
    s.browse.group_by.clear();
    s.save(&dirs.session_path()).unwrap();
    let loaded = Session::load(&dirs.session_path()).unwrap();
    assert_eq!(loaded.list.view_mode, ViewMode::Cards);
    assert_eq!(loaded, s);
    assert_eq!(dirs.db_path().parent().unwrap(), dir.path());
    assert!(DataDirs::portable_override(dir.path()).is_none());
    std::fs::write(dir.path().join("portable"), "").unwrap();
    assert_eq!(
        DataDirs::portable_override(dir.path()),
        Some(dir.path().join("data"))
    );
    assert!(DataDirs::resolve(None).is_ok() || std::env::var_os("HOME").is_none());
}

#[test]
fn migration_2_keeps_local_files() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    migrations::run(&mut conn, &migrations::MIGRATIONS[..1]).unwrap();
    conn.execute(
        "INSERT INTO local_file(path, media_id, episode, kind) VALUES ('/a.mkv', 1, 2, 'main')",
        [],
    )
    .unwrap();
    assert_eq!(
        migrations::run(&mut conn, &migrations::MIGRATIONS[..2]).unwrap(),
        2
    );
    let (root, shelved): (String, i64) = conn
        .query_row("SELECT root, shelved FROM local_file", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((root.as_str(), shelved), ("", 0));
    conn.execute("INSERT INTO local_dir(path, media_id) VALUES ('/x', 3)", [])
        .unwrap();
}

#[test]
fn local_file_scan_apply_and_actions() {
    let s = store();
    let row = |p: &str, root: &str| LocalFileRow {
        path: p.into(),
        media_id: Some(A),
        episode: Some(1),
        kind: "main".into(),
        mtime: 7,
        size: 9,
        root: root.into(),
        ..Default::default()
    };
    s.local_files_apply(&[row("/r/a.mkv", "/r"), row("/r/b.mkv", "/r")], &[])
        .unwrap();
    s.local_files_apply(
        &[LocalFileRow {
            shelved: true,
            ..row("/q/c.mkv", "/q")
        }],
        &["/r/b.mkv".into()],
    )
    .unwrap();
    let all = s.local_files().unwrap();
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|f| f.shelved && f.root == "/q"));

    assert!(s.local_file_action("/r/a.mkv", FileAction::Lock).unwrap());
    assert!(s.local_file_get("/r/a.mkv").unwrap().unwrap().locked);
    assert!(s.local_file_action("/r/a.mkv", FileAction::Ignore).unwrap());
    let f = s.local_file_get("/r/a.mkv").unwrap().unwrap();
    assert!(f.ignored && !f.locked && f.media_id.is_none());
    // Unmatched files cannot be locked.
    assert!(!s.local_file_action("/r/a.mkv", FileAction::Lock).unwrap());
    assert!(
        s.local_file_action("/r/a.mkv", FileAction::Unignore)
            .unwrap()
    );
    let f = s.local_file_get("/r/a.mkv").unwrap().unwrap();
    assert!(!f.ignored && f.mtime == 0);
    s.local_file_set_match("/r/a.mkv", Some(A), Some(4))
        .unwrap();
    s.local_file_action("/r/a.mkv", FileAction::Unmatch)
        .unwrap();
    let f = s.local_file_get("/r/a.mkv").unwrap().unwrap();
    assert!(f.media_id.is_none() && !f.locked);

    assert!(s.local_file_rename("/r/a.mkv", "/r/z.mkv").unwrap());
    assert!(s.local_file_get("/r/a.mkv").unwrap().is_none());
    assert_eq!(s.local_file_get("/r/z.mkv").unwrap().unwrap().root, "/r");

    s.local_dirs_replace(
        &["/r".into()],
        &[LocalDirRow {
            path: "/r/Show".into(),
            media_id: A,
            root: "/r".into(),
        }],
    )
    .unwrap();
    assert_eq!(s.local_dirs().unwrap().len(), 1);
    assert_eq!(s.local_file_roots().unwrap(), ["/q", "/r"]);
    assert_eq!(s.local_files_retain_roots(&["/q".into()]).unwrap(), 1);
    assert!(s.local_dirs().unwrap().is_empty());
    assert_eq!(s.local_files().unwrap().len(), 1);
}

/// #241: a scan writes back the rows it read when it started; what the user did to a file in
/// the meantime wins.
#[test]
fn scans_keep_file_actions_made_while_they_ran() {
    let s = store();
    let path = "/r/a.mkv";
    let unmatched = LocalFileRow {
        path: path.into(),
        mtime: 5,
        size: 10,
        root: "/r".into(),
        ..Default::default()
    };
    s.local_file_put(&unmatched).unwrap();
    let get = || s.local_file_get(path).unwrap().unwrap();
    let scan = |row: &LocalFileRow| {
        let row = LocalFileRow {
            mtime: 9,
            ..row.clone()
        };
        s.local_files_apply(&[row], &[]).unwrap();
    };

    // Matched by hand during a scan that read the file as unmatched.
    s.local_file_set_match(path, Some(A), Some(3)).unwrap();
    scan(&unmatched);
    let matched = get();
    assert_eq!(
        (matched.media_id, matched.episode, matched.locked),
        (Some(A), Some(3), true)
    );
    // The facts from the disk are still taken over.
    assert_eq!(matched.mtime, 9);

    // Matched again: the scan still holds the first match.
    s.local_file_set_match(path, Some(A), Some(4)).unwrap();
    scan(&matched);
    assert_eq!(get().episode, Some(4));

    // Unmatched: the scan does not bring the locked match back.
    let locked = get();
    s.local_file_action(path, FileAction::Unmatch).unwrap();
    scan(&locked);
    assert!(get().media_id.is_none() && !get().locked);

    // Ignored.
    s.local_file_action(path, FileAction::Ignore).unwrap();
    scan(&LocalFileRow {
        media_id: Some(A),
        episode: Some(1),
        kind: "main".into(),
        ..unmatched.clone()
    });
    assert!(get().ignored && get().media_id.is_none());
    s.local_file_action(path, FileAction::Unignore).unwrap();

    // A plain row is replaced as before.
    scan(&LocalFileRow {
        media_id: Some(A),
        episode: Some(1),
        kind: "main".into(),
        ..unmatched
    });
    assert_eq!((get().media_id, get().episode), (Some(A), Some(1)));
}

/// #241: renaming a folder keeps the matches of the files in it.
#[test]
fn folder_renames_move_the_rows_inside() {
    let s = store();
    for p in [
        "/r/Show/01.mkv",
        "/r/Show/Extra/02.mkv",
        "/r/Show 2/01.mkv",
        "E:\\r\\Show\\01.mkv",
    ] {
        s.local_file_put(&LocalFileRow {
            path: p.into(),
            ..Default::default()
        })
        .unwrap();
        s.local_file_set_match(p, Some(A), Some(1)).unwrap();
    }
    assert!(s.local_file_rename("/r/Show", "/r/Été").unwrap());
    assert!(s.local_file_rename("E:\\r\\Show", "E:\\r\\New").unwrap());
    assert!(!s.local_file_rename("/r/None", "/r/New").unwrap());
    let rows = s.local_files().unwrap();
    let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/r/Show 2/01.mkv",
            "/r/Été/01.mkv",
            "/r/Été/Extra/02.mkv",
            "E:\\r\\New\\01.mkv",
        ]
    );
    assert!(rows.iter().all(|r| r.locked && r.media_id == Some(A)));
}

#[test]
fn library_settings_defaults() {
    let l: LibrarySettings = serde_json::from_str(r#"{"folders":["E:/Anime"]}"#).unwrap();
    assert!(l.watch_folders);
    assert_eq!(l.min_file_size(), 10 * 1024 * 1024);
    let r: RecognitionSettings = serde_json::from_str("{}").unwrap();
    assert!(r.notify_not_recognized && !r.notify_recognized);
}

trait Tap: Sized {
    fn tap(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}
impl Tap for ListEntry {}

// ---- HIST-03/04, SYNC-11 ----------------------------------------------------------------

#[test]
fn history_trim_keeps_newest() {
    let s = store();
    for t in 0..5 {
        s.history_insert(A, 100 + t, HistoryKind::Update, &EntryPatch::default())
            .unwrap();
    }
    assert_eq!(s.history_trim(0).unwrap(), 0, "0 keeps everything");
    assert_eq!(s.history_trim(3).unwrap(), 2);
    let times: Vec<i64> = s.history_list(10).unwrap().iter().map(|h| h.time).collect();
    assert_eq!(times, [104, 103, 102]);
}

#[test]
fn queue_merge_applies_locally() {
    let s = synced(1);
    s.apply_edit(A, &watching(A, 2), 10).unwrap();
    let b = AnimeId(2);
    let mut e = watching(b, 3);
    e.remote_id = Some(seiton_core::EntryId(5));
    s.replace_list_from_server(&[s.get_entry(A).unwrap().unwrap(), e.clone()])
        .unwrap();
    e.pending_delete = true;
    s.apply_edit(b, &e, 11).unwrap();
    assert_eq!(s.queue_len().unwrap(), 2);
    assert_eq!(s.queue_merge().unwrap(), Some(2));
    assert_eq!(s.queue_len().unwrap(), 0);
    assert_eq!(s.get_entry(A).unwrap().unwrap().progress, 2, "edit kept");
    assert_eq!(s.get_entry(b).unwrap(), None, "removal carried out");
}

#[test]
fn queue_merge_waits_for_flight_and_retry_now() {
    let s = synced(1);
    s.apply_edit(A, &watching(A, 2), 10).unwrap();
    let item = s.queue_item(A).unwrap().unwrap();
    s.queue_fail(item.id, "boom", 1_000).unwrap();
    assert!(s.queue_next_due(500).unwrap().is_none());
    assert!(s.queue_retry_now(A, 500).unwrap());
    assert!(s.queue_next_due(500).unwrap().is_some());
    s.queue_mark_in_flight(item.id).unwrap();
    assert!(s.queue_in_flight().unwrap());
    assert_eq!(s.queue_merge().unwrap(), None);
    assert_eq!(s.queue_len().unwrap(), 1);
}

#[test]
fn new_settings_have_defaults() {
    let s: Settings = serde_json::from_str("{}").unwrap();
    assert!(s.startup.check_updates && !s.startup.autostart);
    assert!(!s.content.show_adult);
    assert_eq!(s.history.limit, 0);
    assert!(s.notifications.failed_updates && !s.notifications.new_episodes);
}

#[test]
fn queue_remembers_confirmed_progress_for_pending_episodes() {
    let s = synced(3);
    s.apply_edit(A, &watching(A, 4), 100).unwrap();
    s.apply_edit(A, &watching(A, 6), 101).unwrap();
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(q.base_progress, Some(3));
    assert_eq!(q.pending_episodes(), Some(4..=6));

    // Sent 6; episode 7 is watched while the request is in flight.
    let sent = s.queue_mark_in_flight(q.id).unwrap();
    s.apply_edit(A, &watching(A, 7), 102).unwrap();
    s.queue_complete(sent.id, &sent.patch).unwrap();
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(q.pending_episodes(), Some(7..=7));

    // Undoing below the confirmed progress marks the unwatched episodes.
    let fresh = synced(5);
    fresh.apply_edit(A, &watching(A, 3), 100).unwrap();
    let q = fresh.queue_item(A).unwrap().unwrap();
    assert_eq!(q.pending_episodes(), Some(4..=5));

    // A score-only change leaves every episode synced; a new add has nothing on AniList.
    let mut scored = watching(A, 5);
    scored.score = 80;
    let other = synced(5);
    other.apply_edit(A, &scored, 100).unwrap();
    assert_eq!(
        other.queue_item(A).unwrap().unwrap().pending_episodes(),
        None
    );
    let added = store();
    added.apply_edit(A, &watching(A, 2), 100).unwrap();
    assert_eq!(
        added.queue_item(A).unwrap().unwrap().pending_episodes(),
        Some(1..=2)
    );
}

#[test]
fn migration_3_keeps_queued_rows() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    migrations::run(&mut conn, &migrations::MIGRATIONS[..2]).unwrap();
    conn.execute(
        "INSERT INTO update_queue(anime_id, action, patch, created_at, updated_at)
         VALUES (1, 'update', '{\"progress\":4}', 1, 1)",
        [],
    )
    .unwrap();
    assert_eq!(
        migrations::run(&mut conn, &migrations::MIGRATIONS[..3]).unwrap(),
        3
    );
    let base: Option<u32> = conn
        .query_row("SELECT base_progress FROM update_queue", [], |r| r.get(0))
        .unwrap();
    assert_eq!(base, None);
}

#[test]
fn migration_4_keeps_queued_rows_retryable() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    migrations::run(&mut conn, &migrations::MIGRATIONS[..3]).unwrap();
    conn.execute(
        "INSERT INTO update_queue(anime_id, action, patch, created_at, updated_at, last_error)
         VALUES (1, 'update', '{\"progress\":4}', 1, 1, 'boom')",
        [],
    )
    .unwrap();
    assert_eq!(
        migrations::run(&mut conn, &migrations::MIGRATIONS[..4]).unwrap(),
        4
    );
    let stuck: i64 = conn
        .query_row("SELECT failed_permanently FROM update_queue", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(stuck, 0);
}

#[test]
fn stuck_item_is_not_due_and_does_not_hold_the_pull() {
    let s = synced(1);
    s.apply_edit(A, &watching(A, 2), 100).unwrap();
    let id = s.queue_item(A).unwrap().unwrap().id;
    s.queue_mark_in_flight(id).unwrap();
    s.queue_fail_permanently(id, "bad score").unwrap();
    let q = s.queue_item(A).unwrap().unwrap();
    assert_eq!(
        (
            q.attempts,
            q.last_error.as_deref(),
            q.in_flight,
            q.failed_permanently
        ),
        (1, Some("bad score"), false, true)
    );
    assert!(
        s.queue_next_due(i64::MAX).unwrap().is_none(),
        "never retried"
    );
    assert_eq!(s.queue_len().unwrap(), 1, "still listed");
    assert_eq!(s.queue_len_unsent().unwrap(), 0);
    assert!(s.queue_fail_permanently(9999, "x").is_err());

    // "Retry now" clears the flag and sends it once more.
    assert!(s.queue_retry_now(A, 500).unwrap());
    let q = s.queue_next_due(500).unwrap().unwrap();
    assert!(!q.failed_permanently);
    assert_eq!(s.queue_len_unsent().unwrap(), 1);

    // So does a new edit.
    s.queue_mark_in_flight(id).unwrap();
    s.queue_fail_permanently(id, "bad score").unwrap();
    s.apply_edit(A, &watching(A, 3), 600).unwrap();
    assert!(!s.queue_item(A).unwrap().unwrap().failed_permanently);
}

#[test]
fn server_merge_reverts_stuck_items() {
    let s = store();
    let mk = |id: u32, p: u32| {
        let mut e = watching(AnimeId(id), p);
        e.remote_id = Some(seiton_core::EntryId(id as u64));
        e
    };
    s.replace_list_from_server(&[mk(1, 1), mk(2, 1), mk(3, 1), mk(4, 1)])
        .unwrap();
    // 1 and 2 were rejected for good (2 since removed from AniList), 3 is a removal AniList
    // rejected, 4 is still waiting to be sent.
    for id in 1..=4 {
        s.apply_edit(AnimeId(id), &watching(AnimeId(id), 9), 100)
            .unwrap();
    }
    let mut del = watching(AnimeId(3), 9);
    del.pending_delete = true;
    s.apply_edit(AnimeId(3), &del, 100).unwrap();
    for id in 1..=3 {
        let q = s.queue_item(AnimeId(id)).unwrap().unwrap();
        s.queue_mark_in_flight(q.id).unwrap();
        s.queue_fail_permanently(q.id, "rejected").unwrap();
    }
    let stats = s
        .replace_list_from_server(&[mk(1, 5), mk(3, 5), mk(4, 5)])
        .unwrap();
    assert_eq!(
        stats,
        ServerMergeStats {
            upserted: 2,
            kept_local: 1,
            pruned: 1,
            reverted: 3,
        }
    );
    let p = |id: u32| s.get_entry(AnimeId(id)).unwrap().map(|e| e.progress);
    assert_eq!(p(1), Some(5), "AniList wins");
    assert_eq!(p(2), None, "gone from AniList: gone locally");
    let e3 = s.get_entry(AnimeId(3)).unwrap().unwrap();
    assert_eq!((e3.progress, e3.pending_delete), (5, false));
    assert_eq!(p(4), Some(9), "pending edit kept");
    let queued: Vec<u32> = s
        .queue_list()
        .unwrap()
        .iter()
        .map(|q| q.anime_id.0)
        .collect();
    assert_eq!(queued, [4]);
}

#[test]
fn test_build_tags() {
    assert_eq!(test_build_tag("0.1.30-pr.30").as_deref(), Some("pr-30"));
    assert_eq!(test_build_tag("0.1.32"), None);
    assert_eq!(test_build_tag("0.1.0-pr."), None);
    assert_eq!(test_build_tag("0.1.0-pr.3/../x"), None);
}

#[test]
fn migrating_keeps_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("seiton.sqlite");
    {
        let mut conn = rusqlite::Connection::open(&db).unwrap();
        migrations::run(&mut conn, &migrations::MIGRATIONS[..2]).unwrap();
    }
    Store::open(&db).unwrap();
    let bak = backup_path(&db, 2);
    assert_eq!(bak, dir.path().join("seiton.sqlite.v2.bak"));
    let conn = rusqlite::Connection::open(&bak).unwrap();
    assert_eq!(migrations::current_version(&conn).unwrap(), 2);
    drop(conn); // Windows cannot delete an open file.
    // Already current: no new backup.
    std::fs::remove_file(&bak).unwrap();
    Store::open(&db).unwrap();
    assert!(!bak.exists());
}

#[test]
fn test_build_dir_is_seeded_once() {
    let dir = tempfile::tempdir().unwrap();
    let main = DataDirs::at(dir.path());
    let store = Store::open(main.db_path()).unwrap();
    store.apply_edit(A, &watching(A, 3), 100).unwrap();
    store
        .image_put(&ImageMeta {
            url: "https://img/a.jpg".into(),
            etag: None,
            last_modified: None,
            path: main.images_dir().join("a.jpg").to_string_lossy().into(),
            bytes: 1,
            fetched_at: 0,
            failed_at: None,
        })
        .unwrap();
    std::fs::write(main.settings_path(), "{}").unwrap();
    std::fs::create_dir_all(main.logs_dir()).unwrap();
    std::fs::write(main.logs_dir().join("seiton.log"), "x").unwrap();
    std::fs::create_dir_all(main.root().join("extra")).unwrap();
    std::fs::write(main.root().join("extra").join("a.json"), "{}").unwrap();

    let test = main.test_build("pr-30");
    assert!(test.root().starts_with(main.root()));
    assert!(test.seed_from(&main).unwrap());
    assert!(test.settings_path().is_file());
    assert!(test.root().join("extra").join("a.json").is_file());
    assert!(!test.logs_dir().exists());
    let copy = Store::open(test.db_path()).unwrap();
    assert!(copy.get_entry(A).unwrap().is_some());
    assert!(copy.image_get("https://img/a.jpg").unwrap().is_none());
    assert!(main_has_image(&store));

    // Seeded once: later changes to the main dir are not copied again.
    std::fs::write(main.root().join("later.json"), "{}").unwrap();
    assert!(!test.seed_from(&main).unwrap());
    assert!(!test.root().join("later.json").exists());
    // Test builds are not copied into each other.
    let other = main.test_build("pr-31");
    assert!(other.seed_from(&main).unwrap());
    assert!(!other.root().join("test-builds").exists());
}

fn main_has_image(store: &Store) -> bool {
    store.image_get("https://img/a.jpg").unwrap().is_some()
}

#[test]
fn test_build_skips_a_newer_database() {
    let dir = tempfile::tempdir().unwrap();
    let main = DataDirs::at(dir.path());
    {
        let mut conn = rusqlite::Connection::open(main.db_path()).unwrap();
        migrations::run(&mut conn, migrations::MIGRATIONS).unwrap();
        conn.execute(
            "INSERT INTO schema_version(version, name) VALUES (999, 'future')",
            [],
        )
        .unwrap();
    }
    let test = main.test_build("pr-1");
    assert!(test.seed_from(&main).unwrap());
    assert!(!test.db_path().exists());
    Store::open(test.db_path()).unwrap();
}

#[test]
fn settings_upgrade_moves_old_update_defaults_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    // #36: a file from before version 1 with the old defaults written out (and removed keys).
    std::fs::write(
        &path,
        r#"{"recognition":{"update_delay_secs":120,"percent_threshold":80,"ask_confirmation":true,"wait_for_close":true,"pause_countdown_while_paused":true}}"#,
    )
    .unwrap();
    let s = Settings::load(&path).unwrap();
    assert_eq!(s.recognition.percent_threshold, 85);
    assert_eq!(s.version, SETTINGS_VERSION);

    // Values the user picked survive the upgrade.
    std::fs::write(&path, r#"{"recognition":{"percent_threshold":70}}"#).unwrap();
    let s = Settings::load(&path).unwrap();
    assert_eq!(s.recognition.percent_threshold, 70);

    // Once upgraded, 80 % is a choice and is kept.
    let mut s = Settings::load(&path).unwrap();
    s.recognition.percent_threshold = 80;
    s.save(&path).unwrap();
    let s = Settings::load(&path).unwrap();
    assert_eq!(s.recognition.percent_threshold, 80);
}

/// #372: a file this build cannot read is kept before the defaults replace it.
#[test]
fn unreadable_settings_are_backed_up() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let newer = r#"{"app":{"title_language":"from_a_newer_version"}}"#;
    std::fs::write(&path, newer).unwrap();
    assert!(Settings::load(&path).is_err());

    let first = crate::settings::back_up(&path).unwrap();
    assert_eq!(first, dir.path().join("settings.backup.json"));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), newer);
    assert!(path.is_file());
    // The next start finds the same file, unless something was saved meanwhile.
    assert_eq!(crate::settings::back_up(&path).unwrap(), first);

    // Another broken file does not replace the first backup.
    std::fs::write(&path, "{").unwrap();
    let second = crate::settings::back_up(&path).unwrap();
    assert_eq!(second, dir.path().join("settings.backup-2.json"));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), newer);

    std::fs::remove_file(&path).unwrap();
    assert!(crate::settings::back_up(&path).is_err(), "nothing to keep");
}

#[test]
fn settings_onboarding_shows_on_new_installs_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    // No file yet: a new install.
    let s = Settings::load(&path).unwrap();
    assert!(!s.onboarded);
    // A file from before version 2 (#155) was already set up.
    std::fs::write(&path, r#"{"version":1}"#).unwrap();
    assert!(Settings::load(&path).unwrap().onboarded);
    // A current file keeps its flag.
    let mut s = Settings::default();
    s.save(&path).unwrap();
    assert!(!Settings::load(&path).unwrap().onboarded);
    s.onboarded = true;
    s.save(&path).unwrap();
    assert!(Settings::load(&path).unwrap().onboarded);
}

#[test]
fn episode_positions_round_trip_and_clear() {
    let s = store();
    assert_eq!(s.position_get(A, 3).unwrap(), None);
    let p = EpisodePosition {
        episode: 3,
        position_secs: 760.5,
        duration_secs: 1440.0,
        file_size: 350_000_000,
        updated_at: 10,
    };
    s.position_put(A, &p).unwrap();
    assert_eq!(s.position_get(A, 3).unwrap(), Some(p));
    assert!((p.fraction() - 0.528).abs() < 0.001);
    // Saving again replaces the row.
    let later = EpisodePosition {
        position_secs: 800.0,
        updated_at: 20,
        ..p
    };
    s.position_put(A, &later).unwrap();
    s.position_put(AnimeId(2), &p).unwrap();
    assert_eq!(
        s.positions_all().unwrap(),
        vec![(A, later), (AnimeId(2), p)]
    );
    s.position_delete(A, 3).unwrap();
    assert_eq!(s.positions_all().unwrap(), vec![(AnimeId(2), p)]);
    s.positions_clear().unwrap();
    assert!(s.positions_all().unwrap().is_empty());
}

/// #251: the counter moves with every write to the anime and mapping caches, and with
/// nothing else, so list edits do not make the app re-read all cached metadata.
#[test]
fn metadata_version_counts_cache_writes() {
    let s = Store::open_in_memory().unwrap();
    let other = s.clone();
    let v0 = s.metadata_version();
    let id = AnimeId(1);
    s.upsert_anime(&Anime::new(id), 10).unwrap();
    let v1 = other.metadata_version();
    assert!(v1 > v0, "clones share the counter");

    // A list edit and the per-anime settings leave it alone.
    s.apply_edit(id, &ListEntry::new(id), 11).unwrap();
    s.set_anime_user(
        id,
        &AnimeUserSettings {
            folder: "D:/A".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.metadata_version(), v1);

    s.mapping_put(id, &serde_json::json!({"a": 1}), 12).unwrap();
    let v2 = s.metadata_version();
    assert!(v2 > v1);
    s.clear_cache(CacheKind::Search).unwrap();
    assert_eq!(s.metadata_version(), v2);
    s.clear_cache(CacheKind::Mapping).unwrap();
    let v3 = s.metadata_version();
    assert!(v3 > v2);
    s.invalidate_anime(AnimeId(2)).unwrap();
    assert!(s.metadata_version() > v3);
}

/// #251: the counter moves only once the cache write is over. Moved before it, a reader could
/// take the new value with the old rows and keep those until the next cache write.
#[test]
fn metadata_version_moves_after_the_write() {
    let s = Store::open_in_memory().unwrap();
    let v0 = s.metadata_version();
    let during = s
        .write_metadata(|tx| {
            tx.execute("DELETE FROM mapping", [])?;
            Ok(s.metadata_version())
        })
        .unwrap();
    assert_eq!(during, v0);
    assert!(s.metadata_version() > v0);
}

// ---- #295 shared migration runner -----------------------------------------------------------

#[test]
fn migration_6_scopes_existing_rows_and_isolates_sets() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    // Build a pre-#295 store v5 database (no `scope` column on `schema_version`).
    migrations::run(&mut conn, &migrations::MIGRATIONS[..5]).unwrap();
    let cols_before: Vec<String> = conn
        .prepare("PRAGMA table_info(schema_version)")
        .unwrap()
        .query_map([], |r| r.get(1))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(!cols_before.iter().any(|c| c == "scope"));
    assert_eq!(migrations::current_version(&conn).unwrap(), 5);
    assert_eq!(migrations::current_version_for(&conn, "alpha").unwrap(), 0);

    // Non-store sets are refused until store migration 6 adds the `scope` column.
    let alpha_ms = [
        Migration {
            version: 1,
            name: "a1",
            sql: "CREATE TABLE alpha_t1(x INTEGER);",
        },
        Migration {
            version: 2,
            name: "a2",
            sql: "ALTER TABLE alpha_t1 ADD COLUMN y INTEGER NOT NULL DEFAULT 0;",
        },
    ];
    let alpha = migrations::MigrationSet::new("alpha", &alpha_ms);
    assert!(matches!(
        migrations::run_set(&mut conn, &alpha),
        Err(StoreError::Migration(_))
    ));

    // Apply store migration 6; existing rows become scope = 'store'.
    assert_eq!(
        migrations::run(&mut conn, &migrations::MIGRATIONS[..6]).unwrap(),
        6
    );
    let store_versions: Vec<(String, u32)> = conn
        .prepare("SELECT scope, version FROM schema_version ORDER BY version")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        store_versions,
        (1..=6)
            .map(|v| ("store".to_string(), v))
            .collect::<Vec<_>>()
    );

    // Two independent named sets migrate without colliding with `store` or each other.
    let beta_ms = [
        Migration {
            version: 1,
            name: "b1",
            sql: "CREATE TABLE beta_t1(x INTEGER);",
        },
        Migration {
            version: 2,
            name: "b2",
            sql: "CREATE TABLE beta_t2(x INTEGER);",
        },
        Migration {
            version: 3,
            name: "b3",
            sql: "CREATE TABLE beta_t3(x INTEGER);",
        },
    ];
    let beta = migrations::MigrationSet::new("beta", &beta_ms);
    assert_eq!(migrations::run_set(&mut conn, &alpha).unwrap(), 2);
    assert_eq!(migrations::run_set(&mut conn, &beta).unwrap(), 3);
    assert_eq!(migrations::current_version(&conn).unwrap(), 6);
    assert_eq!(migrations::current_version_for(&conn, "alpha").unwrap(), 2);
    assert_eq!(migrations::current_version_for(&conn, "beta").unwrap(), 3);
    // Re-running is idempotent.
    assert_eq!(migrations::run_set(&mut conn, &alpha).unwrap(), 2);
    assert_eq!(migrations::run_set(&mut conn, &beta).unwrap(), 3);
}

#[test]
fn named_migration_set_validates_and_rolls_back_on_failure() {
    let s = Store::open_in_memory().unwrap();
    let m1 = Migration {
        version: 1,
        name: "one",
        sql: "CREATE TABLE ext_t1(x INTEGER);",
    };
    let bad = Migration {
        version: 2,
        name: "bad",
        sql: "CREATE TABLE ext_t2(x INTEGER); THIS IS NOT SQL;",
    };
    let fixed = Migration {
        version: 2,
        name: "two",
        sql: "CREATE TABLE ext_t2(x INTEGER);",
    };

    // Validation errors: empty scope, version 0, out of order.
    assert!(matches!(
        s.migrate(&migrations::MigrationSet::new("  ", &[m1])),
        Err(StoreError::Migration(_))
    ));
    let v0 = [Migration {
        version: 0,
        name: "zero",
        sql: "SELECT 1;",
    }];
    assert!(matches!(
        s.migrate(&migrations::MigrationSet::new("ext", &v0)),
        Err(StoreError::Migration(_))
    ));
    let dup = [m1, m1];
    assert!(matches!(
        s.migrate(&migrations::MigrationSet::new("ext", &dup)),
        Err(StoreError::Migration(_))
    ));

    // Apply v1, then fail on v2: DDL, schema_version and legacy kv key must all roll back.
    let kv_key = "ext.schema_version";
    let v1_ms = [m1];
    let v1_set = migrations::MigrationSet::new("ext", &v1_ms).with_legacy_kv_key(kv_key);
    assert_eq!(s.migrate(&v1_set).unwrap(), 1);
    assert_eq!(s.schema_version_for("ext").unwrap(), 1);
    assert_eq!(s.kv_get(kv_key).unwrap().as_deref(), Some("1"));

    let bad_ms = [m1, bad];
    let bad_set = migrations::MigrationSet::new("ext", &bad_ms).with_legacy_kv_key(kv_key);
    assert!(matches!(s.migrate(&bad_set), Err(StoreError::Migration(_))));
    assert_eq!(s.schema_version_for("ext").unwrap(), 1);
    assert_eq!(s.kv_get(kv_key).unwrap().as_deref(), Some("1"));
    assert!(
        s.read(|c| Ok(c.prepare("SELECT * FROM ext_t2").is_err()))
            .unwrap()
    );

    // Retrying with fixed v2 succeeds and updates both schema_version and legacy kv key.
    let good_ms = [m1, fixed];
    let good_set = migrations::MigrationSet::new("ext", &good_ms).with_legacy_kv_key(kv_key);
    assert_eq!(s.migrate(&good_set).unwrap(), 2);
    assert_eq!(s.schema_version_for("ext").unwrap(), 2);
    assert_eq!(s.kv_get(kv_key).unwrap().as_deref(), Some("2"));

    // Running an older set (only v1) refuses with NewerSchema.
    assert!(matches!(
        s.migrate(&v1_set),
        Err(StoreError::NewerSchema {
            found: 2,
            supported: 1
        })
    ));
}

#[test]
fn legacy_kv_adoption_runs_once_and_rejects_bad_or_newer_values() {
    let kv_key = "ext.schema_version";
    let ms = [
        Migration {
            version: 1,
            name: "one",
            sql: "CREATE TABLE ext_a(x INTEGER);",
        },
        Migration {
            version: 2,
            name: "two",
            sql: "ALTER TABLE ext_a ADD COLUMN y INTEGER NOT NULL DEFAULT 7;",
        },
    ];
    let set = migrations::MigrationSet::new("ext", &ms).with_legacy_kv_key(kv_key);

    // Corrupt kv value fails safely without writing schema_version.
    let s = Store::open_in_memory().unwrap();
    s.kv_set(kv_key, "not-a-number").unwrap();
    assert!(matches!(s.migrate(&set), Err(StoreError::Migration(_))));
    assert_eq!(s.schema_version_for("ext").unwrap(), 0);

    // Newer kv value fails with NewerSchema without writing schema_version.
    s.kv_set(kv_key, "99").unwrap();
    assert!(matches!(
        s.migrate(&set),
        Err(StoreError::NewerSchema {
            found: 99,
            supported: 2
        })
    ));
    assert_eq!(s.schema_version_for("ext").unwrap(), 0);

    // "0" in kv runs from v1 cleanly.
    s.kv_set(kv_key, "0").unwrap();
    assert_eq!(s.migrate(&set).unwrap(), 2);
    assert_eq!(s.schema_version_for("ext").unwrap(), 2);
    assert_eq!(s.kv_get(kv_key).unwrap().as_deref(), Some("2"));

    // Once adopted/recorded in schema_version, deleting or altering kv does not re-adopt or re-run.
    s.kv_delete(kv_key).unwrap();
    assert_eq!(s.migrate(&set).unwrap(), 2);
    s.kv_set(kv_key, "99").unwrap();
    assert_eq!(s.migrate(&set).unwrap(), 2);
}

#[test]
fn store_migrate_backs_up_file_db_for_named_scope() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("seiton.sqlite");
    let s = Store::open(&db).unwrap();
    let m1 = Migration {
        version: 1,
        name: "one",
        sql: "CREATE TABLE plugin_t(x INTEGER);",
    };
    let m2 = Migration {
        version: 2,
        name: "two",
        sql: "ALTER TABLE plugin_t ADD COLUMN y INTEGER NOT NULL DEFAULT 0;",
    };
    // Fresh scope (0 -> 1): no backup created.
    assert_eq!(
        s.migrate(&migrations::MigrationSet::new("plugin", &[m1]))
            .unwrap(),
        1
    );
    assert!(!backup_path_for(&db, "plugin", 0).exists());
    assert!(!backup_path_for(&db, "plugin", 1).exists());

    // Upgrading an existing scope (1 -> 2): backs up to seiton.sqlite.plugin-v1.bak.
    assert_eq!(
        s.migrate(&migrations::MigrationSet::new("plugin", &[m1, m2]))
            .unwrap(),
        2
    );
    let bak = backup_path_for(&db, "plugin", 1);
    assert_eq!(bak, dir.path().join("seiton.sqlite.plugin-v1.bak"));
    let conn = rusqlite::Connection::open(&bak).unwrap();
    assert_eq!(migrations::current_version_for(&conn, "plugin").unwrap(), 1);
    drop(conn);

    // Already current: no new backup.
    std::fs::remove_file(&bak).unwrap();
    assert_eq!(
        s.migrate(&migrations::MigrationSet::new("plugin", &[m1, m2]))
            .unwrap(),
        2
    );
    assert!(!bak.exists());
}

#[test]
fn test_build_seeds_when_other_scope_has_higher_version_than_store() {
    let dir = tempfile::tempdir().unwrap();
    let main = DataDirs::at(dir.path());
    let s = Store::open(main.db_path()).unwrap();
    let future_plugin = [Migration {
        version: 99,
        name: "many_plugin_migrations",
        sql: "CREATE TABLE plugin_v99(x INTEGER);",
    }];
    s.migrate(&migrations::MigrationSet::new("plugin", &future_plugin))
        .unwrap();

    // Store version is still current, so seeding must not falsely reject the database.
    let test = main.test_build("pr-295");
    assert!(test.seed_from(&main).unwrap());
    assert!(test.db_path().is_file());
    let copy = Store::open(test.db_path()).unwrap();
    assert_eq!(copy.schema_version().unwrap(), migrations::latest_version());
    assert_eq!(copy.schema_version_for("plugin").unwrap(), 99);
}

/// #429: an anime added here before the first login, that is further along on AniList.
#[test]
fn an_add_does_not_undo_what_the_server_has_seen() {
    let entry = |id: u32, status, progress| {
        let mut e = ListEntry::new(AnimeId(id));
        e.status = status;
        e.progress = progress;
        e
    };
    let s = Store::open_in_memory().unwrap();
    use ListStatus::{Completed, Current, Planning, Repeating};
    // Local add, what AniList has, what stays.
    let cases = [
        ((Current, 5), (Completed, 28), (Completed, 28)),
        ((Current, 5), (Repeating, 2), (Repeating, 2)),
        ((Planning, 0), (Current, 3), (Current, 3)),
        ((Current, 5), (Current, 3), (Current, 5)),
        ((Completed, 12), (Current, 3), (Completed, 12)),
        ((Current, 3), (Current, 3), (Current, 3)),
    ];
    let mut server = Vec::new();
    for (id, (local, remote, _)) in (1u32..).zip(cases) {
        s.upsert_anime(&Anime::new(AnimeId(id)), 1).unwrap();
        s.apply_edit(AnimeId(id), &entry(id, local.0, local.1), 1)
            .unwrap();
        let mut e = entry(id, remote.0, remote.1);
        e.remote_id = Some(seiton_core::EntryId(100 + u64::from(id)));
        server.push(e);
    }
    s.replace_list_from_server(&server).unwrap();
    for (id, (_, _, after)) in (1u32..).zip(cases) {
        let e = s.get_entry(AnimeId(id)).unwrap().unwrap();
        assert_eq!((e.status, e.progress), after, "anime {id}");
        assert_eq!(e.remote_id, Some(seiton_core::EntryId(100 + u64::from(id))));
    }
    // What the server won is not sent any more.
    assert_eq!(s.queue_len().unwrap(), 3);

    // An edit of an entry that was synced before is not an add: it stays.
    let mut e = s.get_entry(AnimeId(1)).unwrap().unwrap();
    (e.status, e.progress) = (Current, 4);
    s.apply_edit(AnimeId(1), &e, 1).unwrap();
    s.replace_list_from_server(&server).unwrap();
    assert_eq!(s.get_entry(AnimeId(1)).unwrap().unwrap().progress, 4);
}
