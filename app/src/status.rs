//! The 24 px status strip under the content card (NAV-06): sync activity, connectivity and
//! account on the left (highest priority wins), the queue on the right while it has
//! anything. Only ambient state lives here; results of actions are toasts (UX.md 4.2).

use gpui::{
    AnimationExt as _, IntoElement, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use seiton_sync::{Activity, AuthState, Connectivity};
use seiton_ui::badge::badge_accent;
use seiton_ui::cut_text::cut_text;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::Theme;
use seiton_ui::typography::ui_size;

use crate::state::AppState;

/// Icon, text and whether it is a problem.
pub fn status_line(s: &AppState) -> (Icon, SharedString, bool) {
    match s.activity {
        Activity::Pushing { remaining } => {
            return (
                Icon::Sync,
                format!("Syncing ({remaining} left)\u{2026}").into(),
                false,
            );
        }
        Activity::Synchronizing => return (Icon::Sync, "Syncing\u{2026}".into(), false),
        Activity::Refreshing => return (Icon::Sync, "Refreshing\u{2026}".into(), false),
        Activity::Idle => {}
    }
    if let AuthState::Expired(msg) = &s.auth {
        return (Icon::Warning, msg.clone().into(), true);
    }
    match s.connectivity {
        Connectivity::Offline => {
            return (
                Icon::Offline,
                "Offline \u{b7} edits sync later".into(),
                false,
            );
        }
        Connectivity::Degraded => {
            return (
                Icon::Warning,
                "Could not reach AniList \u{b7} retrying".into(),
                true,
            );
        }
        Connectivity::Online => {}
    }
    match (&s.auth, &s.viewer) {
        (AuthState::LoggedIn, Some(v)) => (
            Icon::Cloud,
            format!("Logged in as {}", v.name).into(),
            false,
        ),
        (AuthState::LoggedIn, None) => (Icon::Cloud, "Logged in to AniList".into(), false),
        _ if !s.settings.account.username.is_empty() => (
            Icon::Cloud,
            format!("{} (public list)", s.settings.account.username).into(),
            false,
        ),
        _ => (Icon::Offline, "Not logged in".into(), false),
    }
}

/// Identity of a status message for its fade: the text without its digits.
fn message_key(text: &str) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.chars()
        .filter(|c| !c.is_ascii_digit())
        .for_each(|c| c.hash(&mut h));
    h.finish()
}

pub fn status_strip(theme: &Theme, s: &AppState) -> impl IntoElement {
    let (glyph, text, problem) = status_line(s);
    let color = if problem {
        theme.warning
    } else {
        theme.text_muted
    };
    let detection_off = !s.settings.recognition.detection_enabled;
    let show_queue = (s.queue_len > 0 && !matches!(s.activity, Activity::Pushing { .. }))
        || !s.settings.account.sync_enabled;
    div()
        .h(px(seiton_ui::theme::layout::STATUS_STRIP_HEIGHT))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(12.0))
        .text_size(ui_size(seiton_ui::theme::layout::TEXT_TINY))
        .text_color(color)
        .child(
            // A new message fades in over the old one's place (MOTION.md 4.9); counters
            // inside the same message ("3 of 10") update without fading.
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(icon(glyph).flex_none().size(px(12.0)).text_color(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(cut_text(text.clone())),
                )
                .with_animation(
                    gpui::ElementId::NamedInteger("status-msg".into(), message_key(&text)),
                    seiton_ui::motion::FAST.animation(),
                    |el, t| el.opacity(t),
                ),
        )
        .when(detection_off || show_queue, |el| {
            el.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .text_color(theme.text_muted)
                    // NAV-04: the main menu's switches, when off.
                    .when(detection_off, |el| {
                        el.child(SharedString::from("Detection off"))
                    })
                    // The queue only when something waits (UX.md F4), or sending is paused.
                    .when(show_queue, |el| {
                        el.child(SharedString::from(if s.settings.account.sync_enabled {
                            "Waiting to sync"
                        } else {
                            "Sync paused"
                        }))
                        .when(s.queue_len > 0, |el| {
                            el.child(badge_accent(theme, s.queue_len.to_string()))
                        })
                    }),
            )
        })
}

#[cfg(test)]
mod fade_tests {
    use super::message_key;

    #[test]
    fn counters_keep_the_message_key() {
        assert_eq!(
            message_key("Sending 3 of 10"),
            message_key("Sending 4 of 10")
        );
        assert_ne!(message_key("Sending 3 of 10"), message_key("Offline"));
    }
}
