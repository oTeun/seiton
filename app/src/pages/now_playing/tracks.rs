//! Unified frosted Subtitle & Audio tracks menu for the built-in player (#409).

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use seiton_player::{Track, TrackKind};
use seiton_ui::button::icon_button_sized;
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{
    float_above, menu_heading, menu_list, menu_row, menu_separator, popover_card,
};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::NowPlayingPage;

/// Width of the unified tracks popover card.
const MENU_W: f32 = 264.0;
/// Gap between the trigger button and the upward-anchored popover.
const POPOVER_GAP: f32 = layout::SPACE_SM;

impl NowPlayingPage {
    /// Tracks button with its anchored frosted popover, shared by docked and theater modes (#409).
    pub(super) fn np_tracks_button(
        &self,
        theme: &Theme,
        menu_theme: &Theme,
        btn_size: f32,
        icon_size: f32,
        tracks: &[Track],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.tracks_open;
        let has_tracks = !tracks.is_empty();
        let trigger = icon_button_sized(theme, Icon::Subtitles, true, btn_size, icon_size)
            .id("np-tracks-btn")
            .tooltip(text_tooltip("Subtitles & audio"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.score_open = false;
                this.tracks_open = !this.tracks_open;
                this.bump_activity(cx);
                cx.notify();
            }));
        let popover = open.then(|| {
            let card = self.tracks_card(menu_theme, tracks, has_tracks, cx);
            float_above(
                "np-tracks-menu",
                card,
                POPOVER_GAP,
                true,
                cx.listener(|this, _, _, cx| {
                    this.tracks_open = false;
                    cx.notify();
                }),
            )
        });
        div()
            .relative()
            .flex_none()
            .child(trigger)
            .children(popover)
            .into_any_element()
    }

    fn tracks_card(
        &self,
        theme: &Theme,
        tracks: &[Track],
        has_tracks: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let subs: Vec<&Track> = tracks.iter().filter(|t| t.kind == TrackKind::Sub).collect();
        let audios: Vec<&Track> = tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Audio)
            .collect();
        let any_sub_selected = subs.iter().any(|t| t.selected);

        let mut list = menu_list("np-tracks-list")
            .child(menu_heading(theme, "Subtitles"))
            .child(
                track_item(theme, !any_sub_selected, "Off".into(), None)
                    .id("np-sub-off")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.builtin_set_sub_track(None, cx));
                        this.tracks_open = false;
                        this.bump_activity(cx);
                        cx.notify();
                    })),
            );

        for t in &subs {
            let id = t.id;
            let label = SharedString::from(t.display_label());
            let detail = t.external.then(|| SharedString::from("External"));
            list = list.child(
                track_item(theme, t.selected, label, detail)
                    .id(("np-sub", id as usize))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.builtin_set_sub_track(Some(id), cx));
                        this.tracks_open = false;
                        this.bump_activity(cx);
                        cx.notify();
                    })),
            );
        }

        if !audios.is_empty() {
            list = list
                .child(menu_separator())
                .child(menu_heading(theme, "Audio"));
            for t in &audios {
                let id = t.id;
                let label = SharedString::from(t.display_label());
                let detail = t
                    .codec
                    .as_deref()
                    .map(|c| SharedString::from(c.to_ascii_uppercase()));
                list = list.child(
                    track_item(theme, t.selected, label, detail)
                        .id(("np-audio", id as usize))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state
                                .update(cx, |s, cx| s.builtin_set_audio_track(id, cx));
                            this.tracks_open = false;
                            this.bump_activity(cx);
                            cx.notify();
                        })),
                );
            }
        } else if !has_tracks {
            list = list.child(
                div()
                    .px(px(layout::SPACE_SM))
                    .py(px(layout::SPACE_XS))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child("No audio tracks"),
            );
        }

        popover_card(theme)
            .w(px(MENU_W))
            .when(true, |el| el.child(list))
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
