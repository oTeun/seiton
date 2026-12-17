//! Settings text fields that save themselves (#36). Enter, leaving the field, switching the
//! settings page and leaving Settings all commit the text; there are no Save buttons. Text
//! that does not parse is not saved and its message shows under the field until it is fixed.
//! Only text the user changed since the field was loaded is committed, so leaving the page
//! never writes old text over settings changed elsewhere (a reset).

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, Context, Div, ElementId, Entity, EntityId, Global, InteractiveElement as _,
    ParentElement as _, PathPromptOptions, SharedString, StatefulInteractiveElement as _,
    Styled as _, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState, TextareaState};
use seiton_ui::button::btn_ghost;
use seiton_ui::input::text_input;
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::SettingsView;

type Commit =
    Rc<dyn Fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>) -> Result<(), String>>;
type ReadText = Rc<dyn Fn(&App) -> Option<String>>;

struct Bound {
    id: EntityId,
    label: &'static str,
    text: ReadText,
    commit: Commit,
}

/// Every bound field, for committing on page changes and for loading baselines.
#[derive(Default)]
struct BoundFields(Vec<Bound>);

impl Global for BoundFields {}

/// Inline messages and last saved texts of the bound fields.
#[derive(Default)]
pub struct FieldState {
    errors: HashMap<EntityId, String>,
    saved: HashMap<EntityId, String>,
}

fn register(cx: &mut App, id: EntityId, label: &'static str, text: ReadText, commit: Commit) {
    let fields = &mut cx.default_global::<BoundFields>().0;
    // Fields of a closed window are gone.
    fields.retain(|f| f.id != id);
    fields.push(Bound {
        id,
        label,
        text,
        commit,
    });
}

/// Bind a text field to a setting: `parse` turns the text into a value or the message to
/// show, `apply` stores the value.
pub(crate) fn bind<T: 'static>(
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    label: &'static str,
    input: &Entity<InputState>,
    parse: fn(&str) -> Result<T, String>,
    apply: fn(&mut SettingsView, T, &mut Window, &mut Context<SettingsView>),
) {
    let id = input.entity_id();
    let weak: WeakEntity<InputState> = input.downgrade();
    let text: ReadText =
        Rc::new(move |cx: &App| weak.upgrade().map(|i| i.read(cx).value().to_string()));
    let commit: Commit = {
        let text = text.clone();
        Rc::new(
            move |this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>| {
                let Some(value) = text(cx) else {
                    return Ok(());
                };
                // Not loaded (Settings not open) or unchanged: nothing to save.
                match this.form.fields.saved.get(&id) {
                    None => return Ok(()),
                    Some(saved) if *saved == value => {
                        this.set_field_error(id, None, cx);
                        return Ok(());
                    }
                    Some(_) => {}
                }
                let result = parse(&value).map(|v| apply(this, v, window, cx));
                if result.is_ok() {
                    // `apply` may have rewritten the field (passwords are cleared).
                    let now = text(cx).unwrap_or_default();
                    this.form.fields.saved.insert(id, now);
                }
                this.set_field_error(id, result.as_ref().err().cloned(), cx);
                result
            },
        )
    };
    register(cx, id, label, text, commit.clone());
    cx.subscribe_in(
        input,
        window,
        move |this, input, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    let _ = commit(this, window, cx);
                }
                // A message goes away as soon as the text parses.
                InputEvent::Change if this.form.fields.errors.contains_key(&id) => {
                    let value = input.read(cx).value().to_string();
                    this.set_field_error(id, parse(&value).err(), cx);
                }
                _ => {}
            }
        },
    )
    .detach();
}

/// Bind a multi-line field: it commits when it loses focus (Enter adds a line).
pub(crate) fn bind_text_area(
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    input: &Entity<TextareaState>,
    apply: fn(&mut SettingsView, String, &mut Window, &mut Context<SettingsView>),
) {
    let id = input.entity_id();
    let weak: WeakEntity<TextareaState> = input.downgrade();
    let text: ReadText =
        Rc::new(move |cx: &App| weak.upgrade().map(|i| i.read(cx).value().to_string()));
    let commit: Commit = {
        let text = text.clone();
        Rc::new(
            move |this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>| {
                let Some(value) = text(cx) else {
                    return Ok(());
                };
                let saved = this.form.fields.saved.get(&id);
                if saved.is_some_and(|s| *s != value) {
                    this.form.fields.saved.insert(id, value.clone());
                    apply(this, value, window, cx);
                }
                Ok(())
            },
        )
    };
    register(cx, id, "External links", text, commit.clone());
    cx.subscribe_in(
        input,
        window,
        move |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::Blur = ev {
                let _ = commit(this, window, cx);
            }
        },
    )
    .detach();
}

impl SettingsView {
    /// Commit every changed field (switching the settings page, leaving Settings). A field
    /// that does not parse keeps its message; the first one is flashed.
    pub(crate) fn commit_settings_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let commits: Vec<(&'static str, Commit)> = cx
            .try_global::<BoundFields>()
            .map(|g| g.0.iter().map(|f| (f.label, f.commit.clone())).collect())
            .unwrap_or_default();
        let mut first: Option<(&'static str, String)> = None;
        for (label, commit) in commits {
            if let Err(e) = commit(self, window, cx) {
                first.get_or_insert((label, e));
            }
        }
        if let Some((label, e)) = first {
            self.state.update(cx, |s, cx| {
                s.flash(format!("{label} was not saved: {e}"), true);
                cx.notify();
            });
        }
    }

    /// Leaving Settings: save what is pending, then stop tracking until the fields are loaded
    /// again.
    pub(crate) fn leave_settings_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.fields.saved.is_empty() {
            return;
        }
        self.commit_settings_fields(window, cx);
        self.form.fields.saved.clear();
        self.form.fields.errors.clear();
    }

    /// Commit one field (after Browse... filled it in).
    fn commit_field(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let commit = cx
            .try_global::<BoundFields>()
            .and_then(|g| g.0.iter().find(|f| f.id == id).map(|f| f.commit.clone()));
        if let Some(commit) = commit {
            let _ = commit(self, window, cx);
        }
    }

    /// The fields were just loaded from the settings: that text counts as saved.
    pub(crate) fn mark_settings_fields_saved(&mut self, cx: &mut Context<Self>) {
        let texts: Vec<(EntityId, ReadText)> = cx
            .try_global::<BoundFields>()
            .map(|g| g.0.iter().map(|f| (f.id, f.text.clone())).collect())
            .unwrap_or_default();
        let state = &mut self.form.fields;
        state.errors.clear();
        state.saved.clear();
        for (id, text) in texts {
            if let Some(t) = text(cx) {
                state.saved.insert(id, t);
            }
        }
        cx.notify();
    }

    /// Show (`Some`) or clear the message under a field.
    pub(crate) fn set_field_error(
        &mut self,
        id: EntityId,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let errors = &mut self.form.fields.errors;
        let changed = match error {
            Some(e) => errors.insert(id, e.clone()).as_ref() != Some(&e),
            None => errors.remove(&id).is_some(),
        };
        if changed {
            cx.notify();
        }
    }

    /// A text field for the right side of a row with its message below. `width` fixes the
    /// width (numbers, ports); `None` lets it fill the row (paths, addresses, templates).
    pub(crate) fn field(
        &self,
        theme: &Theme,
        input: &Entity<InputState>,
        width: Option<f32>,
    ) -> Div {
        let error = self.form.fields.errors.get(&input.entity_id()).cloned();
        let frame =
            text_input(theme, input).when(error.is_some(), |el| el.border_color(theme.danger));
        let el = div().flex().flex_col().gap(px(4.0));
        let el = match width {
            Some(w) => el.w(px(w)).flex_none(),
            None => el.flex_1().min_w(px(180.0)).max_w(px(560.0)),
        };
        el.child(frame).when_some(error, |el, e| {
            el.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.danger)
                    .child(e),
            )
        })
    }

    /// [`Shell::field`] that fills the row, with a Browse... button for a folder or a file.
    pub(crate) fn path_field(
        &self,
        theme: &Theme,
        input: &Entity<InputState>,
        folder: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let target = input.clone();
        div()
            .flex_1()
            .min_w(px(220.0))
            .max_w(px(640.0))
            .flex()
            .flex_row()
            .items_start()
            .gap(px(6.0))
            .child(self.field(theme, input, None))
            .child(
                btn_ghost(theme, "Browse\u{2026}")
                    .id(ElementId::from(SharedString::from(format!(
                        "browse-{}",
                        input.entity_id()
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.browse_into(target.clone(), folder, cx)
                    })),
            )
    }

    /// Pick a folder or file into `input` and save it.
    fn browse_into(&mut self, input: Entity<InputState>, folder: bool, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(
                if folder {
                    "Select folder"
                } else {
                    "Select file"
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(p) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let shown = p.display().to_string();
                input.update(cx, |i, cx| i.set_value(shown, window, cx));
                this.commit_field(input.entity_id(), window, cx);
            });
        })
        .detach();
    }
}
