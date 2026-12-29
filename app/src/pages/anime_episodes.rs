//! Episodes of the anime page (issue #2, cards #144): one grid of episode cards, 15 per page.
//! A click plays the file (resuming it, #146), downloads an aired episode without one (#438) or
//! shakes an episode not aired yet (#108); right click for the rest, progress included.
//! Cards show the AniZip still (#145), an mpv thumbnail (#147) or the banner backdrop, the
//! title and air date, watched, up next and not downloaded, and whether the change that set
//! them reached AniList. Long shows page with range chips, or a minimap and pager.

use std::collections::HashMap;
use std::f32::consts::PI;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, Context, Div, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Transformation, Window, anchored,
    canvas, deferred, div, percentage, prelude::FluentBuilder as _, px,
};
use seiton_core::episodes::{Airing, airing, episode_count, episode_pages};
use seiton_core::format::format_relative_time;
use seiton_core::{Anime, AnimeId, FuzzyDate};
use seiton_mapping::{AnimeMapping, EpisodeMeta};
use seiton_player::resume::clock;
use seiton_store::QueueItem;
use seiton_ui::button::{icon_button, icon_button_inline};
use seiton_ui::clip;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::episode::{
    EpisodeArt, EpisodeCardModel, EpisodeCardSlots, GAP_X, GAP_Y, card_width, columns_for,
    episode_card, flash_ring, sync_color,
};
use seiton_ui::frost::frosted;
use seiton_ui::hover::{hover_amount, hover_listener};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::text_input;
use seiton_ui::menu::{menu_heading, menu_row, menu_row_danger, menu_separator, popover_card};
use seiton_ui::theme::{Theme, grey, ink, layout};
use seiton_ui::typography::ui_size;

use super::Step;
use super::anime::section_with;
use super::anime::{AnimePage, AnimePageEvent};
use super::menu_items::join_sections;
use super::releases::{EpisodeRef, Place, episode_label, in_view, releases_button, track};
use super::schedule::strip::{SPRING, step_critical_spring};
use crate::episode_downloads::{EpisodeClick, EpisodeDownload, EpisodeOffer};
use crate::state::AppState;
use crate::stills::{EpisodeImage, episode_image};

/// Episodes per page: three rows of five cards (or five of three) fit on screen without
/// scrolling through the grid.
const PAGE_SIZE: u32 = 15;
/// The shake of a card whose episode has not aired.
const SHAKE: Duration = Duration::from_millis(360);
/// The ring flashed on the card "Go to episode" jumped to.
const FLASH: Duration = Duration::from_millis(1200);
/// Up to this many pages the pager is a row of ranges; more get the minimap and arrows.
const PAGE_CHIPS_MAX: usize = 8;
/// Grid width before the first paint measured it.
const GRID_W_GUESS: f32 = 700.0;
const MINIMAP_H: f32 = 22.0;
const MINIMAP_GAP: f32 = 2.0;
/// Key presses closer than this in the same direction count as a held key (matches `Strip::key`).
const KEY_REPEAT: Duration = Duration::from_millis(60);

/// Stiffness of the page glide: twice as fast as the Schedule.
const GLIDE_SPRING: f32 = 2.0 * SPRING;

/// Which episode page(s) to build for this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum VisiblePages {
    /// At rest: build only this one page.
    One(usize),
    /// Gliding: build `left` and `right` side by side, shifted left by `frac` page widths
    /// (`0.0..=1.0`).
    Two {
        left: usize,
        right: usize,
        frac: f32,
    },
}

/// Spring glide between episode pages (MOTION.md 4.10): a virtual strip stepped by the
/// Schedule's critically damped spring at twice its speed, so repeated keys keep their speed, a
/// held key moves evenly, and a jump across many pages glides only one page width straight to its
/// target.
pub(super) struct PageGlide {
    initialized: bool,
    target_page: usize,
    at: f32,
    speed: f32,
    goal: i32,
    moving: bool,
    last: Option<Instant>,
    last_key: Option<(Instant, i32)>,
    /// Contiguous slot range around `at`..=`goal` mapped to episode page indices.
    slots: HashMap<i32, usize>,
}

impl PageGlide {
    pub(super) fn new() -> Self {
        Self {
            initialized: false,
            target_page: 0,
            at: 0.0,
            speed: 0.0,
            goal: 0,
            moving: false,
            last: None,
            last_key: None,
            slots: HashMap::new(),
        }
    }

    /// Drop state when opening another anime so its initial page snaps without gliding.
    pub(super) fn reset(&mut self) {
        *self = Self::new();
    }

    pub(super) fn target(&self) -> usize {
        self.target_page
    }

    /// Snap to `page` at rest with no motion.
    fn jump(&mut self, page: usize) {
        self.initialized = true;
        self.target_page = page;
        self.at = 0.0;
        self.speed = 0.0;
        self.goal = 0;
        self.moving = false;
        self.last = None;
        self.slots.clear();
        self.slots.insert(0, page);
    }

    /// Reconcile with the shown page before drawing: first draw, progress-driven page
    /// changes or shrinking page counts snap without starting a glide.
    pub(super) fn sync(&mut self, current: usize, page_count: usize) {
        if page_count <= 1 {
            self.jump(0);
            return;
        }
        let max = page_count - 1;
        let current = current.min(max);
        if !self.initialized || self.target_page != current {
            self.jump(current);
            return;
        }
        for page in self.slots.values_mut() {
            *page = (*page).min(max);
        }
    }

    /// Glide to `target` from the current position and velocity. A jump across several pages
    /// from rest glides one page width straight to `target`. Returns `true` when the target
    /// changed.
    pub(super) fn go_to(&mut self, target: usize, page_count: usize, now: Instant) -> bool {
        if page_count <= 1 {
            return false;
        }
        let target = target.min(page_count - 1);
        if target == self.target_page {
            return false;
        }
        let dir: i32 = if target > self.target_page { 1 } else { -1 };
        let new_goal = if !self.moving {
            self.slots.insert(dir, target);
            self.last = Some(now);
            dir
        } else {
            let (vis_lo, vis_hi) = self.visible_slot_pair();
            if self.slots.get(&vis_lo) == Some(&target) {
                vis_lo
            } else if self.slots.get(&vis_hi) == Some(&target) {
                vis_hi
            } else if target.abs_diff(self.target_page) == 1 {
                let cand = self.goal + dir;
                let clashes =
                    (cand == vis_lo || cand == vis_hi) && self.slots.get(&cand) != Some(&target);
                let slot = if clashes {
                    if dir > 0 { vis_hi + 1 } else { vis_lo - 1 }
                } else {
                    cand
                };
                self.slots.insert(slot, target);
                slot
            } else {
                // Multi-page jump mid-flight: place on the nearest off-screen slot so what is
                // currently visible does not pop.
                let slot = if dir > 0 { vis_hi + 1 } else { vis_lo - 1 };
                self.slots.insert(slot, target);
                slot
            }
        };
        self.goal = new_goal;
        self.target_page = target;
        self.moving = true;
        true
    }

    /// Step by `delta` pages (`-1` or `+1`), e.g. from the Prev/Next buttons.
    pub(super) fn step(&mut self, delta: i32, page_count: usize, now: Instant) -> Option<usize> {
        if page_count <= 1 || delta == 0 {
            return None;
        }
        let next = (self.target_page as isize + delta as isize).clamp(0, (page_count - 1) as isize)
            as usize;
        self.go_to(next, page_count, now).then_some(next)
    }

    /// An arrow key (`-1` for Left, `+1` for Right). Held repeats wait until the glide has
    /// nearly arrived (like `Strip::key`), so holding moves evenly and stops soon after.
    pub(super) fn key(&mut self, delta: i32, page_count: usize, now: Instant) -> Option<usize> {
        if page_count <= 1 || delta == 0 {
            return None;
        }
        let repeat = self
            .last_key
            .is_some_and(|(t, d)| d == delta && now.duration_since(t) < KEY_REPEAT);
        self.last_key = Some((now, delta));
        let left = (self.goal as f32 - self.at).abs();
        // A little earlier than the Schedule's 0.6: key repeats come no faster, and waiting for the
        // one after costs a larger part of this shorter glide.
        if repeat && self.moving && left > delta.abs() as f32 * 0.7 {
            return None;
        }
        self.step(delta, page_count, now)
    }

    /// Advance to `now` with `step_px` pixels per page width. Returns `true` while still
    /// moving and needing another frame.
    pub(super) fn tick(&mut self, now: Instant, step_px: f32, reduced: bool) -> bool {
        if !self.moving {
            self.last = None;
            return false;
        }
        if reduced {
            self.jump(self.target_page);
            return false;
        }
        let dt = self
            .last
            .map_or(0.0, |t| now.duration_since(t).as_secs_f32())
            .min(0.1);
        self.last = Some(now);
        if !step_critical_spring(
            &mut self.at,
            &mut self.speed,
            self.goal as f32,
            dt,
            step_px.max(1.0),
            GLIDE_SPRING,
        ) {
            self.jump(self.target_page);
        }
        self.moving
    }

    /// The one page at rest, or the two adjacent pages currently in view while gliding.
    pub(super) fn visible_pages(&self) -> VisiblePages {
        if !self.moving {
            return VisiblePages::One(self.target_page);
        }
        let min_slot = self.slots.keys().copied().min().unwrap_or(self.goal);
        let max_slot = self.slots.keys().copied().max().unwrap_or(self.goal);
        if min_slot == max_slot {
            return VisiblePages::One(self.target_page);
        }
        let (lo, hi) = self.visible_slot_pair();
        let at = self.at.clamp(min_slot as f32, max_slot as f32);
        let frac = (at - lo as f32).clamp(0.0, 1.0);
        let left = self.slots.get(&lo).copied().unwrap_or(self.target_page);
        let right = self.slots.get(&hi).copied().unwrap_or(self.target_page);
        if left == right {
            VisiblePages::One(left)
        } else {
            VisiblePages::Two { left, right, frac }
        }
    }

    fn visible_slot_pair(&self) -> (i32, i32) {
        let min_slot = self.slots.keys().copied().min().unwrap_or(self.goal);
        let max_slot = self.slots.keys().copied().max().unwrap_or(self.goal);
        let at = self.at.clamp(min_slot as f32, max_slot as f32);
        let lo = if at == at.floor() {
            let k = at as i32;
            if (self.goal as f32) < at || k >= max_slot {
                k - 1
            } else {
                k
            }
        } else {
            at.floor() as i32
        }
        .clamp(min_slot, (max_slot - 1).max(min_slot));
        (lo, lo + 1)
    }
}

/// Sync state of one episode's watched mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EpisodeSync {
    Synced,
    Waiting,
    Sending,
    Failed,
}

fn episode_sync(queued: Option<&QueueItem>, n: u32) -> EpisodeSync {
    match queued {
        Some(q) if q.pending_episodes().is_some_and(|r| r.contains(&n)) => {
            if q.in_flight {
                EpisodeSync::Sending
            } else if q.last_error.is_some() {
                EpisodeSync::Failed
            } else {
                EpisodeSync::Waiting
            }
        }
        _ => EpisodeSync::Synced,
    }
}

/// Horizontal offset of a shaking card at `t` (0..1): three damped swings of up to 4 px.
fn shake_offset(t: f32) -> f32 {
    4.0 * (1.0 - t) * (t * 6.0 * PI).sin()
}

/// What clicking an episode card does, for its tooltip (#108, #146).
fn card_hint(
    has_file: bool,
    away: bool,
    upcoming: bool,
    resume_at: Option<f64>,
    download: Option<&EpisodeDownload>,
) -> String {
    if away && !has_file {
        return "Drive offline".into();
    }
    match (has_file, download, resume_at) {
        (true, _, Some(at)) => format!("Resume at {}", clock(at)),
        (true, _, None) => "Play".into(),
        (false, Some(d), _) => d.hint().into(),
        (false, None, _) if upcoming => "Not yet aired".into(),
        (false, None, _) => "Download".into(),
    }
}

/// Whether the episode menu has anything to offer (#303), so right-click opens no empty one:
/// play, the watched mark, Releases or Open folder.
fn has_card_menu(has_file: bool, in_list: bool, aired: bool, has_folder: bool) -> bool {
    has_file || in_list || aired || has_folder
}

/// The episode needs downloading: in the list, aired, not watched and no file (#144). Kept
/// narrow on purpose: people who stream or delete after watching see no flags.
fn not_downloaded(in_list: bool, watched: bool, aired: bool, has_file: bool) -> bool {
    in_list && aired && !watched && !has_file
}

/// The icon and the name of the button for a download that is `paused`, or not.
fn pause_button(paused: bool) -> (Icon, &'static str) {
    if paused {
        (Icon::Download, "Resume download")
    } else {
        (Icon::Pause, "Pause download")
    }
}

/// What the episode menu offers for one card.
#[derive(Clone, Copy)]
struct CardMenu {
    id: AnimeId,
    n: u32,
    in_list: bool,
    progress: u32,
    has_file: bool,
    /// It is in the library, or plays while it downloads.
    plays: bool,
    aired: bool,
    /// Its download, which can wait or go on: whether it is paused.
    pauses: Option<bool>,
    /// The anime has a folder to open (#303).
    has_folder: bool,
    /// Saved position to resume at (#146).
    resume_at: Option<f64>,
}

/// Episode `n` for its releases card.
pub(super) fn episode_ref(anime: &Anime, n: u32) -> EpisodeRef {
    EpisodeRef {
        id: anime.id,
        n,
        last: None,
        label: episode_label(Some(anime), n, None),
        aired: true,
        follows: false,
    }
}

/// The page showing the next episode to watch.
fn default_page(progress: u32, count: u32) -> usize {
    let next = (progress + 1).clamp(1, count.max(1));
    ((next - 1) / PAGE_SIZE) as usize
}

/// The page of episode `n`.
fn page_of(n: u32) -> usize {
    (n.max(1) - 1) as usize / PAGE_SIZE as usize
}

/// What the chips and the minimap show for one page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PageStats {
    first: u32,
    last: u32,
    watched: u32,
    files: u32,
    to_download: u32,
    in_list: bool,
    /// The page's first episode has aired.
    aired: bool,
}

impl PageStats {
    fn watched_share(&self) -> f32 {
        self.watched as f32 / (self.last + 1 - self.first).max(1) as f32
    }
}

/// Per-page counts from the progress (0 when not in the list), the library's episodes (sorted)
/// and the last aired episode: one pass over memory, no queries (#125).
fn page_stats(
    pages: &[(u32, u32)],
    in_list: bool,
    progress: u32,
    files: &[u32],
    away: &[u32],
    aired_upto: u32,
) -> Vec<PageStats> {
    let has = |n: u32| files.binary_search(&n).is_ok();
    pages
        .iter()
        .map(|&(first, last)| {
            let mut s = PageStats {
                first,
                last,
                in_list,
                aired: first <= aired_upto,
                ..Default::default()
            };
            for n in first..=last {
                let watched = in_list && n <= progress;
                let file = has(n);
                s.watched += u32::from(watched);
                s.files += u32::from(file);
                let owned = file || away.binary_search(&n).is_ok();
                s.to_download +=
                    u32::from(not_downloaded(in_list, watched, n <= aired_upto, owned));
            }
            s
        })
        .collect()
}

/// Labelled episodes under the minimap: 1, then every `step` (at most about a dozen labels).
fn minimap_ticks(count: u32) -> Vec<u32> {
    let step = [100, 200, 500, 1000]
        .into_iter()
        .find(|s| count / s <= 12)
        .unwrap_or(1000);
    std::iter::once(1)
        .chain((step..=count).step_by(step as usize))
        .collect()
}

/// Width of each of `pages` minimap segments sharing `width` with the gaps between them.
fn minimap_segment_w(width: f32, pages: usize) -> f32 {
    let n = pages.max(1) as f32;
    ((width - MINIMAP_GAP * (n - 1.0)) / n).max(0.0)
}

/// The episode a "Go to episode" entry names, when it is one of the show's.
fn parse_episode(text: &str, count: u32) -> Option<u32> {
    text.trim()
        .trim_start_matches('#')
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=count).contains(n))
}

/// What the episode section knows about the shown anime: read once per draw, from memory only
/// (#125).
struct Facts<'a> {
    anime: &'a Anime,
    in_list: bool,
    /// The list progress, 0 when not on the list.
    progress: u32,
    /// Episodes in the library, sorted.
    available: Vec<u32>,
    /// Those on a disconnected drive.
    away: Vec<u32>,
    /// The anime has a folder to open (#303).
    has_folder: bool,
    queued: Option<QueueItem>,
    mapping: Option<Arc<AnimeMapping>>,
    today: FuzzyDate,
    count: u32,
    /// The last aired episode: episodes air in order, so it bounds the page counts.
    aired_upto: u32,
}

impl Facts<'_> {
    fn has_file(&self, n: u32) -> bool {
        self.available.binary_search(&n).is_ok()
    }

    fn meta(&self, n: u32) -> Option<&EpisodeMeta> {
        self.mapping.as_deref().and_then(|m| m.episode(n))
    }

    fn air_date(&self, n: u32) -> Option<FuzzyDate> {
        self.meta(n)
            .and_then(|m| m.air_date.as_deref())
            .map(FuzzyDate::parse)
    }

    fn aired_at(&self, n: u32) -> Airing {
        airing(self.anime, n, self.air_date(n), self.today)
    }

    fn watched(&self, n: u32) -> bool {
        self.in_list && n <= self.progress
    }

    /// The next episode to watch, while there is one.
    fn next_episode(&self) -> Option<u32> {
        (self.in_list && self.progress < self.count).then_some(self.progress + 1)
    }
}

/// How the grid of the shown page is laid out.
struct GridLook {
    cols: usize,
    card_w: f32,
    /// The banner's small blurred copy, its aspect, and whether it is the blurred cover.
    backdrop: Option<(gpui::ImageSource, f32, bool)>,
    blur_unwatched: bool,
    reduced: bool,
    /// Cards do not react to the pointer while two pages glide past.
    gliding: bool,
}

impl AnimePage {
    /// The Episodes section: a summary, the page chips or the minimap and pager, the grid of
    /// the shown page and an episode card's menu.
    pub(super) fn anime_episodes(
        &mut self,
        theme: &Theme,
        anime: &Anime,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let facts = self.episode_facts(anime, cx);
        let pages = episode_pages(facts.count, PAGE_SIZE);
        let stats = page_stats(
            &pages,
            facts.in_list,
            facts.progress,
            &facts.available,
            &facts.away,
            facts.aired_upto,
        );
        let summary = episode_summary(theme, &facts, &stats);
        if facts.count == 0 {
            return section_with(theme, "Episodes", summary)
                .child(div().text_color(theme.text_muted).child("No episodes yet"));
        }
        let up_next = default_page(facts.progress, facts.count);
        let current = self.episode_page.unwrap_or(up_next).min(pages.len() - 1);
        // The grid follows its measured width: 3, 4, 6 or 8 columns.
        let measured = self.episode_grid_w.get();
        let grid_w = if measured > 0.0 {
            measured
        } else {
            GRID_W_GUESS
        };
        let step_px = grid_w + GAP_X;
        self.episode_glide.sync(current, pages.len());
        if self
            .episode_glide
            .tick(Instant::now(), step_px, cx.reduce_motion())
        {
            window.request_animation_frame();
        }
        let nav = match pages.len() {
            1 => None,
            n if n <= PAGE_CHIPS_MAX => {
                Some(self.episode_page_chips(theme, current, &stats, up_next, cx))
            }
            _ => Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(self.episode_minimap(theme, current, &stats, facts.count, grid_w, cx))
                    .child(self.episode_pager(
                        theme,
                        current,
                        &pages,
                        up_next,
                        facts.next_episode().unwrap_or(1),
                        window,
                        cx,
                    )),
            ),
        };
        let visible = self.episode_glide.visible_pages();
        let gliding = matches!(visible, VisiblePages::Two { .. });
        tracing::trace!(
            total_pages = pages.len(),
            built_pages = if gliding { 2 } else { 1 },
            ?visible,
            "episode grid"
        );
        let look = self.grid_look(anime, grid_w, gliding, cx);
        self.episode_anchors.borrow_mut().clear();
        let content = match visible {
            VisiblePages::One(page) => {
                self.episode_grid(theme, &facts, pages[page], &look, window, cx)
            }
            VisiblePages::Two { left, right, frac } => {
                let left_grid = self
                    .episode_grid(theme, &facts, pages[left], &look, window, cx)
                    .flex_none()
                    .w(px(grid_w));
                let right_grid = self
                    .episode_grid(theme, &facts, pages[right], &look, window, cx)
                    .flex_none()
                    .w(px(grid_w));
                // On whole device pixels, so card lines and text move as one (as on the Schedule).
                let scale = window.scale_factor();
                let x = ((-frac * step_px) * scale).round() / scale;
                let track = div()
                    .relative()
                    .left(px(x))
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(GAP_X))
                    .child(left_grid)
                    .child(right_grid);
                // Keep the 4 px up-next outline unclipped top and bottom while clipping sideways.
                // The flex row takes the taller of the two pages so nothing below jumps.
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .py(px(layout::SPACE_XS))
                    .my(px(-layout::SPACE_XS))
                    .overflow_hidden()
                    .child(track)
                    // Over the cards while gliding: they neither light up nor take clicks.
                    .child(div().absolute().inset_0().occlude())
            }
        };
        let grid = self.measured_grid(content, cx);
        let menu = self.episode_card_menu(theme, &facts, cx);
        section_with(theme, "Episodes", summary)
            .children(nav)
            .child(grid)
            .children(menu)
    }

    /// The list progress, library files, queue, AniZip mapping and episode count of `anime`.
    fn episode_facts<'a>(&self, anime: &'a Anime, cx: &App) -> Facts<'a> {
        let id = anime.id;
        let state = self.state.read(cx);
        let row = state.row(id);
        let in_list = row.is_some();
        let progress = row.map_or(0, |r| r.entry.progress);
        let mut available: Vec<u32> = state
            .library()
            .map(|l| l.episodes(id).to_vec())
            .unwrap_or_default();
        available.sort_unstable();
        available.dedup();
        let queued = in_list.then(|| state.queue_item(id).cloned()).flatten();
        let mapping = self
            .mapping
            .as_ref()
            .filter(|(m, _)| *m == id)
            .map(|(_, m)| m.clone());
        let known = mapping
            .as_ref()
            .map_or(0, |m| m.main_episode_count())
            .max(available.last().copied().unwrap_or(0));
        let mut facts = Facts {
            anime,
            in_list,
            progress,
            available,
            away: state.library().map_or_else(Vec::new, |l| l.away(id)),
            has_folder: state.has_anime_folder(id),
            queued,
            mapping,
            today: AppState::today(),
            count: episode_count(anime, progress, known),
            aired_upto: 0,
        };
        facts.aired_upto = (1..=facts.count)
            .rev()
            .find(|&n| !matches!(facts.aired_at(n), Airing::Upcoming { .. }))
            .unwrap_or(0);
        facts
    }

    /// Columns, card width and the backdrop for cards without a still.
    fn grid_look(&self, anime: &Anime, grid_w: f32, gliding: bool, cx: &App) -> GridLook {
        let cols = columns_for(grid_w);
        let state = self.state.read(cx);
        let backdrop = {
            let (url, blur) = match (&anime.banner_url, &anime.cover_url) {
                (Some(b), _) => (Some(b.as_str()), false),
                (None, Some(c)) => (Some(c.as_str()), true),
                (None, None) => (None, false),
            };
            url.and_then(|u| state.banner.backdrop(u, blur))
                .map(|(image, aspect)| (image, aspect, blur))
        };
        GridLook {
            cols,
            card_w: card_width(grid_w, cols),
            backdrop,
            blur_unwatched: state.settings.appearance.blur_unwatched_stills,
            reduced: cx.reduce_motion(),
            gliding,
        }
    }

    /// Screen bounds of episode `episode`'s Releases button when it is on screen right now.
    pub(crate) fn visible_episode_anchor(
        &self,
        id: AnimeId,
        episode: u32,
    ) -> Option<(EpisodeRef, Bounds<Pixels>)> {
        if self.shown != Some(id) {
            return None;
        }
        let anchors = self.episode_anchors.borrow();
        let (of, place) = anchors.get(&episode)?;
        let at = place.get();
        in_view(at, self.scroll.bounds()).then(|| (of.clone(), at))
    }

    /// The cards of episodes `first..=last`.
    fn episode_grid(
        &self,
        theme: &Theme,
        facts: &Facts,
        (first, last): (u32, u32),
        look: &GridLook,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut grid = div()
            .grid()
            .grid_cols(look.cols as u16)
            .gap_x(px(GAP_X))
            .gap_y(px(GAP_Y));
        for (i, n) in (first..=last).enumerate() {
            grid = grid.child(self.episode_card_el(theme, facts, look, i, n, window, cx));
        }
        grid
    }

    /// The card of episode `n`, the `i`th on its page.
    #[allow(clippy::too_many_arguments)]
    fn episode_card_el(
        &self,
        theme: &Theme,
        facts: &Facts,
        look: &GridLook,
        i: usize,
        n: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = facts.anime.id;
        let upcoming = matches!(facts.aired_at(n), Airing::Upcoming { .. });
        let file = facts.has_file(n);
        let away = facts.away.binary_search(&n).is_ok();
        let resume = self.state.read(cx).resume_position(id, n);
        let offer = self
            .state
            .read(cx)
            .episode_offer(id, n, file, away, upcoming);
        let click = offer.click;
        let sync = if facts.in_list {
            episode_sync(facts.queued.as_ref(), n)
        } else {
            EpisodeSync::Synced
        };
        let key = SharedString::from(format!("anime-ep-card-{n}"));
        let hover = if look.gliding {
            0.0
        } else {
            hover_amount(&key, window, cx)
        };
        let model = self.episode_card_model(facts, look, i, n, resume, &offer, hover, cx);
        let place = Place::default();
        let of = episode_ref(facts.anime, n);
        // A click plays what comes in, so the corner pauses it; right click has Releases.
        let pauses = (offer.download.as_ref()).filter(|_| offer.loading.is_some());
        let pauses = pauses.map(|d| matches!(d, EpisodeDownload::Running { paused: true, .. }));
        // On disk or on a disconnected drive there is nothing to fetch: right click has Releases.
        let corner = if let Some(paused) = pauses {
            Some(self.pause_corner(theme, id, n, paused, cx))
        } else {
            (!look.gliding && !file && !away && of.has_card(self.state.read(cx))).then(|| {
                self.episode_anchors
                    .borrow_mut()
                    .insert(n, (of.clone(), place.clone()));
                self.releases_corner(theme, n, &of, &place, cx)
            })
        };
        let slots = EpisodeCardSlots {
            sync: self.episode_sync_icon(theme, id, n, sync, cx),
            overlay: self.flash_overlay(theme, n, look.reduced),
            corner,
            corner_rests: pauses == Some(true),
        };
        let has_menu = has_card_menu(file, facts.in_list, !upcoming, facts.has_folder);
        let resume_at = self.state.read(cx).resumes_at(id, n);
        let tip = card_tip(facts, n, resume_at, &offer);
        let pick_of = of.clone();
        let pick_place = place.clone();
        let card = div()
            .id(("anime-ep-card", n as usize))
            .relative()
            .min_w_0()
            .on_hover(hover_listener(key, window))
            .when(!look.gliding, |el| {
                el.tooltip(text_tooltip(tip))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.episode_menu = None;
                        this.episode_flash = None;
                        match click {
                            EpisodeClick::Play => {
                                this.state.update(cx, |s, cx| s.play_episode(id, n, cx));
                            }
                            EpisodeClick::Pick => {
                                cx.emit(AnimePageEvent::Releases(pick_of.clone(), pick_place.get()))
                            }
                            EpisodeClick::Download => this
                                .state
                                .update(cx, |s, cx| s.click_download(id, n, None, cx)),
                            EpisodeClick::Nothing => {
                                // A new key per click restarts the animation.
                                let key = this.episode_shake.map_or(0, |(_, k)| k + 1);
                                this.episode_shake = Some((n, key));
                            }
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.episode_menu = has_menu.then_some((n, ev.position));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
            })
            .child(episode_card(theme, &model, slots));
        // The last shaken card keeps its wrapper after the shake settles: dropping it would
        // change the card's element id between mouse down and up and lose the click.
        match self.episode_shake {
            Some((s, key)) if s == n => card
                .with_animation(("anime-ep-shake", key), Animation::new(SHAKE), |el, t| {
                    el.relative().left(px(shake_offset(t)))
                })
                .into_any_element(),
            _ => card.into_any_element(),
        }
    }

    /// What the card of episode `n` shows: title, caption, image, action and progress.
    #[allow(clippy::too_many_arguments)]
    fn episode_card_model(
        &self,
        facts: &Facts,
        look: &GridLook,
        i: usize,
        n: u32,
        resume: Option<seiton_store::EpisodePosition>,
        offer: &EpisodeOffer,
        hover: f32,
        cx: &mut Context<Self>,
    ) -> EpisodeCardModel {
        let id = facts.anime.id;
        let meta = facts.meta(n);
        let aired = facts.aired_at(n);
        let upcoming = matches!(aired, Airing::Upcoming { .. });
        let watched = facts.watched(n);
        let file = facts.has_file(n);
        let title = meta.and_then(|m| m.best_title());
        let caption = episode_caption(aired, facts.air_date(n));
        let still = episode_image(
            &self.state,
            EpisodeImage {
                id,
                n,
                still_url: meta
                    .and_then(|m| m.image.as_deref())
                    .filter(|u| !u.is_empty()),
                has_file: file,
                blur: look.blur_unwatched && !watched,
                large: false,
            },
            cx,
        );
        EpisodeCardModel {
            number: n,
            title: title
                .map_or_else(|| format!("Episode {n}"), str::to_owned)
                .into(),
            // The same words as Home's shelves: which episodes you could play right now. One
            // you started says what is left instead.
            caption: if file {
                let left = self.state.read(cx).time_left(id, n);
                match (caption.is_empty(), left) {
                    (true, None) => "On disk".into(),
                    (false, None) => format!("{caption} \u{b7} on disk").into(),
                    (true, Some(left)) => left.into(),
                    (false, Some(left)) => format!("{caption} \u{b7} {left}").into(),
                }
            } else {
                caption.into()
            },
            art: episode_art(still, look, i),
            watched,
            playing: self.state.read(cx).now.is_playing(id, n),
            up_next: facts.next_episode() == Some(n),
            not_downloaded: not_downloaded(
                facts.in_list,
                watched,
                !upcoming,
                file || facts.away.contains(&n),
            ),
            action: offer.action,
            loading: offer.loading,
            // What is on a disconnected drive has nothing to press.
            ringless: !file && facts.away.contains(&n),
            progress: match &offer.download {
                Some(d) if offer.loading.is_none() => d.progress(),
                _ if watched => Some(1.0),
                _ => resume.map(|p| p.fraction()),
            },
            width: look.card_w,
            hover,
        }
    }

    /// The button in the card's corner that lets the download of episode `n` wait, or go on.
    fn pause_corner(
        &self,
        theme: &Theme,
        id: AnimeId,
        n: u32,
        paused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (glyph, tip) = pause_button(paused);
        icon_button_inline(theme, glyph, true)
            .id(("anime-ep-pause", n as usize))
            .tooltip(text_tooltip(tip))
            .size(px(26.0))
            .bg(grey(0).opacity(0.65))
            .text_color(grey(255))
            .on_click(cx.listener(move |this, _, _, cx| {
                // The card under it must not play too.
                cx.stop_propagation();
                this.state
                    .update(cx, |s, cx| s.click_download(id, n, None, cx));
            }))
            .into_any_element()
    }

    /// The button in the card's corner that opens the releases of episode `n`.
    fn releases_corner(
        &self,
        theme: &Theme,
        n: u32,
        of: &EpisodeRef,
        place: &Place,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let of = of.clone();
        let at = place.clone();
        let button = releases_button(theme, ("anime-ep-releases", n as usize))
            .size(px(26.0))
            .bg(grey(0).opacity(0.65))
            .text_color(grey(255))
            .on_click(cx.listener(move |_, _, _, cx| {
                // The card under it must not download too.
                cx.stop_propagation();
                cx.emit(AnimePageEvent::Releases(of.clone(), at.get()));
            }));
        div()
            .relative()
            .child(track(place))
            .child(button)
            .into_any_element()
    }

    /// The ring on the card "Go to episode" jumped to.
    fn flash_overlay(&self, theme: &Theme, n: u32, reduced: bool) -> Option<AnyElement> {
        match self.episode_flash {
            Some((f, k)) if f == n => Some(if reduced {
                flash_ring(theme).into_any_element()
            } else {
                flash_ring(theme)
                    .with_animation(("anime-ep-flash", k), Animation::new(FLASH), |el, t| {
                        // Hold, then fade.
                        el.opacity(1.0 - ((t - 0.4) / 0.6).clamp(0.0, 1.0))
                    })
                    .into_any_element()
            }),
            _ => None,
        }
    }

    /// The grid with a layer that measures it while painting: a new width draws the page
    /// again with the right columns, and Go to episode learns where the grid starts.
    fn measured_grid(&self, grid: Div, cx: &Context<Self>) -> Div {
        let y_cell = self.episode_grid_y.clone();
        let page_scroll = self.scroll.clone();
        div()
            .relative()
            .w_full()
            .min_w_0()
            .child(grid)
            .child(super::anime::measure_width(self.episode_grid_w.clone(), cx))
            .child(
                canvas(
                    move |bounds, _, _| {
                        // The grid's top in content coordinates: window y, minus the
                        // viewport's top, plus how far the page is scrolled.
                        y_cell.set(
                            f32::from(bounds.origin.y)
                                - f32::from(page_scroll.bounds().origin.y)
                                - f32::from(page_scroll.offset().y),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }

    /// The open episode card menu, if any.
    fn episode_card_menu(
        &self,
        theme: &Theme,
        facts: &Facts,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (n, position) = self.episode_menu?;
        let id = facts.anime.id;
        let releases = episode_ref(facts.anime, n);
        let spec = CardMenu {
            id,
            n,
            in_list: facts.in_list,
            progress: facts.progress,
            has_file: facts.has_file(n),
            plays: facts.has_file(n) || self.state.read(cx).can_stream(id, n),
            aired: !matches!(facts.aired_at(n), Airing::Upcoming { .. }),
            pauses: match self.state.read(cx).episode_download(id, n) {
                Some(EpisodeDownload::Running { paused, .. }) if !facts.has_file(n) => Some(paused),
                _ => None,
            },
            has_folder: facts.has_folder,
            resume_at: self.state.read(cx).resumes_at(id, n),
        };
        self.episode_menu(theme, spec, releases, position, cx)
    }

    /// The sync state of a card's watched mark (#144): an icon with the words in its tooltip.
    /// A failed update's icon is the Retry button.
    fn episode_sync_icon(
        &self,
        theme: &Theme,
        id: AnimeId,
        n: u32,
        sync: EpisodeSync,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let muted = sync_color(theme, false);
        let el = match sync {
            EpisodeSync::Synced => return None,
            EpisodeSync::Waiting => div()
                .id(("anime-ep-sync", n as usize))
                .child(icon(Icon::Cloud).size(px(12.0)).text_color(muted))
                .tooltip(text_tooltip("Waiting to sync"))
                .into_any_element(),
            EpisodeSync::Sending => div()
                .id(("anime-ep-sync", n as usize))
                .child(
                    icon(Icon::Sync)
                        .size(px(12.0))
                        .text_color(muted)
                        .with_animation(
                            ("anime-ep-sending", n as usize),
                            Animation::new(Duration::from_millis(900)).repeat(),
                            |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
                        ),
                )
                .tooltip(text_tooltip("Sending\u{2026}"))
                .into_any_element(),
            EpisodeSync::Failed => {
                let warn = sync_color(theme, true);
                div()
                    .id(("anime-ep-retry", n as usize))
                    .p(px(2.0))
                    .rounded(px(layout::RADIUS_SM))
                    .cursor_pointer()
                    .hover(|s| s.bg(ink(0.10)))
                    .child(icon(Icon::Warning).size(px(12.0)).text_color(warn))
                    .tooltip(text_tooltip("Sync failed \u{b7} click to retry"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // The card under it must not play or search too.
                        cx.stop_propagation();
                        this.state.read(cx).services.sync.retry_now(id);
                        cx.notify();
                    }))
                    .into_any_element()
            }
        };
        Some(el)
    }

    /// Episode count, number of pages and the default (up-next) page of the shown anime.
    fn episode_page_bounds(&self, cx: &App) -> Option<(u32, usize, usize)> {
        let id = self.shown?;
        let state = self.state.read(cx);
        let anime = state
            .row(id)
            .map(|r| r.anime.clone())
            .or_else(|| self.anime(id))?;
        let progress = state.row(id).map_or(0, |r| r.entry.progress);
        let known = self
            .mapping_for(id)
            .map_or(0, |m| m.main_episode_count())
            .max(
                state
                    .library()
                    .map_or(0, |l| l.episodes(id).iter().copied().max().unwrap_or(0)),
            );
        let count = episode_count(&anime, progress, known);
        let pages = episode_pages(count, PAGE_SIZE).len();
        Some((count, pages, default_page(progress, count)))
    }

    /// Left/Right arrow keys on the anime page: flip episode pages like on the Schedule.
    pub(crate) fn episode_key(&mut self, step: Step, cx: &mut Context<Self>) {
        if self.has_open_overlay() {
            return;
        }
        let delta = match step {
            Step::Left => -1,
            Step::Right => 1,
            Step::Up | Step::Down => return,
        };
        let Some((_, page_count, up_next)) = self.episode_page_bounds(cx) else {
            return;
        };
        if page_count <= 1 {
            return;
        }
        let current = self.episode_page.unwrap_or(up_next).min(page_count - 1);
        self.episode_glide.sync(current, page_count);
        if let Some(target) = self.episode_glide.key(delta, page_count, Instant::now()) {
            self.episode_page = Some(target);
            cx.notify();
        }
    }

    /// Glide straight to episode page `target` (chips, minimap, First/Last, Up next, Go to).
    fn go_to_episode_page(&mut self, target: usize, cx: &mut Context<Self>) {
        let Some((_, page_count, up_next)) = self.episode_page_bounds(cx) else {
            return;
        };
        if page_count <= 1 {
            return;
        }
        let current = self.episode_page.unwrap_or(up_next).min(page_count - 1);
        self.episode_menu = None;
        self.episode_glide.sync(current, page_count);
        if self.episode_glide.go_to(target, page_count, Instant::now()) {
            self.episode_page = Some(self.episode_glide.target());
            cx.notify();
        }
    }

    /// Glide by `delta` pages (`-1` or `+1`) from the Prev/Next pager buttons.
    fn step_episode_page(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some((_, page_count, up_next)) = self.episode_page_bounds(cx) else {
            return;
        };
        if page_count <= 1 {
            return;
        }
        let current = self.episode_page.unwrap_or(up_next).min(page_count - 1);
        self.episode_menu = None;
        self.episode_glide.sync(current, page_count);
        if let Some(target) = self.episode_glide.step(delta, page_count, Instant::now()) {
            self.episode_page = Some(target);
            cx.notify();
        }
    }

    /// "Go to episode" (#144): jump to the page of the typed episode and flash its card.
    pub(super) fn go_to_episode(&mut self, cx: &mut Context<Self>) {
        let Some((count, _, _)) = self.episode_page_bounds(cx) else {
            return;
        };
        let field = self.episode_goto.clone();
        let Some(n) = parse_episode(&field.read(cx).value(), count) else {
            return;
        };
        self.go_to_episode_page(page_of(n), cx);
        let key = self.episode_flash.map_or(0, |(_, k)| k + 1);
        self.episode_flash = Some((n, key));
        // Bring the grid into view smoothly; the card then flashes (MOTION.md 4.10).
        let top = self.episode_grid_y.get();
        if top > 0.0 {
            seiton_ui::scroll::glide_to("anime-scroll", &self.scroll, -(top - 96.0).max(0.0), cx);
        }
        cx.notify();
    }

    /// The right-click menu of an episode card (#108): play or resume, mark watched up to it or
    /// unwatched from it, find torrents for it and open the anime's folder.
    fn episode_menu(
        &self,
        theme: &Theme,
        spec: CardMenu,
        releases: EpisodeRef,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let CardMenu {
            id,
            n,
            in_list,
            progress,
            has_file,
            plays,
            aired,
            pauses,
            has_folder,
            resume_at,
        } = spec;
        let item = |key: &'static str, glyph: Icon, label: String| {
            menu_row(theme, false)
                .id(key)
                .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                .child(label)
        };
        let close = |this: &mut AnimePage| this.episode_menu = None;
        let mut actions: Vec<AnyElement> = Vec::new();
        if plays {
            let label = match resume_at {
                Some(at) => format!("Resume at {}", clock(at)),
                None => "Play".into(),
            };
            actions.push(
                item("ep-menu-play", Icon::Play, label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.state.update(cx, |s, cx| s.play_episode(id, n, cx));
                    }))
                    .into_any_element(),
            );
            if resume_at.is_some() {
                actions.push(
                    item("ep-menu-play-start", Icon::Play, "Play from start".into())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            close(this);
                            this.state
                                .update(cx, |s, cx| s.play_episode_from(id, n, false, cx));
                        }))
                        .into_any_element(),
                );
            }
        }
        // Progress edits keep the page where it is, even when the next episode moves off it.
        let current = self.episode_page;
        let stay = move |this: &mut AnimePage| {
            if current.is_none() {
                this.episode_page = Some(page_of(n));
            }
        };
        if in_list {
            if n > progress {
                actions.push(
                    item(
                        "ep-menu-watched",
                        Icon::Check,
                        "Mark watched to here".into(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        stay(this);
                        this.state.update(cx, |s, cx| s.set_episode(id, n, cx));
                    }))
                    .into_any_element(),
                );
            } else {
                actions.push(
                    item(
                        "ep-menu-unwatched",
                        Icon::Minus,
                        "Mark unwatched from here".into(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        stay(this);
                        this.state.update(cx, |s, cx| s.set_episode(id, n - 1, cx));
                    }))
                    .into_any_element(),
                );
            }
        }
        if let Some(paused) = pauses {
            let (glyph, label) = pause_button(paused);
            actions.push(
                item("ep-menu-pause", glyph, label.into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.state
                            .update(cx, |s, cx| s.click_download(id, n, None, cx));
                    }))
                    .into_any_element(),
            );
        }
        if aired {
            actions.push(
                item("ep-menu-releases", Icon::Magnet, "Releases".into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        let at = Bounds::new(position, Default::default());
                        cx.emit(AnimePageEvent::Releases(releases.clone(), at));
                    }))
                    .into_any_element(),
            );
        }
        let mut folder: Vec<AnyElement> = Vec::new();
        if has_folder {
            folder.push(
                item("ep-menu-folder", Icon::Folder, "Open folder".into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.state.update(cx, |s, cx| s.open_folder(id, cx));
                    }))
                    .into_any_element(),
            );
        }
        let mut danger: Vec<AnyElement> = Vec::new();
        if has_file
            && let Some(path) = self
                .state
                .read(cx)
                .library()
                .and_then(|l| l.find_episode(id, n))
                .map(std::path::Path::to_path_buf)
        {
            danger.push(
                menu_row_danger(theme)
                    .id("ep-menu-delete-file")
                    .child(icon(Icon::Trash).size(px(14.0)))
                    .child("Delete file\u{2026}")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        cx.emit(AnimePageEvent::DeleteFile(path.clone()));
                    }))
                    .into_any_element(),
            );
        }
        let rows = join_sections(vec![actions, folder, danger], || {
            menu_separator().into_any_element()
        });
        if rows.is_empty() {
            return None;
        }
        let card = popover_card(theme)
            .w(px(250.0))
            .child(menu_heading(theme, &format!("Episode {n}")))
            .children(rows);
        Some(
            deferred(
                anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        div()
                            .id("episode-menu")
                            .occlude()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.episode_menu = None;
                                cx.notify();
                            }))
                            .child(frosted(layout::CARD_RADIUS, card)),
                    ),
            )
            .priority(1)
            .into_any_element(),
        )
    }

    /// Short shows: a row of page ranges, each underlined by the share watched and dotted when
    /// it has episodes to download, and back to the next episode.
    fn episode_page_chips(
        &self,
        theme: &Theme,
        current: usize,
        stats: &[PageStats],
        up_next: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let (muted, text) = (theme.text_muted, theme.text);
        let mut chips = Vec::with_capacity(stats.len());
        for (i, s) in stats.iter().enumerate() {
            let watched = s.watched_share();
            chips.push(
                div()
                    .id(("anime-ep-page", i))
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(8.0))
                    // Room under the label for the progress track, inside the chip: on the
                    // chip's edge it read as a selected-tab underline.
                    .pt(px(3.0))
                    .pb(px(8.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .cursor_pointer()
                    .map(|el| {
                        if i == current {
                            el.bg(ink(0.10)).text_color(text)
                        } else {
                            el.text_color(muted)
                        }
                    })
                    .hover(move |s| s.bg(ink(0.06)).text_color(text))
                    .child(format!("{}–{}", s.first, s.last))
                    .when(s.to_download > 0, |el| {
                        el.child(div().size(px(4.0)).rounded_full().bg(text))
                    })
                    .child(
                        div()
                            .absolute()
                            .left(px(8.0))
                            .right(px(8.0))
                            .bottom(px(4.0))
                            .h(px(2.0))
                            .rounded_full()
                            .bg(ink(0.08))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .w(gpui::relative(watched))
                                    .bg(theme.accent),
                            ),
                    )
                    .tooltip(text_tooltip(page_tip(s)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.go_to_episode_page(i, cx);
                    })),
            );
        }
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            // Tall enough for the Up next button, so the grid below stays put when it appears (#348).
            .min_h(ui_size(layout::CONTROL_H))
            .children(chips)
            .child(div().flex_1())
            .when(current != up_next, |el| {
                el.child(self.up_next_button(theme, up_next, cx))
            })
    }

    /// Long shows: one segment per page showing what was watched, what is on disk and what is
    /// left to download, with episode ticks under it (#144). `width` is the grid's.
    fn episode_minimap(
        &self,
        theme: &Theme,
        current: usize,
        stats: &[PageStats],
        count: u32,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        // Segments get their width outright: a hundred flexible ones were most of the page's
        // layout time on every scrolled frame.
        let segment_w = minimap_segment_w(width, stats.len());
        let mut bar = div()
            .h(px(MINIMAP_H))
            .w_full()
            .flex()
            .flex_row()
            .gap(px(MINIMAP_GAP));
        for (i, s) in stats.iter().enumerate() {
            bar = bar.child(
                div()
                    .id(("anime-ep-map", i))
                    .relative()
                    .flex_none()
                    .w(px(segment_w))
                    .h_full()
                    .rounded(px(layout::RADIUS_SM))
                    .overflow_hidden()
                    .bg(ink(0.08))
                    .cursor_pointer()
                    .when(!s.aired, |el| el.opacity(0.4))
                    .hover(|el| el.bg(ink(0.18)))
                    // The fills carry the segment's corners (see `seiton_ui::clip`).
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(gpui::relative(s.watched_share()))
                            .rounded_l(px(layout::RADIUS_SM))
                            .when(s.watched_share() >= 1.0, |el| {
                                el.rounded_r(px(layout::RADIUS_SM))
                            })
                            .bg(theme.accent_strong),
                    )
                    .when(s.files > 0, |el| {
                        // The strip is the bottom border of a box the segment's size, so it
                        // bends with the corners (a 3 px tall box can't hold a 4 px radius).
                        el.child(
                            clip::layer(layout::RADIUS_SM)
                                .border_b(px(3.0))
                                .border_color(theme.warning),
                        )
                    })
                    .when(s.to_download > 0, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(2.0))
                                .right(px(2.0))
                                .size(px(4.0))
                                .rounded_full()
                                .bg(grey(255)),
                        )
                    })
                    .when(i == current, |el| {
                        el.child(
                            clip::layer(layout::RADIUS_SM)
                                .border_2()
                                .border_color(theme.solid),
                        )
                    })
                    .tooltip(text_tooltip(page_tip(s)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.go_to_episode_page(i, cx);
                    })),
            );
        }
        let mut ticks = div().relative().w_full().h(ui_size(14.0));
        for n in minimap_ticks(count) {
            ticks = ticks.child(
                div()
                    .absolute()
                    .top_0()
                    .left(gpui::relative((n - 1) as f32 / count as f32))
                    .text_size(ui_size(layout::TEXT_TINY))
                    .text_color(theme.text_faint)
                    .child(n.to_string()),
            );
        }
        div().flex().flex_col().gap(px(3.0)).child(bar).child(ticks)
    }

    /// Page through long shows: first/previous/next/last, then "Go to episode" and back to the
    /// next episode.
    #[allow(clippy::too_many_arguments)]
    fn episode_pager(
        &self,
        theme: &Theme,
        current: usize,
        pages: &[(u32, u32)],
        up_next: usize,
        next: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let last_page = pages.len() - 1;
        let (first, last) = pages[current];
        let go_to = |key: &'static str,
                     glyph: Icon,
                     tip: &'static str,
                     to: usize,
                     enabled: bool,
                     cx: &mut Context<Self>| {
            icon_button(theme, glyph, enabled)
                .id(key)
                .size(px(28.0))
                .tooltip(text_tooltip(tip))
                .when(enabled, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.go_to_episode_page(to, cx);
                    }))
                })
        };
        let step_by = |key: &'static str,
                       glyph: Icon,
                       tip: &'static str,
                       delta: i32,
                       enabled: bool,
                       cx: &mut Context<Self>| {
            icon_button(theme, glyph, enabled)
                .id(key)
                .size(px(28.0))
                .tooltip(text_tooltip(tip))
                .when(enabled, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.step_episode_page(delta, cx);
                    }))
                })
        };
        let arrows = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(go_to(
                "anime-ep-first",
                Icon::ArrowLeft,
                "First page",
                0,
                current > 0,
                cx,
            ))
            .child(step_by(
                "anime-ep-prev",
                Icon::ChevronLeft,
                "Previous page",
                -1,
                current > 0,
                cx,
            ))
            .child(
                div()
                    .min_w(px(150.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .child(format!("Episodes {first}–{last}")),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(format!("Page {} of {}", current + 1, pages.len())),
                    ),
            )
            .child(step_by(
                "anime-ep-next",
                Icon::ChevronRight,
                "Next page",
                1,
                current < last_page,
                cx,
            ))
            .child(go_to(
                "anime-ep-last",
                Icon::ArrowRight,
                "Last page",
                last_page,
                current < last_page,
                cx,
            ));
        // The placeholder suggests the next episode.
        let field = self.episode_goto.clone();
        if self.episode_goto_hint.replace(next) != next {
            let hint = SharedString::from(next.to_string());
            field.update(cx, |f, cx| f.set_placeholder(hint, window, cx));
        }
        let goto = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .child("Jump to")
            .child(div().w(px(80.0)).child(text_input(theme, &field)));
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(12.0))
            .min_h(ui_size(layout::CONTROL_H))
            .mt(px(4.0))
            .child(arrows)
            .child(div().flex_1())
            .child(goto)
            .when(current != up_next, |el| {
                el.child(self.up_next_button(theme, up_next, cx))
            })
    }

    /// Back to the page of the next episode to watch.
    fn up_next_button(
        &self,
        theme: &Theme,
        up_next: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        seiton_ui::button::btn_ghost(theme, "Up next")
            .id("anime-ep-up-next")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.go_to_episode_page(up_next, cx);
            }))
    }
}

/// "3 of 12 watched · 5 in your library · 2 to download".
fn episode_summary(theme: &Theme, facts: &Facts, stats: &[PageStats]) -> Div {
    let to_download: u32 = stats.iter().map(|s| s.to_download).sum();
    let mut summary = Vec::new();
    if facts.count > 0 && facts.in_list {
        summary.push(format!("{} of {} watched", facts.progress, facts.count));
    }
    if !facts.available.is_empty() {
        summary.push(format!("{} on disk", facts.available.len()));
    }
    if to_download > 0 {
        summary.push(format!("{to_download} to download"));
    }
    div()
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_faint)
        .child(summary.join(" · "))
}

/// The tooltip of episode `n`'s card: its title and what a click does.
fn card_tip(facts: &Facts, n: u32, resume_at: Option<f64>, offer: &EpisodeOffer) -> String {
    let tip = match facts.meta(n).and_then(|m| m.best_title()) {
        Some(t) => format!("Episode {n}: {t}"),
        None => format!("Episode {n}"),
    };
    let upcoming = matches!(facts.aired_at(n), Airing::Upcoming { .. });
    format!(
        "{tip}\n{}",
        card_hint(
            facts.has_file(n) || offer.plays(),
            facts.away.contains(&n),
            upcoming,
            resume_at,
            offer.download.as_ref()
        )
    )
}

/// A card's caption: when it airs, or the date it aired.
pub(super) fn episode_caption(aired: Airing, date: Option<FuzzyDate>) -> String {
    match aired {
        Airing::Upcoming { at: Some(at) } => {
            format!("Airs {}", format_relative_time(at, AppState::now(), ""))
        }
        Airing::Upcoming { at: None } => "Not yet aired".into(),
        Airing::Aired | Airing::Unknown => date
            .filter(|d| !d.is_empty())
            .map_or_else(String::new, |d| d.display("")),
    }
}

/// What the `i`th card of a page shows: its still, else a slice of the backdrop.
fn episode_art(still: Option<gpui::ImageSource>, look: &GridLook, i: usize) -> EpisodeArt {
    let cols = look.cols;
    match (still, &look.backdrop) {
        (Some(s), _) => EpisodeArt::Still(s),
        (None, Some((image, aspect, blur))) => EpisodeArt::Backdrop {
            image: image.clone(),
            aspect: *aspect,
            // The banner spreads over the row; the blurred cover is centred per card.
            slice: if *blur || cols < 2 {
                0.5
            } else {
                (i % cols) as f32 / (cols - 1) as f32
            },
            span: if *blur { 1.0 } else { cols as f32 },
        },
        (None, None) => EpisodeArt::Empty,
    }
}

/// "Episodes 1105–1128" and its counts, for a chip or minimap segment.
fn page_tip(s: &PageStats) -> String {
    let mut parts = Vec::new();
    if s.in_list {
        parts.push(format!("{} watched", s.watched));
    }
    if s.files > 0 {
        parts.push(format!("{} on disk", s.files));
    }
    if s.to_download > 0 {
        parts.push(format!("{} to download", s.to_download));
    }
    if !s.aired {
        parts = vec!["Not yet aired".into()];
    }
    if parts.is_empty() {
        format!("Episodes {}–{}", s.first, s.last)
    } else {
        format!("Episodes {}–{}\n{}", s.first, s.last, parts.join(" · "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::{AnimeId, DirtyFields, EntryPatch};
    use seiton_store::QueueAction;

    fn queued(base: u32, progress: u32) -> QueueItem {
        QueueItem {
            id: 1,
            anime_id: AnimeId(1),
            action: QueueAction::Update,
            dirty: DirtyFields::PROGRESS,
            patch: EntryPatch {
                progress: Some(progress),
                ..Default::default()
            },
            created_at: 0,
            updated_at: 0,
            attempts: 0,
            last_error: None,
            next_attempt_at: 0,
            in_flight: false,
            in_flight_action: None,
            base_progress: Some(base),
            failed_permanently: false,
        }
    }

    #[test]
    fn only_episodes_of_the_queued_change_are_pending() {
        let mut q = queued(3, 5);
        assert_eq!(episode_sync(Some(&q), 3), EpisodeSync::Synced);
        assert_eq!(episode_sync(Some(&q), 4), EpisodeSync::Waiting);
        assert_eq!(episode_sync(Some(&q), 5), EpisodeSync::Waiting);
        assert_eq!(episode_sync(None, 5), EpisodeSync::Synced);
        q.last_error = Some("offline".into());
        assert_eq!(episode_sync(Some(&q), 5), EpisodeSync::Failed);
        q.in_flight = true;
        assert_eq!(episode_sync(Some(&q), 5), EpisodeSync::Sending);
    }

    #[test]
    fn the_shake_settles() {
        assert_eq!(shake_offset(0.0), 0.0);
        assert!(shake_offset(1.0 / 12.0) > 3.0);
        assert!(shake_offset(1.0).abs() < 1e-5);
    }

    #[test]
    fn the_next_episode_picks_the_page() {
        assert_eq!(default_page(0, 1184), 0);
        assert_eq!(default_page(14, 1184), 0);
        assert_eq!(default_page(15, 1184), 1);
        // One Piece at episode 1120: the next one, 1121, is on the page of 1111-1125.
        assert_eq!(default_page(1120, 1184), 74);
        assert_eq!(episode_pages(1184, PAGE_SIZE)[74], (1111, 1125));
        assert_eq!(default_page(1184, 1184), 78);
        assert_eq!(default_page(5, 0), 0);
        assert_eq!(page_of(1121), 74);
        assert_eq!(page_of(15), 0);
        assert_eq!(page_of(16), 1);
    }

    #[test]
    fn only_unwatched_aired_episodes_in_the_list_need_downloading() {
        assert!(not_downloaded(true, false, true, false));
        // Watched and deleted afterwards: normal, not flagged.
        assert!(!not_downloaded(true, true, true, false));
        // Not aired, or already on disk.
        assert!(!not_downloaded(true, false, false, false));
        assert!(!not_downloaded(true, false, true, true));
        // Not in the list: no marks at all.
        assert!(!not_downloaded(false, false, true, false));
    }

    #[test]
    fn the_hint_says_what_a_click_does() {
        assert_eq!(card_hint(true, false, false, None, None), "Play");
        assert_eq!(
            card_hint(true, false, false, Some(755.0), None),
            "Resume at 12:35"
        );
        assert_eq!(card_hint(false, false, false, None, None), "Download");
        assert_eq!(card_hint(false, false, true, None, None), "Not yet aired");
        assert_eq!(card_hint(false, true, false, None, None), "Drive offline");
        let failed = EpisodeDownload::Failed {
            job: 1,
            reason: None,
        };
        assert_eq!(card_hint(false, false, false, None, Some(&failed)), "Retry");
    }

    #[test]
    fn an_upcoming_episode_of_an_unlisted_anime_has_no_menu() {
        assert!(!has_card_menu(false, false, false, false));
        assert!(has_card_menu(true, false, false, false));
        assert!(has_card_menu(false, true, false, false));
        assert!(has_card_menu(false, false, true, false));
        assert!(has_card_menu(false, false, false, true));
    }

    #[test]
    fn page_stats_count_watched_files_and_downloads() {
        let pages = episode_pages(40, PAGE_SIZE);
        // Watched to 18, files 1-5 and 19-21, aired to 32.
        let files: Vec<u32> = (1..=5).chain(19..=21).collect();
        let s = page_stats(&pages, true, 18, &files, &[], 32);
        assert_eq!(s.len(), 3);
        assert_eq!((s[0].watched, s[0].files, s[0].to_download), (15, 5, 0));
        // 16-30: 16-18 watched; 19-21 on disk; 22-30 aired without a file.
        assert_eq!((s[1].watched, s[1].files, s[1].to_download), (3, 3, 9));
        // 31-40: 31-32 aired, the rest not yet.
        assert_eq!((s[2].watched, s[2].to_download, s[2].aired), (0, 2, true));
        assert!((s[1].watched_share() - 0.2).abs() < 1e-6);
        // Not in the list: nothing watched, nothing to download.
        let s = page_stats(&pages, false, 30, &files, &[], 50);
        assert_eq!((s[1].watched, s[1].to_download, s[1].files), (0, 0, 3));
        // A page that has not aired.
        let s = page_stats(&pages, true, 0, &[], &[7], 30);
        assert!(!s[2].aired);
        assert_eq!(s[0].to_download, 14, "7 is on a disconnected drive");
    }

    #[test]
    fn chips_up_to_eight_pages_then_the_minimap() {
        // 8 pages of 15 = 120 episodes still get chips.
        assert_eq!(episode_pages(120, PAGE_SIZE).len(), PAGE_CHIPS_MAX);
        assert_eq!(episode_pages(121, PAGE_SIZE).len(), PAGE_CHIPS_MAX + 1);
    }

    #[test]
    fn minimap_ticks_and_go_to_episode() {
        assert_eq!(minimap_ticks(250), [1, 100, 200]);
        assert_eq!(
            minimap_ticks(1184),
            [1, 100, 200, 300, 400, 500, 600, 700, 800, 900, 1000, 1100]
        );
        assert_eq!(minimap_ticks(3000), [1, 500, 1000, 1500, 2000, 2500, 3000]);
        assert_eq!(parse_episode(" 1121 ", 1184), Some(1121));
        assert_eq!(parse_episode("#5", 1184), Some(5));
        assert_eq!(parse_episode("0", 1184), None);
        assert_eq!(parse_episode("1185", 1184), None);
        assert_eq!(parse_episode("abc", 1184), None);
    }

    #[test]
    fn minimap_segments_share_the_width() {
        // 79 pages of One Piece over 790 px: 78 gaps of 2, the rest split evenly.
        let w = minimap_segment_w(790.0, 79);
        assert!((w * 79.0 + MINIMAP_GAP * 78.0 - 790.0).abs() < 0.01);
        assert_eq!(minimap_segment_w(100.0, 1), 100.0);
        assert_eq!(minimap_segment_w(10.0, 200), 0.0);
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn settle_glide(g: &mut PageGlide, t: &mut Instant) -> usize {
        let mut frames = 0;
        for _ in 0..2000 {
            *t += ms(16);
            frames += 1;
            if !g.tick(*t, 700.0, false) {
                return frames;
            }
        }
        panic!("the episode glide never came to rest");
    }

    #[test]
    fn arrow_keys_step_pages_and_stop_at_the_ends() {
        let mut g = PageGlide::new();
        let mut t = Instant::now();
        g.sync(0, 5);
        assert_eq!(g.visible_pages(), VisiblePages::One(0));

        // At the first page, Left does nothing.
        assert_eq!(g.key(-1, 5, t), None);
        assert_eq!(g.visible_pages(), VisiblePages::One(0));

        // Right glides 0 -> 1.
        assert_eq!(g.key(1, 5, t), Some(1));
        t += ms(80);
        assert!(g.tick(t, 700.0, false));
        match g.visible_pages() {
            VisiblePages::Two { left, right, frac } => {
                assert_eq!((left, right), (0, 1));
                assert!(frac > 0.0 && frac < 1.0, "{frac}");
            }
            other => panic!("expected two gliding pages, got {other:?}"),
        }
        settle_glide(&mut g, &mut t);
        assert_eq!(g.visible_pages(), VisiblePages::One(1));

        // Left glides 1 -> 0, with page 0 entering from the left.
        t += ms(200);
        assert_eq!(g.key(-1, 5, t), Some(0));
        t += ms(80);
        assert!(g.tick(t, 700.0, false));
        match g.visible_pages() {
            VisiblePages::Two { left, right, frac } => {
                assert_eq!((left, right), (0, 1));
                assert!(frac > 0.0 && frac < 1.0, "{frac}");
            }
            other => panic!("expected two gliding pages, got {other:?}"),
        }
        settle_glide(&mut g, &mut t);
        assert_eq!(g.visible_pages(), VisiblePages::One(0));

        // At the last page, Right does nothing.
        g.sync(4, 5);
        assert_eq!(g.key(1, 5, t), None);
        assert_eq!(g.visible_pages(), VisiblePages::One(4));

        // A single-page show ignores both keys.
        g.sync(0, 1);
        assert_eq!(g.key(1, 1, t), None);
        assert_eq!(g.key(-1, 1, t), None);
    }

    #[test]
    fn repeated_key_keeps_position_and_speed() {
        let mut g = PageGlide::new();
        let mut t = Instant::now();
        g.sync(0, 10);
        assert_eq!(g.key(1, 10, t), Some(1));
        for _ in 0..6 {
            t += ms(16);
            g.tick(t, 700.0, false);
        }
        let pos_before = g.at;
        let speed_before = g.speed;
        assert!(pos_before > 0.2 && speed_before > 1.0);

        // Second press (> 60 ms later) moves on from here with the same speed.
        t += ms(20);
        assert_eq!(g.key(1, 10, t), Some(2));
        assert_eq!(g.at, pos_before);
        assert_eq!(g.speed, speed_before);

        settle_glide(&mut g, &mut t);
        assert_eq!(g.target(), 2);
        assert_eq!(g.visible_pages(), VisiblePages::One(2));
    }

    #[test]
    fn reversing_mid_flight_turns_around_without_jumping() {
        let mut g = PageGlide::new();
        let mut t = Instant::now();
        g.sync(0, 10);
        assert_eq!(g.key(1, 10, t), Some(1));
        t += ms(90);
        g.tick(t, 700.0, false);
        let pos_before = g.at;
        let speed_before = g.speed;
        assert_eq!(g.key(-1, 10, t), Some(0));
        assert_eq!(g.at, pos_before);
        assert_eq!(g.speed, speed_before);
        settle_glide(&mut g, &mut t);
        assert_eq!(g.visible_pages(), VisiblePages::One(0));
    }

    /// Half the time the Schedule needs for the same distance.
    #[test]
    fn glides_twice_as_fast_as_the_schedule() {
        let frame = Duration::from_millis(2);
        let mut g = PageGlide::new();
        let mut t = Instant::now();
        g.sync(0, 10);
        g.key(1, 10, t);
        let mut glide = 0_i32;
        while g.moving {
            t += frame;
            g.tick(t, 700.0, false);
            glide += 1;
        }
        let (mut at, mut speed, mut schedule) = (0.0, 0.0, 0_i32);
        while step_critical_spring(&mut at, &mut speed, 1.0, 0.002, 700.0, SPRING) {
            schedule += 1;
        }
        assert!((schedule - 2 * glide).abs() <= 4, "{glide} and {schedule}");
    }

    #[test]
    fn held_key_moves_evenly_and_stops_soon_after() {
        let mut g = PageGlide::new();
        let mut t = Instant::now();
        g.sync(0, 79);
        for _ in 0..30 {
            g.key(1, 79, t);
            t += ms(33);
            g.tick(t, 700.0, false);
        }
        let at_release = g.at;
        let target_at_release = g.target();
        // A second of holding: about twice the Schedule's 7.
        assert!(
            (12..=16).contains(&target_at_release),
            "{target_at_release}"
        );
        assert!(g.goal as f32 - at_release < 1.7);
        settle_glide(&mut g, &mut t);
        assert_eq!(g.target(), target_at_release);
        assert_eq!(g.visible_pages(), VisiblePages::One(target_at_release));
    }

    #[test]
    fn multi_page_jump_glides_one_width_and_builds_only_two_pages_on_one_piece() {
        let pages = episode_pages(1184, PAGE_SIZE);
        assert_eq!(pages.len(), 79);
        let mut g = PageGlide::new();
        let mut t = Instant::now();
        g.sync(0, pages.len());
        assert_eq!(g.visible_pages(), VisiblePages::One(0));

        // Jump straight from page 0 to the last page (78): one page width, only pages 0 and 78.
        assert!(g.go_to(78, pages.len(), t));
        assert_eq!(g.goal, 1);
        let mut max_built = 0usize;
        for _ in 0..2000 {
            t += ms(16);
            let moving = g.tick(t, 700.0, false);
            match g.visible_pages() {
                VisiblePages::Two { left, right, .. } => {
                    assert_eq!((left, right), (0, 78));
                    max_built = max_built.max(2);
                }
                VisiblePages::One(p) => {
                    assert!(!moving);
                    assert_eq!(p, 78);
                    break;
                }
            }
        }
        assert_eq!(max_built, 2);
        assert_eq!(g.visible_pages(), VisiblePages::One(78));
    }

    #[test]
    fn progress_change_and_reduced_motion_do_not_glide() {
        let mut g = PageGlide::new();
        let mut t = Instant::now();
        g.sync(0, 10);
        // Progress moved default_page from 0 to 1: sync snaps without gliding.
        g.sync(1, 10);
        assert_eq!(g.visible_pages(), VisiblePages::One(1));
        assert!(!g.tick(t, 700.0, false));

        // With reduced motion, a key press snaps immediately on tick.
        assert_eq!(g.key(1, 10, t), Some(2));
        t += ms(16);
        assert!(!g.tick(t, 700.0, true));
        assert_eq!(g.visible_pages(), VisiblePages::One(2));
    }
}
