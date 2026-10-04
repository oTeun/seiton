//! Settings > Library: folders (SET-LIB-01), scanning and watching (LIBR-05/07, SET-LIB-02),
//! minimum file size (SET-ADV-02), recognition and list update triggers (SET-REC-01..03) and
//! matching / episode rules (MATCH-17).

use gpui::{
    AnyElement, Context, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, PathPromptOptions, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_store::Settings;
use seiton_store::settings::{DEFAULT_NOTIFY_FORMAT, EpisodeAhead, HydrationRule, MatchRule};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::icons::Icon;
use seiton_ui::input::text_input;
use seiton_ui::theme::Theme;
use seiton_ui::toggle::toggle_switch;

use super::kit::{Section, card_actions, card_hint};
use crate::shell::Shell;

/// Text fields of the page (and the notification text on General).
pub struct LibraryForm {
    pub rescan: Entity<InputState>,
    pub min_size: Entity<InputState>,
    pub notify_format: Entity<InputState>,
    pub rule_pattern: Entity<InputState>,
    pub rule_id: Entity<InputState>,
    pub hyd_pattern: Entity<InputState>,
    pub hyd_id: Entity<InputState>,
    pub hyd_episode: Entity<InputState>,
    pub hyd_kind: Entity<InputState>,
    pub error: Option<String>,
}

impl LibraryForm {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let mut f = |p: &str| crate::pages::text_field(window, cx, p);
        Self {
            rescan: f("30"),
            min_size: f("10"),
            notify_format: f(DEFAULT_NOTIFY_FORMAT),
            rule_pattern: f("(?i)/Mob Psycho 100/Season 3/"),
            rule_id: f("AniList id"),
            hyd_pattern: f(r"(?i)Mob Psycho 100 - (\d+)"),
            hyd_id: f("AniList id (optional)"),
            hyd_episode: f("$1 - 25"),
            hyd_kind: f("main"),
            error: None,
        }
    }

    pub fn sync_from(&self, s: &Settings, window: &mut Window, cx: &mut Context<Shell>) {
        let set =
            |e: &Entity<InputState>, v: String, window: &mut Window, cx: &mut Context<Shell>| {
                e.update(cx, |i, cx| i.set_value(v, window, cx));
            };
        set(
            &self.rescan,
            s.library.rescan_minutes.to_string(),
            window,
            cx,
        );
        set(
            &self.min_size,
            s.library.min_file_size_mb.to_string(),
            window,
            cx,
        );
        set(
            &self.notify_format,
            s.recognition.notify_format.clone(),
            window,
            cx,
        );
    }
}

fn read(e: &Entity<InputState>, cx: &Context<Shell>) -> String {
    e.read(cx).value().trim().to_string()
}

impl Shell {
    /// A library switch: saves, restarts the folder watcher when needed and refreshes what
    /// depends on the library.
    pub(super) fn lib_toggle(
        &mut self,
        theme: &Theme,
        key: &'static str,
        on: bool,
        set: fn(&mut Settings, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        toggle_switch(theme, key, on)
            .id(ElementId::from(SharedString::from(format!("{key}-switch"))))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    set(&mut s.settings, !on);
                    s.save_settings();
                    if key == "lib-watch" {
                        s.restart_watcher(cx);
                    }
                    s.data_version += 1;
                    cx.notify();
                })
            }))
            .into_any_element()
    }

    pub(super) fn save_library_numbers(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.library_settings;
        let (rescan, size, format) = (
            read(&f.rescan, cx),
            read(&f.min_size, cx),
            read(&f.notify_format, cx),
        );
        let (Some(rescan), Some(size)) = (
            rescan.parse::<u32>().ok().filter(|v| *v <= 24 * 60),
            size.parse::<u32>().ok().filter(|v| *v <= 100_000),
        ) else {
            self.pages.library_settings.error =
                Some("Rescan minutes must be 0-1440 and the minimum size a number of MiB.".into());
            cx.notify();
            return;
        };
        self.pages.library_settings.error = None;
        self.state.update(cx, |s, cx| {
            let size_changed = s.settings.library.min_file_size_mb != size;
            s.settings.library.rescan_minutes = rescan;
            s.settings.library.min_file_size_mb = size;
            s.settings.recognition.notify_format = if format.is_empty() {
                DEFAULT_NOTIFY_FORMAT.into()
            } else {
                format
            };
            s.save_settings();
            s.flash("Library settings saved.", false);
            if size_changed {
                s.scan_library(false, cx);
            }
            cx.notify();
        });
    }

    /// Pick folders and add them to the library (Settings and the Library page).
    pub(crate) fn add_library_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add library folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.state
                    .update(cx, |s, cx| s.add_library_folders(paths, cx));
            });
        })
        .detach();
    }

    fn save_recognition(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.settings.more;
        let (poll, delay, percent) = (read(&f.poll, cx), read(&f.delay, cx), read(&f.percent, cx));
        let parse =
            |s: &str, lo: u32, hi: u32| s.parse::<u32>().ok().filter(|v| (lo..=hi).contains(v));
        // An empty delay turns the countdown off (#36).
        let delay = if delay.is_empty() {
            Some(None)
        } else {
            parse(&delay, 0, 3600).map(Some)
        };
        match (parse(&poll, 1, 60), delay, parse(&percent, 1, 100)) {
            (Some(p), Some(d), Some(pc)) => {
                self.pages.settings.more.error = None;
                self.update_settings(cx, |s| {
                    s.recognition.poll_interval_secs = p;
                    s.recognition.update_delay_secs = d;
                    s.recognition.percent_threshold = pc as u8;
                });
                self.state
                    .update(cx, |s, _| s.flash("Recognition settings saved.", false));
            }
            _ => {
                self.pages.settings.more.error = Some(
                    "Poll interval must be 1-60 s, delay empty or 0-3600 s and percent 1-100."
                        .into(),
                );
                cx.notify();
            }
        }
    }

    fn add_match_rule(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.library_settings;
        let (pattern, id) = (read(&f.rule_pattern, cx), read(&f.rule_id, cx));
        let rule = MatchRule {
            pattern,
            media_id: id.parse().unwrap_or(0),
        };
        if let Some(e) = rule_error(std::slice::from_ref(&rule), &[]) {
            self.pages.library_settings.error = Some(e);
            cx.notify();
            return;
        }
        self.pages.library_settings.error = None;
        self.update_rules(cx, |s| s.library.match_rules.push(rule));
    }

    fn add_hydration_rule(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.library_settings;
        let rule = HydrationRule {
            pattern: read(&f.hyd_pattern, cx),
            media_id: read(&f.hyd_id, cx).parse().unwrap_or(0),
            episode: read(&f.hyd_episode, cx),
            kind: read(&f.hyd_kind, cx),
        };
        if let Some(e) = rule_error(&[], std::slice::from_ref(&rule)) {
            self.pages.library_settings.error = Some(e);
            cx.notify();
            return;
        }
        self.pages.library_settings.error = None;
        self.update_rules(cx, |s| s.library.hydration_rules.push(rule));
    }

    /// Rules changed: save and rescan every file (MATCH-17).
    fn update_rules(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        self.state.update(cx, |s, cx| {
            f(&mut s.settings);
            s.save_settings();
            s.scan_library(true, cx);
            cx.notify();
        });
    }

    pub(super) fn settings_library(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let s = self.state.read(cx).settings.clone();
        let rule_errors = self.state.read(cx).lib.rule_errors.clone();
        let f = &self.pages.library_settings;
        let (rescan, min_size) = (f.rescan.clone(), f.min_size.clone());
        let (rp, ri) = (f.rule_pattern.clone(), f.rule_id.clone());
        let (hp, hi, he, hk) = (
            f.hyd_pattern.clone(),
            f.hyd_id.clone(),
            f.hyd_episode.clone(),
            f.hyd_kind.clone(),
        );
        let error = f.error.clone();
        let more = &self.pages.settings.more;
        let (poll, delay, percent) = (more.poll.clone(), more.delay.clone(), more.percent.clone());
        let rec_error = more.error.clone();
        let field = |e: &Entity<InputState>, w: f32| div().w(px(w)).child(text_input(theme, e));

        // ---- folders ----
        let mut folders = Section::new("Folders").keywords("library add remove");
        if s.library.folders.is_empty() {
            folders = folders.child(card_hint(
                theme,
                "No folders yet. Seiton finds and plays episodes from these folders.",
            ));
        }
        for (i, f) in s.library.folders.iter().cloned().enumerate() {
            let missing = !f.exists();
            folders = folders.row(
                theme,
                &f.display().to_string(),
                if missing {
                    "Not available right now (unmounted?)"
                } else {
                    ""
                },
                icon_button(theme, Icon::Trash, true)
                    .id(ElementId::from(SharedString::from(format!(
                        "lib-remove-{i}"
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.remove_library_folder(&f, cx))
                    }))
                    .into_any_element(),
            );
        }
        let folders = folders.child(
            card_actions()
                .when(!s.library.folders.is_empty(), |el| {
                    el.child(
                        btn_ghost(theme, "Scan now")
                            .id("lib-scan")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.rebuild_library(cx))
                            })),
                    )
                })
                .child(
                    btn_ghost(theme, "Add folder...")
                        .id("lib-add")
                        .on_click(cx.listener(|this, _, _, cx| this.add_library_folder(cx))),
                ),
        );

        // ---- scanning ----
        let scanning = Section::new("Scanning")
            .when_some(error, |s, e| s.notice(notice_chip(theme, false, e)))
            .row(
                theme,
                "Scan at startup",
                "Look for new and changed files when Seiton starts.",
                self.lib_toggle(
                    theme,
                    "lib-startup",
                    s.library.scan_at_startup,
                    |s, v| s.library.scan_at_startup = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Watch library folders",
                "Rescan automatically when files are added, renamed or removed.",
                self.lib_toggle(
                    theme,
                    "lib-watch",
                    s.library.watch_folders,
                    |s, v| s.library.watch_folders = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Rescan every (minutes)",
                "Periodic scan for changes; 0 turns it off.",
                field(&rescan, 90.0).into_any_element(),
            )
            .row(
                theme,
                "Minimum file size (MiB)",
                "Smaller video files are treated as samples and skipped.",
                field(&min_size, 90.0).into_any_element(),
            )
            .child(
                card_actions().child(
                    btn_ghost(theme, "Save")
                        .id("lib-save")
                        .on_click(cx.listener(|this, _, _, cx| this.save_library_numbers(cx))),
                ),
            );

        // ---- recognition ----
        let recognition = Section::new("Recognition")
            .keywords("mpv update list watched detect")
            .when_some(rec_error, |s, e| s.notice(notice_chip(theme, false, e)))
            .row(
                theme,
                "Detect media playing in mpv",
                "Seiton recognizes episodes you play in mpv and updates your list.",
                self.setting_toggle(
                    theme,
                    "rec-enabled",
                    s.recognition.detection_enabled,
                    |s, v| s.recognition.detection_enabled = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Update after watching (percent)",
                "Update the list once this much of the episode was watched.",
                field(&percent, 90.0).into_any_element(),
            )
            .row(
                theme,
                "Or after (seconds)",
                "Optional countdown that also updates; empty is off, 0 updates at once.",
                field(&delay, 90.0).into_any_element(),
            )
            .row(
                theme,
                "Check for mpv every (seconds)",
                "How often Seiton looks for a running mpv, 1-60.",
                field(&poll, 90.0).into_any_element(),
            )
            .row(
                theme,
                "Wait for mpv to close",
                "Update only after the player is closed.",
                self.setting_toggle(
                    theme,
                    "rec-wait-close",
                    s.recognition.wait_for_close,
                    |s, v| s.recognition.wait_for_close = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Pause the countdown while paused",
                "Stop counting down while playback is paused.",
                self.setting_toggle(
                    theme,
                    "rec-pause",
                    s.recognition.pause_countdown_while_paused,
                    |s, v| s.recognition.pause_countdown_while_paused = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Ask before updating",
                "Show Update / Cancel instead of updating automatically.",
                self.setting_toggle(
                    theme,
                    "rec-confirm",
                    s.recognition.ask_confirmation,
                    |s, v| s.recognition.ask_confirmation = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Ignore files outside library folders",
                "Only update for files inside your library folders.",
                self.setting_toggle(
                    theme,
                    "rec-library-only",
                    s.recognition.ignore_outside_library,
                    |s, v| s.recognition.ignore_outside_library = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Episode ahead of the next one",
                "When the playing episode skips ahead of your progress.",
                self.choice(
                    theme,
                    "rec-ahead",
                    &[
                        (EpisodeAhead::Confirm, "Ask to confirm"),
                        (EpisodeAhead::Allow, "Update anyway"),
                        (EpisodeAhead::Ignore, "Ignore"),
                    ],
                    s.recognition.episode_ahead,
                    |s, v| s.recognition.episode_ahead = v,
                    cx,
                ),
            )
            .child(
                card_actions().child(
                    btn_ghost(theme, "Save numbers")
                        .id("rec-save")
                        .on_click(cx.listener(|this, _, _, cx| this.save_recognition(cx))),
                ),
            );

        // ---- rules ----
        let mut rules = Section::new("Matching rules")
            .keywords("regex episode rule")
            .children(
                rule_errors
                    .into_iter()
                    .map(|e| div().p(px(12.0)).child(notice_chip(theme, true, e))),
            )
            .child(card_hint(
                theme,
                "Matching rules: files whose full path (with / separators) matches the regex \
                 belong to the anime. Episode rules: for file names matching the regex, the \
                 episode is the expression ($1 = first group; + - * / and calc(...) allowed); \
                 kind is main, special or nc.",
            ));
        for (i, r) in s.library.match_rules.iter().enumerate() {
            rules = rules.row(
                theme,
                &r.pattern,
                &format!("Anime #{}", r.media_id),
                icon_button(theme, Icon::Trash, true)
                    .id(ElementId::from(SharedString::from(format!(
                        "mrule-del-{i}"
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_rules(cx, |s| {
                            if i < s.library.match_rules.len() {
                                s.library.match_rules.remove(i);
                            }
                        })
                    }))
                    .into_any_element(),
            );
        }
        rules = rules.row(
            theme,
            "New matching rule",
            "Path regex and AniList id.",
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(field(&rp, 220.0))
                .child(field(&ri, 90.0))
                .child(
                    btn_ghost(theme, "Add")
                        .id("mrule-add")
                        .on_click(cx.listener(|this, _, _, cx| this.add_match_rule(cx))),
                )
                .into_any_element(),
        );
        for (i, r) in s.library.hydration_rules.iter().enumerate() {
            let target = if r.media_id == 0 {
                "any anime".to_string()
            } else {
                format!("anime #{}", r.media_id)
            };
            rules = rules.row(
                theme,
                &r.pattern,
                &format!(
                    "Episode {} ({}) for {target}",
                    r.episode,
                    if r.kind.is_empty() { "main" } else { &r.kind }
                ),
                icon_button(theme, Icon::Trash, true)
                    .id(ElementId::from(SharedString::from(format!(
                        "hrule-del-{i}"
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_rules(cx, |s| {
                            if i < s.library.hydration_rules.len() {
                                s.library.hydration_rules.remove(i);
                            }
                        })
                    }))
                    .into_any_element(),
            );
        }
        rules = rules.row(
            theme,
            "New episode rule",
            "File name regex, anime id (optional), episode, kind.",
            div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(field(&hp, 170.0))
                .child(field(&hi, 70.0))
                .child(field(&he, 80.0))
                .child(field(&hk, 60.0))
                .child(
                    btn_ghost(theme, "Add")
                        .id("hrule-add")
                        .on_click(cx.listener(|this, _, _, cx| this.add_hydration_rule(cx))),
                )
                .into_any_element(),
        );

        vec![folders, scanning, recognition, rules]
    }
}

/// First problem with new rules, if any.
fn rule_error(m: &[MatchRule], h: &[HydrationRule]) -> Option<String> {
    let (_, errors) = seiton_library::rules::CompiledRules::compile(m, h);
    errors.into_iter().next()
}
