//! Anime List page (LIST-01..17): the group tabs with their counts and the sync state above
//! the collection view (#111), which draws the filters, sort, columns, cards or table, the
//! selection and the batch bar. A tab is a list-status preset of the list's query.

use seiton_ui::typography::ui_size;

use gpui::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use seiton_sync::Connectivity;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::page::page_header;
use seiton_ui::tabs::{underline_bar, underline_tab};
use seiton_ui::theme::{Theme, layout};

use super::anime_item::Collection;
use super::collection::CollectionPage;
use super::collection::{Item, Shown, evaluate, fallback_sort};
use super::empty_state;
use crate::nav::{ListTab, Page};
use crate::state::AppState;

/// The tab the page shows.
fn current_tab(state: &AppState) -> ListTab {
    match state.page() {
        Page::AnimeList(tab) => tab,
        _ => ListTab::All,
    }
}

/// The header title of a tab: "All anime" reads better than "All" on its own.
fn tab_title(tab: ListTab) -> &'static str {
    match tab {
        ListTab::All => "All anime",
        ListTab::Group(g) => g.name(),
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

impl CollectionPage {
    /// The tab's entries through the query (LIST-08/13), sorted (LIST-03), with the ones whose
    /// next episode is on disk first when that is on (LIST-12).
    pub(crate) fn list_items(&mut self, cx: &mut Context<Self>) -> Shown {
        let query = self.collection_query(Collection::List, cx);
        let state = self.state.read(cx);
        let rows: Vec<Item> = match current_tab(state).group() {
            Some(group) => state.rows_in(group).cloned().map(Item::Listed).collect(),
            None => state.rows.iter().cloned().map(Item::Listed).collect(),
        };
        let total = rows.len();
        let mut items = evaluate(state, &query, fallback_sort(Collection::List), rows);
        if state.settings.library.float_available && state.library().is_some() {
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
        let title = match current_tab(self.state.read(cx)) {
            ListTab::All => "Your list is empty".to_string(),
            ListTab::Group(g) => format!("Nothing in {}", g.name()),
        };
        Some(empty_state(theme, Icon::List, &title, "").into_any_element())
    }

    /// Title, entry count and sync state; the status tabs only while the sidebar does not
    /// show the statuses (LIST-01, UX.md N1).
    pub(crate) fn list_header(
        &mut self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = current_tab(self.state.read(cx));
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
        let n = tab.count(&counts);
        let sync = Self::sync_status(theme, sync, cx);
        let header = page_header(if self.sidebar_shows_statuses(window, cx) {
            tab_title(tab)
        } else {
            "Anime list"
        })
        .summary(plural(n, "entry", "entries"))
        .action(sync)
        .action(
            div()
                .rounded(px(layout::CONTROL_RADIUS))
                .bg(theme.bg.opacity(0.78))
                .child(self.page_filter_field(theme, 220.0, cx)),
        )
        .bottom(layout::SPACE_MD);
        if self.sidebar_shows_statuses(window, cx) {
            return header.eyebrow("Anime list").into_any_element();
        }
        let mut tabs = underline_bar(theme, "list-tabs");
        for (ix, t) in ListTab::ALL.into_iter().enumerate() {
            tabs = tabs.child(
                underline_tab(
                    theme,
                    "list-tabs",
                    ix,
                    t.name(),
                    Some(t.count(&counts)),
                    t == tab,
                )
                .id(ElementId::from(SharedString::from(format!(
                    "list-tab-{}",
                    t.name()
                ))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |s, cx| s.navigate(Page::AnimeList(t), cx));
                })),
            );
        }
        header.tabs(tabs).into_any_element()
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
