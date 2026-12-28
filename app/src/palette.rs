//! Command palette (UI-20): Ctrl+K opens a Zeron-style overlay that fuzzy-jumps to
//! anime (list entries and anything cached offline), pages and actions. Keyboard
//! driven: ↑/↓ (or Ctrl+N/P) move, Enter opens, Esc closes. Keys are taken by the
//! shell's keystroke interceptor before the text input sees them.

use gpui::{
    AnyElement, AppContext as _, Context, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::{Input, InputState};
use seiton_core::AnimeId;
use seiton_ui::cut_text::cut_text;
use seiton_ui::frost::frosted;
use seiton_ui::fuzzy::fuzzy_match;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::menu_row;
use seiton_ui::palette::{key_combo, key_hint, palette_band, palette_card};
use seiton_ui::theme::{Theme, ThemePreset, format_hex, layout, scrim};
use seiton_ui::typography::ui_size;

use crate::keymap::{self, Keymap};
use crate::nav::{ListTab, Page};
use crate::pages::up_next::{Watch, watch_rows};
use crate::shell::Shell;
use crate::state::OrLog;

/// Results shown at most.
const LIMIT: usize = 60;
const WIDTH: f32 = 560.0;

/// Open palette state.
pub struct Palette {
    pub input: Entity<InputState>,
    pub active: usize,
    pub scroll: ScrollHandle,
    /// Cached anime not in the list: id, display title and every name to match.
    pub cached: Vec<(AnimeId, SharedString, Vec<String>)>,
    focus_pending: bool,
    /// Closing: the palette stays drawn while it fades out (MOTION.md 4.2).
    closing: Option<std::time::Instant>,
}

/// What a result row does.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Page(Page),
    Action(String),
    /// A built-in theme (`ThemePreset::ALL` index).
    Theme(usize),
    /// The setup helper for mpv and qBittorrent (#291).
    SetupHelper,
    Anime(AnimeId),
    /// Play the anime's next episode.
    Play(AnimeId),
    /// Search AniList (or this computer, `local`) for the text (UX.md N4).
    Search {
        text: String,
        local: bool,
    },
}

/// One ranked result row.
#[derive(Clone, Debug)]
pub struct Item {
    pub target: Target,
    pub label: SharedString,
    pub caption: SharedString,
    pub keys: Option<String>,
    pub glyph: Icon,
    score: i32,
}

/// Pages the palette can jump to. `now_playing` is true only while playback or a pending
/// Now Playing action is active.
pub fn pages(now_playing: bool) -> Vec<(Page, &'static str, Icon)> {
    let mut out = vec![(Page::Home, "Home", Icon::Home)];
    for tab in ListTab::ALL {
        out.push((Page::AnimeList(tab), tab.name(), Icon::List));
    }
    if now_playing {
        out.push((Page::NowPlaying, "Now Playing", Icon::Play));
    }
    out.extend([
        (Page::Schedule, "Schedule", Icon::Calendar),
        (Page::Browse, "Browse", Icon::Grid),
        (Page::History, "History", Icon::History),
        (Page::Statistics, "Statistics", Icon::Star),
        (Page::Library, "Library", Icon::Folder),
        (Page::Torrents, "Torrents", Icon::Magnet),
        (Page::Settings, "Settings", Icon::Settings),
    ]);
    out
}

/// Actions that make no sense from the palette (they act on the palette itself or
/// are digit shortcuts better done by key).
fn hidden_action(name: &str) -> bool {
    let short = name.strip_prefix(keymap::NAMESPACE).unwrap_or(name);
    matches!(
        short,
        "ToggleCommandPalette"
            | "ClearSearch"
            | "FocusNext"
            | "FocusPrev"
            | "OpenSettings"
            | "OpenSearch"
            | "FocusUp"
            | "FocusDown"
            | "FocusLeft"
            | "FocusRight"
            | "ExtendUp"
            | "ExtendDown"
            | "ExtendLeft"
            | "ExtendRight"
            | "ToggleSelected"
            | "OpenItemMenu"
    ) || short.starts_with("Score")
}

fn action_glyph(name: &str) -> Icon {
    match name.strip_prefix(keymap::NAMESPACE).unwrap_or(name) {
        "Synchronize" | "Refresh" => Icon::Sync,
        "PlayNext" | "PlayRandom" | "PlayLastWatched" => Icon::Play,
        "OpenSettings" => Icon::Settings,
        "OpenSearch" => Icon::Search,
        "GoBack" => Icon::ArrowLeft,
        "GoForward" => Icon::ArrowRight,
        "ToggleSidebar" => Icon::SidebarLeft,
        "IncrementEpisode" => Icon::Plus,
        "DecrementEpisode" => Icon::Minus,
        "RemoveSelected" => Icon::Trash,
        "OpenFolder" => Icon::Folder,
        "OpenDetails" => Icon::Info,
        "Quit" => Icon::Close,
        "OpenHelp" => Icon::Info,
        _ => Icon::ChevronRight,
    }
}

/// How well `query` matches `name` (UX.md A2): 4 prefix, 3 the start of a word, 2 anywhere
/// inside, 1 a loose subsequence (only for queries of three characters or more), 0 no match.
pub fn match_tier(query: &str, name: &str) -> u8 {
    let q = query.trim().to_lowercase();
    let n = name.to_lowercase();
    if q.is_empty() {
        return 0;
    }
    if n.starts_with(&q) {
        return 4;
    }
    let mut inside = false;
    for (at, _) in n.match_indices(&q) {
        inside = true;
        if n[..at]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_alphanumeric())
        {
            return 3;
        }
    }
    if inside {
        return 2;
    }
    if q.chars().count() >= 3 && fuzzy_match(&q, name).is_some() {
        return 1;
    }
    0
}

/// The best of `names` against `query`: the tier decides, then the kind (anime and pages
/// before commands), then the fuzzy score. `i32::MIN` when nothing matches or a
/// destructive command matches less than a word.
fn tiered(query: &str, names: &[&str], kind: Kind) -> i32 {
    let mut best = i32::MIN;
    for name in names {
        let tier = match_tier(query, name);
        if tier == 0 || (kind == Kind::Destructive && tier < 3) {
            continue;
        }
        let fuzzy = fuzzy_match(query.trim(), name).map_or(0, |m| m.score.clamp(0, 999));
        let bonus = if kind == Kind::Content { 1_000 } else { 0 };
        best = best.max(i32::from(tier) * 10_000 + bonus + fuzzy);
    }
    best
}

/// What a row is, for [`tiered`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// An anime or a page.
    Content,
    Command,
    /// A command that removes or quits: never from a loose match.
    Destructive,
}

fn destructive(name: &str) -> bool {
    matches!(
        name.strip_prefix(keymap::NAMESPACE).unwrap_or(name),
        "RemoveSelected" | "Quit"
    )
}

/// Next episodes to watch when the launcher field is empty: opens Now Playing for the one
/// playing, plays the ones on disk and opens the anime page for the rest.
pub(crate) fn watch_items(watching: &[Watch]) -> Vec<Item> {
    watching
        .iter()
        .filter(|w| !w.finished())
        .take(LIMIT)
        .map(|w| Item {
            target: if w.playing {
                Target::Page(Page::NowPlaying)
            } else if w.next_on_disk {
                Target::Play(w.id)
            } else {
                Target::Anime(w.id)
            },
            label: w.title.clone(),
            caption: if w.playing {
                "Playing".into()
            } else {
                w.caption().into()
            },
            keys: None,
            glyph: if w.playing || w.next_on_disk {
                Icon::Play
            } else {
                Icon::Info
            },
            score: 0,
        })
        .collect()
}

/// Rank everything against `query`. Empty query (e.g. `>`): kept items only, in order.
pub fn rank_items(query: &str, mut items: Vec<Item>, anime: Vec<Item>) -> Vec<Item> {
    let query = query.trim();
    if query.is_empty() {
        items.retain(|it| it.score > i32::MIN);
        items.truncate(LIMIT);
        return items;
    }
    items.extend(anime);
    let mut ranked: Vec<(usize, Item)> = items
        .into_iter()
        .enumerate()
        .filter(|(_, it)| it.score > i32::MIN)
        .collect();
    ranked.sort_by(|a, b| b.1.score.cmp(&a.1.score).then(a.0.cmp(&b.0)));
    ranked.into_iter().take(LIMIT).map(|(_, it)| it).collect()
}

/// Put "Search AniList for …" and "Search this computer for …" after the anime and page
/// matches, ahead of the commands (UX.md N4): what the titlebar box used to do on Enter.
fn with_search_rows(items: &mut Vec<Item>, query: &str) {
    let at = items
        .iter()
        .position(|it| {
            matches!(
                it.target,
                Target::Action(_) | Target::Theme(_) | Target::SetupHelper
            )
        })
        .unwrap_or(items.len());
    let row = |local: bool| Item {
        target: Target::Search {
            text: query.to_string(),
            local,
        },
        label: if local {
            format!("Search offline for \u{201c}{query}\u{201d}")
        } else {
            format!("Search AniList for \u{201c}{query}\u{201d}")
        }
        .into(),
        caption: if local { "Offline" } else { "Online" }.into(),
        keys: None,
        glyph: Icon::Search,
        score: 0,
    };
    items.insert(at, row(true));
    items.insert(at, row(false));
}

impl Shell {
    /// Open and not on its way out.
    pub(crate) fn palette_open(&self) -> bool {
        self.palette.as_ref().is_some_and(|p| p.closing.is_none())
    }

    pub(crate) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open() {
            self.close_palette(window, cx);
            return;
        }
        self.state.update(cx, |s, cx| s.stop_countdown(cx));
        self.menu = None;
        self.select_open = None;
        self.history.update(cx, |p, cx| p.close_select(cx));
        self.collections.update(cx, |p, cx| p.close_select(cx));
        self.schedule.update(cx, |p, cx| p.close_select(cx));
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search anime, pages, commands\u{2026}")
        });
        cx.subscribe(&input, |this, _, ev: &gpui_base::input::InputEvent, cx| {
            if matches!(ev, gpui_base::input::InputEvent::Change)
                && let Some(p) = this.palette.as_mut()
            {
                p.active = 0;
                p.scroll.set_offset(point(px(0.0), px(0.0)));
                cx.notify();
            }
        })
        .detach();
        self.palette = Some(Palette {
            input,
            active: 0,
            scroll: ScrollHandle::new(),
            cached: Vec::new(),
            focus_pending: true,
            closing: None,
        });
        // Cached anime come from SQLite; read them off the UI thread.
        let store = self.state.read(cx).services.store.clone();
        let read = cx.background_spawn(async move { store.all_anime().or_log("the cached anime") });
        cx.spawn(async move |this, cx| {
            let all = read.await;
            let _ = this.update(cx, |this, cx| {
                let state = this.state.read(cx);
                let cached: Vec<_> = all
                    .into_iter()
                    .filter(|a| state.row(a.id).is_none())
                    .map(|a| {
                        let title = state.title_of(&a);
                        let mut names = vec![
                            a.titles.romaji.clone(),
                            a.titles.english.clone(),
                            a.titles.native.clone(),
                        ];
                        names.extend(a.synonyms.iter().cloned());
                        names.retain(|n| !n.is_empty());
                        (a.id, title, names)
                    })
                    .collect();
                if let Some(p) = this.palette.as_mut() {
                    p.cached = cached;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.palette.as_mut()
            && p.closing.is_none()
        {
            p.closing = Some(std::time::Instant::now());
            self.focus(window, cx);
            cx.notify();
        }
    }

    /// Results for the current query.
    fn palette_items(&self, cx: &Context<Self>) -> Vec<Item> {
        let Some(p) = self.palette.as_ref() else {
            return Vec::new();
        };
        let query = p.input.read(cx).value().to_string();
        // Empty field: next episodes to watch instead of listing every sidebar page.
        if query.trim().is_empty() {
            let (_, watching) = watch_rows(self.state.read(cx));
            return watch_items(&watching);
        }
        // ">" lists commands only (the VS Code convention).
        let (q, commands_only) = match query.trim().strip_prefix('>') {
            Some(rest) => (rest.trim(), true),
            None => (query.trim(), false),
        };
        let score = |names: &[&str], kind: Kind| -> i32 {
            if commands_only && kind == Kind::Content {
                return i32::MIN;
            }
            if q.is_empty() {
                return 0;
            }
            tiered(q, names, kind)
        };
        let mut items = Vec::new();
        let now_playing = self.state.read(cx).now.is_active();
        for (page, name, glyph) in pages(now_playing) {
            let caption = if matches!(page, Page::AnimeList(_)) {
                "Anime List"
            } else {
                "Page"
            };
            let keys_page = format!("{caption} {name}");
            // The pages Browse took over from still find it.
            let old_names = if page == Page::Browse {
                "Search Seasons"
            } else {
                ""
            };
            items.push(Item {
                target: Target::Page(page),
                label: name.into(),
                caption: caption.into(),
                keys: None,
                glyph,
                score: score(&[name, &keys_page, old_names], Kind::Content),
            });
        }
        if cx.has_global::<Keymap>() {
            let folder_count = self.state.read(cx).settings.library.folders.len();
            let km = Keymap::of(cx);
            for (name, keys) in km.effective() {
                if hidden_action(&name) {
                    continue;
                }
                let short = name.strip_prefix(keymap::NAMESPACE).unwrap_or(&name);
                if let Some(n) = short
                    .strip_prefix("OpenLibraryFolder")
                    .and_then(|d| d.parse::<usize>().ok())
                    && n > folder_count
                {
                    continue;
                }
                let (label, group) = keymap::describe(&name);
                let kind = if destructive(&name) {
                    Kind::Destructive
                } else {
                    Kind::Command
                };
                items.push(Item {
                    glyph: action_glyph(&name),
                    target: Target::Action(name),
                    score: score(&[&label], kind),
                    label: label.into(),
                    caption: group.into(),
                    keys: keys.first().cloned(),
                });
            }
        }
        items.push(Item {
            target: Target::SetupHelper,
            score: score(
                &[
                    "Set up mpv and qBittorrent",
                    "install fix detect player torrent client",
                ],
                Kind::Command,
            ),
            label: "Set up mpv and qBittorrent".into(),
            caption: "Help".into(),
            keys: None,
            glyph: Icon::Settings,
        });
        for (i, preset) in ThemePreset::ALL.iter().enumerate() {
            let label = format!("Theme: {}", preset.name);
            items.push(Item {
                target: Target::Theme(i),
                score: score(
                    &[&label, "appearance theme color colour dark light"],
                    Kind::Command,
                ),
                label: label.into(),
                caption: "Appearance".into(),
                keys: None,
                glyph: Icon::Settings,
            });
        }
        let mut anime = Vec::new();
        if !q.is_empty() && !commands_only {
            let state = self.state.read(cx);
            for row in &state.rows {
                let t = &row.anime.titles;
                let names = [
                    row.title.as_ref(),
                    t.romaji.as_str(),
                    t.english.as_str(),
                    t.native.as_str(),
                ];
                let mut s = score(&names, Kind::Content);
                for syn in &row.anime.synonyms {
                    s = s.max(score(&[syn.as_str()], Kind::Content));
                }
                if s > i32::MIN {
                    anime.push(Item {
                        target: Target::Anime(row.anime.id),
                        label: row.title.clone(),
                        caption: row.entry.status.group().name().into(),
                        keys: None,
                        glyph: Icon::Info,
                        // List entries edge out cached anime on ties.
                        score: s + 2,
                    });
                }
            }
            for (id, title, names) in &p.cached {
                let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                let s = score(&refs, Kind::Content);
                if s > i32::MIN {
                    anime.push(Item {
                        target: Target::Anime(*id),
                        label: title.clone(),
                        caption: "Not in list".into(),
                        keys: None,
                        glyph: Icon::Info,
                        score: s,
                    });
                }
            }
        }
        let mut ranked = rank_items(q, items, anime);
        if !q.is_empty() && !commands_only {
            with_search_rows(&mut ranked, q);
        }
        ranked
    }

    fn activate_palette(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        self.close_palette(window, cx);
        match target {
            Target::Page(page) => self.state.update(cx, |s, cx| s.navigate(page, cx)),
            Target::Action(name) => {
                if let Some(action) = Keymap::of(cx).build(&name) {
                    window.dispatch_action(action, cx);
                }
            }
            Target::SetupHelper => {
                self.open_setup_helper(crate::setup_helper::Tool::Mpv, cx);
            }
            Target::Theme(i) => {
                let preset = ThemePreset::ALL[i];
                crate::appearance::update(&self.state, cx, |a| {
                    a.background_color = format_hex(preset.background);
                    a.accent_color = format_hex(preset.accent);
                });
            }
            Target::Anime(id) => {
                self.select(id, cx);
                self.open_details(id, cx);
            }
            Target::Play(id) => self.state.update(cx, |s, cx| s.play_next(id, cx)),
            Target::Search { text, local } => self.search_for(text, local, window, cx),
        }
    }

    /// Palette keys, called from the shell's keystroke interceptor. Returns true when
    /// the key was consumed.
    pub(crate) fn palette_key(
        &mut self,
        keystroke: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.palette_open() {
            return false;
        }
        let m = &keystroke.modifiers;
        let plain = !(m.control || m.alt || m.platform || m.shift);
        let step: Option<isize> = match keystroke.key.as_str() {
            "down" if plain => Some(1),
            "up" if plain => Some(-1),
            "n" if m.control && !m.alt && !m.shift => Some(1),
            "p" if m.control && !m.alt && !m.shift => Some(-1),
            _ => None,
        };
        if let Some(step) = step {
            let count = self.palette_items(cx).len();
            if let Some(p) = self.palette.as_mut()
                && count > 0
            {
                p.active = (p.active as isize + step).rem_euclid(count as isize) as usize;
                p.scroll.scroll_to_item(p.active);
                cx.notify();
            }
            return true;
        }
        match keystroke.key.as_str() {
            "escape" => {
                self.close_palette(window, cx);
                true
            }
            // The palette is modal: Tab must not move focus to the page behind it (#14).
            "tab" => true,
            "enter" if plain => {
                let items = self.palette_items(cx);
                let active = self.palette.as_ref().map_or(0, |p| p.active);
                if let Some(item) = items.get(active) {
                    self.activate_palette(item.target.clone(), window, cx);
                }
                true
            }
            _ => false,
        }
    }

    pub(crate) fn render_palette(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let reduced = cx.reduce_motion();
        let phase = match self.palette.as_ref()?.closing {
            None => seiton_ui::motion::Phase::Open,
            Some(since) => {
                let spec = seiton_ui::motion::EXIT;
                let raw = since.elapsed().as_secs_f32() / spec.total().as_secs_f32();
                if reduced || raw >= 1.0 {
                    self.palette = None;
                    return None;
                }
                window.request_animation_frame();
                seiton_ui::motion::Phase::Closing(spec.progress(raw))
            }
        };
        let items = self.palette_items(cx);
        let p = self.palette.as_mut()?;
        if std::mem::take(&mut p.focus_pending) {
            p.input.update(cx, |i, cx| i.focus(window, cx));
        }
        p.active = p.active.min(items.len().saturating_sub(1));
        let (active, input, scroll) = (p.active, p.input.clone(), p.scroll.clone());
        let theme = Theme::of(cx).clone();
        let viewport = window.viewport_size();
        let max_h = (f32::from(viewport.height) - 220.0).clamp(120.0, 380.0);

        let rows = items.iter().enumerate().map(|(ix, item)| {
            let target = item.target.clone();
            menu_row(&theme, ix == active)
                .id(ElementId::NamedInteger("palette-row".into(), ix as u64))
                .min_h(px(32.0))
                .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                    if let Some(p) = this.palette.as_mut()
                        && p.active != ix
                    {
                        p.active = ix;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate_palette(target.clone(), window, cx)
                }))
                .child(icon(item.glyph).size(px(15.0)).text_color(theme.text_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(cut_text(item.label.clone())),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_faint)
                        .child(item.caption.clone()),
                )
                .when_some(item.keys.clone(), |el, keys| {
                    el.child(key_combo(&theme, &keymap::display_parts(&keys)))
                })
        });
        let list = div()
            .id("palette-results")
            .max_h(px(max_h))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .p(px(layout::CARD_INSET))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(rows)
            .when(items.is_empty(), |el| {
                el.child(
                    div()
                        .py(px(24.0))
                        .flex()
                        .justify_center()
                        .text_color(theme.text_muted)
                        .child("No results"),
                )
            });
        let palette_keys = Keymap::of(cx)
            .keys_for("seiton::ToggleCommandPalette")
            .first()
            .map(|k| keymap::display_parts(k))
            .unwrap_or_default();
        let card = palette_card(&theme, WIDTH)
            .id("command-palette")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                palette_band(&theme)
                    .h(px(46.0))
                    .border_b_1()
                    .border_color(theme.hairline(0.07))
                    .child(
                        icon(Icon::Search)
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(ui_size(layout::TEXT_FIELD))
                            .child(Input::new(&input)),
                    )
                    .child(key_combo(&theme, &palette_keys)),
            )
            .child(list)
            .child(
                palette_band(&theme)
                    .h(px(34.0))
                    .gap(px(14.0))
                    .border_t_1()
                    .border_color(theme.hairline(0.07))
                    .child(key_hint(&theme, "↑↓", "Navigate"))
                    .child(key_hint(&theme, "Enter", "Select"))
                    .child(key_hint(&theme, "Esc", "Close")),
            );
        Some(
            deferred(
                anchored().position(point(px(0.0), px(0.0))).child(
                    div()
                        .id("palette-scrim")
                        .occlude()
                        .w(viewport.width)
                        .h(viewport.height)
                        .bg(scrim(0.25).opacity(match phase {
                            seiton_ui::motion::Phase::Open => 1.0,
                            seiton_ui::motion::Phase::Closing(t) => 1.0 - t,
                        }))
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(88.0))
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
                        )
                        .child(seiton_ui::motion::overlay(
                            "palette-in",
                            div().child(frosted(layout::PALETTE_RADIUS, card)),
                            phase,
                        )),
                ),
            )
            .priority(3)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, score: i32) -> Item {
        Item {
            target: Target::Action(label.into()),
            label: SharedString::from(label.to_string()),
            caption: SharedString::default(),
            keys: None,
            glyph: Icon::Play,
            score,
        }
    }

    #[test]
    fn empty_query_lists_commands_in_order_without_filtered_out_items() {
        let got = rank_items(
            "",
            vec![item("a", 0), item("skip", i32::MIN), item("b", 0)],
            vec![item("x", 0)],
        );
        let labels: Vec<_> = got.iter().map(|i| i.label.to_string()).collect();
        assert_eq!(labels, ["a", "b"]);
    }

    #[test]
    fn empty_launcher_shows_next_episodes_to_watch() {
        let watching = vec![
            Watch {
                id: AnimeId(1),
                title: "Frieren".into(),
                progress: 4,
                total: Some(28),
                next: 5,
                next_on_disk: true,
                playing: false,
            },
            Watch {
                id: AnimeId(2),
                title: "Finished Show".into(),
                progress: 12,
                total: Some(12),
                next: 1,
                next_on_disk: false,
                playing: false,
            },
            Watch {
                id: AnimeId(3),
                title: "Dandadan".into(),
                progress: 2,
                total: Some(12),
                next: 3,
                next_on_disk: true,
                playing: true,
            },
            Watch {
                id: AnimeId(4),
                title: "Mushishi".into(),
                progress: 0,
                total: Some(26),
                next: 1,
                next_on_disk: false,
                playing: false,
            },
        ];
        let got = watch_items(&watching);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].target, Target::Play(AnimeId(1)));
        assert_eq!(got[0].glyph, Icon::Play);
        assert_eq!(got[0].label.as_ref(), "Frieren");
        assert_eq!(got[0].caption.as_ref(), "Ep 5 \u{b7} on disk");
        assert_eq!(got[1].target, Target::Page(Page::NowPlaying));
        assert_eq!(got[1].glyph, Icon::Play);
        assert_eq!(got[1].caption.as_ref(), "Playing");
        assert_eq!(got[2].target, Target::Anime(AnimeId(4)));
        assert_eq!(got[2].glyph, Icon::Info);
    }

    #[test]
    fn search_rows_sit_between_anime_and_commands() {
        let mut anime = item("Frieren", 50);
        anime.target = Target::Anime(AnimeId(1));
        let mut items = vec![anime, item("Refresh", 40)];
        with_search_rows(&mut items, "fri");
        let targets: Vec<_> = items.iter().map(|i| i.target.clone()).collect();
        assert_eq!(
            targets,
            [
                Target::Anime(AnimeId(1)),
                Target::Search {
                    text: "fri".into(),
                    local: false
                },
                Target::Search {
                    text: "fri".into(),
                    local: true
                },
                Target::Action("Refresh".into()),
            ]
        );
    }

    #[test]
    fn query_ranks_by_score_and_drops_misses() {
        let got = rank_items(
            "q",
            vec![item("low", 5), item("miss", i32::MIN)],
            vec![item("anime", 40)],
        );
        let labels: Vec<_> = got.iter().map(|i| i.label.to_string()).collect();
        assert_eq!(labels, ["anime", "low"]);
    }

    #[test]
    fn tiers_prefer_prefix_then_word_start_then_substring() {
        assert_eq!(match_tier("fri", "Frieren"), 4);
        assert_eq!(match_tier("fri", "Sousou no Frieren"), 3);
        assert_eq!(match_tier("rier", "Frieren"), 2);
        assert_eq!(match_tier("fri", "Focus previous anime"), 1);
        assert_eq!(match_tier("frn", "Frieren"), 1);
        assert_eq!(match_tier("fr", "Far river"), 0);
    }

    #[test]
    fn titles_beat_commands_and_destructive_needs_a_word() {
        let anime = tiered("fri", &["Sousou no Frieren"], Kind::Content);
        let command = tiered("fri", &["Focus previous anime"], Kind::Command);
        assert!(anime > command);
        assert_eq!(
            tiered("rmv", &["Remove from list"], Kind::Destructive),
            i32::MIN
        );
        assert!(tiered("remove", &["Remove from list"], Kind::Destructive) > i32::MIN);
        // A command matching better than a title still comes first.
        assert!(
            tiered("sync", &["Synchronize"], Kind::Command)
                > tiered("sync", &["Some year cinema"], Kind::Content)
        );
    }

    #[test]
    fn every_page_is_reachable() {
        let idle = pages(false);
        assert!(idle.iter().any(|(pg, _, _)| *pg == Page::Settings));
        assert!(!idle.iter().any(|(pg, _, _)| *pg == Page::NowPlaying));
        assert_eq!(
            idle.iter()
                .filter(|(pg, _, _)| matches!(pg, Page::AnimeList(_)))
                .count(),
            ListTab::ALL.len()
        );
        let active = pages(true);
        assert!(active.iter().any(|(pg, _, _)| *pg == Page::NowPlaying));
    }

    #[test]
    fn palette_hides_self_and_score_actions() {
        assert!(hidden_action("seiton::ToggleCommandPalette"));
        assert!(hidden_action("seiton::Score5"));
        assert!(!hidden_action("seiton::PlayNext"));
    }
}
