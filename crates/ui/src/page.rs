//! The page header (UX.md 4.1.2): one layout for every page, so the title, its summary and the
//! page's left edge sit in the same place everywhere.
//!
//! ```text
//! EYEBROW (optional)
//! Title  summary ................................ actions
//! subtitle (optional)
//! tabs (optional)
//! ```
//!
//! The header pads itself to the page gutter ([`layout::PAGE_GUTTER`]) and the page top
//! ([`layout::PAGE_TOP`]); the page lays its body out on the same gutter.

use gpui::{
    AnyElement, App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::theme::{Theme, layout};
use crate::typography::ui_size;

/// A page header; build it with [`page_header`].
#[derive(IntoElement)]
pub struct PageHeader {
    title: Option<SharedString>,
    title_slot: Option<AnyElement>,
    eyebrow: Option<SharedString>,
    summary: Option<SharedString>,
    subtitle: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    tabs: Option<AnyElement>,
    bottom: f32,
}

/// A header titled `title`.
pub fn page_header(title: impl Into<SharedString>) -> PageHeader {
    PageHeader {
        title: Some(title.into()),
        title_slot: None,
        eyebrow: None,
        summary: None,
        subtitle: Vec::new(),
        actions: Vec::new(),
        tabs: None,
        bottom: layout::SPACE_LG,
    }
}

impl PageHeader {
    /// Replace the plain title with an element (Seasons and Schedule put their prev/next
    /// arrows around it); it keeps the title's size.
    pub fn title_slot(mut self, el: impl IntoElement) -> Self {
        self.title_slot = Some(el.into_any_element());
        self
    }

    /// A small line above the title ("Browse AniList"), set in tracked capitals like every
    /// section label so the eyebrow looks the same on every page.
    pub fn eyebrow(mut self, text: impl Into<SharedString>) -> Self {
        self.eyebrow = Some(crate::menu::tracked_upper(&text.into()).into());
        self
    }

    /// A count or summary right after the title ("12 entries").
    pub fn summary(mut self, text: impl Into<SharedString>) -> Self {
        self.summary = Some(text.into());
        self
    }

    /// A muted line under the title; call again for more lines.
    pub fn subtitle(mut self, el: impl IntoElement) -> Self {
        self.subtitle.push(el.into_any_element());
        self
    }

    /// An element on the right of the title row.
    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.actions.push(el.into_any_element());
        self
    }

    /// A tab row under the title ([`crate::tabs::underline_bar`]).
    pub fn tabs(mut self, el: impl IntoElement) -> Self {
        self.tabs = Some(el.into_any_element());
        self
    }

    /// Space under the header (default [`layout::SPACE_LG`]).
    pub fn bottom(mut self, space: f32) -> Self {
        self.bottom = space;
        self
    }
}

impl RenderOnce for PageHeader {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::of(cx);
        let title: AnyElement = match (self.title_slot, self.title) {
            (Some(slot), _) => slot,
            (None, Some(t)) => div()
                .min_w_0()
                .truncate()
                .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(t)
                .into_any_element(),
            (None, None) => div().into_any_element(),
        };
        let has_actions = !self.actions.is_empty();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_XS))
            .px(px(layout::PAGE_GUTTER))
            .pt(px(layout::PAGE_TOP))
            .pb(px(self.bottom))
            .when_some(self.eyebrow, |el, e| {
                el.child(
                    div()
                        .text_size(ui_size(layout::TEXT_TINY))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_faint)
                        .child(e),
                )
            })
            .child(
                div()
                    .min_h(px(32.0))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(layout::SPACE_MD))
                    .gap_y(px(layout::SPACE_SM))
                    .child(title)
                    .when_some(self.summary, |el, s| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(ui_size(layout::TEXT_BODY))
                                .text_color(theme.text_muted)
                                .child(s),
                        )
                    })
                    .when(has_actions, |el| {
                        el.child(div().flex_1()).child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(layout::SPACE_SM))
                                .children(self.actions),
                        )
                    }),
            )
            .children(self.subtitle.into_iter().map(|s| {
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(s)
            }))
            .when_some(self.tabs, |el, t| {
                el.child(div().pt(px(layout::SPACE_MD)).child(t))
            })
    }
}
