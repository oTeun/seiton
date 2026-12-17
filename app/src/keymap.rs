//! User-remappable keybindings (UI-21).
//!
//! The defaults stay in `actions::bind_keys`; at startup [`init`] snapshots every
//! `seiton::*` binding gpui then holds (so new actions with default keys need no extra
//! wiring here), and [`apply`] rebuilds the keymap from those defaults plus the
//! overrides in `settings.json` (`shortcuts`: action name -> key strings, an empty list
//! unbinds). gpui-base's own bindings (text inputs) are kept untouched.
//!
//! Key strings use gpui's syntax (`ctrl-shift-k`, `alt-left`, `f5`); the pure helpers
//! below canonicalize, format and conflict-check them.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{Action, App, DummyKeyboardMapper, Global, KeyBinding, KeyBindingContextPredicate};

/// Prefix of the app's own action names.
pub const NAMESPACE: &str = "seiton::";

// ---- pure helpers ---------------------------------------------------------------------

const MAC: bool = cfg!(target_os = "macos");

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Mods {
    ctrl: bool,
    alt: bool,
    shift: bool,
    platform: bool,
    function: bool,
}

/// Split one keystroke (`ctrl-shift-k`, `secondary--`) into modifiers and key.
fn parse_one(source: &str, mac: bool) -> Option<(Mods, String)> {
    let source = source.trim();
    if source.is_empty() {
        return None;
    }
    let mut mods = Mods::default();
    // A trailing "-" after a separator is the minus key itself.
    let (body, minus) = match source.strip_suffix("--") {
        Some(rest) => (rest, true),
        None if source == "-" => ("", true),
        None => (source, false),
    };
    let mut parts: Vec<&str> = if body.is_empty() {
        Vec::new()
    } else {
        body.split('-').collect()
    };
    let key = if minus {
        "-".to_string()
    } else {
        parts.pop()?.to_string()
    };
    if key.is_empty() {
        return None;
    }
    for part in parts {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods.ctrl = true,
            "alt" | "option" => mods.alt = true,
            "shift" => mods.shift = true,
            "fn" => mods.function = true,
            "cmd" | "super" | "win" | "platform" => mods.platform = true,
            "secondary" => {
                if mac {
                    mods.platform = true
                } else {
                    mods.ctrl = true
                }
            }
            _ => return None,
        }
    }
    let key = if key.chars().count() == 1 && key.chars().all(|c| c.is_ascii_uppercase()) {
        mods.shift = true;
        key.to_ascii_lowercase()
    } else {
        key.to_ascii_lowercase()
    };
    Some((mods, key))
}

fn unparse_one(mods: Mods, key: &str, mac: bool) -> String {
    let mut s = String::new();
    if mods.function {
        s.push_str("fn-");
    }
    if mods.ctrl {
        s.push_str("ctrl-");
    }
    if mods.alt {
        s.push_str("alt-");
    }
    if mods.platform {
        s.push_str(if mac { "cmd-" } else { "win-" });
    }
    if mods.shift {
        s.push_str("shift-");
    }
    s.push_str(key);
    s
}

/// Canonical form of a key string (modifier order fixed, `secondary` resolved for
/// `mac`), or `None` when it does not parse. Chords are space-separated.
pub fn canonical_for(keys: &str, mac: bool) -> Option<String> {
    let strokes: Option<Vec<String>> = keys
        .split_whitespace()
        .map(|k| parse_one(k, mac).map(|(m, key)| unparse_one(m, &key, mac)))
        .collect();
    strokes.filter(|s| !s.is_empty()).map(|s| s.join(" "))
}

/// [`canonical_for`] on this platform.
pub fn canonical(keys: &str) -> Option<String> {
    canonical_for(keys, MAC)
}

fn key_label(key: &str) -> String {
    match key {
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "enter" => "Enter".into(),
        "escape" => "Esc".into(),
        "backspace" => "Backspace".into(),
        "delete" => "Del".into(),
        "space" => "Space".into(),
        "tab" => "Tab".into(),
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDn".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        k if k.len() > 1 && k.starts_with('f') && k[1..].chars().all(|c| c.is_ascii_digit()) => {
            k.to_ascii_uppercase()
        }
        k => {
            let mut c = k.chars();
            match c.next() {
                Some(first) => first.to_uppercase().chain(c).collect(),
                None => String::new(),
            }
        }
    }
}

/// Key-cap labels for a key string: `ctrl-shift-k` -> `["Ctrl", "Shift", "K"]`.
/// Chord strokes are separated by a `","` part.
pub fn display_parts_for(keys: &str, mac: bool) -> Vec<String> {
    let mut out = Vec::new();
    for (i, stroke) in keys.split_whitespace().enumerate() {
        let Some((m, key)) = parse_one(stroke, mac) else {
            return vec![keys.to_string()];
        };
        if i > 0 {
            out.push(",".into());
        }
        if m.ctrl {
            out.push(if mac { "⌃" } else { "Ctrl" }.into());
        }
        if m.alt {
            out.push(if mac { "⌥" } else { "Alt" }.into());
        }
        if m.shift {
            out.push(if mac { "⇧" } else { "Shift" }.into());
        }
        if m.platform {
            out.push(
                if mac {
                    "⌘"
                } else if cfg!(windows) {
                    "Win"
                } else {
                    "Super"
                }
                .into(),
            );
        }
        if m.function {
            out.push("Fn".into());
        }
        out.push(key_label(&key));
    }
    out
}

/// [`display_parts_for`] on this platform.
pub fn display_parts(keys: &str) -> Vec<String> {
    display_parts_for(keys, MAC)
}

/// `Ctrl+Shift+K`.
pub fn display(keys: &str) -> String {
    display_parts(keys).join("+").replace("+,+", ", ")
}

/// What one keystroke does while a shortcut is being recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordOutcome {
    /// Escape: stop recording, keep the old binding.
    Cancelled,
    /// A bare modifier: keep listening.
    Ignored,
    /// A complete combo (canonical).
    Set(String),
}

/// Classify a pressed key (gpui `Keystroke` fields) while recording.
pub fn record_key(
    key: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    platform: bool,
    function: bool,
) -> RecordOutcome {
    let key = key.to_ascii_lowercase();
    if key == "escape" && !(ctrl || alt || shift || platform) {
        return RecordOutcome::Cancelled;
    }
    if key.is_empty()
        || matches!(
            key.as_str(),
            "shift" | "control" | "ctrl" | "alt" | "platform" | "cmd" | "function" | "fn"
        )
    {
        return RecordOutcome::Ignored;
    }
    let mods = Mods {
        ctrl,
        alt,
        shift,
        platform,
        function,
    };
    RecordOutcome::Set(unparse_one(mods, &key, MAC))
}

/// Effective keys per action: overrides replace the defaults wholesale.
pub fn effective(
    defaults: &[(String, Vec<String>)],
    overrides: &BTreeMap<String, Vec<String>>,
) -> Vec<(String, Vec<String>)> {
    defaults
        .iter()
        .map(|(name, keys)| {
            let keys = overrides.get(name).unwrap_or(keys);
            let keys = keys.iter().filter_map(|k| canonical(k)).collect();
            (name.clone(), keys)
        })
        .collect()
}

/// The other action already bound to `keys`, if any.
pub fn conflict_owner<'a>(
    effective: &'a [(String, Vec<String>)],
    action: &str,
    keys: &str,
) -> Option<&'a str> {
    let wanted = canonical(keys)?;
    effective
        .iter()
        .filter(|(name, _)| name != action)
        .find(|(_, ks)| {
            ks.iter()
                .any(|k| canonical(k).as_deref() == Some(wanted.as_str()))
        })
        .map(|(name, _)| name.as_str())
}

/// Every key string bound to more than one action.
pub fn conflicts(effective: &[(String, Vec<String>)]) -> Vec<(String, Vec<String>)> {
    let mut by_key: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, keys) in effective {
        for k in keys {
            if let Some(c) = canonical(k) {
                let owners = by_key.entry(c).or_default();
                if !owners.contains(name) {
                    owners.push(name.clone());
                }
            }
        }
    }
    by_key.into_iter().filter(|(_, v)| v.len() > 1).collect()
}

/// Store `keys` for `action`, dropping the override when it equals the default.
pub fn set_override(
    overrides: &mut BTreeMap<String, Vec<String>>,
    defaults: &[(String, Vec<String>)],
    action: &str,
    keys: Vec<String>,
) {
    let canon = |ks: &[String]| -> Vec<String> { ks.iter().filter_map(|k| canonical(k)).collect() };
    let default = defaults
        .iter()
        .find(|(n, _)| n == action)
        .map(|(_, k)| canon(k));
    if default.as_deref() == Some(canon(&keys).as_slice()) {
        overrides.remove(action);
    } else {
        overrides.insert(action.to_string(), canon(&keys));
    }
}

/// Label and group shown in Settings and the palette.
pub fn describe(name: &str) -> (String, &'static str) {
    let short = name.strip_prefix(NAMESPACE).unwrap_or(name);
    let known: Option<(&str, &'static str)> = match short {
        "ToggleCommandPalette" => Some(("Command palette", "General")),
        "OpenSettings" => Some(("Open settings", "General")),
        "Synchronize" => Some(("Sync with AniList", "General")),
        "Refresh" => Some(("Refresh page", "General")),
        "Quit" => Some((
            if cfg!(target_os = "macos") {
                "Quit Seiton"
            } else {
                "Exit"
            },
            "General",
        )),
        "OpenHelp" => Some(("Help", "General")),
        "GoBack" => Some(("Back", "Navigation")),
        "GoForward" => Some(("Forward", "Navigation")),
        "ToggleSidebar" => Some(("Toggle sidebar", "Navigation")),
        "OpenSearch" => Some(("Filter or search", "Navigation")),
        "ClearSearch" => Some(("Dismiss or clear filter", "Navigation")),
        "FocusNext" => Some(("Next control", "Navigation")),
        "FocusPrev" => Some(("Previous control", "Navigation")),
        "FocusUp" => Some(("Focus up", "Navigation")),
        "FocusDown" => Some(("Focus down", "Navigation")),
        "FocusLeft" => Some(("Focus left", "Navigation")),
        "FocusRight" => Some(("Focus right", "Navigation")),
        "ExtendUp" => Some(("Extend selection up", "Anime")),
        "ExtendDown" => Some(("Extend selection down", "Anime")),
        "ExtendLeft" => Some(("Extend selection left", "Anime")),
        "ExtendRight" => Some(("Extend selection right", "Anime")),
        "ToggleSelected" => Some(("Toggle selection", "Anime")),
        "OpenItemMenu" => Some(("Open anime menu", "Anime")),
        "PlayNext" => Some(("Play next episode", "Anime")),
        "IncrementEpisode" => Some(("Increment episode", "Anime")),
        "DecrementEpisode" => Some(("Decrement episode", "Anime")),
        "OpenDetails" => Some(("Open details", "Anime")),
        "RemoveSelected" => Some(("Remove from list", "Anime")),
        "OpenFolder" => Some(("Open folder", "Anime")),
        "CopyTitle" => Some(("Copy title", "Anime")),
        "SelectAll" => Some(("Select all", "Anime")),
        "PlayRandom" => Some(("Play random anime", "Anime")),
        "PlayLastWatched" => Some(("Continue last watched", "Anime")),
        "RenameFile" => Some(("Rename library file", "Anime")),
        "NextListTab" => Some(("Next list tab", "Navigation")),
        "PrevListTab" => Some(("Previous list tab", "Navigation")),
        _ => None,
    };
    if let Some((label, group)) = known {
        return (label.to_string(), group);
    }
    if let Some(d) = short.strip_prefix("OpenLibraryFolder")
        && d.len() == 1
    {
        return (format!("Open library folder {d}"), "Navigation");
    }
    if let Some(d) = short.strip_prefix("Score")
        && d.len() == 1
        && d.chars().all(|c| c.is_ascii_digit())
    {
        return (
            if d == "0" {
                "Clear score".to_string()
            } else {
                format!("Set score {d}")
            },
            "Score",
        );
    }
    (humanize(short), "Other")
}

/// `PlayNextEpisode` -> `Play next episode`.
pub fn humanize(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Sort key for groups in the Shortcuts list.
pub fn group_order(group: &str) -> usize {
    ["General", "Navigation", "Anime", "Score", "Other"]
        .iter()
        .position(|g| *g == group)
        .unwrap_or(9)
}

// ---- gpui ---------------------------------------------------------------------------

/// One rebindable action: its default keys and the context they apply in.
pub struct ActionDefaults {
    pub name: String,
    pub keys: Vec<String>,
    action: Box<dyn Action>,
    predicate: Option<Rc<KeyBindingContextPredicate>>,
}

/// The snapshot of defaults plus the overrides currently applied.
#[derive(Default)]
pub struct Keymap {
    pub actions: Vec<ActionDefaults>,
    pub overrides: BTreeMap<String, Vec<String>>,
}

impl Global for Keymap {}

impl Keymap {
    pub fn defaults(&self) -> Vec<(String, Vec<String>)> {
        self.actions
            .iter()
            .map(|a| (a.name.clone(), a.keys.clone()))
            .collect()
    }

    pub fn effective(&self) -> Vec<(String, Vec<String>)> {
        effective(&self.defaults(), &self.overrides)
    }

    /// Effective keys of one action.
    pub fn keys_for(&self, name: &str) -> Vec<String> {
        self.effective()
            .into_iter()
            .find(|(n, _)| n == name)
            .map(|(_, k)| k)
            .unwrap_or_default()
    }

    /// A fresh instance of the named action (for the command palette).
    pub fn build(&self, name: &str) -> Option<Box<dyn Action>> {
        self.actions
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.action.boxed_clone())
    }

    pub fn of(cx: &App) -> &Keymap {
        cx.global::<Keymap>()
    }
}

/// Snapshot the default `seiton::*` bindings (call right after `actions::bind_keys`)
/// and apply the user's overrides.
pub fn init(overrides: &BTreeMap<String, Vec<String>>, cx: &mut App) {
    let mut actions: Vec<ActionDefaults> = Vec::new();
    {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        for b in keymap.bindings() {
            let name = b.action().name();
            if !name.starts_with(NAMESPACE) {
                continue;
            }
            let keys = b
                .keystrokes()
                .iter()
                .map(|k| k.inner().unparse())
                .collect::<Vec<_>>()
                .join(" ");
            match actions.iter_mut().find(|a| a.name == name) {
                Some(a) => a.keys.push(keys),
                None => actions.push(ActionDefaults {
                    name: name.to_string(),
                    keys: vec![keys],
                    action: b.action().boxed_clone(),
                    predicate: b.predicate(),
                }),
            }
        }
    }
    actions.sort_by_key(|a| {
        let (label, group) = describe(&a.name);
        (group_order(group), label)
    });
    cx.set_global(Keymap {
        actions,
        overrides: BTreeMap::new(),
    });
    apply(overrides, cx);
}

/// Rebuild the keymap with `overrides` (startup and live after a rebinding).
pub fn apply(overrides: &BTreeMap<String, Vec<String>>, cx: &mut App) {
    if !cx.has_global::<Keymap>() {
        return;
    }
    cx.global_mut::<Keymap>().overrides = overrides.clone();
    let km = cx.global::<Keymap>();
    let mut ours = Vec::new();
    for a in &km.actions {
        let keys = overrides.get(&a.name).unwrap_or(&a.keys);
        for k in keys {
            match KeyBinding::load(
                k,
                a.action.boxed_clone(),
                a.predicate.clone(),
                false,
                None,
                &DummyKeyboardMapper,
            ) {
                Ok(binding) => ours.push(binding),
                Err(e) => tracing::warn!("ignoring shortcut {k:?} for {}: {e}", a.name),
            }
        }
    }
    let kept: Vec<KeyBinding> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|b| !b.action().name().starts_with(NAMESPACE))
        .cloned()
        .collect();
    cx.clear_key_bindings();
    cx.bind_keys(kept.into_iter().chain(ours));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Vec<(String, Vec<String>)> {
        vec![
            ("seiton::GoBack".into(), vec!["alt-left".into()]),
            (
                "seiton::IncrementEpisode".into(),
                vec!["ctrl-=".into(), "ctrl-+".into()],
            ),
            ("seiton::PlayNext".into(), vec!["ctrl-n".into()]),
        ]
    }

    #[test]
    fn canonical_orders_modifiers_and_resolves_secondary() {
        assert_eq!(
            canonical_for("shift-ctrl-K", false).as_deref(),
            Some("ctrl-shift-k")
        );
        assert_eq!(
            canonical_for("secondary-k", false).as_deref(),
            Some("ctrl-k")
        );
        assert_eq!(canonical_for("secondary-k", true).as_deref(), Some("cmd-k"));
        assert_eq!(
            canonical_for("secondary--", false).as_deref(),
            Some("ctrl--")
        );
        assert_eq!(canonical_for("-", false).as_deref(), Some("-"));
        assert_eq!(canonical_for("F5", false).as_deref(), Some("f5"));
        assert_eq!(
            canonical_for("ctrl-k ctrl-s", false).as_deref(),
            Some("ctrl-k ctrl-s")
        );
        assert_eq!(canonical_for("hyper-k", false), None);
        assert_eq!(canonical_for("", false), None);
        assert_eq!(canonical_for("ctrl-", false), None);
    }

    #[test]
    fn uppercase_single_letter_means_shift() {
        assert_eq!(canonical_for("K", false).as_deref(), Some("shift-k"));
    }

    #[test]
    fn display_labels() {
        assert_eq!(
            display_parts_for("secondary-shift-k", false),
            ["Ctrl", "Shift", "K"]
        );
        assert_eq!(display_parts_for("alt-left", false), ["Alt", "←"]);
        assert_eq!(display_parts_for("f5", false), ["F5"]);
        assert_eq!(display_parts_for("cmd-,", true), ["⌘", ","]);
        assert_eq!(
            display_parts_for("ctrl-k ctrl-s", false),
            ["Ctrl", "K", ",", "Ctrl", "S"]
        );
    }

    #[test]
    fn recording_ignores_bare_modifiers_and_escape_cancels() {
        assert_eq!(
            record_key("escape", false, false, false, false, false),
            RecordOutcome::Cancelled
        );
        assert_eq!(
            record_key("shift", false, false, true, false, false),
            RecordOutcome::Ignored
        );
        assert_eq!(
            record_key("control", true, false, false, false, false),
            RecordOutcome::Ignored
        );
        assert_eq!(
            record_key("p", true, false, true, false, false),
            RecordOutcome::Set("ctrl-shift-p".into())
        );
        assert_eq!(
            record_key("escape", true, false, false, false, false),
            RecordOutcome::Set("ctrl-escape".into())
        );
    }

    #[test]
    fn overrides_replace_defaults_and_empty_unbinds() {
        let mut o = BTreeMap::new();
        o.insert(
            "seiton::PlayNext".to_string(),
            vec!["ctrl-shift-p".to_string()],
        );
        o.insert("seiton::GoBack".to_string(), vec![]);
        let eff = effective(&defaults(), &o);
        assert_eq!(eff[0].1, Vec::<String>::new());
        assert_eq!(eff[1].1, ["ctrl-=", "ctrl-+"]);
        assert_eq!(eff[2].1, ["ctrl-shift-p"]);
    }

    #[test]
    fn conflict_detection() {
        let eff = effective(&defaults(), &BTreeMap::new());
        assert_eq!(
            conflict_owner(&eff, "seiton::PlayNext", "alt-left"),
            Some("seiton::GoBack")
        );
        assert_eq!(
            conflict_owner(&eff, "seiton::GoBack", "alt-left"),
            None,
            "own key"
        );
        assert_eq!(
            conflict_owner(&eff, "seiton::GoBack", "secondary-n"),
            (!MAC).then_some("seiton::PlayNext")
        );
        assert!(conflicts(&eff).is_empty());
        let mut o = BTreeMap::new();
        o.insert("seiton::GoBack".to_string(), vec!["ctrl-n".to_string()]);
        let c = conflicts(&effective(&defaults(), &o));
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].0, "ctrl-n");
        assert_eq!(c[0].1.len(), 2);
    }

    #[test]
    fn setting_the_default_drops_the_override() {
        let mut o = BTreeMap::new();
        set_override(
            &mut o,
            &defaults(),
            "seiton::PlayNext",
            vec!["ctrl-p".into()],
        );
        assert_eq!(o["seiton::PlayNext"], ["ctrl-p"]);
        set_override(
            &mut o,
            &defaults(),
            "seiton::PlayNext",
            vec!["Ctrl-n".into()],
        );
        assert!(o.is_empty());
        set_override(&mut o, &defaults(), "seiton::PlayNext", vec![]);
        assert_eq!(o["seiton::PlayNext"], Vec::<String>::new());
    }

    #[test]
    fn labels() {
        assert_eq!(describe("seiton::PlayNext").0, "Play next episode");
        assert_eq!(describe("seiton::Score7"), ("Set score 7".into(), "Score"));
        assert_eq!(describe("seiton::OpenSeasonsPage").0, "Open seasons page");
        assert_eq!(humanize("FooBar"), "Foo bar");
    }
}
