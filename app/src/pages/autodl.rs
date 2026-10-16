//! Auto-downloader UI (TOR-14, spec 13.9/13.10): rules list and rule editor (validation
//! from `save_rule`), profiles, the queue with download/remove, "Check RSS feed" (run now),
//! simulation results and the auto-downloader settings.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_core::{AiringStatus, AnimeId};
use seiton_torrent::autodl::{
    AutoDlProfile, AutoDlRule, ConditionAction, EpisodeType, ProfileCondition, SimulationResult,
    TitleComparison,
};
use seiton_ui::badge::{badge, badge_accent, badge_success, notice_chip};
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary, icon_button};
use seiton_ui::dialog::{dialog_card, dialog_title, modal, text_tooltip};
use seiton_ui::icons::Icon;
use seiton_ui::input::{search_field, text_input};
use seiton_ui::menu::{menu_row, popover_card};
use seiton_ui::tabs::{tab, tab_bar};
use seiton_ui::theme::{Theme, hairline, layout, wash};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::ui_size;

use super::empty_state;
use super::settings::{setting_row, settings_card};
use super::text_field;
use super::torrents::{
    TorConfirm, ago, caption, input_field, labeled, read_input, select_box, set_input, split_list,
};
use super::torrents_filters::new_input;
use crate::shell::Shell;
use crate::state::AppState;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AdTab {
    #[default]
    Rules,
    Profiles,
    Queue,
    Settings,
}

pub struct RuleEditor {
    rule: AutoDlRule,
    is_new: bool,
    anime_filter: Entity<InputState>,
    destination: Entity<InputState>,
    comparison_title: Entity<InputState>,
    episodes: Entity<InputState>,
    offset: Entity<InputState>,
    groups: Entity<InputState>,
    resolutions: Entity<InputState>,
    min_seeders: Entity<InputState>,
    min_size: Entity<InputState>,
    max_size: Entity<InputState>,
    additional: Entity<InputState>,
    exclude: Entity<InputState>,
    error: Option<String>,
    /// "Multiple series at once" (13.9): one rule per entry, shared settings.
    batch: Option<Vec<BatchEntry>>,
}

/// A batch entry as the editor renders it: (anime, title, destination, comparison title).
type BatchRow = (
    AnimeId,
    SharedString,
    Entity<InputState>,
    Entity<InputState>,
);

/// One anime of the "Multiple series at once" form.
struct BatchEntry {
    media_id: AnimeId,
    title: SharedString,
    destination: Entity<InputState>,
    comparison: Entity<InputState>,
}

/// Anime picker filter (13.9), persisted in `session.json`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerFilter {
    Airing,
    AiringUpcoming,
    All,
}

impl PickerFilter {
    fn from_id(s: &str) -> Self {
        match s {
            "airing" => PickerFilter::Airing,
            "all" => PickerFilter::All,
            _ => PickerFilter::AiringUpcoming,
        }
    }
    fn id(self) -> &'static str {
        match self {
            PickerFilter::Airing => "airing",
            PickerFilter::AiringUpcoming => "airing_upcoming",
            PickerFilter::All => "all",
        }
    }
    fn next(self) -> Self {
        match self {
            PickerFilter::Airing => PickerFilter::AiringUpcoming,
            PickerFilter::AiringUpcoming => PickerFilter::All,
            PickerFilter::All => PickerFilter::Airing,
        }
    }
    fn label(self) -> SharedString {
        match self {
            PickerFilter::Airing => SharedString::new_static("Showing airing only"),
            PickerFilter::AiringUpcoming => SharedString::new_static("Showing airing & upcoming"),
            PickerFilter::All => SharedString::new_static("Showing all"),
        }
    }
    fn accepts(self, s: Option<AiringStatus>) -> bool {
        match self {
            PickerFilter::Airing => s == Some(AiringStatus::Releasing),
            PickerFilter::AiringUpcoming => matches!(
                s,
                Some(AiringStatus::Releasing | AiringStatus::NotYetReleased)
            ),
            PickerFilter::All => true,
        }
    }
}

fn airing_label(s: Option<AiringStatus>) -> &'static str {
    match s {
        Some(AiringStatus::Releasing) => "Airing",
        Some(AiringStatus::Finished) => "Finished",
        Some(AiringStatus::NotYetReleased) => "Not yet aired",
        Some(AiringStatus::Cancelled) => "Cancelled",
        Some(AiringStatus::Hiatus) => "Hiatus",
        None => "",
    }
}

pub struct ProfileEditor {
    profile: AutoDlProfile,
    name: Entity<InputState>,
    groups: Entity<InputState>,
    resolutions: Entity<InputState>,
    min_score: Entity<InputState>,
    min_seeders: Entity<InputState>,
    min_size: Entity<InputState>,
    max_size: Entity<InputState>,
    delay: Entity<InputState>,
    skip_delay: Entity<InputState>,
    cond_term: Entity<InputState>,
    cond_score: Entity<InputState>,
    cond_regex: bool,
    cond_action: ConditionAction,
    error: Option<String>,
}

pub struct AutoDlUi {
    pub tab: AdTab,
    pub rule: Option<RuleEditor>,
    pub profile: Option<ProfileEditor>,
    simulation: Option<(String, Vec<SimulationResult>)>,
    simulating: bool,
    interval: Entity<InputState>,
    message: Option<String>,
}

impl AutoDlUi {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            tab: AdTab::Rules,
            rule: None,
            profile: None,
            simulation: None,
            simulating: false,
            interval: text_field(window, cx, "20"),
            message: None,
        }
    }

    /// Close the simulation results dialog (Esc, #14); true when it was open.
    pub(crate) fn close_simulation(&mut self) -> bool {
        self.simulation.take().is_some()
    }
}

fn join(v: &[String], sep: &str) -> String {
    v.join(sep)
}

fn num<T: std::str::FromStr + Default>(s: &str) -> Result<T, ()> {
    if s.trim().is_empty() {
        Ok(T::default())
    } else {
        s.trim().parse().map_err(|_| ())
    }
}

fn condition_action_label(a: ConditionAction) -> &'static str {
    match a {
        ConditionAction::Score => "Score",
        ConditionAction::Block => "Block",
        ConditionAction::Require => "Require",
    }
}

/// A row of toggle chips for picking sources.
fn provider_chips(
    theme: &Theme,
    key: &str,
    sources: &[(String, String)],
    selected: &[String],
    on_toggle: impl Fn(&mut Shell, String, &mut Context<Shell>) + Clone + 'static,
    cx: &mut Context<Shell>,
) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(4.0))
        .children(sources.iter().map(|(id, name)| {
            let on = selected.contains(id);
            let f = on_toggle.clone();
            let id2 = id.clone();
            let chip = if on {
                badge_accent(theme, name.clone())
            } else {
                badge(theme, name.clone())
            };
            chip.id(ElementId::from(SharedString::from(format!("{key}-{id}"))))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    f(this, id2.clone(), cx);
                    cx.notify();
                }))
        }))
}

fn toggle_in(v: &mut Vec<String>, id: String) {
    if let Some(p) = v.iter().position(|x| *x == id) {
        v.remove(p);
    } else {
        v.push(id);
    }
}

impl Shell {
    fn ad_sources(&self, cx: &gpui::App) -> Vec<(String, String)> {
        self.state
            .read(cx)
            .torrent
            .sources
            .iter()
            .filter(|s| s.search_url.is_some() || s.id == "subsplease")
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect()
    }

    /// Default destination (13.9): the anime's folder, else `<library>/<title>`.
    pub(crate) fn default_destination(&self, id: AnimeId, cx: &gpui::App) -> PathBuf {
        let s = self.state.read(cx);
        if let Some(f) = s
            .user
            .get(&id)
            .map(|u| u.folder.trim().to_string())
            .filter(|f| !f.is_empty())
        {
            return PathBuf::from(f);
        }
        if let Some(f) = s.library.as_ref().and_then(|l| l.folder_of(id)) {
            return f;
        }
        let title = s
            .row(id)
            .map(|r| r.anime.titles.romaji.clone())
            .filter(|t| !t.is_empty())
            .or_else(|| s.row(id).map(|r| r.title.to_string()))
            .unwrap_or_default();
        match s.settings.library.folders.first() {
            Some(root) if !title.is_empty() => {
                root.join(seiton_torrent::util::sanitize_folder_title(&title))
            }
            _ => PathBuf::new(),
        }
    }

    fn open_rule(
        &mut self,
        rule: AutoDlRule,
        is_new: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ed = RuleEditor {
            anime_filter: new_input(window, cx, ""),
            destination: new_input(window, cx, &rule.destination.display().to_string()),
            comparison_title: new_input(window, cx, &rule.comparison_title),
            episodes: new_input(
                window,
                cx,
                &rule
                    .episode_numbers
                    .iter()
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            offset: new_input(window, cx, &rule.custom_episode_offset.to_string()),
            groups: new_input(window, cx, &join(&rule.release_groups, ", ")),
            resolutions: new_input(window, cx, &join(&rule.resolutions, ", ")),
            min_seeders: new_input(window, cx, &rule.min_seeders.to_string()),
            min_size: new_input(window, cx, &rule.min_size),
            max_size: new_input(window, cx, &rule.max_size),
            additional: new_input(window, cx, &join(&rule.additional_terms, "; ")),
            exclude: new_input(window, cx, &join(&rule.exclude_terms, ", ")),
            rule,
            is_new,
            error: None,
            batch: None,
        };
        self.pages.torrents.autodl.rule = Some(ed);
        self.pages.torrents.tab = super::torrents::TorTab::AutoDownloader;
        cx.notify();
    }

    /// "New rule > Multiple series at once" (13.9).
    fn open_batch_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rule = AutoDlRule {
            enabled: true,
            episode_type: EpisodeType::Recent,
            ..Default::default()
        };
        self.open_rule(rule, true, window, cx);
        if let Some(ed) = self.pages.torrents.autodl.rule.as_mut() {
            ed.batch = Some(Vec::new());
        }
    }

    /// Picked an anime in the rule editor: set it, or add a batch entry.
    fn pick_rule_anime(&mut self, id: AnimeId, window: &mut Window, cx: &mut Context<Self>) {
        let dest = self.default_destination(id, cx).display().to_string();
        let (romaji, title) = {
            let s = self.state.read(cx);
            (
                s.row(id)
                    .map(|r| r.anime.titles.romaji.clone())
                    .unwrap_or_default(),
                s.row(id).map(|r| r.title.clone()).unwrap_or_default(),
            )
        };
        let Some(ed) = self.pages.torrents.autodl.rule.as_ref() else {
            return;
        };
        let filter = ed.anime_filter.clone();
        let batch = ed.batch.is_some();
        let (dest_e, cmp_e) = (ed.destination.clone(), ed.comparison_title.clone());
        set_input(&filter, "", window, cx);
        if batch {
            let destination = new_input(window, cx, &dest);
            let comparison = new_input(window, cx, &romaji);
            if let Some(entries) = self
                .pages
                .torrents
                .autodl
                .rule
                .as_mut()
                .and_then(|e| e.batch.as_mut())
                && !entries.iter().any(|e| e.media_id == id)
            {
                entries.push(BatchEntry {
                    media_id: id,
                    title,
                    destination,
                    comparison,
                });
            }
        } else {
            if let Some(ed) = self.pages.torrents.autodl.rule.as_mut() {
                ed.rule.media_id = id;
            }
            set_input(&dest_e, dest, window, cx);
            set_input(&cmp_e, romaji, window, cx);
        }
        cx.notify();
    }

    /// The anime combobox of the rule editor: list anime with covers, filtered by airing
    /// status (toggle) and the search text.
    fn rule_anime_picker(
        &mut self,
        theme: &Theme,
        anime_filter: &Entity<InputState>,
        label: String,
        cx: &mut Context<Self>,
    ) -> Div {
        let q = read_input(anime_filter, cx).to_lowercase();
        let mode = PickerFilter::from_id(&self.state.read(cx).session.torrents.anime_filter);
        let mut rows: Vec<_> = self
            .state
            .read(cx)
            .rows
            .iter()
            .filter(|r| q.is_empty() || r.title.to_lowercase().contains(&q))
            .filter(|r| mode.accepts(r.anime.status))
            .cloned()
            .collect();
        rows.sort_by_key(|r| r.title.to_lowercase());
        let total = rows.len();
        rows.truncate(8);
        let mut list = div().flex().flex_col();
        for r in rows {
            let id = r.anime.id;
            let source = self.poster_of(&r.anime, cx);
            list =
                list.child(
                    div()
                        .id(ElementId::from(SharedString::from(format!(
                            "ad-pick-{}",
                            id.0
                        ))))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(6.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(wash(0.06)))
                        .child(seiton_ui::poster::poster(
                            theme,
                            ("ad-pick-img", id.0 as usize),
                            source,
                            22.0,
                        ))
                        .child(div().flex_1().min_w_0().truncate().child(r.title.clone()))
                        .child(caption(theme, airing_label(r.anime.status)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_rule_anime(id, window, cx)
                        })),
                );
        }
        if total > 8 {
            list = list.child(caption(
                theme,
                format!("{} more; type to narrow the list.", total - 8),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(labeled(
                theme,
                &label,
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(div().flex_1().child(search_field(theme, anime_filter)))
                    .child(btn_ghost(theme, mode.label()).id("ad-pick-mode").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.state.update(cx, |s, _| {
                                s.session.torrents.anime_filter = mode.next().id().into();
                                s.save_session();
                            });
                            cx.notify();
                        }),
                    )),
            ))
            .child(list)
    }

    /// "New rule" (optionally for an anime, pre-filled with a group and resolution).
    pub(crate) fn open_new_rule(
        &mut self,
        media: Option<AnimeId>,
        group_res: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut rule = AutoDlRule {
            enabled: true,
            ..Default::default()
        };
        if let Some(id) = media {
            rule.media_id = id;
            rule.destination = self.default_destination(id, cx);
            rule.comparison_title = self
                .state
                .read(cx)
                .row(id)
                .map(|r| r.anime.titles.romaji.clone())
                .unwrap_or_default();
        }
        if let Some((g, r)) = group_res {
            if !g.is_empty() {
                rule.release_groups = vec![g];
            }
            if !r.is_empty() {
                rule.resolutions = vec![r];
            }
        }
        self.open_rule(rule, true, window, cx);
    }

    fn save_rule_editor(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.pages.torrents.autodl.rule.as_ref() else {
            return;
        };
        let r = |e: &Entity<InputState>| read_input(e, cx);
        let mut rule = ed.rule.clone();
        rule.destination = PathBuf::from(r(&ed.destination));
        rule.comparison_title = r(&ed.comparison_title);
        rule.release_groups = split_list(&r(&ed.groups), ',');
        rule.resolutions = split_list(&r(&ed.resolutions), ',');
        rule.min_size = r(&ed.min_size);
        rule.max_size = r(&ed.max_size);
        rule.additional_terms = split_list(&r(&ed.additional), ';');
        rule.exclude_terms = split_list(&r(&ed.exclude), ',');
        if let Some(entries) = ed.batch.as_ref() {
            // "Multiple series at once": one Recent rule per entry; entries without a
            // destination are skipped (13.9).
            let parsed = num(&r(&ed.min_seeders)).map_err(|_| "Min seeders must be a number.");
            let error = match parsed {
                Err(e) => Some(e.to_string()),
                Ok(_) if entries.is_empty() => Some("Add at least one anime.".to_string()),
                Ok(min_seeders) => {
                    rule.min_seeders = min_seeders;
                    rule.episode_type = EpisodeType::Recent;
                    rule.custom_episode_offset = 0;
                    rule.episode_numbers.clear();
                    let svc = self.state.read(cx).services.torrents.clone();
                    let mut errors = Vec::new();
                    let mut saved = Vec::new();
                    for e in entries {
                        let dest = r(&e.destination);
                        if dest.is_empty() {
                            continue;
                        }
                        let mut one = rule.clone();
                        one.id = 0;
                        one.media_id = e.media_id;
                        one.destination = PathBuf::from(dest);
                        one.comparison_title = r(&e.comparison);
                        match svc.save_rule(one) {
                            Ok(_) => saved.push(e.media_id),
                            Err(err) => errors.push(format!("{}: {err}", e.title)),
                        }
                    }
                    if let Some(entries) = self
                        .pages
                        .torrents
                        .autodl
                        .rule
                        .as_mut()
                        .and_then(|e| e.batch.as_mut())
                    {
                        entries.retain(|e| !saved.contains(&e.media_id));
                    }
                    (!errors.is_empty()).then(|| errors.join("\n"))
                }
            };
            match error {
                None => self.pages.torrents.autodl.rule = None,
                Some(e) => {
                    if let Some(ed) = self.pages.torrents.autodl.rule.as_mut() {
                        ed.error = Some(e);
                    }
                }
            }
            cx.notify();
            return;
        }
        let parsed = (|| -> Result<(), String> {
            rule.episode_numbers = split_list(&r(&ed.episodes), ',')
                .iter()
                .map(|s| s.parse::<u32>())
                .collect::<Result<_, _>>()
                .map_err(|_| "Episode numbers must be numbers.".to_string())?;
            rule.custom_episode_offset =
                num(&r(&ed.offset)).map_err(|_| "The offset must be a number.".to_string())?;
            rule.min_seeders = num(&r(&ed.min_seeders))
                .map_err(|_| "Min seeders must be a number.".to_string())?;
            Ok(())
        })();
        let result = parsed.and_then(|()| self.state.read(cx).services.torrents.save_rule(rule));
        match result {
            Ok(_) => self.pages.torrents.autodl.rule = None,
            Err(e) => {
                if let Some(ed) = self.pages.torrents.autodl.rule.as_mut() {
                    ed.error = Some(e);
                }
            }
        }
        cx.notify();
    }

    fn simulate_rule(&mut self, rule_id: i64, title: String, cx: &mut Context<Self>) {
        let svc = self.state.read(cx).services.torrents.clone();
        self.pages.torrents.autodl.simulating = true;
        let task = gpui_tokio::Tokio::spawn(cx, async move { svc.simulate(rule_id).await });
        cx.spawn(async move |this, cx| {
            let r = task.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.pages.torrents.autodl.simulating = false;
                this.pages.torrents.autodl.simulation = Some((
                    format!("Simulation results for rule \"{title}\" (ID: {rule_id})"),
                    r,
                ));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_profile(&mut self, p: AutoDlProfile, window: &mut Window, cx: &mut Context<Self>) {
        let n = |v: i64| if v == 0 { String::new() } else { v.to_string() };
        let ed = ProfileEditor {
            name: new_input(window, cx, &p.name),
            groups: new_input(window, cx, &join(&p.release_groups, ", ")),
            resolutions: new_input(window, cx, &join(&p.resolutions, ", ")),
            min_score: new_input(window, cx, &n(p.minimum_score.into())),
            min_seeders: new_input(window, cx, &n(p.min_seeders.into())),
            min_size: new_input(window, cx, &p.min_size),
            max_size: new_input(window, cx, &p.max_size),
            delay: new_input(window, cx, &n(p.delay_minutes.into())),
            skip_delay: new_input(window, cx, &n(p.skip_delay_score.into())),
            cond_term: new_input(window, cx, ""),
            cond_score: new_input(window, cx, "10"),
            cond_regex: false,
            cond_action: ConditionAction::Score,
            profile: p,
            error: None,
        };
        self.pages.torrents.autodl.profile = Some(ed);
        cx.notify();
    }

    fn save_profile_editor(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.pages.torrents.autodl.profile.as_ref() else {
            return;
        };
        let r = |e: &Entity<InputState>| read_input(e, cx);
        let mut p = ed.profile.clone();
        p.name = r(&ed.name);
        p.release_groups = split_list(&r(&ed.groups), ',');
        p.resolutions = split_list(&r(&ed.resolutions), ',');
        p.min_size = r(&ed.min_size);
        p.max_size = r(&ed.max_size);
        let parsed = (|| -> Result<(), String> {
            let bad = |f: &str| format!("{f} must be a number.");
            p.minimum_score = num(&r(&ed.min_score)).map_err(|_| bad("Minimum score"))?;
            p.min_seeders = num(&r(&ed.min_seeders)).map_err(|_| bad("Min seeders"))?;
            p.delay_minutes = num(&r(&ed.delay)).map_err(|_| bad("Delay"))?;
            p.skip_delay_score = num(&r(&ed.skip_delay)).map_err(|_| bad("Skip delay score"))?;
            Ok(())
        })();
        let result = parsed.and_then(|()| self.state.read(cx).services.torrents.save_profile(p));
        match result {
            Ok(_) => self.pages.torrents.autodl.profile = None,
            Err(e) => {
                if let Some(ed) = self.pages.torrents.autodl.profile.as_mut() {
                    ed.error = Some(e);
                }
            }
        }
        cx.notify();
    }

    // ---- the tab -------------------------------------------------------------------------

    pub(crate) fn autodl_tab(
        &mut self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = self.pages.torrents.autodl.tab;
        let (queue_len, rules_len, profiles_len) = {
            let t = &self.state.read(cx).torrent;
            (t.items.len(), t.rules.len(), t.profiles.len())
        };
        let pill = |label: String, t: AdTab, cx: &mut Context<Self>| {
            tab(theme, label, current == t)
                .id(ElementId::from(SharedString::from(format!("ad-tab-{t:?}"))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pages.torrents.autodl.tab = t;
                    cx.notify();
                }))
        };
        let count = |label: &str, n: usize| {
            if n > 0 {
                format!("{label} ({n})")
            } else {
                label.to_string()
            }
        };
        let tabs = tab_bar(theme)
            .child(pill(count("Rules", rules_len), AdTab::Rules, cx))
            .child(pill(count("Profiles", profiles_len), AdTab::Profiles, cx))
            .child(pill(count("Queue", queue_len), AdTab::Queue, cx))
            .child(pill("Settings".into(), AdTab::Settings, cx));
        let actions = (current == AdTab::Rules).then(|| self.ad_rule_actions(theme, cx));
        let head = self.ad_status_card(theme, cx);
        let body = match current {
            AdTab::Rules => self.ad_rules(theme, cx),
            AdTab::Profiles => self.ad_profiles(theme, cx),
            AdTab::Queue => self.ad_queue(theme, cx),
            AdTab::Settings => self.ad_settings(theme, cx),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(head)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    // Flex, so the outlined track hugs its tabs instead of filling the row.
                    .child(div().flex_1().flex().child(tabs))
                    .children(actions),
            )
            .child(body)
    }

    /// On/off, interval and last run in one card (redesign): "disabled" is a state of the
    /// card, not a warning, and offline simply waits.
    fn ad_status_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (enabled, running, last, interval, offline) = {
            let s = self.state.read(cx);
            let t = &s.torrent;
            (
                t.settings.autodl.enabled,
                t.autodl_running,
                t.last_run.clone(),
                t.settings.autodl.interval_min,
                s.connectivity == seiton_sync::Connectivity::Offline,
            )
        };
        let last_text = last.map(|r| {
            if r.message.is_empty() {
                format!(
                    "last run: {} downloaded, {} queued, {} delayed",
                    r.downloaded, r.queued, r.delayed
                )
            } else {
                r.message
            }
        });
        let mut parts: Vec<String> = Vec::new();
        if !enabled {
            parts.push("Rules are kept, nothing is checked".into());
        } else {
            parts.push(if offline {
                "Offline".to_string()
            } else {
                format!("Every {interval} minutes")
            });
            parts.extend(last_text);
        }
        let switch = toggle_switch(theme, "ad-master", enabled)
            .id("ad-master-sw")
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, _| {
                    s.update_torrent_settings(|t| t.autodl.enabled = !enabled)
                });
                cx.notify();
            }));
        let run = btn_ghost(
            theme,
            if running {
                "Checking..."
            } else {
                "Check RSS feed"
            },
        )
        .id("ad-run")
        .when(!enabled, |el| el.opacity(0.4))
        .on_click(cx.listener(move |this, _, _, cx| {
            if enabled {
                this.state.read(cx).services.torrents.run_autodl_now();
            }
        }));
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.0))
            .px(px(18.0))
            .py(px(14.0))
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .child(switch)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(
                        SharedString::new_static(if enabled {
                            "Auto-downloader is on"
                        } else {
                            "Auto-downloader is off"
                        }),
                    ))
                    .child(caption(theme, parts.join(" · ")).truncate()),
            )
            .child(run)
    }

    /// New rule, plus the rarer actions in a menu (redesign).
    fn ad_rule_actions(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        const KEY: &str = "ad-rule-more";
        let open = self.pages.torrents.open.as_deref() == Some(KEY);
        let more = icon_button(theme, Icon::More, true)
            .id("ad-rule-more-btn")
            .size(px(30.0))
            .tooltip(text_tooltip("More"))
            .on_click(cx.listener(|this, _, _, cx| {
                let t = &mut this.pages.torrents;
                t.open = if t.open.as_deref() == Some(KEY) {
                    None
                } else {
                    Some(KEY.to_string())
                };
                cx.notify();
            }));
        let mut more_el = div().relative().child(more);
        if open {
            let card = popover_card(theme)
                .id("ad-rule-more-card")
                .w(px(260.0))
                .child(
                    menu_row(theme, false)
                        .id("ad-new-batch")
                        .child(SharedString::new_static("Multiple series at once..."))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pages.torrents.open = None;
                            this.open_batch_rule(window, cx)
                        })),
                )
                .child(
                    menu_row(theme, false)
                        .id("ad-rm-finished")
                        .child(SharedString::new_static("Remove no longer airing media"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pages.torrents.open = None;
                            this.pages.torrents.confirm = Some(TorConfirm::RemoveFinishedRules);
                            cx.notify();
                        })),
                );
            more_el = more_el.child(seiton_ui::menu::float_at(
                3,
                "ad-rule-more-float",
                div().child(card),
                34.0,
                cx.listener(|this, _, _, cx| {
                    this.pages.torrents.open = None;
                    cx.notify();
                }),
            ));
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(more_el)
            .child(btn_primary(theme, "New rule").id("ad-new").on_click(
                cx.listener(|this, _, window, cx| this.open_new_rule(None, None, window, cx)),
            ))
    }

    fn ad_rules(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (rules, profiles) = {
            let t = &self.state.read(cx).torrent;
            (t.rules.clone(), t.profiles.clone())
        };
        let out = div().flex().flex_col().gap(px(10.0));
        if rules.is_empty() {
            return out.child(empty_state(
                theme,
                Icon::Download,
                "No rules",
                "Create a rule to download new episodes of an anime automatically.",
            ));
        }
        // Sort: missing media last; releasing, finished, upcoming; then title (13.9).
        let s = self.state.read(cx);
        type Card = (
            AutoDlRule,
            Option<AiringStatus>,
            Option<seiton_core::Anime>,
            SharedString,
        );
        let mut cards: Vec<Card> = rules
            .into_iter()
            .map(|r| {
                let row = s.row(r.media_id);
                let status = row.and_then(|row| row.anime.status);
                let title = row
                    .map(|row| row.title.clone())
                    .unwrap_or_else(|| format!("#{}", r.media_id.0).into());
                (r, status, row.map(|row| row.anime.clone()), title)
            })
            .collect();
        cards.sort_by_key(|(r, st, anime, title)| {
            let rank = match st {
                Some(AiringStatus::Releasing) => 0,
                Some(AiringStatus::Finished) => 1,
                Some(AiringStatus::NotYetReleased) => 2,
                _ => 1,
            };
            (anime.is_none(), rank, title.to_lowercase(), r.id)
        });
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .overflow_hidden();
        for (rule, status, anime, title) in cards {
            let id = rule.id;
            let in_list = anime.is_some();
            // One quiet line of settings instead of a row of chips (redesign).
            let mut parts: Vec<String> = vec![match rule.episode_type {
                EpisodeType::Recent => "Recent releases".into(),
                EpisodeType::Selected => "Select episodes".into(),
            }];
            if !rule.release_groups.is_empty() {
                parts.push(rule.release_groups.join(", "));
            }
            if !rule.resolutions.is_empty() {
                parts.push(rule.resolutions.join(", "));
            }
            if !rule.providers.is_empty() {
                parts.push(rule.providers.join(", "));
            }
            if let Some(p) = rule
                .profile_id
                .and_then(|pid| profiles.iter().find(|p| p.id == pid))
            {
                parts.push(format!("{} profile", p.name));
            }
            // Only a missing anime is an error; "no longer airing" is grey.
            let note = if !in_list {
                Some(("This anime is not in your library", theme.danger))
            } else if status == Some(AiringStatus::Finished) {
                Some(("No longer airing", theme.text_faint))
            } else {
                None
            };
            let source = anime.as_ref().and_then(|a| self.poster_of(a, cx));
            let enabled = rule.enabled;
            let toggled = AutoDlRule {
                enabled: !enabled,
                ..rule.clone()
            };
            let switch = toggle_switch(theme, ("ad-rule-sw", id as usize), enabled)
                .id(ElementId::from(SharedString::from(format!(
                    "ad-rule-en-{id}"
                ))))
                .cursor_pointer()
                .tooltip(text_tooltip(if enabled { "Enabled" } else { "Disabled" }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Err(e) = this
                        .state
                        .read(cx)
                        .services
                        .torrents
                        .save_rule(toggled.clone())
                    {
                        this.state.update(cx, |s, _| s.flash(e, true));
                    }
                    cx.notify();
                }));
            list = list.child(
                div()
                    .id(ElementId::from(SharedString::from(format!("ad-rule-{id}"))))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(14.0))
                    .px(px(16.0))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .cursor_pointer()
                    .hover(|s| s.bg(wash(0.04)))
                    .child(
                        div()
                            .flex_none()
                            .when(!enabled, |el| el.opacity(0.5))
                            .child(seiton_ui::poster::poster(
                                theme,
                                ("ad-rule-img", id as usize),
                                source,
                                34.0,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .when(!enabled, |el| el.text_color(theme.text_muted))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(caption(theme, parts.join(" · ")).truncate())
                                    .children(note.map(|(t, c)| {
                                        div()
                                            .flex_none()
                                            .text_size(ui_size(layout::TEXT_SMALL))
                                            .text_color(c)
                                            .child(SharedString::from(format!("· {t}")))
                                    })),
                            ),
                    )
                    .child(switch)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_rule(rule.clone(), false, window, cx)
                    })),
            );
        }
        out.child(list)
    }

    fn ad_profiles(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let profiles = self.state.read(cx).torrent.profiles.clone();
        let mut list = div().flex().flex_col().gap(px(6.0));
        for p in profiles.iter().cloned() {
            let id = p.id;
            let mut details = Vec::new();
            if p.global {
                details.push("Global".to_string());
            }
            if !p.release_groups.is_empty() {
                details.push(p.release_groups.join(", "));
            }
            if !p.resolutions.is_empty() {
                details.push(p.resolutions.join(" > "));
            }
            if !p.conditions.is_empty() {
                details.push(format!("{} conditions", p.conditions.len()));
            }
            if p.delay_minutes > 0 {
                details.push(format!("delay {} min", p.delay_minutes));
            }
            list = list.child(
                div()
                    .id(ElementId::from(SharedString::from(format!("ad-prof-{id}"))))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(layout::PANEL_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface_card)
                    .cursor_pointer()
                    .hover(|s| s.bg(wash(0.04)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(SharedString::from(p.name.clone()))
                            .child(caption(theme, details.join(" · "))),
                    )
                    .child(
                        icon_button(theme, Icon::Trash, true)
                            .id(ElementId::from(SharedString::from(format!(
                                "ad-prof-del-{id}"
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.pages.torrents.confirm = Some(TorConfirm::DeleteProfile(id));
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_profile(p.clone(), window, cx)
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(caption(
                theme,
                "Profiles share preferences between rules. Global profiles apply to every rule.",
            ))
            .child(
                div().flex().flex_row().child(
                    btn_primary(theme, "New profile")
                        .id("ad-new-profile")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_profile(AutoDlProfile::default(), window, cx)
                        })),
                ),
            )
            .child(if profiles.is_empty() {
                empty_state(theme, Icon::Filter, "No profiles", "")
            } else {
                list
            })
    }

    fn ad_queue(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let mut items = self.state.read(cx).torrent.items.clone();
        items.sort_by_key(|i| std::cmp::Reverse(i.updated_at));
        let now = AppState::now();
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card);
        let titles: Vec<SharedString> = {
            let s = self.state.read(cx);
            items
                .iter()
                .map(|i| {
                    s.row(i.media_id)
                        .map(|r| r.title.clone())
                        .unwrap_or_else(|| format!("#{}", i.media_id.0).into())
                })
                .collect()
        };
        for (item, title) in items.iter().zip(titles) {
            let id = item.id;
            let status: AnyElement = if item.is_delayed {
                let left = item
                    .delay_until
                    .map(|t| super::torrents::countdown(t - now))
                    .unwrap_or_default();
                badge_accent(theme, format!("Delayed for {left}")).into_any_element()
            } else if item.downloaded {
                badge_success(theme, "File downloaded · Not yet scanned").into_any_element()
            } else {
                badge(theme, "Manual action required").into_any_element()
            };
            let link = item.link.clone();
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .id(ElementId::from(SharedString::from(format!(
                                        "ad-q-name-{id}"
                                    ))))
                                    .truncate()
                                    .cursor_pointer()
                                    .child(SharedString::from(item.torrent_name.clone()))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        if link.starts_with("http") {
                                            cx.open_url(&link);
                                        }
                                    })),
                            )
                            .child(caption(
                                theme,
                                format!(
                                    "{title} · episode {} · added {}",
                                    item.episode,
                                    ago(now - item.created_at)
                                ),
                            )),
                    )
                    .child(status)
                    .when(!item.downloaded, |el| {
                        el.child(
                            btn_ghost(theme, "Download")
                                .id(ElementId::from(SharedString::from(format!("ad-q-dl-{id}"))))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state
                                        .read(cx)
                                        .services
                                        .torrents
                                        .download_autodl_item(id);
                                })),
                        )
                    })
                    .child(
                        btn_ghost(theme, "Remove")
                            .id(ElementId::from(SharedString::from(format!("ad-q-rm-{id}"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.read(cx).services.torrents.remove_autodl_item(id);
                            })),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(caption(
                theme,
                "The queue shows items waiting to be downloaded or scanned.",
            ))
            .child(if items.is_empty() {
                empty_state(theme, Icon::Download, "Queue is empty", "")
            } else {
                list
            })
    }

    fn ad_settings(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let s = self.state.read(cx).torrent.settings.autodl.clone();
        let sources = self.ad_sources(cx);
        let toggle = |key: &'static str,
                      on: bool,
                      f: fn(&mut seiton_torrent::TorrentSettings, bool),
                      cx: &mut Context<Self>| {
            toggle_switch(theme, key, on)
                .id(ElementId::from(SharedString::from(format!("{key}-sw"))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |s, _| s.update_torrent_settings(|t| f(t, !on)));
                    cx.notify();
                }))
                .into_any_element()
        };
        let interval = self.pages.torrents.autodl.interval.clone();
        let message = self.pages.torrents.autodl.message.clone();
        settings_card(theme)
            .child(setting_row(
                theme,
                "Enabled",
                "Check the feeds for new episodes of your rules.",
                toggle("ad-enabled", s.enabled, |t, v| t.autodl.enabled = v, cx),
            ))
            .child(setting_row(
                theme,
                "Download episodes immediately",
                "If disabled, torrents will be added to the queue.",
                toggle(
                    "ad-auto",
                    s.download_automatically,
                    |t, v| t.autodl.download_automatically = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Interval",
                &format!("Every {} minutes (at least 15).", s.interval_min),
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(div().w(px(80.0)).child(text_input(theme, &interval)))
                    .child(
                        btn_ghost(theme, "Save")
                            .id("ad-interval-save")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let v = read_input(&this.pages.torrents.autodl.interval, cx);
                                match v.parse::<u32>() {
                                    Ok(n) => {
                                        this.pages.torrents.autodl.message = (n < 15).then(|| {
                                            "Interval changed to be at least 15 minutes".to_string()
                                        });
                                        this.state.update(cx, |s, _| {
                                            s.update_torrent_settings(|t| {
                                                t.autodl.interval_min = n.max(15)
                                            })
                                        });
                                    }
                                    Err(_) => {
                                        this.pages.torrents.autodl.message =
                                            Some("Enter a number of minutes.".into())
                                    }
                                }
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            ))
            .children(message.map(|m| div().px(px(16.0)).py(px(4.0)).child(caption(theme, m))))
            .child(setting_row(
                theme,
                "Strict season check",
                "If enabled, the torrents and media titles should contain the same season \
                 number. This can lead to false negatives.",
                toggle(
                    "ad-strict",
                    s.strict_season_check,
                    |t, v| t.autodl.strict_season_check = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Notifications",
                "Tell me when episodes were downloaded or queued.",
                toggle("ad-notify", s.notify, |t, v| t.autodl.notify = v, cx),
            ))
            .child(setting_row(
                theme,
                "Default providers",
                "Feeds searched for rules without their own providers.",
                provider_chips(
                    theme,
                    "ad-src",
                    &sources,
                    &s.sources,
                    |this, id, cx| {
                        this.state.update(cx, |s, _| {
                            s.update_torrent_settings(|t| toggle_in(&mut t.autodl.sources, id))
                        });
                    },
                    cx,
                )
                .into_any_element(),
            ))
    }

    // ---- dialogs -------------------------------------------------------------------------

    pub(crate) fn render_autodl_dialogs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.pages.torrents.autodl.simulation.is_some() {
            return self.render_simulation(window, cx);
        }
        if self.pages.torrents.autodl.rule.is_some() {
            return self.render_rule_editor(window, cx);
        }
        if self.pages.torrents.autodl.profile.is_some() {
            return self.render_profile_editor(window, cx);
        }
        None
    }

    fn render_rule_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).clone();
        let open = self.pages.torrents.open.clone();
        let sources = self.ad_sources(cx);
        let profiles = self.state.read(cx).torrent.profiles.clone();
        let simulating = self.pages.torrents.autodl.simulating;
        let ed = self.pages.torrents.autodl.rule.as_ref()?;
        let rule = ed.rule.clone();
        let is_new = ed.is_new;
        let error = ed.error.clone();
        let batch: Option<Vec<BatchRow>> = ed.batch.as_ref().map(|v| {
            v.iter()
                .map(|e| {
                    (
                        e.media_id,
                        e.title.clone(),
                        e.destination.clone(),
                        e.comparison.clone(),
                    )
                })
                .collect()
        });
        let inputs = (
            ed.anime_filter.clone(),
            ed.destination.clone(),
            ed.comparison_title.clone(),
            ed.episodes.clone(),
            ed.offset.clone(),
            ed.groups.clone(),
            ed.resolutions.clone(),
            ed.min_seeders.clone(),
            ed.min_size.clone(),
            ed.max_size.clone(),
            ed.additional.clone(),
            ed.exclude.clone(),
        );
        let (
            anime_filter,
            destination,
            comparison,
            episodes,
            offset,
            groups,
            resolutions,
            min_seeders,
            min_size,
            max_size,
            additional,
            exclude,
        ) = inputs;
        let (anime_title, finished, movie, other_titles) = {
            let s = self.state.read(cx);
            let row = s.row(rule.media_id);
            // "Most likely" also compares these titles (13.9 preview).
            let mut others: Vec<String> = Vec::new();
            if let Some(r) = row {
                let t = &r.anime.titles;
                for x in [&t.english, &t.romaji]
                    .into_iter()
                    .chain(r.anime.synonyms.iter())
                {
                    let x = x.trim();
                    if !x.is_empty() && !others.iter().any(|o| o.eq_ignore_ascii_case(x)) {
                        others.push(x.to_string());
                    }
                }
            }
            (
                row.map(|r| r.title.clone()),
                row.and_then(|r| r.anime.status) == Some(AiringStatus::Finished),
                row.is_some_and(|r| {
                    r.anime.format == Some(seiton_core::MediaFormat::Movie)
                        || r.anime.episodes == Some(1)
                }),
                others,
            )
        };
        let is_batch = batch.is_some();

        let edit = |f: Box<dyn Fn(&mut AutoDlRule)>| {
            move |this: &mut Shell,
                  _: &gpui::ClickEvent,
                  _: &mut Window,
                  cx: &mut Context<Shell>| {
                if let Some(ed) = this.pages.torrents.autodl.rule.as_mut() {
                    f(&mut ed.rule);
                }
                cx.notify();
            }
        };
        let seg = |key: &str, label: &str, on: bool| {
            div()
                .id(ElementId::from(SharedString::from(key.to_string())))
                .flex_1()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .border_1()
                .cursor_pointer()
                .border_color(if on {
                    theme.accent_strong
                } else {
                    hairline(0.08)
                })
                .when(on, |el| el.bg(theme.accent_wash))
                .text_size(ui_size(layout::TEXT_SMALL))
                .child(SharedString::from(label.to_string()))
        };

        // Anime picker (create only; adds entries in the batch form).
        let anime_el: AnyElement = if let Some(entries) = &batch {
            let mut list = div().flex().flex_col().gap(px(6.0));
            if entries.is_empty() {
                list = list.child(caption(
                    &theme,
                    SharedString::new_static("Pick the anime to create a rule for, one at a time."),
                ));
            }
            for (id, title, dest, cmp) in entries.iter().cloned() {
                list = list.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .p(px(8.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(hairline(0.08))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .child(title),
                                )
                                .child(
                                    icon_button(&theme, Icon::Trash, true)
                                        .id(ElementId::from(SharedString::from(format!(
                                            "ad-batch-rm-{}",
                                            id.0
                                        ))))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(v) = this
                                                .pages
                                                .torrents
                                                .autodl
                                                .rule
                                                .as_mut()
                                                .and_then(|e| e.batch.as_mut())
                                            {
                                                v.retain(|e| e.media_id != id);
                                            }
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.0))
                                .child(div().flex_1().child(input_field(
                                    &theme,
                                    "Destination",
                                    &dest,
                                )))
                                .child(div().flex_1().child(input_field(
                                    &theme,
                                    "Comparison title",
                                    &cmp,
                                ))),
                        ),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(self.rule_anime_picker(
                    &theme,
                    &anime_filter,
                    SharedString::new_static("Add anime").to_string(),
                    cx,
                ))
                .child(list)
                .into_any_element()
        } else if is_new {
            self.rule_anime_picker(
                &theme,
                &anime_filter,
                format!(
                    "Anime: {}",
                    anime_title
                        .clone()
                        .unwrap_or_else(|| "(none selected)".into())
                ),
                cx,
            )
            .into_any_element()
        } else {
            div()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(anime_title.unwrap_or_else(|| format!("#{}", rule.media_id.0).into()))
                .into_any_element()
        };
        let titles_preview = (!is_batch
            && rule.title_comparison == TitleComparison::Likely
            && !other_titles.is_empty())
        .then(|| {
            caption(
                &theme,
                format!(
                    "{} {}",
                    SharedString::new_static("Will also use these titles:"),
                    other_titles.join(", ")
                ),
            )
        });

        let profile_opts: Vec<(Option<i64>, SharedString)> =
            std::iter::once((None, "No profile".into()))
                .chain(profiles.iter().map(|p| (Some(p.id), p.name.clone().into())))
                .collect();
        let profile_sel = select_box(
            &theme,
            open.as_deref(),
            "ad-rule-profile",
            220.0,
            &rule.profile_id,
            profile_opts,
            |this, v, _, _| {
                if let Some(ed) = this.pages.torrents.autodl.rule.as_mut() {
                    ed.rule.profile_id = v;
                }
            },
            cx,
        );
        let dest_e = destination.clone();
        let rule_id = rule.id;
        let sim_title = rule.comparison_title.clone();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        toggle_switch(&theme, "ad-rule-enabled", rule.enabled)
                            .id("ad-rule-enabled-sw")
                            .on_click(cx.listener(edit(Box::new(|r| r.enabled = !r.enabled)))),
                    )
                    .child("Enabled"),
            )
            .child(anime_el)
            .when(finished && !is_batch, |el| {
                el.child(caption(&theme, "No longer airing"))
            })
            .when(!is_batch, |el| el.child(labeled(
                &theme,
                "Destination · folder in your local library where the files will be saved",
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(div().flex_1().child(text_input(&theme, &destination)))
                    .child(btn_ghost(&theme, "...").id("ad-rule-browse").on_click(
                        cx.listener(move |this, _, _, cx| {
                            let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
                                files: false,
                                directories: true,
                                multiple: false,
                                prompt: Some("Destination".into()),
                            });
                            let dest_e = dest_e.clone();
                            cx.spawn(async move |this, cx| {
                                let Ok(Ok(Some(p))) = rx.await else { return };
                                let Some(p) = p.into_iter().next() else { return };
                                let _ = this.update_in(cx, |_, window, cx| {
                                    set_input(&dest_e, p.display().to_string(), window, cx)
                                });
                            })
                            .detach();
                            let _ = this;
                        }),
                    )),
            )))
            .when(!is_batch, |el| {
                el.child(input_field(&theme, "Comparison title", &comparison))
            })
            .children(titles_preview)
            .child(labeled(
                &theme,
                "Type of search",
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        seg(
                            "ad-cmp-likely",
                            "Most likely: the torrent name is parsed and compared",
                            rule.title_comparison == TitleComparison::Likely,
                        )
                        .on_click(cx.listener(edit(Box::new(|r| {
                            r.title_comparison = TitleComparison::Likely
                        })))),
                    )
                    .child(
                        seg(
                            "ad-cmp-exact",
                            "Exact match: the name must contain the comparison title",
                            rule.title_comparison == TitleComparison::Contains,
                        )
                        .on_click(cx.listener(edit(Box::new(|r| {
                            r.title_comparison = TitleComparison::Contains
                        })))),
                    ),
            ))
            .when(!is_batch, |el| el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .when(movie, |el| el.opacity(0.4))
                    .child(labeled(
                        &theme,
                        "Episodes to look for",
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(
                                seg(
                                    "ad-ep-recent",
                                    "Recent releases: new episodes you have not yet watched",
                                    rule.episode_type == EpisodeType::Recent,
                                )
                                .on_click(cx.listener(edit(Box::new(|r| {
                                    r.episode_type = EpisodeType::Recent
                                })))),
                            )
                            .child(
                                seg(
                                    "ad-ep-select",
                                    "Select: only the specified episodes not in your library",
                                    rule.episode_type == EpisodeType::Selected,
                                )
                                .on_click(cx.listener(edit(Box::new(|r| {
                                    r.episode_type = EpisodeType::Selected
                                })))),
                            ),
                    ))
                    .child(if rule.episode_type == EpisodeType::Selected {
                        input_field(&theme, "Episode numbers (comma-separated)", &episodes)
                    } else {
                        input_field(
                            &theme,
                            "Episode number absolute offset (e.g. 12 if the group numbers from 13)",
                            &offset,
                        )
                    }),
            ))
            .child(labeled(&theme, "Profile", profile_sel))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(div().flex_1().child(input_field(
                        &theme,
                        "Release groups (e.g. SubsPlease)",
                        &groups,
                    )))
                    .child(div().flex_1().child(input_field(
                        &theme,
                        "Resolutions (e.g. 1080p)",
                        &resolutions,
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(div().w(px(120.0)).child(input_field(&theme, "Min seeders", &min_seeders)))
                    .child(div().flex_1().child(input_field(&theme, "Min size (e.g. 100MB)", &min_size)))
                    .child(div().flex_1().child(input_field(
                        &theme,
                        "Max size (e.g. 2GB or 10GiB)",
                        &max_size,
                    ))),
            )
            .child(labeled(
                &theme,
                "Providers (none = defaults)",
                provider_chips(
                    &theme,
                    "ad-rule-src",
                    &sources,
                    &rule.providers,
                    |this, id, _| {
                        if let Some(ed) = this.pages.torrents.autodl.rule.as_mut() {
                            toggle_in(&mut ed.rule.providers, id);
                        }
                    },
                    cx,
                ),
            ))
            .child(input_field(
                &theme,
                "Additional terms (entries separated by ';' must all match; commas inside an entry are alternatives)",
                &additional,
            ))
            .child(input_field(
                &theme,
                "Exclude terms (comma-separated, any match excludes)",
                &exclude,
            ));

        let footer = div()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .when(!is_new, |el| {
                el.child(
                    btn_danger(&theme, "Delete this rule")
                        .id("ad-rule-del")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.torrents.confirm = Some(TorConfirm::DeleteRule(rule_id));
                            cx.notify();
                        })),
                )
                .child(
                    btn_ghost(
                        &theme,
                        if simulating {
                            "Simulating..."
                        } else {
                            "Run simulation"
                        },
                    )
                    .id("ad-rule-sim")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.pages.torrents.autodl.simulating {
                            this.simulate_rule(rule_id, sim_title.clone(), cx);
                        }
                    })),
                )
            })
            .child(div().flex_1())
            .child(
                btn_ghost(&theme, "Cancel")
                    .id("ad-rule-cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.torrents.autodl.rule = None;
                        cx.notify();
                    })),
            )
            .child(
                btn_primary(&theme, if is_new { "Create" } else { "Update" })
                    .id("ad-rule-save")
                    .on_click(cx.listener(|this, _, _, cx| this.save_rule_editor(cx))),
            );
        let card = dialog_card(&theme)
            .w(px(760.0))
            .id("ad-rule-card")
            .child(dialog_title(
                &theme,
                if is_batch {
                    "New rules: multiple series at once"
                } else if is_new {
                    "New rule"
                } else {
                    "Edit rule"
                },
            ))
            .child(
                div()
                    .id("ad-rule-scroll")
                    .max_h(px(520.0))
                    .overflow_y_scroll()
                    .pr(px(6.0))
                    .child(body),
            )
            .children(error.map(|e| notice_chip(&theme, true, e)))
            .child(footer);
        Some(modal(
            "ad-rule-modal",
            window.viewport_size(),
            div().child(card),
        ))
    }

    fn render_profile_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).clone();
        let open = self.pages.torrents.open.clone();
        let sources = self.ad_sources(cx);
        let ed = self.pages.torrents.autodl.profile.as_ref()?;
        let p = ed.profile.clone();
        let error = ed.error.clone();
        let (name, groups, resolutions, min_score, min_seeders, min_size, max_size, delay, skip) = (
            ed.name.clone(),
            ed.groups.clone(),
            ed.resolutions.clone(),
            ed.min_score.clone(),
            ed.min_seeders.clone(),
            ed.min_size.clone(),
            ed.max_size.clone(),
            ed.delay.clone(),
            ed.skip_delay.clone(),
        );
        let (term, score, regex, action) = (
            ed.cond_term.clone(),
            ed.cond_score.clone(),
            ed.cond_regex,
            ed.cond_action,
        );
        let mut conds = div().flex().flex_col().gap(px(4.0));
        for (i, c) in p.conditions.iter().enumerate() {
            conds = conds.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .py(px(2.0))
                    .child(badge(&theme, condition_action_label(c.action)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(c.term.clone())),
                    )
                    .when(c.is_regex, |el| el.child(caption(&theme, "regex")))
                    .when(c.action == ConditionAction::Score, |el| {
                        el.child(caption(&theme, format!("{:+}", c.score)))
                    })
                    .child(
                        icon_button(&theme, Icon::Trash, true)
                            .id(ElementId::from(SharedString::from(format!(
                                "ad-pc-del-{i}"
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(ed) = this.pages.torrents.autodl.profile.as_mut()
                                    && i < ed.profile.conditions.len()
                                {
                                    ed.profile.conditions.remove(i);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        let action_sel = select_box(
            &theme,
            open.as_deref(),
            "ad-pc-action",
            120.0,
            &action,
            [
                ConditionAction::Score,
                ConditionAction::Block,
                ConditionAction::Require,
            ]
            .iter()
            .map(|a| (*a, SharedString::from(condition_action_label(*a))))
            .collect(),
            |this, v, _, _| {
                if let Some(ed) = this.pages.torrents.autodl.profile.as_mut() {
                    ed.cond_action = v;
                }
            },
            cx,
        );
        let (term2, score2) = (term.clone(), score.clone());
        let add_cond = div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(6.0))
            .child(div().flex_1().child(input_field(
                &theme,
                "Term (comma-separated case insensitive values or regex pattern)",
                &term,
            )))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        toggle_switch(&theme, "ad-pc-regex", regex)
                            .id("ad-pc-regex-sw")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(ed) = this.pages.torrents.autodl.profile.as_mut() {
                                    ed.cond_regex = !ed.cond_regex;
                                }
                                cx.notify();
                            })),
                    )
                    .child(caption(&theme, "Regex")),
            )
            .child(labeled(&theme, "Action", action_sel))
            .when(action == ConditionAction::Score, |el| {
                el.child(
                    div()
                        .w(px(70.0))
                        .child(input_field(&theme, "Score", &score)),
                )
            })
            .child(
                btn_ghost(&theme, "Add")
                    .id("ad-pc-add")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let t = read_input(&term2, cx);
                        if t.is_empty() {
                            return;
                        }
                        let sc = read_input(&score2, cx).parse::<i32>().unwrap_or(0);
                        if let Some(ed) = this.pages.torrents.autodl.profile.as_mut() {
                            let n = ed.profile.conditions.len();
                            let id = (n..)
                                .map(|k| format!("c{k}"))
                                .find(|id| !ed.profile.conditions.iter().any(|c| c.id == *id))
                                .unwrap_or_default();
                            ed.profile.conditions.push(ProfileCondition {
                                id,
                                term: t,
                                is_regex: ed.cond_regex,
                                action: ed.cond_action,
                                score: sc,
                            });
                        }
                        set_input(&term2, "", window, cx);
                        cx.notify();
                    })),
            );

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(input_field(&theme, "Name", &name))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        toggle_switch(&theme, "ad-prof-global", p.global)
                            .id("ad-prof-global-sw")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(ed) = this.pages.torrents.autodl.profile.as_mut() {
                                    ed.profile.global = !ed.profile.global;
                                }
                                cx.notify();
                            })),
                    )
                    .child("Global (applies to all rules)"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .child(input_field(&theme, "Release groups", &groups)),
                    )
                    .child(div().flex_1().child(input_field(
                        &theme,
                        "Resolutions (in order of preference)",
                        &resolutions,
                    ))),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Conditions"),
            )
            .child(conds)
            .child(add_cond)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .child(input_field(&theme, "Minimum score", &min_score)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(input_field(&theme, "Min seeders", &min_seeders)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(input_field(&theme, "Min size", &min_size)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(input_field(&theme, "Max size", &max_size)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(div().flex_1().child(input_field(
                        &theme,
                        "Delay (wait this many minutes before downloading)",
                        &delay,
                    )))
                    .child(div().flex_1().child(input_field(
                        &theme,
                        "Skip delay score (skip the delay above this score)",
                        &skip,
                    ))),
            )
            .child(labeled(
                &theme,
                "Providers",
                provider_chips(
                    &theme,
                    "ad-prof-src",
                    &sources,
                    &p.providers,
                    |this, id, _| {
                        if let Some(ed) = this.pages.torrents.autodl.profile.as_mut() {
                            toggle_in(&mut ed.profile.providers, id);
                        }
                    },
                    cx,
                ),
            ));
        let card =
            dialog_card(&theme)
                .w(px(720.0))
                .id("ad-prof-card")
                .child(dialog_title(
                    &theme,
                    if p.id == 0 {
                        "New profile"
                    } else {
                        "Edit profile"
                    },
                ))
                .child(
                    div()
                        .id("ad-prof-scroll")
                        .max_h(px(520.0))
                        .overflow_y_scroll()
                        .pr(px(6.0))
                        .child(body),
                )
                .children(error.map(|e| notice_chip(&theme, true, e)))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(div().flex_1())
                        .child(btn_ghost(&theme, "Cancel").id("ad-prof-cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.pages.torrents.autodl.profile = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            btn_primary(&theme, "Save").id("ad-prof-save").on_click(
                                cx.listener(|this, _, _, cx| this.save_profile_editor(cx)),
                            ),
                        ),
                );
        Some(modal(
            "ad-prof-modal",
            window.viewport_size(),
            div().child(card),
        ))
    }

    fn render_simulation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (title, rows) = self.pages.torrents.autodl.simulation.clone()?;
        let theme = Theme::of(cx).clone();
        let json = serde_json_rows(&rows);
        let mut table = div().flex().flex_col();
        if rows.is_empty() {
            table = table.child(caption(&theme, "No torrent matched this rule."));
        }
        for r in &rows {
            table = table.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .child(
                        div()
                            .w(px(40.0))
                            .child(SharedString::from(r.episode.to_string())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(r.torrent_name.clone())),
                    )
                    .child(caption(&theme, format!("score {}", r.score)))
                    .child(caption(&theme, r.source_id.clone()))
                    .when(r.is_delayed, |el| el.child(badge(&theme, "delayed"))),
            );
        }
        let card =
            dialog_card(&theme)
                .w(px(720.0))
                .id("ad-sim-card")
                .child(dialog_title(&theme, "Result"))
                .child(caption(&theme, title))
                .child(
                    div()
                        .id("ad-sim-scroll")
                        .max_h(px(420.0))
                        .overflow_y_scroll()
                        .child(table),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(btn_ghost(&theme, "Copy JSON").id("ad-sim-copy").on_click(
                            cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    json.clone(),
                                ));
                            }),
                        ))
                        .child(div().flex_1())
                        .child(btn_primary(&theme, "Close").id("ad-sim-close").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.pages.torrents.autodl.simulation = None;
                                cx.notify();
                            }),
                        )),
                );
        Some(modal(
            "ad-sim-modal",
            window.viewport_size(),
            div().child(card),
        ))
    }
}

/// Simulation rows as JSON ("Copy JSON").
fn serde_json_rows(rows: &[SimulationResult]) -> String {
    let items: Vec<String> = rows
        .iter()
        .map(|r| {
            format!(
                "{{\"ruleId\":{},\"mediaId\":{},\"episode\":{},\"torrentName\":{:?},\"score\":{},\"source\":{:?},\"hash\":{:?},\"isDelayed\":{}}}",
                r.rule_id, r.media_id.0, r.episode, r.torrent_name, r.score, r.source_id, r.hash, r.is_delayed
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}
