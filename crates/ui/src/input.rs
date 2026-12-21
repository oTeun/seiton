//! Text input: gpui-base's single-line editing engine inside Zeron's field frame.

use crate::typography::ui_size;
use gpui::{App, Div, Entity, Global, ParentElement as _, Styled as _, WeakEntity, div, px};
use gpui_base::input::{DiagnosticColors, Input, InputEditorStyle, InputState};

use crate::icons::{Icon, icon};
use crate::theme::{Theme, hairline, ink, layout};

/// Caret, selection and placeholder colours for gpui-base inputs (its defaults are
/// transparent).
pub fn editor_style(theme: &Theme) -> InputEditorStyle {
    InputEditorStyle {
        foreground: theme.text,
        muted_foreground: theme.text_faint,
        background: gpui::transparent_black(),
        border: theme.border,
        selection: theme.selection,
        caret: theme.caret,
        diagnostics: DiagnosticColors {
            error: theme.danger,
            warning: theme.warning,
            info: theme.accent,
            hint: theme.text_muted,
        },
        ..Default::default()
    }
}

/// Every live input, so a theme change can restyle them.
#[derive(Default)]
struct Inputs(Vec<WeakEntity<InputState>>);

impl Global for Inputs {}

/// Style every input created from now on with the installed theme.
pub fn init(cx: &mut App) {
    cx.observe_new::<InputState>(|state, _, cx| {
        if let Some(theme) = cx.try_global::<Theme>() {
            state.set_editor_style(editor_style(theme));
        }
        let weak = cx.weak_entity();
        let inputs = &mut cx.default_global::<Inputs>().0;
        inputs.retain(|w| w.upgrade().is_some());
        inputs.push(weak);
    })
    .detach();
}

/// Re-apply [`editor_style`] to every live input (called by `Theme::install`).
pub(crate) fn restyle_all(cx: &mut App) {
    let Some(inputs) = cx.try_global::<Inputs>().map(|i| i.0.clone()) else {
        return;
    };
    let style = editor_style(Theme::of(cx));
    for input in inputs.iter().filter_map(WeakEntity::upgrade) {
        input.update(cx, |state, cx| {
            state.set_editor_style(style.clone());
            cx.notify();
        });
    }
}

/// Zeron's dialog/text field frame around an [`InputState`] entity: radius 8,
/// hairline .08, ink .04, 14 px text.
pub fn text_input(theme: &Theme, state: &Entity<InputState>) -> Div {
    div()
        .w_full()
        // The shared control height (#348): a field and its Browse… or Add button line up.
        .h(ui_size(layout::CONTROL_H))
        .flex()
        .flex_col()
        .justify_center()
        .px(px(12.0))
        .rounded(px(layout::CONTROL_RADIUS))
        .border_1()
        .border_color(hairline(0.08))
        .bg(ink(0.04))
        .text_size(ui_size(layout::TEXT_FIELD))
        .text_color(theme.text)
        .child(Input::new(state))
}

/// A compact search field: magnifier glyph plus [`Input`], the height of the filter pills
/// and toolbar buttons it sits beside.
pub fn search_field(theme: &Theme, state: &Entity<InputState>) -> Div {
    div()
        .h(ui_size(layout::CONTROL_H))
        .px(px(8.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .rounded(px(layout::CONTROL_RADIUS))
        .border_1()
        .border_color(hairline(0.08))
        .bg(ink(0.04))
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(theme.text)
        .child(
            icon(Icon::Search)
                .size(px(14.0))
                .text_color(theme.text_faint),
        )
        .child(div().flex_1().min_w_0().child(Input::new(state)))
}

/// The page's main search field (Search): [`search_field`] at 36 px with field-size text,
/// a larger glyph and room for trailing key hints.
pub fn search_field_large(theme: &Theme, state: &Entity<InputState>) -> Div {
    div()
        .h(px(36.0))
        .pl(px(12.0))
        .pr(px(8.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .rounded(px(layout::CONTROL_RADIUS))
        .border_1()
        .border_color(hairline(0.10))
        .bg(ink(0.05))
        .text_size(ui_size(layout::TEXT_FIELD))
        .text_color(theme.text)
        .child(
            icon(Icon::Search)
                .size(px(16.0))
                .text_color(theme.text_faint),
        )
        .child(div().flex_1().min_w_0().child(Input::new(state)))
}
