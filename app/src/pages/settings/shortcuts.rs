//! Settings > Shortcuts (UI-21): every action with its keys; click the keys and press
//! a combo to rebind (Esc cancels, conflicts are refused), clear or reset per row, or
//! restore all defaults. Overrides persist in `settings.json` (`shortcuts`) and are
//! applied to gpui's keymap immediately. The fixed keys of menus and controls are
//! listed below them (#14).

use gpui::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, icon_button_inline};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::Icon;
use seiton_ui::palette::key_combo;
use seiton_ui::theme::{Theme, layout, wash};
use seiton_ui::typography::ui_size;

use super::SettingsView;
use super::kit::{ROW_PAD_X, ROW_SEPARATOR_OVERLAP, Section, card_actions};
use crate::keymap::{self, Keymap, RecordOutcome};

/// Width of the reset / clear icons at the end of a row; fixed rows keep it empty so
/// every row's keys line up.
const ACTION_SLOT_W: f32 = 52.0;
/// Minimum height of the key-caps slot (20 px key cap + 4 px top/bottom padding) so
/// recording and "Not set" states never shrink the row (#348).
const CAPS_MIN_H: f32 = 28.0;

/// Keys that are not actions, so they cannot be changed (#14): label and key strings.
const FIXED_KEYS: [(&str, &[&str]); 3] = [
    ("Activate focused control", &["enter", "space"]),
    ("Move between menu items", &["up", "down"]),
    ("First or last menu item", &["home", "end"]),
];

/// Built-in player shortcuts listed in Settings > Shortcuts (#408).
const PLAYER_KEYS: [(&str, &[&str]); 7] = [
    ("Play or pause", &["space"]),
    ("Seek 10 seconds", &["left", "right"]),
    ("Volume", &["up", "down"]),
    ("Mute", &["m"]),
    ("Full screen", &["f"]),
    ("Stop watching", &["q"]),
    ("Leave full screen or close", &["escape"]),
];

/// Which action is being recorded and the last refusal message.
#[derive(Default)]
pub struct ShortcutsState {
    pub recording: Option<String>,
    pub notice: Option<String>,
}

impl ShortcutsState {
    /// Stop recording and drop the refusal message, keeping the old binding.
    pub fn stop(&mut self) {
        self.recording = None;
        self.notice = None;
    }
}

impl SettingsView {
    fn save_shortcuts(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut std::collections::BTreeMap<String, Vec<String>>),
    ) {
        let overrides = self.state.update(cx, |s, cx| {
            f(&mut s.settings.shortcuts);
            s.save_settings();
            cx.notify();
            s.settings.shortcuts.clone()
        });
        keymap::apply(&overrides, cx);
        cx.notify();
    }

    /// Keystrokes while recording (from the shell's interceptor). True = consumed.
    pub(crate) fn record_shortcut_key(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(action) = self.shortcuts.recording.clone() else {
            return false;
        };
        let m = &keystroke.modifiers;
        match keymap::record_key(
            &keystroke.key,
            m.control,
            m.alt,
            m.shift,
            m.platform,
            m.function,
        ) {
            RecordOutcome::Ignored => {}
            RecordOutcome::Cancelled => {
                self.shortcuts.stop();
                cx.notify();
            }
            RecordOutcome::Set(keys) => {
                let km = Keymap::of(cx);
                let effective = km.effective();
                if let Some(owner) = keymap::conflict_owner(&effective, &action, &keys) {
                    self.shortcuts.notice = Some(format!(
                        "{} is already used by {}.",
                        keymap::display(&keys),
                        keymap::describe(owner).0
                    ));
                    cx.notify();
                } else {
                    let defaults = km.defaults();
                    self.shortcuts.stop();
                    self.save_shortcuts(cx, |o| {
                        keymap::set_override(o, &defaults, &action, vec![keys])
                    });
                }
            }
        }
        true
    }

    fn shortcut_row(
        &mut self,
        theme: &Theme,
        name: &str,
        keys: &[String],
        overridden: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let recording = self.shortcuts.recording.as_deref() == Some(name);
        let (label, _) = keymap::describe(name);
        let id = |what: &str| ElementId::from(SharedString::from(format!("sc-{what}-{name}")));
        let caps: AnyElement = if recording {
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.accent)
                .child("Press a shortcut…")
                .into_any_element()
        } else if keys.is_empty() {
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child("Not set")
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .children(
                    keys.iter()
                        .map(|k| key_combo(theme, &keymap::display_parts(k))),
                )
                .into_any_element()
        };
        let (n1, n2, n3) = (name.to_string(), name.to_string(), name.to_string());
        let text = theme.text;
        let ring = seiton_ui::focus::ring(theme, false);
        // The keys are the button: a click (or Enter / Space when focused) records new ones,
        // or cancels while recording.
        let change = seiton_ui::focus::control(div().id(id("change")), theme)
            .min_h(px(CAPS_MIN_H))
            .flex()
            .flex_row()
            .items_center()
            .px(px(6.0))
            .py(px(4.0))
            .rounded(px(layout::CONTROL_RADIUS))
            .cursor_pointer()
            .hover(move |s| s.bg(wash(0.08)).text_color(text))
            .child(caps)
            .tooltip(text_tooltip(if recording { "Cancel" } else { "Change" }))
            .on_click(cx.listener(move |this, _, _, cx| {
                let st = &mut this.shortcuts;
                st.notice = None;
                st.recording = if st.recording.as_deref() == Some(n1.as_str()) {
                    None
                } else {
                    Some(n1.clone())
                };
                cx.notify();
            }));
        // Reset and clear as icons in a fixed slot, so every row's keys line up.
        let actions = div()
            .w(px(ACTION_SLOT_W))
            .flex_none()
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(4.0))
            .when(overridden && !recording, |el| {
                el.child(
                    icon_button_inline(theme, Icon::Sync, true)
                        .id(id("reset"))
                        .tooltip(text_tooltip("Reset to default"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let key = n3.clone();
                            this.save_shortcuts(cx, |o| {
                                o.remove(&key);
                            });
                        })),
                )
            })
            .when(!keys.is_empty() && !recording, |el| {
                el.child(
                    // Only on hover or keyboard focus: a cross on every row would be noise.
                    // (This focus style replaces `focus::control`'s, so it repeats the ring.)
                    icon_button_inline(theme, Icon::Close, true)
                        .opacity(0.0)
                        .group_hover("sc-row", |s| s.opacity(1.0))
                        .focus_visible(move |s| s.opacity(1.0).shadow(ring.clone()))
                        .id(id("clear"))
                        .tooltip(text_tooltip("Clear"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let defaults = Keymap::of(cx).defaults();
                            this.save_shortcuts(cx, |o| {
                                keymap::set_override(o, &defaults, &n2, Vec::new())
                            });
                        })),
                )
            });
        div()
            .group("sc-row")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(ROW_PAD_X))
            .py(px(5.0))
            .border_b_1()
            .border_color(theme.hairline(0.06))
            .mb(px(-ROW_SEPARATOR_OVERLAP))
            .when(recording, |el| el.bg(theme.accent_wash.opacity(0.35)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .child(SharedString::from(label)),
            )
            .child(change)
            .child(actions)
            .into_any_element()
    }

    /// One row of the fixed keys: label and key caps, nothing to change.
    fn fixed_key_row(theme: &Theme, label: &'static str, keys: &[&str]) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(ROW_PAD_X))
            .py(px(5.0))
            .border_b_1()
            .border_color(theme.hairline(0.06))
            .mb(px(-ROW_SEPARATOR_OVERLAP))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .child(label),
            )
            // The same padding and empty action slot as an action row, so the keys of
            // both kinds of row line up.
            .child(
                div()
                    .min_h(px(CAPS_MIN_H))
                    .px(px(6.0))
                    .py(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .children(
                        keys.iter()
                            .map(|k| key_combo(theme, &keymap::display_parts(k))),
                    ),
            )
            .child(div().w(px(ACTION_SLOT_W)).flex_none())
            .into_any_element()
    }

    /// Settings > Shortcuts: one section per action group.
    pub(super) fn settings_shortcuts(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let (effective, overrides) = {
            let km = Keymap::of(cx);
            (km.effective(), km.overrides.clone())
        };
        let any_override = !overrides.is_empty();
        let conflicts = keymap::conflicts(&effective);
        let mut notices = Vec::new();
        if let Some(n) = self.shortcuts.notice.clone() {
            notices.push(notice_chip(theme, true, n));
        }
        for (keys, owners) in conflicts {
            let names: Vec<String> = owners.iter().map(|o| keymap::describe(o).0).collect();
            let joined = match names.as_slice() {
                [] => String::new(),
                [a] => a.clone(),
                [a, b] => format!("{a} and {b}"),
                [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
            };
            notices.push(notice_chip(
                theme,
                true,
                format!("{} is used by {joined}.", keymap::display(&keys)),
            ));
        }
        // One section per action group, in keymap order.
        let mut sections: Vec<Section> = Vec::new();
        let mut current: Option<Section> = None;
        let mut last_group = "";
        for (name, keys) in &effective {
            let (label, group) = keymap::describe(name);
            if current.is_none() || group != last_group {
                last_group = group;
                sections.extend(current.take());
                current = Some(Section::new(group).keywords("shortcut key keyboard"));
            }
            let overridden = overrides.contains_key(name);
            let row = self.shortcut_row(theme, name, keys, overridden, cx);
            let text = format!("{label} {}", keys.join(" "));
            current = current.map(|s| s.row_el(text, row));
        }
        sections.extend(current);
        if let Some(first) = sections.first_mut() {
            let taken = std::mem::replace(first, Section::new(""));
            *first = notices.into_iter().fold(taken, |s, n| s.notice(n));
        }
        if any_override && let Some(last) = sections.last_mut() {
            let taken = std::mem::replace(last, Section::new(""));
            *last = taken.child(
                card_actions().child(
                    btn_ghost(theme, "Reset to defaults")
                        .id("sc-reset-all")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shortcuts.stop();
                            this.save_shortcuts(cx, |o| o.clear());
                        })),
                ),
            );
        }
        if crate::player_runtime::BuiltinPlayer::compiled() {
            let player = PLAYER_KEYS.iter().fold(
                Section::new("Player").keywords("player video pause seek volume mute fullscreen"),
                |section, &(label, keys)| {
                    let text = format!("{label} {}", keys.join(" "));
                    section.row_el(text, Self::fixed_key_row(theme, label, keys))
                },
            );
            sections.push(player);
        }
        let fixed = FIXED_KEYS.iter().fold(
            Section::new("Menus and controls").keywords("shortcut key keyboard focus tab"),
            |section, &(label, keys)| {
                let text = format!("{label} {}", keys.join(" "));
                section.row_el(text, Self::fixed_key_row(theme, label, keys))
            },
        );
        sections.push(fixed);
        sections
    }
}

#[cfg(test)]
mod tests {
    use super::ShortcutsState;

    #[test]
    fn stop_clears_recording_and_notice() {
        let mut st = ShortcutsState {
            recording: Some("seiton::Search".into()),
            notice: Some("already used".into()),
        };
        st.stop();
        assert!(st.recording.is_none());
        assert!(st.notice.is_none());
    }
}
