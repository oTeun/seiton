//! Unified Subtitle & Audio tracks menu for the built-in player (#409).

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use seiton_player::{Track, TrackKind};
use seiton_ui::cut_text::cut_text;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{menu_heading, menu_row, menu_separator, popover_card};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::PlayerPage;

/// Width of the unified tracks popover card.
const MENU_W: f32 = 264.0;
/// Bottom offset clearing the bottom control bar cleanly.
const MENU_BOTTOM: f32 = 76.0;

impl PlayerPage {
    /// One frosted menu listing both Subtitles (with Off) and Audio tracks (#409).
    pub(super) fn render_tracks_menu(
        &self,
        theme: &Theme,
        tracks: &[Track],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let subs: Vec<&Track> = tracks.iter().filter(|t| t.kind == TrackKind::Sub).collect();
        let audios: Vec<&Track> = tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Audio)
            .collect();
        let any_sub_selected = subs.iter().any(|t| t.selected);

        let mut card = popover_card(theme).w(px(MENU_W)).max_h(px(360.0));

        // Subtitles section (always offers Off).
        card = card.child(menu_heading(theme, "Subtitles")).child(
            track_item(theme, !any_sub_selected, "Off".into(), None)
                .id("player-sub-off")
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.state
                        .update(cx, |s, cx| s.builtin_set_sub_track(None, cx));
                    this.tracks_open = false;
                    this.focus.focus(window, cx);
                    cx.notify();
                })),
        );

        for t in &subs {
            let id = t.id;
            let label = SharedString::from(t.display_label());
            let detail = t.external.then(|| SharedString::from("External"));
            card = card.child(
                track_item(theme, t.selected, label, detail)
                    .id(("player-sub", id as usize))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.state
                            .update(cx, |s, cx| s.builtin_set_sub_track(Some(id), cx));
                        this.tracks_open = false;
                        this.focus.focus(window, cx);
                        cx.notify();
                    })),
            );
        }

        // Audio section.
        if !audios.is_empty() {
            card = card
                .child(menu_separator())
                .child(menu_heading(theme, "Audio"));
            for t in &audios {
                let id = t.id;
                let label = SharedString::from(t.display_label());
                let detail = t
                    .codec
                    .as_deref()
                    .map(|c| SharedString::from(c.to_ascii_uppercase()));
                card = card.child(
                    track_item(theme, t.selected, label, detail)
                        .id(("player-audio", id as usize))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.state
                                .update(cx, |s, cx| s.builtin_set_audio_track(id, cx));
                            this.tracks_open = false;
                            this.focus.focus(window, cx);
                            cx.notify();
                        })),
                );
            }
        }

        div()
            .id("player-tracks-anchor")
            .absolute()
            .right(px(layout::SPACE_XL))
            .bottom(px(MENU_BOTTOM))
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.controls_hovered = *hovered;
                cx.notify();
            }))
            .child(card)
            .into_any_element()
    }
}

/// One track row with reserved checkmark column, truncated label, and optional muted detail.
fn track_item(
    theme: &Theme,
    selected: bool,
    label: SharedString,
    detail: Option<SharedString>,
) -> gpui::Div {
    let check = div()
        .size(px(14.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .children(selected.then(|| icon(Icon::Check).size(px(14.0)).text_color(theme.accent)));
    menu_row(theme, selected)
        .child(check)
        .child(div().flex_1().min_w_0().truncate().child(cut_text(label)))
        .children(detail.map(|d| {
            div()
                .flex_none()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child(d)
        }))
}
