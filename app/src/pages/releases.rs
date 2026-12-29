//! The releases of one episode (#438), in a card below its button: the star keeps the group,
//! quality and kind of a release for the show, the arrow downloads. On the Schedule it also has
//! the show's automatic downloads switch.
//!
//! The [`Shell`] draws the card, so it can open from the Schedule, the anime page and a menu.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Render, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Transformation, Window, anchored,
    canvas, deferred, div, percentage, point, prelude::FluentBuilder as _, px,
};
use seiton_core::{Anime, AnimeId, MediaFormat};
use seiton_matching::ParsedData;
use seiton_torrent::DownloadResult;
use seiton_torrent::download::{DownloadRequest, same_release};
use seiton_torrent::pick::{Want, labels};
use seiton_torrent::search::{ProviderTorrent, TorrentPreview};
use seiton_ui::button::{icon_button, icon_button_inline};
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::frost::frosted;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::menu::popover_card;
use seiton_ui::theme::{Theme, layout, wash, wash_level};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::{tabular, ui_size};

use crate::episode_downloads::RowDownloadState;
use crate::shell::Shell;
use crate::state::AppState;

/// Wide enough for a group name with its quality and what differs ("H.264 · NF").
const CARD_W: f32 = 400.0;
const ROW_H: f32 = 36.0;
/// Rows in view before the list scrolls.
const ROWS: f32 = 6.0;
/// Space below the trigger button before the releases card opens.
const GAP: f32 = 6.0;
const PAD_X: f32 = 14.0;
const BUTTON: f32 = 28.0;
/// Trailing column width when a row shows a download state ("62%", "Queued", "On hold", "Failed").
const STATE_W: f32 = 54.0;
pub(crate) const PREFER_HINT: &str = "Prefer for this show";

/// Short download state label ("62%", "Queued", "On hold", "Failed") shared by the Releases card
/// and Find torrents.
pub(crate) fn row_state_label(theme: &Theme, st: &RowDownloadState) -> Div {
    let color = if st.danger {
        theme.danger
    } else if st.warning {
        theme.warning
    } else if st.active {
        theme.accent
    } else {
        theme.text_muted
    };
    div()
        .flex_none()
        .whitespace_nowrap()
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_weight(gpui::FontWeight::MEDIUM)
        .font_features(tabular())
        .text_color(color)
        .child(st.label.clone())
}

/// Tabular muted file size cell shared by the Releases card and Find torrents.
pub(crate) fn release_size(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .font_features(tabular())
        .child(text.into())
}

/// Seeders count with rotated arrow shared by the Releases card and Find torrents.
pub(crate) fn release_seeds(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    seeders: i64,
) -> Stateful<Div> {
    let count = match seeders {
        ..0 => "?".into(),
        n => n.to_string(),
    };
    div()
        .id(id)
        .flex_none()
        .w(px(52.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(layout::SPACE_XS))
        .tooltip(text_tooltip("Seeds"))
        .child(
            icon(Icon::ArrowRight)
                .size(px(12.0))
                .text_color(theme.text_faint)
                .with_transformation(Transformation::rotate(percentage(0.75))),
        )
        .child(release_size(theme, count))
}

/// Release group (or its whole name without one) with the quality and what differs from the
/// others beside it. The group gives way when it does not fit.
fn release_name(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    t: &ProviderTorrent,
    label: String,
) -> Div {
    let group = t.release_group.trim();
    let name = if group.is_empty() { &t.name } else { group };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(layout::SPACE_XS_SM))
        .child(web_link(id, name.to_string(), t.link.clone()))
        .children(release_facts(theme, t, label))
}

/// The quality of a release and what tells it from the others of its group (`pick::labels`),
/// shared by the Releases card and Find torrents.
pub(crate) fn release_facts(
    theme: &Theme,
    t: &ProviderTorrent,
    label: String,
) -> impl Iterator<Item = Div> + use<> {
    let color = theme.text_faint;
    [t.resolution.trim().to_string(), label]
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(move |s| {
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(color)
                .child(s)
        })
}

/// An episode, or a show that came out at once.
#[derive(Clone, Debug, PartialEq)]
pub struct EpisodeRef {
    pub id: AnimeId,
    /// The episode, or the first one of the show.
    pub n: u32,
    /// The last episode of a show that came out at once.
    pub last: Option<u32>,
    /// "Ep 5", "Ep 1–10" or "Movie".
    pub label: SharedString,
    pub aired: bool,
    /// It is on My list of the Schedule, so it can download by itself.
    pub follows: bool,
}

impl EpisodeRef {
    /// Whether the card has anything to show: releases once aired, or the show's automatic
    /// downloads switch in the header while it is followed on the Schedule.
    pub fn has_card(&self, state: &AppState) -> bool {
        self.aired || (self.follows && state.torrent.settings.automatic.enabled)
    }
}

/// What an episode is called where there is little room.
pub(super) fn episode_label(anime: Option<&Anime>, n: u32, last: Option<u32>) -> SharedString {
    match last {
        Some(last) => format!("Ep {n}\u{2013}{last}").into(),
        None if anime.is_some_and(|a| a.format == Some(MediaFormat::Movie)) => "Movie".into(),
        None => format!("Ep {n}").into(),
    }
}

impl AppState {
    /// Whether the show takes releases like this one: the star is on.
    pub(super) fn is_starred(&self, id: AnimeId, t: &ProviderTorrent) -> bool {
        let show = self.torrent.shows.get(&id);
        show.is_some_and(|s| s.wishes.starred(t))
    }

    /// A click on the star: take the group, quality and kind of this release for the show from
    /// now on, or no longer.
    pub(super) fn toggle_star(&mut self, id: AnimeId, t: &ProviderTorrent, cx: &mut Context<Self>) {
        let torrents = &self.services.torrents;
        if self.is_starred(id, t) {
            torrents.prefer_release(id, "", "");
        } else {
            torrents.prefer_like(id, t);
        }
        self.show_changed(cx);
    }
}

/// Whether a release can have the star: not when nobody put their name on it.
pub(crate) fn can_star(t: &ProviderTorrent) -> bool {
    !t.release_group.trim().is_empty()
}

/// The star button, filled while the release is preferred.
pub(crate) fn star_button(theme: &Theme, on: bool) -> Div {
    let glyph = if on { Icon::StarFilled } else { Icon::Star };
    icon_button(theme, glyph, true).when(on, |el| el.text_color(theme.accent))
}

/// The button that opens the card on an episode card of the anime page.
/// Uses [`icon_button_inline`] so hovering it keeps the card under it hovered.
pub(super) fn releases_button(theme: &Theme, id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    icon_button_inline(theme, Icon::Magnet, true)
        .id(id)
        .tooltip(text_tooltip("Releases"))
}

/// Where the card's trigger button was drawn.
pub(super) type Place = Rc<Cell<Bounds<Pixels>>>;

/// Whether the button drawn at `at` can be seen in the scrolling page `view`: a card that opens
/// by itself must not come out of nowhere.
pub(super) fn in_view(at: Bounds<Pixels>, view: Bounds<Pixels>) -> bool {
    at.size.width > px(0.0) && view.contains(&at.center())
}

/// Keeps where its parent (which must be `relative`) is drawn in `place`.
pub(super) fn track(place: &Place) -> impl IntoElement + use<> {
    let place = place.clone();
    canvas(move |at, _, _| place.set(at), |_, _, _, _| {})
        .absolute()
        .inset_0()
}

/// Where the card goes: below `at`, right-aligned with the button (or at the click point for a
/// zero-size context menu anchor), clamped inside the window.
fn card_position(at: Bounds<Pixels>, window_w: Pixels) -> Point<Pixels> {
    let margin = px(layout::SPACE_SM);
    let max_x = (window_w - px(CARD_W) - margin).max(margin);
    let (raw_x, y) = if at.size.width > px(0.0) {
        (at.right() - px(CARD_W), at.bottom() + px(GAP))
    } else {
        (at.left(), at.top() + px(GAP))
    };
    point(raw_x.clamp(margin, max_x), y)
}

// ---- the card ----------------------------------------------------------------------------------------

enum Found {
    Searching,
    Releases(Rows),
    Failed(SharedString),
}

/// The releases in the card, with what tells them apart.
#[derive(Default)]
struct Rows {
    list: Vec<TorrentPreview>,
    /// The release that is downloading, when it is not in `list`.
    job: Option<Box<TorrentPreview>>,
    /// Of `list`, then of `job`.
    labels: Vec<String>,
}

impl Rows {
    fn new(list: Vec<TorrentPreview>, job: Option<&DownloadRequest>) -> Self {
        let job = job
            .filter(|job| !list.iter().any(|t| is_job(job, &t.torrent)))
            .map(job_release);
        let mut all = list;
        let shown = all.len();
        all.extend(job);
        let labels = labels(&all);
        let job = (all.len() > shown)
            .then(|| all.pop())
            .flatten()
            .map(Box::new);
        Rows {
            list: all,
            job,
            labels,
        }
    }

    fn label(&self, ix: usize) -> String {
        self.labels.get(ix).cloned().unwrap_or_default()
    }
}

/// Whether `t` is what `job` downloads.
fn is_job(job: &DownloadRequest, t: &ProviderTorrent) -> bool {
    let hash = crate::episode_downloads::provider_torrent_hash(t);
    same_release(
        job.effective_hash().as_deref(),
        &job.link,
        hash.as_deref(),
        &t.item.link,
    )
}

/// A download as a release, as far as its name says.
fn job_release(job: &DownloadRequest) -> TorrentPreview {
    let quality = match seiton_matching::extract_resolution_int(&job.title) {
        0 => String::new(),
        h => format!("{h}p"),
    };
    TorrentPreview {
        torrent: ProviderTorrent {
            name: job.title.clone(),
            release_group: ParsedData::parse(&job.title).release_group.trim().into(),
            resolution: quality,
            link: job.info_link.clone().unwrap_or_default(),
            ..Default::default()
        },
        episode: None,
        range: None,
        episodes: Vec::new(),
    }
}

/// What the card asks of the [`Shell`].
#[derive(Clone, Debug)]
pub enum ReleasesEvent {
    FindTorrents(AnimeId, u32),
    Close,
}

pub struct Releases {
    state: Entity<AppState>,
    of: EpisodeRef,
    title: SharedString,
    at: Bounds<Pixels>,
    found: Found,
    torrents_seen: u64,
    /// When true (#400, #401), picking a release also stars its group preference and starts
    /// streaming playback right away.
    play_on_pick: bool,
}

impl EventEmitter<ReleasesEvent> for Releases {}

impl Releases {
    pub fn new(
        state: Entity<AppState>,
        of: EpisodeRef,
        at: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&state, |this, state, cx| {
            let version = state.read(cx).torrent.version;
            if std::mem::replace(&mut this.torrents_seen, version) != version {
                state.update(cx, |s, cx| s.poll_transfers(cx));
                this.follow_job(cx);
                cx.notify();
            }
        })
        .detach();
        let title = state.read(cx).display_title(of.id).into();
        let torrents_seen = state.read(cx).torrent.version;
        let mut this = Self {
            state,
            of,
            title,
            at,
            found: Found::Releases(Rows::default()),
            torrents_seen,
            play_on_pick: false,
        };
        if this.of.aired {
            this.search(cx);
        }
        this
    }

    fn want(of: &EpisodeRef, svc: &seiton_torrent::TorrentService) -> Want {
        match of.last {
            Some(last) => Want::Show(last),
            None => svc.want_episode(of.id, of.n),
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.found = Found::Searching;
        let svc = self.state.read(cx).services.torrents.clone();
        let of = self.of.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            let want = Self::want(&of, &svc);
            svc.releases(of.id, want).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.found = match result {
                    Ok(Ok(list)) => {
                        let job = this.active(cx).map(|(job, _)| job);
                        Found::Releases(Rows::new(list, job.as_ref()))
                    }
                    Ok(Err(e)) => Found::Failed(e.into()),
                    Err(e) => Found::Failed(e.to_string().into()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// The unfinished download of what the card is about.
    fn active(&self, cx: &App) -> Option<(DownloadRequest, RowDownloadState)> {
        let (first, last) = (self.of.n, self.of.last.unwrap_or(self.of.n));
        let state = self.state.read(cx);
        let active = state.replaceable_download_for(self.of.id, first, last);
        active.map(|(job, st)| (job.clone(), st))
    }

    /// Another download than when the list came needs a row and labels of its own.
    fn follow_job(&mut self, cx: &App) {
        let job = self.active(cx).map(|(job, _)| job);
        let Found::Releases(rows) = &mut self.found else {
            return;
        };
        let title = |job: &DownloadRequest| {
            let listed = rows.list.iter().any(|t| is_job(job, &t.torrent));
            (!listed).then(|| job.title.clone())
        };
        let shown = rows.job.as_ref().map(|t| &t.torrent.name);
        if job.as_ref().and_then(title).as_ref() != shown {
            *rows = Rows::new(std::mem::take(&mut rows.list), job.as_ref());
        }
    }

    /// Configure this card to star the chosen release's group and start streaming it (#400).
    pub fn with_play_on_pick(mut self, yes: bool) -> Self {
        self.play_on_pick = yes;
        self
    }

    fn download(&mut self, t: &TorrentPreview, allow_replace: bool, cx: &mut Context<Self>) {
        let of = &self.of;
        let play_on_pick = self.play_on_pick;
        let result = self.state.update(cx, |s, cx| {
            if play_on_pick && can_star(&t.torrent) {
                s.services.torrents.prefer_like(of.id, &t.torrent);
                s.show_changed(cx);
            }
            let svc = &s.services.torrents;
            let res = svc.download_release_checked(of.id, Self::want(of, svc), t, allow_replace);
            s.torrent.no_match.remove(&(of.id, of.n));
            s.torrent.downloads = svc.downloads();
            s.torrent.version += 1;
            if play_on_pick && matches!(res, DownloadResult::Queued(_)) {
                let expected_hash = crate::episode_downloads::provider_torrent_hash(&t.torrent);
                s.wait_and_stream_episode(
                    of.id,
                    of.n,
                    t.torrent.name.clone(),
                    expected_hash,
                    None,
                    cx,
                );
            }
            cx.notify();
            res
        });
        if result != DownloadResult::NeedsConfirmReplace {
            cx.emit(ReleasesEvent::Close);
        }
    }

    fn header(&self, theme: &Theme, follows: bool, cx: &mut Context<Self>) -> Div {
        let id = self.of.id;
        let title = div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(cut_text(self.title.clone())),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(self.of.label.clone()),
            );
        let shows = &self.state.read(cx).torrent.shows;
        let on = shows.get(&id).is_none_or(|s| s.downloads);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XS))
            .pl(px(PAD_X))
            .pr(px(layout::SPACE_SM_MD))
            .py(px(layout::SPACE_SM_MD))
            .child(title)
            .child(
                icon_button(theme, Icon::Search, true)
                    .size(px(BUTTON))
                    .id("releases-find")
                    .tooltip(text_tooltip("Find torrents"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.emit(ReleasesEvent::FindTorrents(this.of.id, this.of.n));
                    })),
            )
            .when(follows, |el| {
                let glyph = if on {
                    Icon::Download
                } else {
                    Icon::DownloadOff
                };
                el.child(
                    div()
                        .id("releases-automatic")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(layout::SPACE_SM))
                        .pl(px(layout::SPACE_XS_SM))
                        .cursor_pointer()
                        .tooltip(text_tooltip("Automatic downloads"))
                        .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                        .child(toggle_switch(theme, "releases-automatic-knob", on))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.edit_show(id, |s| s.downloads = !on, cx);
                            });
                        })),
                )
            })
    }

    /// The star of a row, or its place when it cannot have one.
    fn star(
        &self,
        id: impl Into<gpui::ElementId>,
        theme: &Theme,
        t: &ProviderTorrent,
        cx: &mut Context<Self>,
    ) -> Div {
        let show = self.of.id;
        let star = can_star(t).then(|| {
            let t = t.clone();
            star_button(theme, self.state.read(cx).is_starred(show, &t))
                .size(px(BUTTON))
                .id(id)
                .tooltip(text_tooltip(PREFER_HINT))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.toggle_star(show, &t, cx));
                }))
        });
        div().flex_none().size(px(BUTTON)).children(star)
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        theme: &Theme,
        ix: usize,
        t: &TorrentPreview,
        label: String,
        active_state: Option<&RowDownloadState>,
        has_active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picked = t.clone();
        let trailing: AnyElement = if let Some(st) = active_state {
            row_state_label(theme, st).into_any_element()
        } else if self.play_on_pick {
            icon_button(theme, Icon::Play, true)
                .size(px(BUTTON))
                .id(("release-play", ix))
                .tooltip(text_tooltip("Play"))
                .on_click(cx.listener(move |this, _, _, cx| this.download(&picked, true, cx)))
                .into_any_element()
        } else if has_active {
            icon_button(theme, Icon::Replace, true)
                .size(px(BUTTON))
                .id(("release-replace", ix))
                .tooltip(text_tooltip("Replace"))
                .on_click(cx.listener(move |this, _, _, cx| this.download(&picked, true, cx)))
                .into_any_element()
        } else {
            icon_button(theme, Icon::Download, true)
                .size(px(BUTTON))
                .id(("release-download", ix))
                .tooltip(text_tooltip("Download"))
                .on_click(cx.listener(move |this, _, _, cx| this.download(&picked, false, cx)))
                .into_any_element()
        };
        let trailing_w = if has_active { STATE_W } else { BUTTON };
        div()
            .flex_none()
            .h(px(ROW_H))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XS_SM))
            .pl(px(layout::SPACE_SM))
            .pr(px(layout::SPACE_SM_MD))
            .hover(|s| s.bg(wash(wash_level::HOVER)))
            .child(self.star(("release-star", ix), theme, &t.torrent, cx))
            .child(release_name(theme, ("release-page", ix), &t.torrent, label))
            .child(
                release_size(theme, t.torrent.formatted_size.clone()).pl(px(layout::SPACE_XS_SM)),
            )
            .child(release_seeds(
                theme,
                ("release-seeds", ix),
                t.torrent.seeders,
            ))
            .child(
                div()
                    .flex_none()
                    .w(px(trailing_w))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .child(trailing),
            )
            .into_any_element()
    }

    /// First row for the release that is downloading, when it is not among the search results.
    fn active_job_row(
        &self,
        theme: &Theme,
        t: &ProviderTorrent,
        label: String,
        st: &RowDownloadState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex_none()
            .h(px(ROW_H))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XS_SM))
            .pl(px(layout::SPACE_SM))
            .pr(px(layout::SPACE_SM_MD))
            .hover(|s| s.bg(wash(wash_level::HOVER)))
            .child(self.star("release-active-star", theme, t, cx))
            .child(release_name(theme, "release-active-page", t, label))
            .child(
                div()
                    .flex_none()
                    .w(px(STATE_W))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .child(row_state_label(theme, st)),
            )
            .into_any_element()
    }

    fn list(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let line = |child: AnyElement| {
            div()
                .h(px(ROW_H + 12.0))
                .px(px(PAD_X))
                .flex()
                .items_center()
                .justify_center()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child(child)
                .into_any_element()
        };
        match &self.found {
            Found::Searching => {
                line(spinner("releases-spinner", 16.0, theme.text_muted).into_any_element())
            }
            Found::Failed(e) => line(
                div()
                    .truncate()
                    .child(cut_text(e.clone()))
                    .into_any_element(),
            ),
            Found::Releases(found) => {
                let active = self.active(cx);
                if found.list.is_empty() && active.is_none() {
                    return line("No releases".into_any_element());
                }
                let mut rows: Vec<AnyElement> = Vec::with_capacity(found.list.len() + 1);
                if let Some(((_, st), t)) = active.as_ref().zip(found.job.as_ref()) {
                    let label = found.label(found.list.len());
                    rows.push(self.active_job_row(theme, &t.torrent, label, st, cx));
                }
                for (ix, t) in found.list.iter().enumerate() {
                    let row_state = active
                        .as_ref()
                        .filter(|(job, _)| is_job(job, &t.torrent))
                        .map(|(_, st)| st);
                    let label = found.label(ix);
                    rows.push(self.row(theme, ix, t, label, row_state, active.is_some(), cx));
                }
                div()
                    .id("releases-list")
                    .max_h(px(ROWS * ROW_H + 8.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .py(px(layout::SPACE_XS))
                    .children(rows)
                    .into_any_element()
            }
        }
    }
}

/// Open an http(s) URL in the browser.
pub(super) fn open_web_url(url: &str, cx: &mut App) {
    if url.starts_with("http") {
        cx.open_url(url);
    }
}

/// Text that opens `url` in the browser, underlined under the pointer; plain without one.
pub(super) fn web_link(
    id: impl Into<gpui::ElementId>,
    text: impl Into<SharedString>,
    url: String,
) -> Stateful<Div> {
    let opens = url.starts_with("http");
    div()
        .id(id)
        .min_w_0()
        .truncate()
        .child(cut_text(text))
        .when(opens, |el| {
            el.cursor_pointer()
                .hover(|s| s.underline())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    open_web_url(&url, cx);
                })
        })
}

impl Render for Releases {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let automatic = self.state.read(cx).torrent.settings.automatic.enabled;
        let follows = self.of.follows && automatic;
        let line = || div().flex_none().h(px(1.0)).bg(theme.border);
        let mut card = popover_card(&theme)
            .w(px(CARD_W))
            .p_0()
            .gap_0()
            .child(self.header(&theme, follows, cx));
        if self.of.aired {
            card = card.child(line()).child(self.list(&theme, cx));
        }
        // As `menu::float`, but it closes through an event.
        let scrim = anchored().position(Point::default()).child(
            div()
                .id("releases-scrim")
                .size(
                    window
                        .viewport_size()
                        .width
                        .max(window.viewport_size().height),
                )
                .occlude()
                .on_any_mouse_down(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(ReleasesEvent::Close);
                })),
        );
        let card = anchored()
            .position(card_position(self.at, window.viewport_size().width))
            .snap_to_window_with_margin(px(8.0))
            .child(seiton_ui::motion::menu_in(
                "releases-in",
                div()
                    .occlude()
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(frosted(layout::CARD_RADIUS, card)),
            ));
        deferred(div().child(scrim).child(card)).priority(1)
    }
}

impl Shell {
    /// Show the releases of an episode below `at`.
    pub(crate) fn open_releases(
        &mut self,
        of: EpisodeRef,
        at: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_releases_mode(of, at, false, window, cx);
    }

    /// Show the releases of an episode with optional instant-stream mode (#400, #401).
    pub(crate) fn open_releases_mode(
        &mut self,
        of: EpisodeRef,
        at: Bounds<Pixels>,
        play_on_pick: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.clone();
        let card = cx.new(|cx| Releases::new(state, of, at, cx).with_play_on_pick(play_on_pick));
        cx.subscribe_in(&card, window, |this, _, ev, window, cx| {
            this.releases = None;
            if let ReleasesEvent::FindTorrents(id, n) = *ev {
                this.open_find_torrents(id, Some(n), window, cx);
            }
            cx.notify();
        })
        .detach();
        self.releases = Some(card);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_opens_below_the_button_inside_the_window() {
        let btn = |x: f32| Bounds {
            origin: point(px(x), px(200.0)),
            size: gpui::size(px(120.0), px(32.0)),
        };
        // Right-aligned under the button: 600 + 120 - 400 = 320, y = 200 + 32 + 6 = 238.
        assert_eq!(
            card_position(btn(600.0), px(1320.0)),
            point(px(320.0), px(238.0))
        );
        // Near left edge: clamped to 8 px margin.
        assert_eq!(
            card_position(btn(40.0), px(1320.0)),
            point(px(8.0), px(238.0))
        );
        // Near right edge: clamped so right edge stays 8 px inside window.
        assert_eq!(
            card_position(btn(1300.0), px(1320.0)),
            point(px(1320.0 - CARD_W - 8.0), px(238.0))
        );
        // Zero-size anchor (context menu): starts at click x, clamped to window.
        let click = Bounds::new(point(px(1200.0), px(300.0)), Default::default());
        assert_eq!(
            card_position(click, px(1320.0)),
            point(px(1320.0 - CARD_W - 8.0), px(306.0))
        );
    }

    #[test]
    fn a_button_scrolled_away_is_not_in_view() {
        let view = Bounds::new(
            point(px(240.0), px(40.0)),
            gpui::size(px(1000.0), px(800.0)),
        );
        let btn =
            |x: f32, y: f32| Bounds::new(point(px(x), px(y)), gpui::size(px(120.0), px(32.0)));
        assert!(in_view(btn(600.0, 400.0), view));
        // Under the title bar, below the foot, and behind the sidebar.
        assert!(!in_view(btn(600.0, 10.0), view));
        assert!(!in_view(btn(600.0, 900.0), view));
        assert!(!in_view(btn(60.0, 400.0), view));
        assert!(!in_view(Bounds::default(), view));
    }

    fn release(name: &str, hash: u32) -> TorrentPreview {
        let mut t = job_release(&DownloadRequest {
            title: name.into(),
            ..Default::default()
        });
        t.torrent.info_hash = format!("{hash:040x}");
        t
    }

    /// The release that downloads is compared with the others, also when the search did not
    /// find it.
    #[test]
    fn the_download_is_told_apart_from_the_list() {
        let avc = "[Erai-raws] Show - 05 [1080p CR WEB-DL AVC AAC]";
        let hevc = "[Erai-raws] Show - 05 [1080p CR WEBRip HEVC AAC]";
        let list = || vec![release(avc, 1), release("[A] Show - 05 (1080p)", 2)];
        let job = |title: &str, hash: u32| DownloadRequest {
            title: title.into(),
            info_hash: Some(format!("{hash:040x}")),
            ..Default::default()
        };
        assert_eq!(Rows::new(list(), None).labels, ["", ""]);
        let rows = Rows::new(list(), Some(&job(hevc, 3)));
        assert_eq!((rows.list.len(), rows.labels.len()), (2, 3));
        assert_eq!(rows.labels, ["H.264", "", "HEVC"]);
        let t = &rows.job.unwrap().torrent;
        assert_eq!(
            (t.release_group.as_str(), t.resolution.as_str()),
            ("Erai-raws", "1080p")
        );
        // It is one of the list.
        let rows = Rows::new(list(), Some(&job(avc, 1)));
        assert!(rows.job.is_none());
        assert_eq!(rows.labels, ["", ""]);
    }

    #[test]
    fn only_a_release_with_a_group_has_a_star() {
        assert!(can_star(&release("[A] Show - 05 (1080p)", 1).torrent));
        assert!(!can_star(&release("Show 05", 1).torrent));
    }
}
