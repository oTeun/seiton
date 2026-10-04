//! What an import changes, decided purely from the Taiga data and the local list, and the
//! writes that carry it out.

use std::collections::{HashMap, HashSet};

use seiton_core::{AnimeId, ListEntry, ListStatus};
use seiton_store::settings::ProxyKind;
use seiton_store::{HistoryKind, Settings, Store};

use crate::TaigaData;
use crate::parse::{TaigaEntry, TaigaQueueItem, TaigaSettings};

/// The decisions of an import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportPlan {
    /// Entries to save (queued for AniList): new ones and ones Taiga changed more recently.
    pub edits: Vec<ListEntry>,
    /// Entries to remove (unsent removals in Taiga's queue).
    pub removals: Vec<AnimeId>,
    /// Taiga and Seiton already agree.
    pub unchanged: usize,
    /// Seiton's entry is newer than Taiga's; left alone.
    pub kept_newer: usize,
}

/// What [`apply`] did, for the summary shown after an import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub user: Option<String>,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub unchanged: usize,
    pub kept_newer: usize,
    pub history: usize,
    pub titles: usize,
    pub anime_settings: usize,
    pub settings: Vec<String>,
    pub warnings: Vec<String>,
}

impl ImportSummary {
    /// One line per non-empty count.
    pub fn lines(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(u) = &self.user {
            v.push(format!("AniList list of {u}"));
        }
        let mut count = |n: usize, what: &str| {
            if n > 0 {
                v.push(format!("{n} {what}"));
            }
        };
        count(self.added, "entries added");
        count(self.updated, "entries updated");
        count(self.removed, "entries removed");
        count(self.unchanged, "entries already up to date");
        count(self.kept_newer, "entries kept (Seiton's are newer)");
        count(self.history, "history items");
        count(self.titles, "cached titles");
        count(self.anime_settings, "anime folders or synonyms");
        if !self.settings.is_empty() {
            v.push(format!("Settings: {}", self.settings.join(", ")));
        }
        v.extend(self.warnings.iter().cloned());
        v
    }
}

fn apply_entry(e: &mut ListEntry, t: &TaigaEntry) {
    e.status = t.status;
    e.progress = t.progress;
    e.score = t.score;
    e.repeat = t.repeat;
    e.started_at = t.started_at;
    e.completed_at = t.completed_at;
    e.notes = t.notes.clone();
    e.private = t.private;
}

fn apply_queue_item(e: &mut ListEntry, q: &TaigaQueueItem) {
    if let Some(s) = q.status {
        e.status = s;
    }
    match q.rewatching {
        Some(true) if e.status == ListStatus::Current => e.status = ListStatus::Repeating,
        Some(false) if e.status == ListStatus::Repeating => e.status = ListStatus::Current,
        _ => {}
    }
    if let Some(n) = q.episode {
        e.progress = n;
    }
    if let Some(s) = q.score {
        e.score = s;
    }
    if let Some(r) = q.repeat {
        e.repeat = r;
    }
    if let Some(n) = &q.notes {
        e.notes = n.clone();
    }
    if let Some(d) = q.started_at {
        e.started_at = d;
    }
    if let Some(d) = q.completed_at {
        e.completed_at = d;
    }
}

/// The fields an import may change, for comparison.
fn same_values(a: &ListEntry, b: &ListEntry) -> bool {
    (
        a.status,
        a.progress,
        a.score,
        a.repeat,
        a.started_at,
        a.completed_at,
        &a.notes,
        a.private,
    ) == (
        b.status,
        b.progress,
        b.score,
        b.repeat,
        b.started_at,
        b.completed_at,
        &b.notes,
        b.private,
    )
}

/// Decide what to import. Taiga's list plus its unsent queue (in time order) gives Taiga's
/// view of each anime and when it last changed. Anime missing locally are added; anime on
/// both sides take Taiga's values only when Taiga changed them after Seiton did.
pub fn plan(data: &TaigaData, local: &HashMap<AnimeId, ListEntry>) -> ImportPlan {
    // Taiga's view: id -> (entry or removal, last change).
    let mut taiga: HashMap<AnimeId, (Option<ListEntry>, i64)> = HashMap::new();
    let mut order: Vec<AnimeId> = Vec::new();
    for t in &data.list {
        let mut e = ListEntry::new(t.anime_id);
        apply_entry(&mut e, t);
        if taiga
            .insert(t.anime_id, (Some(e), t.last_updated))
            .is_none()
        {
            order.push(t.anime_id);
        }
    }
    let mut queue: Vec<&TaigaQueueItem> = data.history.queue.iter().collect();
    queue.sort_by_key(|q| q.time);
    for q in queue {
        let slot = taiga.entry(q.anime_id).or_insert_with(|| {
            order.push(q.anime_id);
            let base = local
                .get(&q.anime_id)
                .filter(|e| !e.pending_delete)
                .cloned();
            (base, 0)
        });
        if q.delete {
            slot.0 = None;
        } else {
            let e = slot.0.get_or_insert_with(|| ListEntry::new(q.anime_id));
            apply_queue_item(e, q);
        }
        slot.1 = slot.1.max(q.time);
    }

    let mut out = ImportPlan::default();
    for id in order {
        let (want, changed_at) = taiga.remove(&id).unwrap_or((None, 0));
        let have = local.get(&id).filter(|e| !e.pending_delete);
        match (want, have) {
            (None, None) => {}
            (None, Some(h)) => {
                if changed_at > h.updated_at {
                    out.removals.push(id);
                } else {
                    out.kept_newer += 1;
                }
            }
            (Some(w), None) => out.edits.push(w),
            (Some(w), Some(h)) => {
                let mut merged = h.clone();
                apply_entry_from(&mut merged, &w);
                if same_values(&merged, h) {
                    out.unchanged += 1;
                } else if changed_at > h.updated_at {
                    out.edits.push(merged);
                } else {
                    out.kept_newer += 1;
                }
            }
        }
    }
    out
}

fn apply_entry_from(e: &mut ListEntry, w: &ListEntry) {
    e.status = w.status;
    e.progress = w.progress;
    e.score = w.score;
    e.repeat = w.repeat;
    e.started_at = w.started_at;
    e.completed_at = w.completed_at;
    e.notes = w.notes.clone();
    e.private = w.private;
}

/// Copy the settings that map onto Seiton's. Returns the names of what changed. Library
/// folders are merged (case-insensitively); a proxy is only taken when none is configured.
pub fn apply_settings(t: &TaigaSettings, s: &mut Settings) -> Vec<String> {
    let mut changed = Vec::new();
    let mut set = |name: &str, changed_now: bool| {
        if changed_now {
            changed.push(name.to_owned());
        }
    };
    fn put<T: PartialEq + Copy>(dst: &mut T, v: Option<T>) -> bool {
        match v {
            Some(v) if *dst != v => {
                *dst = v;
                true
            }
            _ => false,
        }
    }
    let before = s.library.folders.len();
    for f in &t.library_folders {
        let key = f.to_string_lossy().to_lowercase();
        if !s
            .library
            .folders
            .iter()
            .any(|x| x.to_string_lossy().to_lowercase() == key)
        {
            s.library.folders.push(f.clone());
        }
    }
    set("library folders", s.library.folders.len() != before);
    if let Some(u) = &t.anilist_username
        && s.account.username.is_empty()
    {
        s.account.username = u.clone();
        set("AniList username", true);
    }
    set(
        "title language",
        put(&mut s.app.title_language, t.title_language),
    );
    set(
        "close to tray",
        put(&mut s.app.close_to_tray, t.close_to_tray),
    );
    set(
        "minimize to tray",
        put(&mut s.app.minimize_to_tray, t.minimize_to_tray),
    );
    set(
        "start minimized",
        put(&mut s.app.start_minimized, t.start_minimized),
    );
    set("start at login", put(&mut s.startup.autostart, t.autostart));
    set(
        "check for updates",
        put(&mut s.startup.check_updates, t.check_updates),
    );
    set(
        "scan library at startup",
        put(&mut s.library.scan_at_startup, t.scan_library),
    );
    set(
        "automatic sync",
        put(&mut s.account.sync_enabled, t.sync_enabled),
    );
    let r = &mut s.recognition;
    set(
        "recognition",
        put(&mut r.detection_enabled, t.detection_enabled),
    );
    set(
        "detection interval",
        put(
            &mut r.poll_interval_secs,
            t.poll_interval_secs.map(|v| v.clamp(1, 60)),
        ),
    );
    set(
        "update delay",
        put(
            &mut r.update_delay_secs,
            t.update_delay_secs.map(|v| Some(v.min(3600))),
        ),
    );
    set(
        "wait for player to close",
        put(&mut r.wait_for_close, t.wait_for_close),
    );
    set(
        "ask before updating",
        put(&mut r.ask_confirmation, t.ask_confirmation),
    );
    set(
        "library-only updates",
        put(&mut r.ignore_outside_library, t.ignore_outside_library),
    );
    if let Some((kind, host, port, user, pass)) = &t.proxy
        && s.proxy.kind == ProxyKind::None
        && s.proxy.host.is_empty()
    {
        s.proxy.kind = *kind;
        s.proxy.host = host.clone();
        s.proxy.port = *port;
        s.proxy.username = user.clone();
        s.proxy.password = pass.clone();
        set("proxy", true);
    }
    // Deduplicate names (several recognition flags share one label).
    let mut seen = HashSet::new();
    changed.retain(|n| seen.insert(n.clone()));
    changed
}

/// Write a plan and the rest of the Taiga data into the store. `settings` is updated in place
/// (the caller saves it). Returns the anime ids whose metadata is missing locally.
pub fn apply(
    store: &Store,
    data: &TaigaData,
    plan: &ImportPlan,
    settings: &mut Settings,
    now: i64,
) -> crate::Result<(ImportSummary, Vec<AnimeId>)> {
    let mut sum = ImportSummary {
        user: data.user.clone(),
        unchanged: plan.unchanged,
        kept_newer: plan.kept_newer,
        warnings: data.warnings.clone(),
        ..Default::default()
    };

    // Titles first, so imported entries display offline. Never overwrite fresher metadata;
    // fetched_at 0 marks them stale so they refresh when online.
    for a in &data.anime {
        if store.get_anime(a.id)?.is_none() {
            store.upsert_anime(a, 0)?;
            sum.titles += 1;
        }
    }

    for e in &plan.edits {
        let existed = store
            .get_entry(e.anime_id)?
            .is_some_and(|x| !x.pending_delete);
        store.apply_edit(e.anime_id, e, now)?;
        if existed {
            sum.updated += 1;
        } else {
            sum.added += 1;
        }
    }
    for id in &plan.removals {
        if let Some(mut e) = store.get_entry(*id)? {
            e.pending_delete = true;
            store.apply_edit(*id, &e, now)?;
            sum.removed += 1;
        }
    }

    // The watch log, without duplicating an earlier import.
    let existing: HashSet<(AnimeId, i64)> = store
        .history_list(usize::MAX >> 1)?
        .into_iter()
        .map(|h| (h.anime_id, h.time))
        .collect();
    for h in &data.history.items {
        if h.time > 0 && !existing.contains(&(h.anime_id, h.time)) {
            let patch = seiton_core::EntryPatch {
                progress: Some(h.episode),
                ..Default::default()
            };
            store.history_insert(h.anime_id, h.time, HistoryKind::Update, &patch)?;
            sum.history += 1;
        }
    }

    if let Some(t) = &data.settings {
        sum.settings = apply_settings(t, settings);
        // Per-anime ids are the active service's ids: only AniList ids map.
        let anilist = t
            .active_service
            .as_deref()
            .is_none_or(|s| s.eq_ignore_ascii_case("anilist"));
        if anilist {
            let mut users: HashMap<AnimeId, _> = store.all_anime_user()?.into_iter().collect();
            for a in &t.anime {
                let u = users.entry(a.anime_id).or_default();
                let mut changed = false;
                if u.folder.is_empty() && !a.folder.is_empty() {
                    u.folder = a.folder.clone();
                    changed = true;
                }
                for syn in &a.synonyms {
                    if !u.synonyms.iter().any(|s| s.eq_ignore_ascii_case(syn)) {
                        u.synonyms.push(syn.clone());
                        changed = true;
                    }
                }
                if changed {
                    store.set_anime_user(a.anime_id, u)?;
                    sum.anime_settings += 1;
                }
            }
        }
    }

    let mut missing = Vec::new();
    for e in &plan.edits {
        if store.get_anime(e.anime_id)?.is_none() {
            missing.push(e.anime_id);
        }
    }
    Ok((sum, missing))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::TaigaHistory;
    use seiton_core::FuzzyDate;
    use std::path::PathBuf;

    fn entry(id: u32, status: ListStatus, progress: u32, updated: i64) -> TaigaEntry {
        TaigaEntry {
            anime_id: AnimeId(id),
            status,
            progress,
            score: 0,
            repeat: 0,
            started_at: FuzzyDate::EMPTY,
            completed_at: FuzzyDate::EMPTY,
            notes: String::new(),
            private: false,
            last_updated: updated,
        }
    }

    fn local(id: u32, status: ListStatus, progress: u32, updated: i64) -> ListEntry {
        let mut e = ListEntry::new(AnimeId(id));
        e.status = status;
        e.progress = progress;
        e.updated_at = updated;
        e
    }

    #[test]
    fn plan_adds_updates_and_keeps_newer() {
        let data = TaigaData {
            list: vec![
                entry(1, ListStatus::Current, 5, 100), // new
                entry(2, ListStatus::Current, 7, 300), // Taiga newer
                entry(3, ListStatus::Current, 1, 100), // Seiton newer
                entry(4, ListStatus::Current, 2, 100), // same
            ],
            ..Default::default()
        };
        let local: HashMap<_, _> = [
            local(2, ListStatus::Current, 6, 200),
            local(3, ListStatus::Current, 9, 200),
            local(4, ListStatus::Current, 2, 50),
        ]
        .into_iter()
        .map(|e| (e.anime_id, e))
        .collect();
        let p = plan(&data, &local);
        let ids: Vec<(u32, u32)> = p.edits.iter().map(|e| (e.anime_id.0, e.progress)).collect();
        assert_eq!(ids, [(1, 5), (2, 7)]);
        assert_eq!((p.unchanged, p.kept_newer), (1, 1));
        assert!(p.removals.is_empty());
    }

    #[test]
    fn queue_items_replay_on_top() {
        let data = TaigaData {
            list: vec![entry(1, ListStatus::Current, 3, 100)],
            history: TaigaHistory {
                items: vec![],
                queue: vec![
                    TaigaQueueItem {
                        anime_id: AnimeId(1),
                        time: 500,
                        episode: Some(4),
                        ..Default::default()
                    },
                    TaigaQueueItem {
                        anime_id: AnimeId(2),
                        time: 600,
                        delete: true,
                        ..Default::default()
                    },
                    TaigaQueueItem {
                        anime_id: AnimeId(3),
                        time: 50,
                        delete: true,
                        ..Default::default()
                    },
                ],
            },
            ..Default::default()
        };
        let local: HashMap<_, _> = [
            local(1, ListStatus::Current, 3, 400),
            local(2, ListStatus::Completed, 12, 400),
            local(3, ListStatus::Completed, 12, 400),
        ]
        .into_iter()
        .map(|e| (e.anime_id, e))
        .collect();
        let p = plan(&data, &local);
        assert_eq!(p.edits.len(), 1);
        assert_eq!(
            p.edits[0].progress, 4,
            "unsent episode is newer than the list"
        );
        assert_eq!(p.removals, [AnimeId(2)]);
        assert_eq!(
            p.kept_newer, 1,
            "old removal of 3 loses to Seiton's newer entry"
        );
    }

    #[test]
    fn settings_merge_without_clobbering() {
        let mut s = Settings::default();
        s.library.folders = vec![PathBuf::from(r"d:\anime")];
        s.account.username = "me".into();
        let t = TaigaSettings {
            library_folders: vec![PathBuf::from(r"D:\Anime"), PathBuf::from(r"E:\More")],
            anilist_username: Some("other".into()),
            close_to_tray: Some(true),
            check_updates: Some(true), // already the default: not reported
            update_delay_secs: Some(99_999),
            proxy: Some((ProxyKind::Http, "p".into(), 1, String::new(), String::new())),
            ..Default::default()
        };
        let changed = apply_settings(&t, &mut s);
        assert_eq!(s.library.folders.len(), 2);
        assert_eq!(s.account.username, "me");
        assert!(s.app.close_to_tray);
        assert_eq!(s.recognition.update_delay_secs, Some(3600));
        assert_eq!(s.proxy.host, "p");
        assert_eq!(
            changed,
            ["library folders", "close to tray", "update delay", "proxy"]
        );
    }

    #[test]
    fn apply_writes_queue_history_titles_and_synonyms() {
        let store = Store::open_in_memory().unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v1");
        let data = crate::read_dir(&dir, 0).unwrap();
        let p = plan(&data, &HashMap::new());
        // 154587, 153518 (+queue ep 4), 5114 (queue: watching ep 1); 21 removed by the queue.
        assert_eq!(p.edits.len(), 3);
        let mut settings = Settings::default();
        let (sum, missing) = apply(&store, &data, &p, &mut settings, 2_000_000_000).unwrap();
        assert_eq!((sum.added, sum.updated, sum.removed), (3, 0, 0));
        assert_eq!(sum.history, 3);
        assert_eq!(sum.titles, 1);
        assert_eq!(sum.anime_settings, 1);
        assert_eq!(store.queue_len().unwrap(), 3, "queued for AniList");
        assert_eq!(
            store.get_entry(AnimeId(153518)).unwrap().unwrap().progress,
            4
        );
        assert_eq!(missing.len(), 2, "only Frieren has cached titles");
        assert!(settings.app.close_to_tray);
        assert!(!sum.lines().is_empty());

        // Importing again changes nothing and does not duplicate history.
        let local: HashMap<_, _> = store
            .list_entries()
            .unwrap()
            .into_iter()
            .map(|e| (e.anime_id, e))
            .collect();
        let again = plan(&data, &local);
        assert!(again.edits.is_empty());
        let (sum2, _) = apply(&store, &data, &again, &mut settings, 2_000_000_100).unwrap();
        assert_eq!(sum2.history, 0);
        assert!(sum2.settings.is_empty());
    }
}
