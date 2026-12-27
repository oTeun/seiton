//! The releases of one episode (#438), in a card below its button: the star keeps a release
//! group and quality for the show, the arrow downloads. On the Schedule it also has the show's
//! automatic downloads switch.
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
use seiton_torrent::follow::Show;
use seiton_torrent::pick::Want;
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

const CARD_W: f32 = 344.0;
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

/// Release group (or fallback title) with quality beside it, shared by the Releases card and
/// Find torrents.
pub(crate) fn release_group_quality(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    group: String,
    quality: String,
    url: String,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(layout::SPACE_XS_SM))
        .child(web_link(id, group, url))
        .when(!quality.is_empty(), |el| {
            el.child(
                div()
                    .flex_none()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(quality),
            )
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

/// The group and quality of a release, which the star keeps for a show.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Release {
    pub(crate) group: String,
    pub(crate) quality: String,
}

impl Release {
    /// `None`: nobody put their name on it.
    pub fn of(t: &ProviderTorrent) -> Option<Self> {
        let group = t.release_group.trim();
        (!group.is_empty()).then(|| Self {
            group: group.into(),
            quality: t.resolution.trim().into(),
        })
    }

    fn is_wish_of(&self, show: &Show) -> bool {
        let w = &show.wishes;
        matches!(&w.groups[..], [g] if g.eq_ignore_ascii_case(&self.group))
            && w.quality.eq_ignore_ascii_case(&self.quality)
    }
}

impl AppState {
    /// Whether this is the group and quality the show takes.
    pub(super) fn is_preferred(&self, id: AnimeId, release: &Release) -> bool {
        let show = self.torrent.shows.get(&id);
        show.is_some_and(|s| release.is_wish_of(s))
    }

    /// The star: take this group and quality for the show from now on, or no longer.
    pub(super) fn toggle_preferred(
        &mut self,
        id: AnimeId,
        release: &Release,
        cx: &mut Context<Self>,
    ) {
        let (group, quality) = if self.is_preferred(id, release) {
            ("", "")
        } else {
            (release.group.as_str(), release.quality.as_str())
        };
        self.services.torrents.prefer_release(id, group, quality);
        self.show_changed(cx);
    }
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
    Releases(Vec<TorrentPreview>),
    Failed(SharedString),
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
            found: Found::Releases(Vec::new()),
            torrents_seen,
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
                    Ok(Ok(list)) => Found::Releases(list),
                    Ok(Err(e)) => Found::Failed(e.into()),
                    Err(e) => Found::Failed(e.to_string().into()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn download(&mut self, t: &TorrentPreview, allow_replace: bool, cx: &mut Context<Self>) {
        let of = &self.of;
        let result = self.state.update(cx, |s, cx| {
            let svc = &s.services.torrents;
            let res = svc.download_release_checked(of.id, Self::want(of, svc), t, allow_replace);
            s.torrent.no_match.remove(&(of.id, of.n));
            s.torrent.downloads = svc.downloads();
            s.torrent.version += 1;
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

    fn row(
        &self,
        theme: &Theme,
        ix: usize,
        t: &TorrentPreview,
        active_state: Option<&RowDownloadState>,
        has_active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = self.of.id;
        let release = Release::of(&t.torrent);
        let star = release.as_ref().map(|r| {
            let r = r.clone();
            star_button(theme, self.state.read(cx).is_preferred(id, &r))
                .size(px(BUTTON))
                .id(("release-star", ix))
                .tooltip(text_tooltip(PREFER_HINT))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |s, cx| s.toggle_preferred(id, &r, cx));
                }))
        });
        let name = match release {
            Some(r) => r.group,
            None => t.torrent.name.clone(),
        };
        let page = t.torrent.link.clone();
        let picked = t.clone();
        let trailing: AnyElement = if let Some(st) = active_state {
            row_state_label(theme, st).into_any_element()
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
            .child(div().flex_none().size(px(BUTTON)).children(star))
            .child(release_group_quality(
                theme,
                ("release-page", ix),
                name,
                t.torrent.resolution.clone(),
                page,
            ))
            .child(release_size(theme, t.torrent.formatted_size.clone()))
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

    /// Synthesised first row for the currently downloading release when it is not among the
    /// search results.
    fn active_job_row(
        &self,
        theme: &Theme,
        job: &DownloadRequest,
        st: &RowDownloadState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = self.of.id;
        let parsed = ParsedData::parse(&job.title);
        let group = parsed.release_group.trim().to_string();
        let quality = match seiton_matching::extract_resolution_int(&job.title) {
            0 => String::new(),
            h => format!("{h}p"),
        };
        let release = (!group.is_empty()).then(|| Release {
            group: group.clone(),
            quality: quality.clone(),
        });
        let star = release.as_ref().map(|r| {
            let r = r.clone();
            star_button(theme, self.state.read(cx).is_preferred(id, &r))
                .size(px(BUTTON))
                .id("release-active-star")
                .tooltip(text_tooltip(PREFER_HINT))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |s, cx| s.toggle_preferred(id, &r, cx));
                }))
        });
        let name = if group.is_empty() {
            job.title.clone()
        } else {
            group
        };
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
            .child(div().flex_none().size(px(BUTTON)).children(star))
            .child(release_group_quality(
                theme,
                "release-active-page",
                name,
                quality,
                job.info_link.clone().unwrap_or_default(),
            ))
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
            Found::Releases(list) => {
                let active = self
                    .state
                    .read(cx)
                    .replaceable_download_for(
                        self.of.id,
                        self.of.n,
                        self.of.last.unwrap_or(self.of.n),
                    )
                    .map(|(d, st)| (d.clone(), st));
                if list.is_empty() && active.is_none() {
                    return line("No releases".into_any_element());
                }
                let matches_active = |job: &DownloadRequest, t: &TorrentPreview| {
                    let t_hash = crate::episode_downloads::provider_torrent_hash(&t.torrent);
                    same_release(
                        job.effective_hash().as_deref(),
                        &job.link,
                        t_hash.as_deref(),
                        &t.torrent.item.link,
                    )
                };
                let in_results = active
                    .as_ref()
                    .is_some_and(|(job, _)| list.iter().any(|t| matches_active(job, t)));
                let has_active = active.is_some();
                let mut rows: Vec<AnyElement> = Vec::with_capacity(list.len() + 1);
                if let Some((job, st)) = active.as_ref()
                    && !in_results
                {
                    rows.push(self.active_job_row(theme, job, st, cx));
                }
                for (ix, t) in list.iter().enumerate() {
                    let row_state = active
                        .as_ref()
                        .filter(|(job, _)| matches_active(job, t))
                        .map(|(_, st)| st);
                    rows.push(self.row(theme, ix, t, row_state, has_active, cx));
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
        let state = self.state.clone();
        let card = cx.new(|cx| Releases::new(state, of, at, cx));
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
        // Right-aligned under the button: 600 + 120 - 344 = 376, y = 200 + 32 + 6 = 238.
        assert_eq!(
            card_position(btn(600.0), px(1320.0)),
            point(px(376.0), px(238.0))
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

    #[test]
    fn the_star_is_the_group_and_the_quality() {
        let release = |group: &str, quality: &str| Release {
            group: group.into(),
            quality: quality.into(),
        };
        let mut show = Show::default();
        assert!(!release("Judas", "1080p").is_wish_of(&show));
        show.wishes.groups = vec!["judas".into()];
        show.wishes.quality = "1080p".into();
        assert!(release("Judas", "1080p").is_wish_of(&show));
        assert!(!release("Judas", "720p").is_wish_of(&show));
        show.wishes.groups.push("Ember".into());
        assert!(!release("Judas", "1080p").is_wish_of(&show));
    }
}
