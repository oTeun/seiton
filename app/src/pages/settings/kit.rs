//! The settings toolkit (#36): rows, cards and the [`Section`] builder every settings page is
//! made of, plus the toggle and select controls bound to a `Settings` field. Other pages reuse
//! [`setting_row`] and [`settings_card`] for their own key/value cards.

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use seiton_store::Settings;
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::ui_size;

use crate::pages::section_title;
use crate::shell::Shell;

/// Rows draw their separator as a bottom border and pull the next element up over it by this
/// much. The last row's separator then lands on the card's own bottom border, where the card's
/// overflow clip (which stops inside the border) hides it, so the card never shows a double
/// line at the bottom (#11). Rows outside a card just sit 1px closer together.
pub(crate) const ROW_SEPARATOR_OVERLAP: f32 = 1.0;

/// A settings row: title and hint on the left, control on the right.
pub(crate) fn setting_row(theme: &Theme, title: &str, hint: &str, control: AnyElement) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .px(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(hairline(0.06))
        .mb(px(-ROW_SEPARATOR_OVERLAP))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .child(SharedString::from(title.to_string())),
                )
                // An empty hint adds no line, so one-line rows centre their title.
                .when(!hint.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(hint.to_string())),
                    )
                }),
        )
        .child(control)
}

pub(crate) fn settings_card(theme: &Theme) -> Div {
    div()
        // Clip the last row's separator; never shrink below the content (overflow-hidden items
        // otherwise have a zero minimum size in flex columns).
        .overflow_hidden()
        .flex_shrink_0()
        .w_full()
        .max_w(px(layout::CONTENT_MAX_W))
        .rounded(px(layout::PANEL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
}

/// A padded muted line inside a card (explanations above a list, empty states).
pub(crate) fn card_hint(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .px(px(16.0))
        .py(px(10.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .child(text.into())
}

/// Buttons at the bottom right of a card.
pub(crate) fn card_actions() -> Div {
    div()
        .px(px(16.0))
        .py(px(10.0))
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
    /// A row and the text search looks at (its title and hint).
    Row { text: String, el: AnyElement },
    /// Anything else (button bars, explanations): shown with the whole section only.
    Other(AnyElement),
}

/// One block of a settings page: a heading and a card of rows. Pages return a list of these
/// so the settings search can filter rows across every page.
pub(crate) struct Section {
    title: &'static str,
    keywords: &'static str,
    notices: Vec<AnyElement>,
    items: Vec<Item>,
    footer: Vec<AnyElement>,
    bare: bool,
}

impl Section {
    pub fn new(title: &'static str) -> Self {
        Self {
            title,
            keywords: "",
            notices: Vec::new(),
            items: Vec::new(),
            footer: Vec::new(),
            bare: false,
        }
    }

    /// Extra words the section is found by, besides its title and rows.
    pub fn keywords(mut self, keywords: &'static str) -> Self {
        self.keywords = keywords;
        self
    }

    /// Items are drawn as they are, without the card (blocks that bring their own card).
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// A [`setting_row`].
    pub fn row(self, theme: &Theme, title: &str, hint: &str, control: AnyElement) -> Self {
        let el = setting_row(theme, title, hint, control);
        self.row_el(format!("{title} {hint}"), el)
    }

    /// A custom row found by `text`.
    pub fn row_el(mut self, text: impl Into<String>, el: impl IntoElement) -> Self {
        self.items.push(Item::Row {
            text: text.into(),
            el: el.into_any_element(),
        });
        self
    }

    /// A non-row child of the card.
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.items.push(Item::Other(el.into_any_element()));
        self
    }

    pub fn children(mut self, els: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.items
            .extend(els.into_iter().map(|el| Item::Other(el.into_any_element())));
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
    pub fn render(self, theme: &Theme, words: &[String]) -> Option<Div> {
        let whole =
            words.is_empty() || matches(words, &format!("{} {}", self.title, self.keywords));
        let items: Vec<AnyElement> = self
            .items
            .into_iter()
            .filter_map(|item| match item {
                Item::Row { el, .. } if whole => Some(el),
                Item::Row { text, el } => matches(words, &text).then_some(el),
                Item::Other(el) => whole.then_some(el),
            })
            .collect();
        if items.is_empty() {
            return None;
        }
        let body = if self.bare {
            div().flex().flex_col().gap(px(12.0)).children(items)
        } else {
            settings_card(theme).children(items)
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(section_title(theme, self.title))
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
