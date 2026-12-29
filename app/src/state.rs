//! `AppState`: the UI-facing snapshot every view reads, built from the store and refreshed by
//! sync events. One entity, mutated with `cx.notify()`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use gpui::{Context, SharedString};
use seiton_anilist::Viewer;
use seiton_core::edit::entry_with_episode_watched;
use seiton_core::{
    Anime, AnimeId, AnimeUserSettings, FuzzyDate, ListEntry, ListGroup, ListStatus, ScoreFormat,
    TitleLanguage,
};
use seiton_store::{AiringRow, HistoryRow, QueueItem, Session, Settings};
use seiton_sync::{Activity, AuthState, Connectivity, SyncEvent};

use crate::list_rows;
pub use crate::list_rows::ListSnapshot;
use crate::nav::{NavHistory, Page};
use crate::services::Services;

/// History rows kept in memory: Home counts the last week from them, History shows 300.
pub const HISTORY_ROWS: usize = 500;

/// One list entry with its anime and the display title.
#[derive(Clone, Debug)]
pub struct Row {
    pub entry: ListEntry,
    pub anime: Anime,
    pub title: SharedString,
}

/// Status-bar text of a failed store action (NAV-06).
fn failure_text(action: &str, e: impl std::fmt::Display) -> String {
    format!("Could not {action}: {e}")
}

/// Store reads that fall back to a default (empty list, `None`) when they fail (#127).
pub trait OrLog<T> {
    /// The value, or `T::default()` after logging that `what` could not be read.
    fn or_log(self, what: &str) -> T;
}

impl<T: Default, E: std::fmt::Display> OrLog<T> for Result<T, E> {
    fn or_log(self, what: &str) -> T {
        self.unwrap_or_else(|e| {
            tracing::warn!("could not read {what}: {e}");
            T::default()
        })
    }
}

/// A short-lived message about something that just happened (UX.md 4.2): the result of an
/// edit, with Undo when it can be undone, or an error. Shown as a toast in the bottom-right
/// corner; the status strip keeps only ambient state (connectivity, sync, account).
#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u64,
    pub text: SharedString,
    pub error: bool,
    /// When the toast (re)started its countdown; hovering it holds the countdown.
    pub at: std::time::Instant,
    pub undo: Option<Undo>,
    /// A button that opens a file or folder (the crash log, #191).
    pub action: Option<ToastAction>,
}

/// A toast button.
#[derive(Clone, Debug)]
pub struct ToastAction {
    pub label: SharedString,
    pub kind: ToastActionKind,
}

/// What a toast button does.
#[derive(Clone, Debug)]
pub enum ToastActionKind {
    /// Open the file or folder with the system's default program.
    Open(std::path::PathBuf),
    /// Open the setup helper for this program (#291).
    SetupHelper(crate::setup_helper::Tool),
}

/// What Undo restores: each entry as it was before the edit (`None`: it was not on the list,
/// so Undo removes it again).
#[derive(Clone, Debug)]
pub struct Undo {
    pub kind: UndoKind,
    pub before: Vec<(AnimeId, Option<ListEntry>)>,
}

impl Undo {
    pub(crate) fn touches(&self, id: AnimeId) -> bool {
        self.before.iter().any(|(a, _)| *a == id)
    }
}

/// The title of `id` in the store, if it is there and has one.
fn stored_title(
    store: &seiton_store::Store,
    id: AnimeId,
    lang: TitleLanguage,
    user: Option<&AnimeUserSettings>,
) -> Option<String> {
    let anime = store.get_anime(id).or_log("the anime")?;
    let title = anime.preferred_title(lang, user);
    (!title.is_empty()).then(|| title.to_owned())
}

/// Drop the Undo of every toast that covers `id`: Undo writes back whole entries, so after a
/// newer edit of `id` it would also throw that edit away (#162 review).
fn drop_undo_of(toasts: &mut [Toast], id: AnimeId) {
    for t in toasts {
        if t.undo.as_ref().is_some_and(|u| u.touches(id)) {
            t.undo = None;
        }
    }
}

/// The edit an [`Undo`] belongs to. Repeated episode steps on one anime share one toast, so
/// Undo goes back to before the first step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoKind {
    Episode,
    Status,
    Score,
    Remove,
    Batch,
}

/// A status change with its side effects (MEDIA-10): Completed fills progress and the finish
/// date, Watching the start date.
fn apply_status(e: &mut ListEntry, status: ListStatus, total: Option<u32>, today: FuzzyDate) {
    e.status = status;
    if status == ListStatus::Completed {
        if let Some(t) = total {
            e.progress = t;
        }
        if e.completed_at.is_empty() {
            e.completed_at = today;
        }
    }
    if status == ListStatus::Current && e.started_at.is_empty() {
        e.started_at = today;
    }
}

/// How long a toast takes to fade out once its time is up.
pub const TOAST_EXIT_SECS: f32 = 0.2;
/// How long a toast stays: errors and undoable edits a little longer.
pub const TOAST_SECS: f32 = 5.0;
pub const TOAST_LONG_SECS: f32 = 7.0;
/// At most this many toasts at once; the oldest goes first.
pub const TOASTS_MAX: usize = 3;

impl Toast {
    pub fn lifetime(&self) -> f32 {
        if self.error || self.undo.is_some() || self.action.is_some() {
            TOAST_LONG_SECS
        } else {
            TOAST_SECS
        }
    }

    /// Seconds left before it starts leaving (negative while it fades out).
    pub fn left(&self) -> f32 {
        self.lifetime() - self.at.elapsed().as_secs_f32()
    }
}

/// A poster finished loading, or failed to (#302). Emitted instead of a notify: only the
/// views that draw it need to draw again, not every `AppState` observer (#246).
#[derive(Clone, Copy, Debug)]
pub struct PosterLoaded;

impl gpui::EventEmitter<PosterLoaded> for AppState {}

pub struct AppState {
    nav: NavHistory<Page>,
    pub sidebar_collapsed: bool,
    /// The expanded sidebar's width (G4), within the layout's min and max.
    pub sidebar_width: f32,
    /// Whether the "Anime List" group shows its status children.
    pub list_expanded: bool,
    pub services: Services,
    pub settings: Settings,
    pub session: Session,
    /// Every list entry not pending removal, sorted by title. Replaced by `apply_list`,
    /// patched by `reload_rows`; a change to it or to `user` must end in `rows_changed`, or
    /// `list_changed` when only `user` changes (#246).
    pub rows: Vec<Arc<Row>>,
    /// Index into `rows` by anime id, for [`Self::row`].
    row_index: HashMap<AnimeId, usize>,
    /// The whole list was read at least once; until then there is nothing to patch (#127).
    list_read: bool,
    pub user: HashMap<AnimeId, AnimeUserSettings>,
    /// Entries per group, indexed like [`ListGroup::ALL`].
    pub list_counts: [usize; 5],
    /// Pending AniList updates (History badge).
    pub queue_len: usize,
    /// The update queue and the newest [`HISTORY_ROWS`] history rows, re-read when they
    /// change so pages render from memory (#125).
    pub queue: Arc<Vec<QueueItem>>,
    pub history: Arc<Vec<HistoryRow>>,
    /// Cached anime that are not on the list, for pages that show them (History, Now
    /// Playing, Library). `None`: not in the cache. Filled by `Shell::want_anime`.
    pub off_list: HashMap<AnimeId, Option<Anime>>,
    /// Bumped when the title of any anime may have changed: with `rows` and `off_list`.
    pub titles_version: u64,
    /// The cached airing schedule (AIR-01) and when it was fetched. Read when the Schedule
    /// page opens and on `SyncEvent::ScheduleUpdated`.
    pub airing: Arc<Vec<AiringRow>>,
    pub airing_fetched_at: Option<i64>,
    /// The older days that were loaded, by [`seiton_sync::past_block`] (#435).
    pub airing_past: BTreeMap<i64, seiton_store::PastAiring>,
    /// Anime with a queued update, for the list's "Waiting to sync" line.
    pub queued: HashSet<AnimeId>,
    /// Queued anime whose last push AniList rejected (`SyncEvent::UpdateFailed`, never sent
    /// while offline), shown as "Not synced" until the update leaves the queue.
    pub failed: HashSet<AnimeId>,
    pub connectivity: Connectivity,
    pub auth: AuthState,
    pub activity: Activity,
    pub viewer: Option<Viewer>,
    pub toasts: Vec<Toast>,
    next_toast: u64,
    /// The toast under the pointer: its countdown holds.
    pub toast_hovered: Option<u64>,
    /// How the current page was reached, for its entrance (MOTION.md 3.1).
    pub nav_dir: seiton_ui::motion::NavDirection,
    /// The current page came from Back or Forward, so it gets its old scroll position back.
    pub nav_restore: bool,
    /// When each entry was last edited here: its numbers flash the accent (MOTION.md 4.7).
    pub edited: HashMap<AnimeId, std::time::Instant>,
    pub posters: crate::posters::PosterCache,
    /// Episode stills and mpv thumbnails of the anime page (#145, #147).
    pub stills: crate::posters::PosterCache,
    /// mpv thumbnails per episode file (#147), see `stills.rs`.
    pub thumbs: crate::stills::Thumbnails,
    /// Resume positions (#146) by anime and episode. A handful of rows, read at start-up.
    pub positions: HashMap<(AnimeId, u32), seiton_store::EpisodePosition>,
    /// Bumped when cached data other than the list changes (schedule, metadata).
    pub data_version: u64,
    /// Now playing (M4).
    pub now: crate::playing::NowPlaying,
    pub recognition_cache: Option<Arc<crate::playing::Recognition>>,
    /// The last recognition data built, kept when `recognition_cache` is dropped: most of it
    /// is still good after a list edit (#251, `Recognition::refreshed`).
    pub recognition_last: Option<Arc<crate::playing::Recognition>>,
    /// The library index. Replaced only through [`Self::set_library`], which bumps
    /// `list_version` (#246).
    library: Option<Arc<seiton_library::LibraryIndex>>,
    /// Bumped whenever `rows`, `user` or `library` change: the collection pages filter, sort
    /// and group by them, and build their items again only when this moves (#246).
    list_version: u64,
    pub library_busy: bool,
    /// A scan was requested while one was running; run again when it finishes.
    pub(crate) library_rescan: bool,
    /// The anime page banner (issue #2).
    pub banner: crate::posters::Banner,
    /// Scan progress, watcher, play/recognition extras (LIBR-05..08, NP-10/12/13).
    pub lib: crate::library_ops::LibraryRuntime,
    pub tray: Option<seiton_platform::tray::Tray>,
    pub window_active: bool,
    /// Torrent page caches (TOR-*), see `torrent_service.rs`.
    pub torrent: crate::torrent_service::TorrentRuntime,
    /// Feeds the mpv watcher its IPC name (#239), see `playing::start_player`.
    pub(crate) player_watch: Option<tokio::sync::watch::Sender<seiton_player::WatchConfig>>,
    /// Sends commands (load, pause, seek, quit) to the mpv that is running (#431).
    pub(crate) player_commands: Option<async_channel::Sender<seiton_player::PlayerCommand>>,
    /// The anime being dragged towards a list status (NAV-13).
    pub(crate) dragged: Option<crate::anime_drag::Dragged>,
    /// Built-in libmpv video player runtime (#406, #408).
    pub builtin: crate::player_runtime::BuiltinPlayer,
}

impl AppState {
    pub fn new(
        services: Services,
        settings: Settings,
        session: Session,
        list: seiton_store::Result<ListSnapshot>,
    ) -> Self {
        let sync = services.sync.clone();
        let mut s = Self {
            nav: NavHistory::new(Page::Home),
            sidebar_collapsed: session.sidebar_collapsed,
            sidebar_width: clamp_sidebar_width(session.sidebar_width),
            list_expanded: true,
            services,
            settings,
            session,
            rows: Vec::new(),
            row_index: HashMap::new(),
            list_read: false,
            user: HashMap::new(),
            list_counts: [0; 5],
            queue_len: 0,
            queue: Arc::default(),
            history: Arc::default(),
            off_list: HashMap::new(),
            titles_version: 0,
            airing: Arc::default(),
            airing_fetched_at: None,
            airing_past: BTreeMap::new(),
            queued: HashSet::new(),
            failed: HashSet::new(),
            connectivity: sync.connectivity(),
            auth: sync.auth_state(),
            activity: Activity::Idle,
            viewer: sync.viewer(),
            toasts: Vec::new(),
            next_toast: 0,
            toast_hovered: None,
            nav_dir: Default::default(),
            nav_restore: false,
            edited: HashMap::new(),
            posters: Default::default(),
            stills: crate::posters::PosterCache::new(crate::posters::STILLS),
            thumbs: Default::default(),
            positions: HashMap::new(),
            data_version: 0,
            now: crate::playing::NowPlaying::default(),
            recognition_cache: None,
            recognition_last: None,
            library: None,
            list_version: 0,
            library_busy: false,
            library_rescan: false,
            banner: Default::default(),
            lib: Default::default(),
            tray: None,
            window_active: true,
            torrent: Default::default(),
            player_watch: None,
            player_commands: None,
            dragged: None,
            builtin: crate::player_runtime::BuiltinPlayer::default(),
        };
        match list {
            Ok(list) => s.apply_list(list),
            Err(e) => s.report_error("read the anime list", e),
        }
        s.queue_len = s.services.store.queue_len().or_log("the update queue");
        s.positions = s
            .services
            .store
            .positions_all()
            .or_log("the resume positions")
            .into_iter()
            .map(|(id, p)| ((id, p.episode), p))
            .collect();
        s.refresh_log();
        // NAV-02: Anime List > Watching when non-empty.
        if s.list_counts[0] > 0 {
            s.nav = NavHistory::new(Page::AnimeList(ListGroup::Watching.into()));
        }
        s
    }

    // ---- data -----------------------------------------------------------------------------

    pub fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64)
    }

    pub fn title_language(&self) -> TitleLanguage {
        self.settings.app.title_language
    }

    pub fn score_format(&self) -> ScoreFormat {
        self.viewer
            .as_ref()
            .map_or(ScoreFormat::Point100, |v| v.score_format)
    }

    pub fn title_of(&self, anime: &Anime) -> SharedString {
        SharedString::from(
            anime
                .preferred_title(self.title_language(), self.user.get(&anime.id))
                .to_owned(),
        )
    }

    /// Re-read the list from the store, with the queue and history its edits change. A
    /// failed read keeps the rows shown.
    pub fn reload_list(&mut self) {
        self.refresh_log();
        match ListSnapshot::read(&self.services.store) {
            Ok(snapshot) => self.apply_list(snapshot),
            Err(e) => return self.report_error("read the anime list", e),
        }
        self.torrent_list_changed();
    }

    fn apply_list(&mut self, snapshot: ListSnapshot) {
        (self.user, self.rows) = snapshot.build(self.title_language());
        self.row_index = list_rows::index(&self.rows);
        self.list_read = true;
        self.rows_changed();
    }

    /// Re-read only `ids` after they were edited (#247). The queue and history are left to
    /// the `QueueChanged` event every edit and push ends with. A failed read keeps the rows
    /// shown.
    pub fn reload_rows(&mut self, ids: &[AnimeId]) {
        if !self.list_read {
            return self.reload_list();
        }
        let fresh = match ListSnapshot::read_some(&self.services.store, ids) {
            Ok(fresh) => fresh,
            Err(e) => return self.report_error("read the anime list", e),
        };
        let language = self.title_language();
        list_rows::patch(
            &mut self.user,
            &mut self.rows,
            &mut self.row_index,
            ids,
            fresh,
            language,
        );
        self.rows_changed();
        self.torrent_list_changed();
    }

    /// After every change to `rows`: what is derived from them.
    fn rows_changed(&mut self) {
        self.list_counts = list_rows::counts(&self.rows);
        self.titles_version += 1;
        self.recognition_cache = None;
        self.redecide_playing();
        self.library_list_changed();
        self.list_changed();
    }

    /// `rows`, `user` or `library` changed. Every change to them ends here, so the collection
    /// pages build their items again (#246).
    fn list_changed(&mut self) {
        self.list_version = self.list_version.wrapping_add(1);
    }

    /// Changes each time `rows`, `user` or `library` change (#246).
    pub fn list_version(&self) -> u64 {
        self.list_version
    }

    /// The library index (LIBR-02), when there is one.
    pub fn library(&self) -> Option<&Arc<seiton_library::LibraryIndex>> {
        self.library.as_ref()
    }

    /// Replace the library index (a scan, a file action, the last folder removed).
    pub fn set_library(&mut self, index: Option<Arc<seiton_library::LibraryIndex>>) {
        self.library = index;
        self.list_changed();
    }

    pub fn rows_in(&self, group: ListGroup) -> impl Iterator<Item = &Arc<Row>> {
        self.rows
            .iter()
            .filter(move |r| r.entry.status.group() == group)
    }

    /// The list row of `id`. Called several times per drawn item, so not a scan (#117).
    pub fn row(&self, id: AnimeId) -> Option<&Arc<Row>> {
        self.row_index.get(&id).map(|&i| &self.rows[i])
    }

    // ---- edits (local first; the sync engine pushes the queue) -----------------------------

    /// The user's local date.
    pub fn today() -> FuzzyDate {
        let offset = chrono::Local::now().offset().local_minus_utc();
        seiton_core::date::local_today(Self::now(), offset)
    }

    fn mark_edited(&mut self, id: AnimeId) {
        let span = seiton_ui::motion::LONG.total();
        self.edited.retain(|_, at| at.elapsed() < span);
        self.edited.insert(id, std::time::Instant::now());
    }

    /// How strongly `id`'s changed numbers show the accent: 1 right after an edit, easing to
    /// 0 over `LONG` (MOTION.md 4.7).
    pub fn edit_flash(&self, id: AnimeId) -> f32 {
        let spec = seiton_ui::motion::LONG;
        self.edited.get(&id).map_or(0.0, |at| {
            let raw = at.elapsed().as_secs_f32() / spec.total().as_secs_f32();
            if raw >= 1.0 {
                0.0
            } else {
                1.0 - spec.progress(raw)
            }
        })
    }

    /// Some entry is still flashing: the shell keeps frames coming until it settles.
    pub fn flashing(&self) -> bool {
        let span = seiton_ui::motion::LONG.total();
        self.edited.values().any(|at| at.elapsed() < span)
    }

    /// Apply `f` to the entry (a fresh Planning entry if absent) and queue the change.
    pub fn edit_entry(
        &mut self,
        id: AnimeId,
        f: impl FnOnce(&mut ListEntry),
        cx: &mut Context<Self>,
    ) {
        // A failed read must not save a fresh entry over the stored one (#127).
        let read = self.services.store.get_entry(id);
        let Some(current) = self.report(read, "read the list entry", cx) else {
            return;
        };
        let mut e = current
            .filter(|e| !e.pending_delete)
            .unwrap_or_else(|| ListEntry::new(id));
        f(&mut e);
        self.save_entry(id, e, cx);
    }

    pub(crate) fn save_entry(&mut self, id: AnimeId, e: ListEntry, cx: &mut Context<Self>) -> bool {
        let saved = match self.services.store.apply_edit(id, &e, Self::now()) {
            Ok(_) => {
                self.services.sync.queue_changed(id);
                self.mark_edited(id);
                self.drop_undo_of(id);
                self.reload_rows(&[id]);
                self.leave_empty_now_playing(cx);
                true
            }
            Err(err) => {
                self.flash(format!("Could not save: {err}"), true);
                false
            }
        };
        cx.notify();
        saved
    }

    /// [`Self::save_entry`] with an Undo toast saying `text` (UX.md 4.2).
    pub(crate) fn save_undoable(
        &mut self,
        id: AnimeId,
        e: ListEntry,
        kind: UndoKind,
        text: String,
        cx: &mut Context<Self>,
    ) {
        // Another episode step on the same anime extends the toast already shown, so its
        // Undo still goes back to before the first step.
        let step = (kind == UndoKind::Episode)
            .then(|| {
                self.toasts.iter().rev().find_map(|t| {
                    let u = t.undo.as_ref()?;
                    let same = u.kind == UndoKind::Episode
                        && matches!(u.before.as_slice(), [(prev, _)] if *prev == id);
                    same.then(|| (t.id, u.before.clone()))
                })
            })
            .flatten();
        let before = self.entry_before(id);
        if !self.save_entry(id, e, cx) {
            return;
        }
        if let Some((toast, before)) = step
            && let Some(t) = self.toasts.iter_mut().find(|t| t.id == toast)
        {
            t.text = text.into();
            t.at = std::time::Instant::now();
            t.undo = Some(Undo { kind, before });
            return;
        }
        self.toast_undo(text, kind, vec![(id, before)]);
    }

    /// Set progress with Taiga's side effects (start/finish dates, status).
    pub fn set_episode(&mut self, id: AnimeId, number: u32, cx: &mut Context<Self>) {
        let Some(row) = self.row(id).cloned() else {
            return;
        };
        let total = row.anime.total_episodes();
        let number = total.map_or(number, |t| number.min(t));
        let e = if number > row.entry.progress {
            entry_with_episode_watched(&row.anime, Some(&row.entry), number, Self::today())
        } else {
            let mut e = row.entry.clone();
            e.progress = number;
            e
        };
        if e == row.entry {
            return;
        }
        let text = match total {
            Some(t) => format!("{}: ep {number}/{t}", row.title),
            None => format!("{}: ep {number}", row.title),
        };
        self.save_undoable(id, e, UndoKind::Episode, text, cx);
    }

    pub fn increment(&mut self, id: AnimeId, delta: i32, cx: &mut Context<Self>) {
        if let Some(row) = self.row(id) {
            let n = (row.entry.progress as i64 + delta as i64).max(0) as u32;
            self.set_episode(id, n, cx);
        }
    }

    pub fn set_score(&mut self, id: AnimeId, score: u8, cx: &mut Context<Self>) {
        let Some(mut e) = self.entry_before(id) else {
            return self.edit_entry(id, |e| e.score = score, cx);
        };
        if e.score == score {
            return;
        }
        e.score = score;
        let title = self.display_title(id);
        let text = if score == 0 {
            format!("Cleared score for {title}")
        } else {
            format!("Scored {title} {}", self.score_format().format(score))
        };
        self.save_undoable(id, e, UndoKind::Score, text, cx);
    }

    /// [`apply_status`] with the anime's episode count.
    pub fn apply_status(&self, e: &mut ListEntry, status: ListStatus) {
        let total = self.anime(e.anime_id).and_then(|a| a.total_episodes());
        apply_status(e, status, total, Self::today());
    }

    pub fn set_status(&mut self, id: AnimeId, status: ListStatus, cx: &mut Context<Self>) {
        let before = self.entry_before(id);
        if before.as_ref().is_some_and(|b| b.status == status) {
            return;
        }
        let mut e = before.clone().unwrap_or_else(|| ListEntry::new(id));
        self.apply_status(&mut e, status);
        let title = self.display_title(id);
        let group = status.group().name();
        let text = if before.is_some() {
            format!("Moved {title} to {group}")
        } else {
            format!("Added {title} to {group}")
        };
        self.save_undoable(id, e, UndoKind::Status, text, cx);
    }

    /// Move every anime in `animes` to `group` with one Undo, adding those not on the list
    /// (NAV-13). Entries already in the group stay as they are.
    pub fn move_to_group(&mut self, animes: &[Anime], group: ListGroup, cx: &mut Context<Self>) {
        let (status, today, now) = (group.status(), Self::today(), Self::now());
        let animes: Vec<&Anime> = animes
            .iter()
            .filter(|a| self.group_of(a.id) != Some(group))
            .collect();
        if let [anime] = animes[..] {
            return match self.row(anime.id) {
                Some(_) => self.set_status(anime.id, status, cx),
                None => self.add_to_list(anime, status, cx),
            };
        }
        let mut before = Vec::new();
        let mut error = None;
        for anime in animes {
            let id = anime.id;
            let read = self.services.store.get_entry(id);
            // A failed read must not save a fresh entry over the stored one (#127).
            let old = match read {
                Ok(old) => old.filter(|e| !e.pending_delete),
                Err(e) => {
                    error = Some(e.to_string());
                    continue;
                }
            };
            if old.is_none()
                && let Err(e) = self.services.store.upsert_anime(anime, now)
            {
                error = Some(e.to_string());
                continue;
            }
            let mut e = old.clone().unwrap_or_else(|| ListEntry::new(id));
            apply_status(&mut e, status, anime.total_episodes(), today);
            match self.services.store.apply_edit(id, &e, now) {
                Ok(_) => {
                    self.services.sync.queue_changed(id);
                    self.mark_edited(id);
                    self.drop_undo_of(id);
                    before.push((id, old));
                }
                Err(e) => error = Some(e.to_string()),
            }
        }
        let ids: Vec<AnimeId> = before.iter().map(|(id, _)| *id).collect();
        if !ids.is_empty() {
            self.reload_rows(&ids);
            let text = format!("Moved {} anime to {}", ids.len(), group.name());
            self.toast_batch(text, before);
        }
        if let Some(e) = error {
            self.flash(format!("Could not save: {e}"), true);
        }
        cx.notify();
    }

    /// The status group `id` is in, `None` when it is not on the list.
    pub fn group_of(&self, id: AnimeId) -> Option<ListGroup> {
        self.row(id).map(|r| r.entry.status.group())
    }

    /// Add an anime (from search/schedule) to the list with `status` (MEDIA-02).
    pub fn add_to_list(&mut self, anime: &Anime, status: ListStatus, cx: &mut Context<Self>) {
        let saved = self.services.store.upsert_anime(anime, Self::now());
        if self
            .report(saved, "add the anime to the list", cx)
            .is_some()
        {
            self.set_status(anime.id, status, cx);
        }
    }

    /// Remove from the list (queued as a delete), with Undo instead of a confirmation
    /// (UX.md 4.2, Decisions 16).
    pub fn remove(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let read = self.services.store.get_entry(id);
        let Some(Some(mut e)) = self.report(read, "remove the anime", cx) else {
            return;
        };
        let title = self.display_title(id);
        e.pending_delete = true;
        self.save_undoable(id, e, UndoKind::Remove, format!("Removed {title}"), cx);
    }

    /// Remove several entries with one Undo.
    pub fn remove_many(&mut self, ids: &[AnimeId], cx: &mut Context<Self>) {
        let now = Self::now();
        let mut before = Vec::new();
        let mut error = None;
        for &id in ids {
            let Some(mut e) = self.entry_before(id) else {
                continue;
            };
            before.push((id, Some(e.clone())));
            e.pending_delete = true;
            match self.services.store.apply_edit(id, &e, now) {
                Ok(_) => {
                    self.services.sync.queue_changed(id);
                    self.drop_undo_of(id);
                }
                Err(err) => error = Some(err.to_string()),
            }
        }
        self.reload_rows(ids);
        match error {
            Some(e) => self.flash(format!("Could not remove: {e}"), true),
            None if !before.is_empty() => {
                let n = before.len();
                let text = format!("Removed {n} anime");
                self.toast_undo(text, UndoKind::Remove, before);
            }
            None => {}
        }
        cx.notify();
    }

    /// Re-read the update queue and the history (#125). Rejections of updates that left the
    /// queue are forgotten.
    pub fn refresh_log(&mut self) {
        let store = &self.services.store;
        let queue = store.queue_list().or_log("the update queue");
        self.history = Arc::new(store.history_list(HISTORY_ROWS).or_log("the watch history"));
        self.queued = queue.iter().map(|i| i.anime_id).collect();
        self.queue = Arc::new(queue);
        let queued = &self.queued;
        self.failed.retain(|id| queued.contains(id));
    }

    /// The queued update of `id`, if any.
    pub fn queue_item(&self, id: AnimeId) -> Option<&QueueItem> {
        self.queue.iter().find(|q| q.anime_id == id)
    }

    /// The anime of a list row, else the cached off-list copy (see `Shell::want_anime`).
    pub fn anime(&self, id: AnimeId) -> Option<&Anime> {
        self.row(id)
            .map(|r| &r.anime)
            .or_else(|| self.off_list.get(&id)?.as_ref())
    }

    /// The ones of `ids` that [`Self::anime`] knows nothing about yet: neither on the list nor
    /// looked up in the cache (see `Shell::want_anime`).
    pub fn unknown_anime(&self, ids: impl IntoIterator<Item = AnimeId>) -> Vec<AnimeId> {
        ids.into_iter()
            .filter(|id| self.row(*id).is_none() && !self.off_list.contains_key(id))
            .collect()
    }

    /// Re-read the cached airing schedule (AIR-01).
    pub fn reload_airing(&mut self) {
        let store = &self.services.store;
        self.airing = Arc::new(
            store
                .airing_between(i64::MIN, i64::MAX)
                .or_log("the airing schedule"),
        );
        self.airing_fetched_at = store.airing_fetched_at().or_log("the airing schedule");
        self.airing_past = store.airing_past().or_log("the airing schedule");
    }

    // ---- sync events ----------------------------------------------------------------------

    pub fn on_sync_event(&mut self, ev: SyncEvent, cx: &mut Context<Self>) {
        match ev {
            SyncEvent::Connectivity(c) => {
                if c != Connectivity::Offline && self.connectivity == Connectivity::Offline {
                    self.posters.forget_missing();
                    self.stills.forget_missing();
                }
                self.connectivity = c;
                self.services
                    .torrents
                    .set_online(c != Connectivity::Offline);
            }
            SyncEvent::Auth(a) => {
                self.auth = a;
                self.viewer = self.services.sync.viewer();
                self.services.torrents.set_config(self.torrent_config());
            }
            SyncEvent::Activity(a) => self.activity = a,
            SyncEvent::QueueChanged { len } => {
                self.queue_len = len;
                crate::system::after_queue_changed(self);
            }
            SyncEvent::EntryChanged(id) => {
                self.viewer = self.services.sync.viewer();
                self.reload_rows(&[id]);
            }
            SyncEvent::ListReplaced(_) => {
                self.viewer = self.services.sync.viewer();
                self.reload_list();
            }
            SyncEvent::AnimeUpdated(ids) => {
                for id in &ids {
                    self.off_list.remove(id);
                }
                self.titles_version += 1;
                self.data_version += 1;
                self.reload_list();
            }
            SyncEvent::AnimeRemoved { id, title } => {
                self.off_list.remove(&id);
                self.titles_version += 1;
                self.flash(format!("Removed from AniList: {title}"), false);
                self.reload_list();
            }
            SyncEvent::ScheduleUpdated => {
                self.reload_airing();
                self.data_version += 1;
                self.services.torrents.schedule_changed();
            }
            SyncEvent::UpdateFailed { anime_id, error } => {
                self.failed.insert(anime_id);
                let title = self.display_title(anime_id);
                self.flash(format!("Update failed for {title}: {error}"), true);
                crate::system::on_update_failed(self, anime_id, &error, cx);
            }
            SyncEvent::QueuedWhileUnauthenticated(_) => {}
            SyncEvent::Error(e) => self.flash(e, true),
        }
        cx.notify();
    }

    /// Tell the user what just happened, as a toast (UX.md 4.2).
    pub fn flash(&mut self, text: impl Into<SharedString>, error: bool) {
        self.push_toast(text.into(), error, None);
    }

    fn push_toast(&mut self, text: SharedString, error: bool, undo: Option<Undo>) {
        // The same message again (a retry failing twice) restarts the one shown.
        if let Some(t) = self
            .toasts
            .iter_mut()
            .find(|t| t.text == text && t.undo.is_none() && undo.is_none())
        {
            t.at = std::time::Instant::now();
            return;
        }
        self.next_toast += 1;
        self.toasts.push(Toast {
            id: self.next_toast,
            text,
            error,
            at: std::time::Instant::now(),
            undo,
            action: None,
        });
        if self.toasts.len() > TOASTS_MAX {
            self.toasts.remove(0);
        }
    }

    /// An error toast with a button that opens `path` (the crash log, #191).
    pub fn flash_with_open(
        &mut self,
        text: impl Into<SharedString>,
        label: impl Into<SharedString>,
        path: std::path::PathBuf,
    ) {
        self.flash_with_action(text, label, ToastActionKind::Open(path));
    }

    /// An error toast with a button.
    pub fn flash_with_action(
        &mut self,
        text: impl Into<SharedString>,
        label: impl Into<SharedString>,
        kind: ToastActionKind,
    ) {
        let text = text.into();
        self.push_toast(text.clone(), true, None);
        if let Some(t) = self.toasts.iter_mut().rev().find(|t| t.text == text) {
            t.action = Some(ToastAction {
                label: label.into(),
                kind,
            });
        }
    }

    /// A toast with Undo for an edit of the entries in `before`. Call it after the edit was
    /// saved, which dropped the Undo of older toasts for those entries.
    fn toast_undo(
        &mut self,
        text: String,
        kind: UndoKind,
        before: Vec<(AnimeId, Option<ListEntry>)>,
    ) {
        self.push_toast(text.into(), false, Some(Undo { kind, before }));
    }

    /// After an edit of `id`: older toasts and the Now Playing commit lose their Undo for it.
    pub fn drop_undo_of(&mut self, id: AnimeId) {
        drop_undo_of(&mut self.toasts, id);
        if self.now.commit_undo.as_ref().is_some_and(|u| u.touches(id)) {
            self.now.commit_undo = None;
            // If mpv already closed, nothing is left for Now Playing to show.
            if self.now.media.is_none()
                && matches!(self.now.phase(), seiton_player::Phase::Committed)
            {
                self.now.clear_finished();
            }
        }
    }

    /// An Undo toast for a batch edit (`before`: each entry as it was).
    pub fn toast_batch(&mut self, text: String, before: Vec<(AnimeId, Option<ListEntry>)>) {
        self.toast_undo(text, UndoKind::Batch, before);
    }

    pub fn dismiss_toast(&mut self, id: u64) {
        self.toasts.retain(|t| t.id != id);
    }

    /// Drop toasts that finished fading out; true when any is still on screen.
    pub fn prune_toasts(&mut self) -> bool {
        let hovered = self.toast_hovered;
        for t in &mut self.toasts {
            if Some(t.id) == hovered {
                t.at = std::time::Instant::now();
            }
        }
        self.toasts.retain(|t| t.left() > -TOAST_EXIT_SECS);
        !self.toasts.is_empty()
    }

    /// Undo the edit of toast `id`: every entry goes back to how it was.
    pub fn undo(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(undo) = self
            .toasts
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.undo.clone())
        else {
            return;
        };
        self.dismiss_toast(id);
        self.restore_entries(undo.before, cx);
    }

    /// Restore every entry in `before` to how it was before an edit (`None`: remove it again).
    /// Shared by toast Undo and the automatic Now Playing update Undo.
    pub(crate) fn restore_entries(
        &mut self,
        before: Vec<(AnimeId, Option<ListEntry>)>,
        cx: &mut Context<Self>,
    ) {
        let now = Self::now();
        let mut error = None;
        let ids: Vec<AnimeId> = before.iter().map(|(id, _)| *id).collect();
        for (anime, before) in before {
            let entry = match before {
                Some(mut e) => {
                    e.pending_delete = false;
                    e
                }
                // It was added by the edit: remove it again.
                None => match self.services.store.get_entry(anime) {
                    Ok(Some(mut e)) => {
                        e.pending_delete = true;
                        e
                    }
                    Ok(None) => continue,
                    Err(e) => {
                        error = Some(e.to_string());
                        continue;
                    }
                },
            };
            match self.services.store.apply_edit(anime, &entry, now) {
                Ok(_) => {
                    self.services.sync.queue_changed(anime);
                    self.mark_edited(anime);
                    self.drop_undo_of(anime);
                }
                Err(e) => error = Some(e.to_string()),
            }
        }
        self.reload_rows(&ids);
        if let Some(e) = error {
            self.flash(format!("Could not undo: {e}"), true);
        }
        cx.notify();
    }

    /// The display title of `id` for messages. An anime just added or removed is in neither
    /// the rows nor `off_list`, so its title comes from the store (#308). Not for render paths:
    /// it may read the store (#125).
    pub(crate) fn display_title(&self, id: AnimeId) -> String {
        if let Some(r) = self.row(id) {
            return r.title.to_string();
        }
        self.anime(id)
            .map(|a| self.title_of(a).to_string())
            .filter(|t| !t.is_empty())
            .or_else(|| {
                let lang = self.title_language();
                stored_title(&self.services.store, id, lang, self.user.get(&id))
            })
            .unwrap_or_else(|| format!("#{id}"))
    }

    /// The stored entry of `id` before an edit, for Undo (`None`: not on the list).
    pub(crate) fn entry_before(&self, id: AnimeId) -> Option<ListEntry> {
        self.services
            .store
            .get_entry(id)
            .ok()
            .flatten()
            .filter(|e| !e.pending_delete)
    }

    /// A store write that must not fail silently (#127): on error, log it and show
    /// "Could not `action`" in the status bar (NAV-06).
    pub fn report<T, E: std::fmt::Display>(
        &mut self,
        result: Result<T, E>,
        action: &str,
        cx: &mut Context<Self>,
    ) -> Option<T> {
        match result {
            Ok(v) => Some(v),
            Err(e) => {
                self.report_error(action, e);
                cx.notify();
                None
            }
        }
    }

    fn report_error(&mut self, action: &str, e: impl std::fmt::Display) {
        tracing::error!("could not {action}: {e}");
        self.flash(failure_text(action, e), true);
    }

    /// Whether `id` is not on the list, for automatic adds (NP-06, 14.6). A missing row is
    /// checked against the store: the rows are empty when the list could not be read (#127),
    /// and an add must not overwrite a stored entry. A failed read counts as listed.
    pub fn is_unlisted(&self, id: AnimeId) -> bool {
        self.row(id).is_none()
            && match self.services.store.get_entry(id) {
                Ok(e) => e.is_none_or(|e| e.pending_delete),
                Err(e) => {
                    tracing::warn!("could not read the list entry: {e}");
                    false
                }
            }
    }

    // ---- posters ---------------------------------------------------------------------------

    /// Start downloads for covers not yet known (six at a time).
    pub fn request_posters<'a>(
        &mut self,
        anime: impl IntoIterator<Item = &'a Anime>,
        cx: &mut Context<Self>,
    ) {
        let urls: Vec<String> = anime
            .into_iter()
            .filter_map(|a| a.cover_url.clone())
            .collect();
        self.request_poster_urls(urls, cx);
    }

    /// Fetch (when needed) and decode covers not decoded or loading yet.
    /// Disk-cache lookups run on the background worker so scrolling never blocks the UI thread
    /// on SQLite or filesystem `stat()` calls.
    pub fn request_poster_urls(
        &mut self,
        urls: impl IntoIterator<Item = String>,
        cx: &mut Context<Self>,
    ) {
        for url in urls {
            if self.posters.is_pending_or_ready(&url) {
                continue;
            }
            self.posters.enqueue(url, None);
        }
        self.pump_posters(cx);
    }

    /// Start queued poster jobs, newest request first, so the cards on screen load before
    /// the ones scrolled past (those still finish later and land in the disk cache).
    fn pump_posters(&mut self, cx: &mut Context<Self>) {
        let online = self.connectivity != Connectivity::Offline;
        while let Some(job) = self.posters.next_job() {
            let images = self.services.images.clone();
            let width = self.posters.thumb_width();
            let key = job.key;
            let (url, cached) = (job.url.unwrap_or_default(), job.cached);
            let fetch = gpui_tokio::Tokio::spawn(cx, async move {
                let path = match cached {
                    Some(p) => p,
                    None => {
                        let images_c = images.clone();
                        let url_c = url.clone();
                        let hit = tokio::task::spawn_blocking(move || images_c.cached(&url_c))
                            .await
                            .ok()
                            .flatten();
                        match hit {
                            Some(p) => p,
                            None if online => images.get(&url, true).await?,
                            None => return None,
                        }
                    }
                };
                tokio::task::spawn_blocking(move || crate::posters::decode_thumbnail(&path, width))
                    .await
                    .ok()
                    .flatten()
            });
            cx.spawn(async move |this, cx| {
                let result = fetch.await.ok().flatten();
                let _ = this.update(cx, |s, cx| {
                    s.posters.job_done();
                    match result {
                        Some(image) => s.posters.insert(key, image, cx),
                        // Failed or offline: allow a retry on a later request.
                        None => s.posters.set_missing(key),
                    }
                    s.pump_posters(cx);
                    cx.emit(PosterLoaded);
                });
            })
            .detach();
        }
    }

    // ---- navigation -----------------------------------------------------------------------

    fn can_visit(&self, page: Page) -> bool {
        match page {
            Page::NowPlaying => self.now.is_active(),
            Page::Player => self.builtin.active,
            _ => true,
        }
    }

    pub fn page(&self) -> Page {
        self.nav.current()
    }

    pub fn can_go_back(&self) -> bool {
        self.nav.can_go_back_matching(|p| self.can_visit(p))
    }

    pub fn can_go_forward(&self) -> bool {
        self.nav.can_go_forward_matching(|p| self.can_visit(p))
    }

    pub fn navigate(&mut self, page: Page, cx: &mut Context<Self>) {
        let page = if !self.can_visit(page) {
            Page::Home
        } else {
            page
        };
        if self.nav.visit(page) {
            // A drill-down slides in from the right; switching sections just appears.
            self.nav_dir = if matches!(page, Page::Anime(_)) {
                seiton_ui::motion::NavDirection::Forward
            } else {
                seiton_ui::motion::NavDirection::Jump
            };
            self.nav_restore = false;
            if matches!(page, Page::AnimeList(_)) {
                self.list_expanded = true;
            }
            cx.notify();
        }
    }

    /// Go back from Now Playing when it has nothing left to show (playback ended without a next
    /// episode, undo clicked, or post-close question cancelled); Home when no page came before it.
    pub(crate) fn leave_empty_now_playing(&mut self, cx: &mut Context<Self>) {
        if !self.has_now_page() {
            self.leave_now_playing(cx);
        }
    }

    pub(crate) fn leave_now_playing(&mut self, cx: &mut Context<Self>) {
        if self.page() != Page::NowPlaying {
            return;
        }
        self.nav.drop_from_stacks(Page::NowPlaying);
        if self.can_go_back() {
            self.go_back(cx);
        } else {
            self.nav.replace_current(Page::Home);
            self.nav_dir = seiton_ui::motion::NavDirection::Jump;
            self.nav_restore = false;
            cx.notify();
        }
    }

    pub(crate) fn leave_player(&mut self, cx: &mut Context<Self>) {
        if self.page() != Page::Player {
            return;
        }
        self.nav.drop_from_stacks(Page::Player);
        if self.can_go_back() {
            self.go_back(cx);
        } else {
            self.nav.replace_current(Page::Home);
            self.nav_dir = seiton_ui::motion::NavDirection::Jump;
            self.nav_restore = false;
            cx.notify();
        }
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        let active = self.now.is_active();
        let builtin = self.builtin.active;
        if self.nav.go_back_matching(|p| match p {
            Page::NowPlaying => active,
            Page::Player => builtin,
            _ => true,
        }) {
            self.nav_dir = seiton_ui::motion::NavDirection::Back;
            self.nav_restore = true;
            cx.notify();
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        let active = self.now.is_active();
        let builtin = self.builtin.active;
        if self.nav.go_forward_matching(|p| match p {
            Page::NowPlaying => active,
            Page::Player => builtin,
            _ => true,
        }) {
            self.nav_dir = seiton_ui::motion::NavDirection::Forward;
            self.nav_restore = true;
            cx.notify();
        }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        self.session.sidebar_collapsed = self.sidebar_collapsed;
        self.save_session();
        cx.notify();
    }

    /// Open the sidebar, or close it (a drag past the snap point, G4).
    pub fn set_sidebar_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        if self.sidebar_collapsed != collapsed {
            self.toggle_sidebar(cx);
        }
    }

    /// Resize the expanded sidebar (G4); `save` at the end of a drag.
    pub fn set_sidebar_width(&mut self, width: f32, save: bool, cx: &mut Context<Self>) {
        self.sidebar_width = clamp_sidebar_width(width);
        if save {
            self.session.sidebar_width = self.sidebar_width;
            self.save_session();
        }
        cx.notify();
    }

    pub fn toggle_list_expanded(&mut self, cx: &mut Context<Self>) {
        self.list_expanded = !self.list_expanded;
        cx.notify();
    }

    pub fn save_session(&self) {
        if let Err(e) = self.session.save(&self.services.dirs.session_path()) {
            tracing::warn!("could not save session: {e}");
        }
    }

    pub fn save_settings(&self) {
        if let Err(e) = self.settings.save(&self.services.dirs.settings_path()) {
            tracing::warn!("could not save settings: {e}");
        }
        self.services
            .sync
            .set_config(crate::services::sync_config(&self.settings));
        self.services.torrents.set_config(self.torrent_config());
        // #239: a new mpv IPC name applies without a restart.
        if let Some(watch) = &self.player_watch {
            let config = crate::playing::watch_config(&self.settings);
            watch.send_if_modified(|c| {
                let changed = *c != config;
                *c = config;
                changed
            });
        }
    }
}

/// Each `QueueChanged` re-reads the queue and history, and a batch edit sends one per entry:
/// of those waiting together only the last is needed (#247).
fn keep_last_queue_change(events: &mut Vec<SyncEvent>) {
    let is_queue = |e: &SyncEvent| matches!(e, SyncEvent::QueueChanged { .. });
    let last = events.iter().rposition(is_queue);
    let mut i = 0;
    events.retain(|e| {
        i += 1;
        !is_queue(e) || Some(i - 1) == last
    });
}

/// Spawn the task that feeds sync events into the state.
pub fn pump_events(
    state: &gpui::Entity<AppState>,
    events: async_channel::Receiver<SyncEvent>,
    cx: &mut gpui::App,
) {
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        while let Ok(ev) = events.recv().await {
            let mut batch = vec![ev];
            batch.extend(std::iter::from_fn(|| events.try_recv().ok()));
            keep_last_queue_change(&mut batch);
            let fed = weak.update(cx, |s, cx| {
                for ev in batch {
                    s.on_sync_event(ev, cx);
                }
            });
            if fed.is_err() {
                break;
            }
        }
    })
    .detach();
}

/// A stored sidebar width within the allowed range; 0 (never dragged) is the default.
pub fn clamp_sidebar_width(width: f32) -> f32 {
    use seiton_ui::theme::layout;
    if width <= 0.0 || !width.is_finite() {
        return layout::SIDEBAR_WIDTH;
    }
    width.clamp(layout::SIDEBAR_MIN_WIDTH, layout::SIDEBAR_MAX_WIDTH)
}

#[cfg(test)]
mod tests {
    use super::{
        ListSnapshot, OrLog, Toast, Undo, UndoKind, drop_undo_of, failure_text,
        keep_last_queue_change, stored_title,
    };
    use seiton_core::{Anime, AnimeId, AnimeUserSettings, TitleLanguage};
    use seiton_store::Store;
    use seiton_sync::SyncEvent;

    #[test]
    fn waiting_queue_changes_collapse_into_the_last() {
        let queue = |len| SyncEvent::QueueChanged { len };
        let entry = |id| SyncEvent::EntryChanged(AnimeId(id));
        let mut events = vec![queue(1), entry(1), queue(2), entry(2), queue(3), entry(3)];
        keep_last_queue_change(&mut events);
        assert_eq!(events, [entry(1), entry(2), queue(3), entry(3)]);
        let mut none = vec![entry(1), entry(2)];
        keep_last_queue_change(&mut none);
        assert_eq!(none, [entry(1), entry(2)]);
    }

    #[test]
    fn list_snapshot_fails_instead_of_reading_empty() {
        assert!(ListSnapshot::read(&Store::open_in_memory().unwrap()).is_ok());
        // Each part: entries, their anime, and the per-anime settings (#127 review).
        for table in ["list_entry", "anime", "anime_user"] {
            let store = Store::open_in_memory().unwrap();
            // The anime are only read for listed entries.
            store
                .replace_list_from_server(&[seiton_core::ListEntry::new(seiton_core::AnimeId(1))])
                .unwrap();
            store
                .write(|tx| {
                    tx.execute_batch(&format!("DROP TABLE {table};"))?;
                    Ok(())
                })
                .unwrap();
            assert!(ListSnapshot::read(&store).is_err(), "{table}");
        }
    }

    #[test]
    fn newer_edit_drops_older_undo_of_the_same_entry() {
        let toast = |id, ids: &[u32]| Toast {
            id,
            text: "edit".into(),
            error: false,
            at: std::time::Instant::now(),
            action: None,
            undo: Some(Undo {
                kind: UndoKind::Batch,
                before: ids.iter().map(|&a| (AnimeId(a), None)).collect(),
            }),
        };
        let mut toasts = vec![toast(1, &[1]), toast(2, &[1, 2]), toast(3, &[3])];
        drop_undo_of(&mut toasts, AnimeId(1));
        let undoable: Vec<bool> = toasts.iter().map(|t| t.undo.is_some()).collect();
        assert_eq!(undoable, [false, false, true]);
    }

    #[test]
    fn stored_title_names_an_anime_that_is_not_on_the_list() {
        let store = Store::open_in_memory().unwrap();
        let id = AnimeId(177937);
        let title = |user: Option<&AnimeUserSettings>| {
            stored_title(&store, id, TitleLanguage::English, user)
        };
        assert_eq!(title(None), None);

        // Known by id only: no title to show.
        let mut anime = Anime::new(id);
        store.upsert_anime(&anime, 1).unwrap();
        assert_eq!(title(None), None);

        anime.titles.romaji = "Romaji".into();
        anime.titles.english = "English".into();
        store.upsert_anime(&anime, 1).unwrap();
        assert_eq!(title(None).as_deref(), Some("English"));
        let user = AnimeUserSettings {
            display_title: "Mine".into(),
            ..Default::default()
        };
        assert_eq!(title(Some(&user)).as_deref(), Some("Mine"));
    }

    #[test]
    fn failure_text_names_the_action() {
        assert_eq!(
            failure_text("save the library folders", "database is locked"),
            "Could not save the library folders: database is locked"
        );
    }

    #[test]
    fn or_log_falls_back_to_default() {
        let failed: Result<Vec<u32>, &str> = Err("database is locked");
        assert!(failed.or_log("the list").is_empty());
        let missing: Result<Option<u32>, &str> = Err("disk I/O error");
        assert_eq!(missing.or_log("the anime"), None);
        assert_eq!(Ok::<_, &str>(Some(3)).or_log("the anime"), Some(3));
    }
}
