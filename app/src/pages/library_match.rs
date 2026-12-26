//! "Match..." (MATCH-11, #241): tell Seiton which anime and episode a library file
//! is. A dialog over the Library page with the matcher's best guesses for the file, a search
//! over the list and the anime saved on this computer (no network needed), and an episode
//! field. The match is locked (`AppState::match_file`), so scans keep it; Unmatch gives the
//! file back to the matcher.

use std::path::PathBuf;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::{Anime, AnimeId};
use seiton_matching::{LocalFile, Matcher};
use seiton_ui::button::{btn_ghost, btn_primary_enabled};
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::{dialog_card, dialog_title, modal_dismissable};
use seiton_ui::input::{search_field, text_input};
use seiton_ui::menu::{menu_list, menu_row};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::library_browser::ParsedName;
use super::play_menu::confidence_meter;
use crate::palette::match_tier;
use crate::shell::Shell;
use crate::state::OrLog;

/// Rows the search shows at most.
const SHOWN_MAX: usize = 50;
/// Guesses the matcher offers before anything is typed.
const SUGGESTED_MAX: usize = 8;

/// One anime the dialog can offer.
#[derive(Clone, Debug)]
struct Choice {
    id: AnimeId,
    title: SharedString,
    /// Episode count, when known.
    total: Option<u32>,
    /// Every name the search looks at: titles, AniList synonyms and the user's own.
    names: Vec<String>,
    /// The list status, or that it is not on the list.
    caption: SharedString,
    on_list: bool,
}

impl Choice {
    fn new(anime: &Anime, title: SharedString, extra_names: &[String]) -> Self {
        let t = &anime.titles;
        let names = [title.as_ref(), &t.romaji, &t.english, &t.native]
            .into_iter()
            .chain(anime.synonyms.iter().map(String::as_str))
            .chain(extra_names.iter().map(String::as_str))
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect();
        Choice {
            id: anime.id,
            total: anime.total_episodes(),
            title,
            names,
            caption: "Not on list".into(),
            on_list: false,
        }
    }
}

/// The anime the file will be matched to.
#[derive(Clone, Debug)]
struct Chosen {
    id: AnimeId,
    title: SharedString,
    total: Option<u32>,
}

impl From<&Choice> for Chosen {
    fn from(c: &Choice) -> Self {
        Chosen {
            id: c.id,
            title: c.title.clone(),
            total: c.total,
        }
    }
}

/// The open dialog (lives in `LibraryBrowser`).
pub(super) struct FileMatch {
    path: PathBuf,
    name: SharedString,
    query: Entity<InputState>,
    episode: Entity<InputState>,
    pool: Vec<Choice>,
    /// The matcher's best guesses for the file, highest first, with their scores (NP-12).
    suggested: Vec<(AnimeId, f64)>,
    /// What the list shows: `pool` indices with the guess score, worked out when the text or
    /// the pool changes, never in render.
    shown: Vec<(usize, Option<f64>)>,
    chosen: Option<Chosen>,
    /// Why "Match" did not go through.
    error: Option<SharedString>,
    /// The guesses and the saved anime are still being read.
    loading: bool,
}

impl FileMatch {
    fn refresh(&mut self, cx: &Context<Shell>) {
        let query = self.query.read(cx).value();
        self.shown = rank_choices(&query, &self.pool, &self.suggested, SHOWN_MAX);
    }

    /// Take pool entry `i` and move on to the episode.
    fn choose(&mut self, i: usize, window: &mut Window, cx: &mut Context<Shell>) {
        self.chosen = Some(Chosen::from(&self.pool[i]));
        self.error = None;
        self.episode.update(cx, |e, cx| e.focus(window, cx));
        cx.notify();
    }
}

/// Give the chosen anime the title and episode count `pool` has for it. A matched anime that is
/// not on the list is only known by its id until the saved anime are read.
fn fill_in_chosen(chosen: &mut Option<Chosen>, pool: &[Choice]) {
    if let Some(c) = chosen
        && let Some(known) = pool.iter().find(|p| p.id == c.id)
    {
        *c = Chosen::from(known);
    }
}

/// What the list shows for `query`: the matcher's guesses (in their order) while it is
/// empty, else every choice with a name that matches (palette tiers: prefix, word start,
/// inside, loose), best tier first, then guesses, then anime on the list, then pool order.
fn rank_choices(
    query: &str,
    pool: &[Choice],
    suggested: &[(AnimeId, f64)],
    limit: usize,
) -> Vec<(usize, Option<f64>)> {
    if query.trim().is_empty() {
        return suggested
            .iter()
            .filter_map(|(id, score)| Some((pool.iter().position(|c| c.id == *id)?, Some(*score))))
            .take(limit)
            .collect();
    }
    let score_of = |id: AnimeId| suggested.iter().find(|(s, _)| *s == id).map(|(_, v)| *v);
    let mut hits: Vec<(u8, usize, Option<f64>)> = pool
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let tier = c.names.iter().map(|n| match_tier(query, n)).max()?;
            (tier > 0).then(|| (tier, i, score_of(c.id)))
        })
        .collect();
    hits.sort_by_key(|&(tier, i, score)| {
        (
            std::cmp::Reverse(tier),
            score.is_none(),
            !pool[i].on_list,
            i,
        )
    });
    hits.into_iter()
        .take(limit)
        .map(|(_, i, score)| (i, score))
        .collect()
}

/// The episode typed into the dialog: a whole number, at most `total` when the anime's
/// episode count is known.
fn check_episode(text: &str, total: Option<u32>) -> Result<u32, String> {
    let n: u32 = text
        .trim()
        .parse()
        .map_err(|_| "Enter an episode number".to_string())?;
    match total {
        Some(t) if n > t => Err(format!("Only {t} episode{}", if t == 1 { "" } else { "s" })),
        _ => Ok(n),
    }
}

impl Shell {
    /// Open "Match..." for the library file at `path` (#241).
    pub(crate) fn open_match_dialog(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        // The row can be gone when a scan finished since the page was drawn.
        let Some(row) = state.library().and_then(|l| l.row(&path)).cloned() else {
            return;
        };
        // The stored spelling of the path, which the match is saved under.
        let path = PathBuf::from(&row.path);
        let parsed = ParsedName::of(&row);
        // The episode it holds now, else the one in its name, else 1.
        let episode = match (row.kind.as_str(), row.episode) {
            ("main", Some(e)) => e,
            _ => parsed
                .episode
                .as_deref()
                .and_then(|e| e.trim().parse::<f64>().ok())
                .filter(|e| *e >= 0.0)
                .map_or(1, |e| e as u32),
        };
        let pool: Vec<Choice> = state
            .rows
            .iter()
            .map(|r| {
                let own = state.user.get(&r.anime.id).map(|u| u.synonyms.as_slice());
                Choice {
                    caption: r.entry.status.group().name().into(),
                    on_list: true,
                    ..Choice::new(&r.anime, r.title.clone(), own.unwrap_or_default())
                }
            })
            .collect();
        // A matched file starts from its anime, so that only the episode needs changing.
        let chosen = row.media_id.map(|id| {
            let anime = state.anime(id);
            Chosen {
                id,
                title: anime.map_or_else(|| format!("#{id}").into(), |a| state.title_of(a)),
                total: anime.and_then(Anime::total_episodes),
            }
        });
        let roots: Vec<String> = state
            .settings
            .library
            .folders
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let store = state.services.store.clone();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());

        let query = super::text_field(window, cx, "Search");
        cx.subscribe_in(&query, window, |this, _, ev: &InputEvent, window, cx| {
            let Some(m) = this.pages.browser.matching.as_mut() else {
                return;
            };
            match ev {
                InputEvent::Change => {
                    m.refresh(cx);
                    cx.notify();
                }
                // Enter takes the top row.
                InputEvent::PressEnter { .. } => {
                    if let Some(&(i, _)) = m.shown.first() {
                        m.choose(i, window, cx);
                    }
                }
                _ => {}
            }
        })
        .detach();
        let field = super::text_field(window, cx, "");
        field.update(cx, |e, cx| e.set_value(episode.to_string(), window, cx));
        cx.subscribe_in(&field, window, |this, _, ev: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.confirm_match(cx);
            }
        })
        .detach();
        query.update(cx, |q, cx| q.focus(window, cx));

        self.pages.browser.renaming = None;
        self.pages.browser.matching = Some(FileMatch {
            path: path.clone(),
            name: name.into(),
            query,
            episode: field,
            pool,
            suggested: Vec::new(),
            shown: Vec::new(),
            chosen,
            error: None,
            loading: true,
        });

        // The matcher's guesses and the saved anime, off the UI thread. The recognition data
        // is built already in practice (startup scan) and kept across list edits (#251).
        let rec = self.state.update(cx, |s, _| s.recognition());
        let work = cx.background_spawn(async move {
            let lf = LocalFile::new(&row.path, &roots);
            let suggested = Matcher::new(&rec.container).candidates(&lf, SUGGESTED_MAX);
            (suggested, store.all_anime().or_log("the saved anime"))
        });
        cx.spawn(async move |this, cx| {
            let (suggested, saved) = work.await;
            let _ = this.update(cx, |this, cx| {
                // Not for a dialog that was closed, or opened again, in the meantime.
                let Some(m) = this
                    .pages
                    .browser
                    .matching
                    .as_mut()
                    .filter(|m| m.loading && m.path == path)
                else {
                    return;
                };
                let state = this.state.read(cx);
                let listed: std::collections::HashSet<AnimeId> =
                    m.pool.iter().map(|c| c.id).collect();
                m.pool.extend(
                    saved
                        .iter()
                        .filter(|a| !listed.contains(&a.id))
                        .map(|a| Choice::new(a, state.title_of(a), &[])),
                );
                fill_in_chosen(&mut m.chosen, &m.pool);
                m.suggested = suggested;
                m.loading = false;
                m.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// "Match": store the chosen anime and episode (#241).
    fn confirm_match(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.pages.browser.matching.as_mut() else {
            return;
        };
        let text = m.episode.read(cx).value();
        let checked = match &m.chosen {
            Some(c) => check_episode(&text, c.total).map(|n| (c.clone(), n)),
            None => Err("Select an anime".into()),
        };
        match checked {
            Ok((c, episode)) => {
                let path = m.path.clone();
                self.pages.browser.matching = None;
                self.state
                    .update(cx, |s, cx| s.match_file(&path, c.id, episode, c.title, cx));
            }
            Err(e) => m.error = Some(e.into()),
        }
        cx.notify();
    }

    /// The "Match..." dialog, when open.
    pub(crate) fn render_match_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let m = self.pages.browser.matching.as_ref()?;
        let theme = Theme::of(cx).clone();
        let chosen = m.chosen.as_ref();
        // Fixed height so the centred dialog stays put while typing (#348).
        let mut list = menu_list("match-results").h(px(260.0));
        for (row, &(i, score)) in m.shown.iter().enumerate() {
            let c = &m.pool[i];
            list = list.child(
                menu_row(&theme, chosen.is_some_and(|x| x.id == c.id))
                    .id(("match-row", row))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(cut_text(c.title.clone())),
                    )
                    .child(match score {
                        Some(s) => confidence_meter(&theme, s).into_any_element(),
                        None => div()
                            .flex_none()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(c.caption.clone())
                            .into_any_element(),
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(m) = this.pages.browser.matching.as_mut() {
                            m.choose(i, window, cx);
                        }
                    })),
            );
        }
        if m.shown.is_empty() {
            let empty_text = if m.loading {
                "Searching\u{2026}"
            } else if m.query.read(cx).value().trim().is_empty() {
                "Type to search"
            } else {
                "No anime found"
            };
            list = list.child(
                div()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(layout::SPACE_SM))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(empty_text),
            );
        }
        let can_match = chosen.is_some();
        let card = dialog_card(&theme)
            .w(px(440.0))
            .child(dialog_title(&theme, "Match to anime"))
            .child(
                div()
                    .truncate()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(cut_text(m.name.clone())),
            )
            .child(search_field(&theme, &m.query))
            .child(list)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_SM))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(div().flex_none().child("Episode"))
                    .child(
                        div()
                            .w(px(80.0))
                            .flex_none()
                            .child(text_input(&theme, &m.episode)),
                    )
                    .children(chosen.map(|c| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(cut_text(c.title.clone()))
                    })),
            )
            .children(m.error.clone().map(|e| {
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.danger)
                    .child(e)
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(layout::SPACE_SM))
                    .child(
                        btn_ghost(&theme, "Cancel")
                            .id("match-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pages.browser.matching = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        btn_primary_enabled(&theme, "Match", can_match)
                            .id("match-ok")
                            .when(can_match, |el| {
                                el.on_click(cx.listener(|this, _, _, cx| this.confirm_match(cx)))
                            }),
                    ),
            );
        Some(modal_dismissable(
            "match-file",
            window.viewport_size(),
            div().child(card),
            cx.listener(|this, _, _, cx| {
                this.pages.browser.matching = None;
                cx.notify();
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: u32, title: &str, on_list: bool) -> Choice {
        let mut anime = Anime::new(AnimeId(id));
        anime.titles.romaji = title.into();
        Choice {
            on_list,
            ..Choice::new(&anime, SharedString::from(title.to_string()), &[])
        }
    }

    fn ids(pool: &[Choice], shown: &[(usize, Option<f64>)]) -> Vec<u32> {
        shown.iter().map(|&(i, _)| pool[i].id.0).collect()
    }

    #[test]
    fn empty_query_lists_the_guesses_in_order() {
        let pool = [
            choice(1, "Frieren", true),
            choice(2, "Dandadan", true),
            choice(3, "Dungeon Meshi", false),
        ];
        // A guess missing from the pool is skipped.
        let suggested = [(AnimeId(3), 9.0), (AnimeId(9), 8.0), (AnimeId(1), 4.0)];
        let shown = rank_choices("  ", &pool, &suggested, 10);
        assert_eq!(ids(&pool, &shown), [3, 1]);
        assert_eq!(shown[0].1, Some(9.0));
        assert!(rank_choices("", &pool, &[], 10).is_empty());
    }

    #[test]
    fn typed_query_ranks_by_tier_then_guess_then_list() {
        let pool = [
            choice(1, "Made in Abyss", true),
            choice(2, "Dandadan", false),
            choice(3, "Dandadan", true),
            choice(4, "Abyss Dandadan", true),
            choice(5, "Dungeon Meshi", true),
        ];
        let shown = rank_choices("dan", &pool, &[(AnimeId(2), 7.0)], 10);
        // Prefix matches first (the guess before the list entry), then a word start.
        assert_eq!(ids(&pool, &shown), [2, 3, 4]);
        assert_eq!(shown[0].1, Some(7.0));
        // Without a guess, the list comes before other saved anime.
        assert_eq!(ids(&pool, &rank_choices("dan", &pool, &[], 2)), [3, 2]);
        assert!(rank_choices("zzz", &pool, &[], 10).is_empty());
    }

    #[test]
    fn search_finds_synonyms_and_the_users_own_names() {
        let mut anime = Anime::new(AnimeId(1));
        anime.titles.romaji = "Sousou no Frieren".into();
        anime.synonyms = vec!["Frieren at the Funeral".into()];
        let pool = [Choice::new(
            &anime,
            "Frieren".into(),
            &["Elf Show".to_string()],
        )];
        for q in ["sousou", "funeral", "elf"] {
            assert_eq!(ids(&pool, &rank_choices(q, &pool, &[], 5)), [1], "{q}");
        }
    }

    #[test]
    fn saved_anime_fill_in_the_chosen_one() {
        let mut saved = Anime::new(AnimeId(2));
        saved.episodes = Some(12);
        let pool = [
            choice(1, "Frieren", true),
            Choice::new(&saved, "Dandadan".into(), &[]),
        ];
        let by_id = |id: u32| {
            Some(Chosen {
                id: AnimeId(id),
                title: format!("#{id}").into(),
                total: None,
            })
        };
        let mut chosen = by_id(2);
        fill_in_chosen(&mut chosen, &pool);
        let c = chosen.unwrap();
        assert_eq!((c.id, c.title.as_ref()), (AnimeId(2), "Dandadan"));
        assert!(check_episode("13", c.total).is_err());
        // Not saved: it keeps its id.
        let mut chosen = by_id(3);
        fill_in_chosen(&mut chosen, &pool);
        assert_eq!(chosen.unwrap().title, "#3");
        let mut none = None;
        fill_in_chosen(&mut none, &pool);
        assert!(none.is_none());
    }

    #[test]
    fn episode_must_be_a_number_within_the_count() {
        assert_eq!(check_episode(" 7 ", Some(28)), Ok(7));
        assert_eq!(check_episode("0", Some(28)), Ok(0));
        assert_eq!(check_episode("40", None), Ok(40));
        assert_eq!(
            check_episode("29", Some(28)),
            Err("Only 28 episodes".into())
        );
        assert_eq!(check_episode("2", Some(1)), Err("Only 1 episode".into()));
        assert!(check_episode("seven", None).is_err());
        assert!(check_episode("-1", None).is_err());
    }
}
