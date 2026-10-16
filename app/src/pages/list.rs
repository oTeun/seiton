//! Anime List page (LIST-01..17): the group tabs with their counts and the sync state above
//! the collection view (#111), which draws the filters, sort, columns, cards or table, the
//! selection and the batch bar. A tab is a list-status preset of the list's query.

use seiton_ui::typography::ui_size;

use gpui::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use seiton_core::ListGroup;
use seiton_sync::Connectivity;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, hairline, layout};

use super::anime_item::Collection;
use super::collection::{Item, PAGE_X, Shown, evaluate, fallback_sort};
use super::empty_state;
use crate::nav::Page;
use crate::shell::Shell;
use crate::state::AppState;

/// The tab the page shows.
fn current_group(state: &AppState) -> ListGroup {
    match state.page() {
        Page::AnimeList(g) => g,
        _ => ListGroup::Watching,
    }
}

/// What the header's sync line needs, read before `cx` is borrowed for listeners.
#[derive(Clone, Copy)]
struct SyncSummary {
    failed: usize,
    queued: usize,
    offline: bool,
    signed_in: bool,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Shell {
    /// The tab's entries through the query (LIST-08/13), sorted (LIST-03), with the ones whose
    /// next episode is on disk first when that is on (LIST-12).
    pub(crate) fn list_items(&mut self, cx: &mut Context<Self>) -> Shown {
        let query = self.collection_query(Collection::List, cx);
        let state = self.state.read(cx);
        let group = current_group(state);
        let rows: Vec<Item> = state.rows_in(group).cloned().map(Item::Listed).collect();
        let total = rows.len();
        let mut items = evaluate(state, &query, fallback_sort(Collection::List), rows);
        if state.settings.library.float_available && state.library.is_some() {
            items.sort_by_cached_key(|it| match it {
                Item::Listed(r) => !super::list_library::is_next_available(state, r),
                Item::Remote(_) => true,
            });
        }
        Shown { items, total }
    }

    /// An empty tab: nothing to filter.
    pub(crate) fn list_empty(
        &mut self,
        theme: &Theme,
        total: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if total > 0 {
            return None;
        }
        let group = current_group(self.state.read(cx));
        Some(
            empty_state(
                theme,
                Icon::List,
                &format!("Nothing in {}", group.name()),
                "Entries with this status will appear here. Add anime from Search.",
            )
            .into_any_element(),
        )
    }

    /// Title, entry count, sync state, then the group tabs (LIST-01).
    pub(crate) fn list_header(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let group = current_group(self.state.read(cx));
        let (counts, sync) = {
            let state = self.state.read(cx);
            (
                state.list_counts,
                SyncSummary {
                    failed: state.failed.len(),
                    queued: state.queue_len,
                    offline: state.connectivity == Connectivity::Offline,
                    signed_in: state.viewer.is_some(),
                },
            )
        };
        let n = counts[group as usize];
        let sync = Self::sync_status(theme, sync, cx);
        let mut tabs = div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(8.0))
            .border_b_1()
            .border_color(hairline(0.08));
        for g in ListGroup::ALL {
            let active = g == group;
            let text = theme.text;
            tabs = tabs.child(
                div()
                    .id(ElementId::from(SharedString::from(format!(
                        "list-tab-{}",
                        g.name()
                    ))))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .px(px(4.0))
                    .pt(px(8.0))
                    .pb(px(10.0))
                    .mb(px(-1.0))
                    .border_b_2()
                    .border_color(if active {
                        text
                    } else {
                        gpui::transparent_black()
                    })
                    .text_size(ui_size(layout::TEXT_BODY))
                    .cursor_pointer()
                    .text_color(if active { text } else { theme.text_muted })
                    .when(active, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                    .hover(move |s| s.text_color(text))
                    .child(g.name())
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(counts[g as usize].to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.navigate(Page::AnimeList(g), cx));
                    })),
            );
        }
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .px(px(PAGE_X))
            .pt(px(32.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Anime list"),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .text_color(theme.text_muted)
                            .child(plural(n, "entry", "entries")),
                    )
                    .child(div().flex_1())
                    .child(sync),
            )
            .child(tabs)
            .into_any_element()
    }

    /// Header sync state: grey while changes wait (offline is normal), warning only when
    /// AniList rejected a change, with a link to History.
    fn sync_status(theme: &Theme, sync: SyncSummary, cx: &mut Context<Self>) -> AnyElement {
        let line = |glyph: Icon, color: gpui::Hsla, text: String| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(color)
                .child(icon(glyph).size(px(12.0)).text_color(color))
                .child(text)
        };
        let failed = sync.failed;
        if failed > 0 {
            let text = theme.text;
            return line(
                Icon::Warning,
                theme.warning,
                format!("{} not synced \u{b7}", plural(failed, "change", "changes")),
            )
            .child(
                div()
                    .id("list-sync-review")
                    .cursor_pointer()
                    .text_color(text)
                    .hover(|s| s.opacity(0.8))
                    .child("Review in History")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.navigate(Page::History, cx));
                    })),
            )
            .into_any_element();
        }
        if sync.queued > 0 {
            let offline = if sync.offline { " \u{b7} offline" } else { "" };
            return line(
                Icon::Cloud,
                theme.text_muted,
                format!(
                    "{} waiting to sync{offline}",
                    plural(sync.queued, "change", "changes")
                ),
            )
            .into_any_element();
        }
        if sync.signed_in {
            return line(Icon::Check, theme.text_faint, "Synced".into()).into_any_element();
        }
        div().into_any_element()
    }
}
