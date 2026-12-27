//! The releases of one episode (#438), in a card beside it: the star keeps a release group and
//! quality for the show, the arrow downloads. On the Schedule it also has what the show's
//! automatic downloads have of their own: on or off, and the offset from the air time.
//!
//! The [`Shell`] draws the card, so it can open from the Schedule, the anime page and a menu.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Transformation, Window, anchored, canvas,
    deferred, div, percentage, point, prelude::FluentBuilder as _, px, relative,
};
use seiton_core::{Anime, AnimeId, MediaFormat};
use seiton_torrent::follow::{MAX_OFFSET_HOURS, Show};
use seiton_torrent::pick::Want;
use seiton_torrent::search::{ProviderTorrent, TorrentPreview};
use seiton_ui::button::{icon_button, icon_button_inline};
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::frost::frosted;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::menu::popover_card;
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::{tabular, ui_size};

use super::slider::{Slot, drag_tracker, fraction};
use crate::shell::Shell;
use crate::state::AppState;

const CARD_W: f32 = 344.0;
const ROW_H: f32 = 36.0;
/// Rows in view before the list scrolls.
const ROWS: f32 = 6.0;
/// Space between the card and what it belongs to.
const GAP: f32 = 10.0;
const PAD_X: f32 = 14.0;
const BUTTON: f32 = 28.0;
const KNOB: f32 = 14.0;
const VALUE_W: f32 = 64.0;
pub(super) const PREFER_HINT: &str = "Prefer for this show";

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
    /// Whether the card has anything to show.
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
pub(super) struct Release {
    group: String,
    quality: String,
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
pub(super) fn star_button(theme: &Theme, on: bool) -> Div {
    let glyph = if on { Icon::StarFilled } else { Icon::Star };
    icon_button(theme, glyph, true).when(on, |el| el.text_color(theme.accent))
}

/// The button that opens the card. The card comes beside the element that [`track`]s `place`.
pub(super) fn releases_button(theme: &Theme, id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    icon_button_inline(theme, Icon::Magnet, true)
        .id(id)
        .tooltip(text_tooltip("Releases"))
}

/// Where the card's episode was drawn.
pub(super) type Place = Rc<Cell<Bounds<Pixels>>>;

/// Keeps where its parent (which must be `relative`) is drawn in `place`.
pub(super) fn track(place: &Place) -> impl IntoElement + use<> {
    let place = place.clone();
    canvas(move |at, _, _| place.set(at), |_, _, _, _| {})
        .absolute()
        .inset_0()
}

/// Where the card goes: right of `at`, left of it without room there.
fn card_position(at: Bounds<Pixels>, window_w: Pixels) -> Point<Pixels> {
    let right = at.right() + px(GAP);
    let left = at.left() - px(GAP + CARD_W);
    let fits = right + px(CARD_W + 8.0) <= window_w;
    let x = if fits || left < px(8.0) { right } else { left };
    point(x, at.top() - px(6.0))
}

// ---- the offset ------------------------------------------------------------------------------------

/// The slider runs from -8 to 8: every step to the outside doubles the hours, 8 is
/// [`MAX_OFFSET_HOURS`], and around the middle it is 0.
const REACH: f32 = 8.0;

/// The nearest offset the slider stops at: whole hours to 24, then every 4, from 48 every 8.
fn round_hours(h: f32) -> i32 {
    let step = match h {
        ..=24.0 => 1.0,
        ..=48.0 => 4.0,
        _ => 8.0,
    };
    ((h / step).round() * step) as i32
}

/// The offset at `p`, which sticks to 0 and to the doublings a little.
fn hours_at(p: f32) -> i32 {
    let p = p.clamp(-REACH, REACH);
    if p.abs() < 0.5 {
        return 0;
    }
    let near = p.round();
    let p = if (p - near).abs() < 0.08 { near } else { p };
    let hours = round_hours((p.abs() - 1.0).exp2()).clamp(1, MAX_OFFSET_HOURS);
    if p < 0.0 { -hours } else { hours }
}

/// Where the knob stands for an offset.
fn position_of(hours: i32) -> f32 {
    if hours == 0 {
        return 0.0;
    }
    let p = (hours.unsigned_abs() as f32).log2() + 1.0;
    p.min(REACH).copysign(hours as f32)
}

/// The next offset to the later or earlier side.
fn step_hours(hours: i32, later: bool) -> i32 {
    // Away from 0 the step of the distance, toward it that of the distance below.
    let h = hours.abs();
    let away = (hours >= 0) == later;
    let step = |h: i32| match h {
        ..24 => 1,
        24..48 => 4,
        _ => 8,
    };
    let next = if away || h == 0 {
        h + step(h)
    } else {
        h - step(h - 1)
    };
    let next = next.min(MAX_OFFSET_HOURS);
    if hours < 0 || (hours == 0 && !later) {
        -next
    } else {
        next
    }
}

/// "0 h", "+4 h", "−1 d", "+5 d 8 h".
fn offset_label(hours: i32) -> String {
    let sign = match hours {
        0 => return "0 h".into(),
        1.. => '+',
        _ => '\u{2212}',
    };
    let h = hours.unsigned_abs();
    match (h / 24, h % 24) {
        (0, h) => format!("{sign}{h} h"),
        (d, 0) => format!("{sign}{d} d"),
        (d, h) => format!("{sign}{d} d {h} h"),
    }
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
    /// The knob while it is dragged.
    dragged: Option<f32>,
    slider: Slot,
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
            dragged: None,
            slider: Slot::default(),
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

    fn download(&mut self, t: &TorrentPreview, cx: &mut Context<Self>) {
        let of = &self.of;
        self.state.update(cx, |s, cx| {
            let svc = &s.services.torrents;
            svc.download_release(of.id, Self::want(of, svc), t);
            s.torrent.downloads = svc.downloads();
            s.torrent.version += 1;
            cx.notify();
        });
        cx.emit(ReleasesEvent::Close);
    }

    fn offset(&self, cx: &App) -> i32 {
        let shows = &self.state.read(cx).torrent.shows;
        shows.get(&self.of.id).map_or(0, |s| s.offset_hours)
    }

    fn set_offset(&mut self, hours: i32, cx: &mut Context<Self>) {
        let id = self.of.id;
        self.state
            .update(cx, |s, cx| s.edit_show(id, |s| s.offset_hours = hours, cx));
        cx.notify();
    }

    /// The knob follows the pointer; the offset changes once, on release.
    fn slid(&mut self, at: Point<Pixels>, done: bool, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(p), Some(track)) = (self.dragged, self.slider.get()) else {
            return;
        };
        if done {
            // What was shown is what is saved, even if the release lands a pixel further.
            self.dragged = None;
            self.set_offset(hours_at(p), cx);
        } else {
            self.dragged = Some((fraction(at.x, track, KNOB / 2.0) * 2.0 - 1.0) * REACH);
            cx.notify();
        }
    }

    fn slider_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let hours = self.offset(cx);
        let hours = match ev.keystroke.key.as_str() {
            _ if ev.keystroke.modifiers.modified() => return,
            "right" => step_hours(hours, true),
            "left" => step_hours(hours, false),
            "home" => -MAX_OFFSET_HOURS,
            "end" => MAX_OFFSET_HOURS,
            _ => return,
        };
        cx.stop_propagation();
        self.set_offset(hours, cx);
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
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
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
        let small = |text: String| {
            div()
                .flex_none()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .font_features(tabular())
                .child(text)
        };
        let page = t.torrent.link.clone();
        let picked = t.clone();
        div()
            .flex_none()
            .h(px(ROW_H))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XS_SM))
            .pl(px(layout::SPACE_SM))
            .pr(px(layout::SPACE_SM_MD))
            .child(div().flex_none().size(px(BUTTON)).children(star))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap(px(layout::SPACE_XS_SM))
                    .child(web_link(("release-page", ix), name, page))
                    .child(
                        div()
                            .flex_none()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(t.torrent.resolution.clone()),
                    ),
            )
            .child(small(t.torrent.formatted_size.clone()))
            .child(
                div()
                    .id(("release-seeds", ix))
                    .flex_none()
                    .w(px(52.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .tooltip(text_tooltip("Seeds"))
                    .child(
                        icon(Icon::ArrowRight)
                            .size(px(12.0))
                            .text_color(theme.text_faint)
                            .with_transformation(Transformation::rotate(percentage(0.75))),
                    )
                    .child(small(match t.torrent.seeders {
                        ..0 => "?".into(),
                        n => n.to_string(),
                    })),
            )
            .child(
                icon_button(theme, Icon::Download, true)
                    .size(px(BUTTON))
                    .id(("release-download", ix))
                    .tooltip(text_tooltip("Download"))
                    .on_click(cx.listener(move |this, _, _, cx| this.download(&picked, cx))),
            )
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
            Found::Releases(list) if list.is_empty() => line("No releases".into_any_element()),
            Found::Releases(list) => {
                let rows: Vec<_> = list
                    .iter()
                    .enumerate()
                    .map(|(ix, t)| self.row(theme, ix, t, cx))
                    .collect();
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

    /// The offset from the air time: earlier to the left, later to the right.
    fn offset_row(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let p = self.dragged.unwrap_or_else(|| position_of(self.offset(cx)));
        let hours = hours_at(p);
        let at = (p / REACH + 1.0) / 2.0;
        let bar = |from: f32, to: f32| {
            div()
                .absolute()
                .h_full()
                .left(relative(from))
                .w(relative(to - from))
                .rounded_full()
        };
        let track = div()
            .relative()
            .w_full()
            .h(px(4.0))
            .rounded_full()
            .bg(ink(0.14))
            .child(bar(at.min(0.5), at.max(0.5)).bg(theme.accent));
        let knob = div()
            .absolute()
            .inset_0()
            .right(px(KNOB))
            .flex()
            .items_center();
        let knob = knob.child(
            div()
                .relative()
                .left(relative(at))
                .size(px(KNOB))
                .flex_none()
                .rounded_full()
                .bg(theme.accent),
        );
        let slider = seiton_ui::focus::control(div().id("releases-offset"), theme)
            .role(gpui::Role::Slider)
            .aria_label("Offset from airing")
            .relative()
            .flex_1()
            .h(px(28.0))
            .flex()
            .items_center()
            .cursor_pointer()
            .rounded(px(layout::RADIUS_SM))
            .child(track)
            .child(drag_tracker(
                self.slider.clone(),
                self.dragged.is_some(),
                cx.entity().downgrade(),
                Self::slid,
            ))
            .child(knob)
            .on_key_down(cx.listener(Self::slider_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.dragged = Some(p);
                    this.slid(ev.position, false, window, cx);
                }),
            )
            .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                if ev.click_count() == 2 {
                    this.set_offset(0, cx);
                }
            }));
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM_MD))
            .px(px(PAD_X))
            .py(px(layout::SPACE_SM))
            .child(
                div()
                    .id("releases-offset-icon")
                    .tooltip(text_tooltip("Wait after airing"))
                    .child(
                        icon(Icon::History)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    ),
            )
            .child(slider)
            .child(
                div()
                    .flex_none()
                    .w(px(VALUE_W))
                    .text_right()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_features(tabular())
                    .child(offset_label(hours)),
            )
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
        if follows {
            card = card.child(line()).child(self.offset_row(&theme, cx));
        }
        // As `menu::float`, beside an episode instead of under a button.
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
    /// Show the releases of an episode beside `at`.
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
    fn the_slider_doubles_outward_and_rests_at_zero() {
        assert_eq!([-0.49, 0.0, 0.49].map(hours_at), [0; 3]);
        assert_eq!([0.6, 1.0, 2.0, 3.0, 5.0].map(hours_at), [1, 1, 2, 4, 16]);
        assert_eq!([-3.0, 8.0, -8.0, 99.0].map(hours_at), [-4, 128, -128, 128]);
        // It sticks to the doublings, and rounds in between.
        assert_eq!(hours_at(6.08), 32);
        assert_eq!(hours_at(6.3), 40);
    }

    #[test]
    fn every_stop_keeps_its_place() {
        let mut h = 0;
        let mut stops = vec![0];
        while h < MAX_OFFSET_HOURS {
            h = step_hours(h, true);
            stops.push(h);
        }
        assert_eq!(stops[24..28], [24, 28, 32, 36]);
        assert_eq!(stops[29..33], [44, 48, 56, 64]);
        for h in &stops {
            assert_eq!(hours_at(position_of(*h)), *h);
            assert_eq!(hours_at(position_of(-h)), -h);
        }
        // And back, over 0 to the other end.
        for want in stops.iter().rev().skip(1) {
            h = step_hours(h, false);
            assert_eq!(h, *want);
        }
        for want in &stops[1..] {
            h = step_hours(h, false);
            assert_eq!(h, -want);
        }
        assert_eq!(step_hours(-MAX_OFFSET_HOURS, false), -MAX_OFFSET_HOURS);
        assert_eq!(step_hours(-28, true), -24);
    }

    #[test]
    fn offsets_read_in_days_and_hours() {
        assert_eq!(
            [0, 4, -4, 24, 128].map(offset_label),
            ["0 h", "+4 h", "\u{2212}4 h", "+1 d", "+5 d 8 h"]
        );
    }

    #[test]
    fn the_card_stays_beside_its_episode() {
        let at = |x: f32| Bounds {
            origin: point(px(x), px(100.0)),
            size: gpui::size(px(84.0), px(118.0)),
        };
        assert_eq!(card_position(at(300.0), px(1320.0)).x, px(394.0));
        assert_eq!(card_position(at(1000.0), px(1320.0)).x, px(646.0));
        // No room on either side: right, and the window keeps it in view.
        assert_eq!(card_position(at(200.0), px(600.0)).x, px(294.0));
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
