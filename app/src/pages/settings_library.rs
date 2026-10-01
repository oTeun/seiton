//! Library settings section: scanning and watching (LIBR-05/07, SET-LIB-02), minimum file
//! size (SET-ADV-02), list highlights (SET-APP-04), recognition notifications (SET-REC-04,
//! NP-13) and matching / episode rules (MATCH-17).

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use gpui_base::input::InputState;
use seiton_store::Settings;
use seiton_store::settings::{DEFAULT_NOTIFY_FORMAT, HydrationRule, MatchRule};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::icons::Icon;
use seiton_ui::input::text_input;
use seiton_ui::theme::{Theme, layout};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::ui_size;

use super::section_title;
use super::settings::{setting_row, settings_card};
use crate::shell::Shell;

/// Text fields of the section.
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
        let mut f = |p: &str| super::text_field(window, cx, p);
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
    fn lib_toggle(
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

    fn save_library_numbers(&mut self, cx: &mut Context<Self>) {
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

    pub(crate) fn settings_library(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let s = self.state.read(cx).settings.clone();
        let rule_errors = self.state.read(cx).lib.rule_errors.clone();
        let f = &self.pages.library_settings;
        let (rescan, min_size, format) = (
            f.rescan.clone(),
            f.min_size.clone(),
            f.notify_format.clone(),
        );
        let (rp, ri) = (f.rule_pattern.clone(), f.rule_id.clone());
        let (hp, hi, he, hk) = (
            f.hyd_pattern.clone(),
            f.hyd_id.clone(),
            f.hyd_episode.clone(),
            f.hyd_kind.clone(),
        );
        let error = f.error.clone();
        let field = |e: &Entity<InputState>, w: f32| div().w(px(w)).child(text_input(theme, e));

        let scanning = settings_card(theme)
            .child(setting_row(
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
            ))
            .child(setting_row(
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
            ))
            .child(setting_row(
                theme,
                "Rescan every (minutes)",
                "Periodic scan for changes; 0 turns it off.",
                field(&rescan, 90.0).into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Minimum file size (MiB)",
                "Smaller video files are treated as samples and skipped.",
                field(&min_size, 90.0).into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Notification text",
                "%title%, %episode%, %total%, %group%, %resolution% and %file% are replaced.",
                field(&format, 260.0).into_any_element(),
            ))
            .child(
                div()
                    .px(px(16.0))
                    .py(px(10.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .child(
                        btn_ghost(theme, "Save")
                            .id("lib-save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_library_numbers(cx))),
                    ),
            );

        let list = settings_card(theme)
            .child(setting_row(
                theme,
                "Highlight available episodes",
                "Rows whose next episode is in the library are highlighted.",
                self.lib_toggle(
                    theme,
                    "lib-highlight",
                    s.library.highlight_available,
                    |s, v| s.library.highlight_available = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "List them first",
                "Float highlighted rows to the top of the list.",
                self.lib_toggle(
                    theme,
                    "lib-float",
                    s.library.float_available,
                    |s, v| s.library.float_available = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Show episodes in the library",
                "Progress bars mark the episodes you have.",
                self.lib_toggle(
                    theme,
                    "lib-progress-avail",
                    s.library.progress_available,
                    |s, v| s.library.progress_available = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Show aired episodes",
                "Progress bars show how far a current anime has aired.",
                self.lib_toggle(
                    theme,
                    "lib-progress-aired",
                    s.library.progress_aired,
                    |s, v| s.library.progress_aired = v,
                    cx,
                ),
            ));

        let notify = settings_card(theme)
            .child(setting_row(
                theme,
                "Notify when recognized",
                "Show a notification for each episode Seiton recognizes.",
                self.lib_toggle(
                    theme,
                    "rec-notify-ok",
                    s.recognition.notify_recognized,
                    |s, v| s.recognition.notify_recognized = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Notify when not recognized",
                "Show a notification when a playing file matches nothing on your list.",
                self.lib_toggle(
                    theme,
                    "rec-notify-fail",
                    s.recognition.notify_not_recognized,
                    |s, v| s.recognition.notify_not_recognized = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Show Seiton when recognized",
                "Bring the window forward to the now-playing bar.",
                self.lib_toggle(
                    theme,
                    "rec-show-ok",
                    s.recognition.show_on_recognized,
                    |s, v| s.recognition.show_on_recognized = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Show Seiton when not recognized",
                "Bring the window forward to pick the right anime.",
                self.lib_toggle(
                    theme,
                    "rec-show-fail",
                    s.recognition.show_on_not_recognized,
                    |s, v| s.recognition.show_on_not_recognized = v,
                    cx,
                ),
            ));

        // ---- rules ----
        let mut rules = settings_card(theme);
        let hint = |t: String| {
            div()
                .px(px(16.0))
                .py(px(8.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(t)
        };
        rules = rules.child(hint(
            "Matching rules: files whose full path (with / separators) matches the regex belong to the anime. Episode rules: for file names matching the regex, the episode is the expression ($1 = first group; + - * / and calc(...) allowed); kind is main, special or nc."
                .into(),
        ));
        for (i, r) in s.library.match_rules.iter().enumerate() {
            rules = rules.child(setting_row(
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
            ));
        }
        rules = rules.child(setting_row(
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
        ));
        for (i, r) in s.library.hydration_rules.iter().enumerate() {
            let target = if r.media_id == 0 {
                "any anime".to_string()
            } else {
                format!("anime #{}", r.media_id)
            };
            rules = rules.child(setting_row(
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
            ));
        }
        rules = rules.child(setting_row(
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
        ));

        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_title(theme, "Library scanning"));
        if let Some(e) = error {
            body = body.child(notice_chip(theme, false, e));
        }
        body = body
            .child(scanning)
            .child(section_title(theme, "Anime list"))
            .child(list)
            .child(section_title(theme, "Recognition notifications"))
            .child(notify)
            .child(section_title(theme, "Matching rules"));
        for e in rule_errors {
            body = body.child(notice_chip(theme, true, e));
        }
        body.child(rules)
    }
}

/// First problem with new rules, if any.
fn rule_error(m: &[MatchRule], h: &[HydrationRule]) -> Option<String> {
    let (_, errors) = seiton_library::rules::CompiledRules::compile(m, h);
    errors.into_iter().next()
}
