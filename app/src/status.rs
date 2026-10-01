//! The 24 px status strip under the content card (NAV-06): sync activity, connectivity and
//! account on the left (highest-priority message wins), the queue on the right.

use gpui::{
    IntoElement, ParentElement as _, SharedString, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use seiton_sync::{Activity, AuthState, Connectivity};
use seiton_ui::badge::{badge, badge_accent};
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
                format!("Updating list entries... ({remaining} left)").into(),
                false,
            );
        }
        Activity::Synchronizing => return (Icon::Sync, "Synchronizing...".into(), false),
        Activity::Refreshing => return (Icon::Sync, "Refreshing...".into(), false),
        Activity::Idle => {}
    }
    if let Some(m) = s.message.as_ref().filter(|m| m.visible()) {
        return (
            if m.error { Icon::Warning } else { Icon::Info },
            m.text.clone(),
            m.error,
        );
    }
    if let AuthState::Expired(msg) = &s.auth {
        return (Icon::Warning, msg.clone().into(), true);
    }
    match s.connectivity {
        Connectivity::Offline => {
            return (
                Icon::Offline,
                "Offline: changes are saved and will sync when you are back online".into(),
                false,
            );
        }
        Connectivity::Degraded => {
            return (
                Icon::Warning,
                "AniList is having trouble; retrying later".into(),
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
            format!("Reading {}'s public list", s.settings.account.username).into(),
            false,
        ),
        _ => (Icon::Offline, "Not signed in to AniList".into(), false),
    }
}

pub fn status_strip(theme: &Theme, s: &AppState) -> impl IntoElement {
    let (glyph, text, problem) = status_line(s);
    let color = if problem {
        theme.warning
    } else {
        theme.text_muted
    };
    div()
        .h(px(seiton_ui::theme::layout::STATUS_STRIP_HEIGHT))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(12.0))
        .text_size(ui_size(11.0))
        .text_color(color)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(icon(glyph).size(px(12.0)).text_color(color))
                .child(div().truncate().child(text)),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .text_color(theme.text_muted)
                // NAV-04: the main menu's switches, when off.
                .when(!s.settings.recognition.detection_enabled, |el| {
                    el.child(SharedString::from("Detection off"))
                })
                .child(SharedString::from(if s.settings.account.sync_enabled {
                    "Queue"
                } else {
                    "Queue (sending paused)"
                }))
                .child(if s.queue_len > 0 {
                    badge_accent(theme, s.queue_len.to_string())
                } else {
                    badge(theme, "0")
                }),
        )
}
