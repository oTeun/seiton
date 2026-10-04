//! The settings toolkit (#36): rows, cards and the [`Section`] builder every settings page is
//! made of, plus the toggle, select and segmented controls bound to a `Settings` field. Other
//! pages reuse [`setting_row`] and [`settings_card`] for their own key/value cards.

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use seiton_store::Settings;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::theme::{Theme, hairline, ink, layout};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::ui_size;

use crate::pages::section_title;
use crate::shell::Shell;

/// Rows draw their separator as a bottom border and pull the next element up over it by this
/// much. The last row's separator then lands on the card's own bottom border, where the card's
/// overflow clip (which stops inside the border) hides it, so the card never shows a double
/// line at the bottom (#11). Rows outside a card just sit 1px closer together.
pub(crate) const ROW_SEPARATOR_OVERLAP: f32 = 1.0;

/// Horizontal padding of settings rows (the redesign's roomier rows).
const ROW_PAD_X: f32 = 20.0;
/// Vertical padding of settings rows.
const ROW_PAD_Y: f32 = 16.0;
/// Rows that depend on a switch are indented by this much, behind a thin line.
const SUB_INDENT: f32 = 18.0;
/// Opacity of rows whose switch is off.
const DISABLED_OPACITY: f32 = 0.42;

/// Title and hint of a row; an empty hint adds no line, so one-line rows centre their title.
fn row_label(theme: &Theme, title: &str, hint: &str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .child(SharedString::from(title.to_string())),
        )
        .when(!hint.is_empty(), |el| {
            el.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(SharedString::from(hint.to_string())),
            )
        })
}

/// The separator every row draws below itself (see [`ROW_SEPARATOR_OVERLAP`]).
fn separated(el: Div) -> Div {
    el.border_b_1()
        .border_color(hairline(0.06))
        .mb(px(-ROW_SEPARATOR_OVERLAP))
}

/// A settings row: title and hint on the left, control on the right. Compact; used by other
/// pages' key/value cards. Settings pages use [`Section::row`], which is roomier.
pub(crate) fn setting_row(theme: &Theme, title: &str, hint: &str, control: AnyElement) -> Div {
    separated(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .px(px(16.0))
            .py(px(12.0)),
    )
    .child(row_label(theme, title, hint))
    .child(control)
}

/// The roomy row of the settings pages: control on the right.
fn page_row(theme: &Theme, title: &str, hint: &str, control: AnyElement) -> Div {
    separated(
        div()
            .min_h(px(64.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(24.0))
            .px(px(ROW_PAD_X))
            .py(px(ROW_PAD_Y)),
    )
    .child(row_label(theme, title, hint))
    .child(control)
}

/// A row whose control needs the full width (paths, URLs, templates): label above, control
/// below.
fn stack_row(theme: &Theme, title: &str, hint: &str, control: AnyElement) -> Div {
    separated(
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(ROW_PAD_X))
            .py(px(ROW_PAD_Y)),
    )
    .child(row_label(theme, title, hint))
    .child(div().w_full().flex().flex_row().child(control))
}

/// A row that only matters while a switch above it is on: indented behind a thin line, dimmed
/// and not clickable while `enabled` is false.
fn sub_row(theme: &Theme, inner: Div, enabled: bool) -> Div {
    div()
        .relative()
        .pl(px(ROW_PAD_X))
        .child(
            div()
                .ml(px(2.0))
                .pl(px(SUB_INDENT))
                .border_l_1()
                .border_color(theme.border)
                .child(
                    inner
                        .px(px(0.0))
                        .pr(px(ROW_PAD_X))
                        .py(px(12.0))
                        .min_h(px(52.0)),
                ),
        )
        .when(!enabled, |el| {
            el.opacity(DISABLED_OPACITY)
                // Swallow clicks so a switch that is off really disables its rows.
                .child(div().absolute().top_0().left_0().size_full().occlude())
        })
}

pub(crate) fn settings_card(theme: &Theme) -> Div {
    div()
        // Clip the last row's separator; never shrink below the content (overflow-hidden items
        // otherwise have a zero minimum size in flex columns).
        .overflow_hidden()
        .flex_shrink_0()
        .w_full()
        .max_w(px(layout::CONTENT_MAX_W))
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
}

/// A padded muted line inside a card (explanations above a list, empty states).
pub(crate) fn card_hint(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .px(px(ROW_PAD_X))
        .py(px(12.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_faint)
        .child(text.into())
}

/// Buttons at the bottom right of a card.
pub(crate) fn card_actions() -> Div {
    div()
        .px(px(16.0))
        .py(px(12.0))
        .flex()
        .flex_row()
        .flex_wrap()
        .justify_end()
        .gap(px(8.0))
}

/// Lower-case words of a settings search.
pub(crate) fn search_words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// Every word of the search occurs in `text` (case-insensitive). No words match everything.
pub(crate) fn matches(words: &[String], text: &str) -> bool {
    let text = text.to_lowercase();
    words.iter().all(|w| text.contains(w.as_str()))
}

enum Item {
    /// A row and the text search looks at (its title and hint). `advanced` rows sit in the
    /// section's Advanced fold.
    Row {
        text: String,
        el: AnyElement,
        advanced: bool,
    },
    /// Anything else (button bars, explanations): shown with the whole section only.
    Other { el: AnyElement, advanced: bool },
}

impl Item {
    fn advanced(&self) -> bool {
        match self {
            Item::Row { advanced, .. } | Item::Other { advanced, .. } => *advanced,
        }
    }

    fn set_advanced(&mut self) {
        match self {
            Item::Row { advanced, .. } | Item::Other { advanced, .. } => *advanced = true,
        }
    }
}

/// The closed or open "Advanced" fold at the bottom of a section.
struct Fold {
    open: bool,
    label: &'static str,
    /// Shown next to the label; `None` counts the rows ("3 settings").
    summary: Option<String>,
    /// Clickable, empty; filled in by [`Section::render`].
    trigger: Stateful<Div>,
}

/// One block of a settings page: a heading and a card of rows. Pages return a list of these
/// so the settings search can filter rows across every page.
pub(crate) struct Section {
    title: &'static str,
    keywords: &'static str,
    description: Option<SharedString>,
    meta: Option<AnyElement>,
    notices: Vec<AnyElement>,
    items: Vec<Item>,
    footer: Vec<AnyElement>,
    fold: Option<Fold>,
    bare: bool,
}

impl Section {
    pub fn new(title: &'static str) -> Self {
        Self {
            title,
            keywords: "",
            description: None,
            meta: None,
            notices: Vec::new(),
            items: Vec::new(),
            footer: Vec::new(),
            fold: None,
            bare: false,
        }
    }

    /// Extra words the section is found by, besides its title and rows.
    pub fn keywords(mut self, keywords: &'static str) -> Self {
        self.keywords = keywords;
        self
    }

    /// A short line under the heading.
    pub fn description(mut self, text: impl Into<SharedString>) -> Self {
        self.description = Some(text.into());
        self
    }

    /// Something at the right end of the heading (a chip, a count).
    pub fn meta(mut self, el: impl IntoElement) -> Self {
        self.meta = Some(el.into_any_element());
        self
    }

    /// Items are drawn as they are, without the card (blocks that bring their own card).
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// A row with the control on the right.
    pub fn row(self, theme: &Theme, title: &str, hint: &str, control: AnyElement) -> Self {
        let el = page_row(theme, title, hint, control);
        self.row_el(format!("{title} {hint}"), el)
    }

    /// A row whose control takes the full width under the label (paths, URLs, templates).
    pub fn stacked(self, theme: &Theme, title: &str, hint: &str, control: AnyElement) -> Self {
        let el = stack_row(theme, title, hint, control);
        self.row_el(format!("{title} {hint}"), el)
    }

    /// A row that depends on the switch row above it; dimmed while `enabled` is false.
    pub fn sub(
        self,
        theme: &Theme,
        title: &str,
        hint: &str,
        control: AnyElement,
        enabled: bool,
    ) -> Self {
        let inner = page_row(theme, title, hint, control);
        self.row_el(format!("{title} {hint}"), sub_row(theme, inner, enabled))
    }

    /// [`Section::sub`] with the control under the label.
    pub fn sub_stacked(
        self,
        theme: &Theme,
        title: &str,
        hint: &str,
        control: AnyElement,
        enabled: bool,
    ) -> Self {
        let inner = stack_row(theme, title, hint, control);
        self.row_el(format!("{title} {hint}"), sub_row(theme, inner, enabled))
    }

    /// A custom row found by `text`.
    pub fn row_el(mut self, text: impl Into<String>, el: impl IntoElement) -> Self {
        self.items.push(Item::Row {
            text: text.into(),
            el: el.into_any_element(),
            advanced: false,
        });
        self
    }

    /// A non-row child of the card.
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.items.push(Item::Other {
            el: el.into_any_element(),
            advanced: false,
        });
        self
    }

    pub fn children(mut self, els: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.items.extend(els.into_iter().map(|el| Item::Other {
            el: el.into_any_element(),
            advanced: false,
        }));
        self
    }

    /// Move the item added last into the Advanced fold.
    pub fn advanced(mut self) -> Self {
        if let Some(item) = self.items.last_mut() {
            item.set_advanced();
        }
        self
    }

    /// Move every item added so far into the fold (a section that is folded as a whole).
    pub fn all_advanced(mut self) -> Self {
        self.items.iter_mut().for_each(Item::set_advanced);
        self
    }

    /// The fold for the advanced items: `trigger` comes from [`Shell::fold_trigger`].
    pub fn fold(
        mut self,
        open: bool,
        label: &'static str,
        summary: Option<String>,
        trigger: Stateful<Div>,
    ) -> Self {
        self.fold = Some(Fold {
            open,
            label,
            summary,
            trigger,
        });
        self
    }

    /// A message above the card (errors, warnings).
    pub fn notice(mut self, el: impl IntoElement) -> Self {
        self.notices.push(el.into_any_element());
        self
    }

    /// Something below the card.
    pub fn footer(mut self, el: impl IntoElement) -> Self {
        self.footer.push(el.into_any_element());
        self
    }

    pub fn when(self, condition: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if condition { f(self) } else { self }
    }

    pub fn when_some<T>(self, value: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match value {
            Some(v) => f(self, v),
            None => self,
        }
    }

    /// The section for a search (`words` from [`search_words`]; empty = no search): a matching
    /// title shows everything, otherwise only the matching rows. `None` when nothing matches.
    /// While searching, folded rows are shown in place; otherwise they follow the fold's
    /// trigger when it is open.
    pub fn render(self, theme: &Theme, words: &[String]) -> Option<Div> {
        let searching = !words.is_empty();
        let whole = !searching || matches(words, &format!("{} {}", self.title, self.keywords));
        let fold_open = searching || self.fold.as_ref().is_some_and(|f| f.open);
        let adv_rows = self
            .items
            .iter()
            .filter(|i| i.advanced() && matches!(i, Item::Row { .. }))
            .count();
        let has_advanced = self.items.iter().any(Item::advanced);
        let mut main = Vec::new();
        let mut folded = Vec::new();
        for item in self.items {
            let advanced = item.advanced();
            let shown = match item {
                Item::Row { el, .. } if whole => Some(el),
                Item::Row { text, el, .. } => matches(words, &text).then_some(el),
                Item::Other { el, .. } => whole.then_some(el),
            };
            if let Some(el) = shown {
                if advanced {
                    folded.push(el);
                } else {
                    main.push(el);
                }
            }
        }
        if main.is_empty() && folded.is_empty() && !(whole && has_advanced) {
            return None;
        }
        let mut items = main;
        match self.fold {
            Some(fold) if has_advanced && !searching => {
                let summary = fold.summary.unwrap_or_else(|| {
                    format!("{adv_rows} setting{}", if adv_rows == 1 { "" } else { "s" })
                });
                let trigger = separated(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(ROW_PAD_X))
                        .py(px(14.0)),
                )
                .child(
                    fold.trigger
                        .flex_1()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .text_color(theme.text_muted)
                        .child(fold.label)
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_faint)
                                .child(summary),
                        )
                        .child(div().flex_1())
                        .child(
                            icon(if fold.open {
                                Icon::ChevronUp
                            } else {
                                Icon::ChevronDown
                            })
                            .size(px(14.0))
                            .text_color(theme.text_faint),
                        ),
                );
                items.push(trigger.into_any_element());
                if fold.open {
                    items.extend(folded);
                }
            }
            _ => {
                if fold_open {
                    items.extend(folded);
                }
            }
        }
        let body = if self.bare {
            div().flex().flex_col().gap(px(12.0)).children(items)
        } else {
            settings_card(theme).children(items)
        };
        let heading = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(section_title(theme, self.title))
            .children(self.meta);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(heading)
                        .when_some(self.description, |el, d| {
                            el.child(
                                div()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .child(d),
                            )
                        }),
                )
                .children(self.notices)
                .child(body)
                .when(whole, |el| el.children(self.footer)),
        )
    }
}

impl Shell {
    /// Change the settings and save them (skipped when nothing changed).
    pub(crate) fn update_settings(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Settings),
    ) {
        self.state.update(cx, |s, cx| {
            let before = s.settings.clone();
            f(&mut s.settings);
            if s.settings != before {
                s.save_settings();
                cx.notify();
            }
        });
    }

    /// A switch bound to one `Settings` field; saves on click.
    pub(crate) fn setting_toggle(
        &mut self,
        theme: &Theme,
        key: &'static str,
        on: bool,
        set: fn(&mut Settings, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        toggle_switch(theme, key, on)
            .id(ElementId::from(SharedString::from(format!("{key}-switch"))))
            .on_click(cx.listener(move |this, _, _, cx| this.update_settings(cx, |s| set(s, !on))))
            .into_any_element()
    }

    /// The clickable part of a section's Advanced fold; clicking opens or closes the fold
    /// named `key`. Returns whether it is open and the trigger for [`Section::fold`].
    pub(crate) fn fold_trigger(
        &mut self,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> (bool, Stateful<Div>) {
        let open = self.pages.settings.folds.contains(key);
        let trigger = div()
            .id(ElementId::from(SharedString::from(format!("{key}-fold"))))
            .on_click(cx.listener(move |this, _, _, cx| {
                let folds = &mut this.pages.settings.folds;
                if !folds.remove(key) {
                    folds.insert(key);
                }
                cx.notify();
            }));
        (open, trigger)
    }

    /// A segmented control for two or three choices; `pick` runs for a click on another
    /// option.
    pub(crate) fn segmented<T: Copy + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        options: &[(T, &'static str)],
        current: T,
        pick: impl Fn(&mut Shell, T, &mut Context<Shell>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (text, muted, active_bg) = (theme.text, theme.text_muted, theme.surface_card);
        div()
            .flex_none()
            .flex()
            .flex_row()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(8.0))
            .bg(ink(0.06))
            .children(options.iter().map(|&(v, label)| {
                let active = v == current;
                let pick = pick.clone();
                div()
                    .id(ElementId::from(SharedString::from(format!(
                        "{key}-seg-{label}"
                    ))))
                    .px(px(10.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .cursor_pointer()
                    .text_color(if active { text } else { muted })
                    .when(active, |el| el.bg(active_bg).shadow_sm())
                    .when(!active, |el| el.hover(move |s| s.text_color(text)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !active {
                            pick(this, v, cx);
                        }
                    }))
            }))
            .into_any_element()
    }

    /// [`Shell::segmented`] bound to one `Settings` field; saves on click.
    pub(crate) fn setting_segmented<T: Copy + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        options: &[(T, &'static str)],
        current: T,
        set: fn(&mut Settings, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.segmented(
            theme,
            key,
            options,
            current,
            move |this, v, cx| this.update_settings(cx, |s| set(s, v)),
            cx,
        )
    }

    /// A select bound to one `Settings` field; saves on pick.
    pub(crate) fn choice<T: Copy + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        options: &[(T, &'static str)],
        current: T,
        set: fn(&mut Settings, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.choice_then(theme, key, options, current, set, |_, _| {}, cx)
    }

    /// [`Shell::choice`] that runs `then` after saving a pick.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn choice_then<T: Copy + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        options: &[(T, &'static str)],
        current: T,
        set: fn(&mut Settings, T),
        then: fn(&mut Shell, &mut Context<Shell>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.select_open == Some(key);
        let label = options
            .iter()
            .find(|(v, _)| *v == current)
            .map_or("", |(_, l)| l);
        let options = options.to_vec();
        div()
            .relative()
            .w(px(170.0))
            .child(
                select_trigger(theme, label, open)
                    .id(ElementId::from(SharedString::from(format!("{key}-select"))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = if this.select_open == Some(key) {
                            None
                        } else {
                            Some(key)
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let card = popover_card(theme)
                    .w(px(170.0))
                    .children(options.into_iter().map(|(v, l)| {
                        select_row(theme, l, v == current)
                            .id(ElementId::from(SharedString::from(format!("{key}-{l}"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                this.update_settings(cx, |s| set(s, v));
                                then(this, cx);
                            }))
                    }));
                el.child(float((key, 0usize), card, 34.0, Shell::dismiss_select(cx)))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_needs_every_word() {
        let words = search_words("  Proxy  PORT ");
        assert_eq!(words, ["proxy", "port"]);
        assert!(matches(&words, "Proxy server: host and port"));
        assert!(!matches(&words, "Proxy type"));
        assert!(matches(&[], "anything"));
    }
}
