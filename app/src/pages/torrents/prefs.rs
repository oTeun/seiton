//! Torrent preferences dialog (TORRENTS 8.12, #165): one anime's release group, resolution,
//! words to leave out and words that must appear, and whether new episodes download. Saved as
//! the anime's "[Show]" filter. Opens from the anime page, the Feed menu, the "Why?" dialog and
//! the Find torrents drawer; it belongs to the Torrents page like the drawer, so it draws over
//! any page.

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::AnimeId;
use seiton_torrent::automatic::filter_sentence;
use seiton_torrent::filter::{self, FilterAction};
use seiton_torrent::prefs::{NewEpisodes, TorrentPrefs};
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::dialog::{dialog_card, dialog_title, modal};
use seiton_ui::theme::{Theme, layout, wash};
use seiton_ui::typography::ui_size;

use super::filters::new_input;
use super::widgets::{caption, input_field, labeled, read_input, split_list};
use super::{PageEvent, TorrentsPage};

/// Resolution choices: (stored value, label). "" = any.
const RESOLUTIONS: [(&str, &str); 5] = [
    ("", "Any"),
    ("2160p", "2160p"),
    ("1080p", "1080p"),
    ("720p", "720p"),
    ("480p", "480p"),
];

/// What to fill in when the dialog opens from a release (Feed row, Find drawer).
#[derive(Clone, Debug, Default)]
pub(crate) struct PrefsSeed {
    pub(super) group: String,
    pub(super) resolution: String,
    /// "Get future episodes like this automatically": also pick "Always".
    pub(super) always: bool,
}

pub(super) struct PrefsDialog {
    id: AnimeId,
    title: SharedString,
    group: Entity<InputState>,
    resolution: &'static str,
    exclude: Entity<InputState>,
    require: Entity<InputState>,
    new_episodes: NewEpisodes,
    /// Other filters that also decide this anime's releases.
    others: Vec<String>,
}

/// The resolution choice for a stored or parsed value ("1920x1080" reads as 1080p).
fn resolution_choice(v: &str) -> &'static str {
    let h = seiton_torrent::util::resolution_height(v);
    RESOLUTIONS
        .iter()
        .find(|(r, _)| !r.is_empty() && seiton_torrent::util::resolution_height(r) == h)
        .map_or("", |(r, _)| r)
}

/// One sentence on what the "Download new episodes" choice means.
fn new_episodes_caption(n: NewEpisodes) -> &'static str {
    match n {
        NewEpisodes::LikeOthers => {
            "Your other filters decide, as for every anime. These preferences only pick which \
             release."
        }
        NewEpisodes::Always => {
            "Releases that fit are picked even when no other filter selects this anime. Skip \
             filters and episodes you have still win."
        }
        NewEpisodes::Never => "Every release of this anime is skipped.",
    }
}

fn input<V: 'static>(window: &mut Window, cx: &mut Context<V>, v: &str) -> Entity<InputState> {
    let e = new_input(window, cx, v);
    // The preview follows the typing.
    cx.subscribe(&e, |_, _, _: &InputEvent, cx| cx.notify())
        .detach();
    e
}

impl TorrentsPage {
    /// Open the Torrent preferences of an anime, optionally filled in from a release.
    pub(crate) fn open_torrent_prefs(
        &mut self,
        id: AnimeId,
        seed: Option<PrefsSeed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.tor_svc(cx).torrent_prefs(id);
        let mut p = found.prefs;
        if let Some(seed) = seed {
            if !seed.group.trim().is_empty() {
                p.group = seed.group.trim().to_string();
            }
            if !seed.resolution.trim().is_empty() {
                p.resolution = seed.resolution;
            }
            if seed.always || p.new_episodes == NewEpisodes::Never {
                p.new_episodes = if seed.always {
                    NewEpisodes::Always
                } else {
                    NewEpisodes::LikeOthers
                };
            }
        }
        let title = self
            .tor_svc(cx)
            .anime_view(id)
            .map(|a| a.preferred_title)
            .unwrap_or_default();
        self.ui.prefs = Some(PrefsDialog {
            id,
            title: title.into(),
            group: input(window, cx, &p.group),
            resolution: resolution_choice(&p.resolution),
            exclude: input(window, cx, &p.exclude.join(", ")),
            require: input(window, cx, &p.require.join(", ")),
            new_episodes: p.new_episodes,
            others: found.others,
        });
        cx.notify();
    }

    /// The preferences as typed so far.
    fn prefs_from_dialog(&self, cx: &gpui::App) -> Option<(AnimeId, TorrentPrefs)> {
        let d = self.ui.prefs.as_ref()?;
        let p = TorrentPrefs {
            group: read_input(&d.group, cx),
            resolution: d.resolution.to_string(),
            exclude: split_list(&read_input(&d.exclude, cx), ','),
            require: split_list(&read_input(&d.require, cx), ','),
            new_episodes: d.new_episodes,
        };
        Some((d.id, p.normalized()))
    }

    fn save_torrent_prefs(&mut self, cx: &mut Context<Self>) {
        let Some((id, p)) = self.prefs_from_dialog(cx) else {
            return;
        };
        self.ui.prefs = None;
        let state = self.state.clone();
        let saved = state
            .read(cx)
            .torrent_job(move |svc| svc.set_torrent_prefs(id, &p));
        cx.spawn(async move |_, cx| {
            if saved.recv().await == Ok(true) {
                state.update(cx, |s, cx| {
                    s.flash("Torrent preferences saved.", false);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// The filter the preferences become, in one sentence, and how many of the anime's releases
    /// in the feed fit them now.
    fn prefs_preview(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let Some((id, p)) = self.prefs_from_dialog(cx) else {
            return div();
        };
        let (feed, lookup, user) = self.state.update(cx, |s, _| {
            (
                s.torrent.feed.clone(),
                s.torrent_lookup(),
                s.torrent_config().username,
            )
        });
        // The releases are counted once the anime views are read (#254).
        let counting = lookup.is_none();
        let lookup = lookup.unwrap_or_default();
        let title = self.ui.prefs.as_ref().map(|d| d.title.clone());
        let title = title.unwrap_or_default();
        let Some(f) = p.to_filter(id, &title) else {
            return caption(
                theme,
                "No preferences: any release can download, as your other filters decide.",
            );
        };
        let ctx = filter::EvalCtx {
            lookup: lookup.as_ref(),
            user: &user,
        };
        let releases: Vec<_> = feed
            .items
            .iter()
            .filter(|i| i.media_id == Some(id))
            .collect();
        let fit = releases
            .iter()
            .filter(|i| {
                let m = filter::filter_matches(&f, i, &ctx);
                // A Skip filter matches the releases that do not fit; Prefer the ones that do.
                if f.action == FilterAction::Prefer {
                    m
                } else {
                    !m && p.new_episodes != NewEpisodes::Never
                }
            })
            .count();
        let feed_line = match releases.len() {
            _ if counting => "Counting the releases in the feed...".to_string(),
            0 => "No release of this anime is in the feed right now.".to_string(),
            1 => format!("{fit} of 1 release of this anime in the feed fits now."),
            n => format!("{fit} of {n} releases of this anime in the feed fit now."),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_XS))
            .px(px(layout::SPACE_MD))
            .py(px(layout::SPACE_SM))
            .rounded(px(layout::CONTROL_RADIUS))
            .bg(wash(0.04))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .child(SharedString::from(format!(
                        "Saved as the filter \"{}\": {}.",
                        f.name,
                        filter_sentence(&f, lookup.as_ref())
                    ))),
            )
            .child(caption(theme, feed_line))
    }

    pub(super) fn render_prefs_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let d = self.ui.prefs.as_ref()?;
        let theme = Theme::of(cx).clone();
        let (title, group, exclude, require) = (
            d.title.clone(),
            d.group.clone(),
            d.exclude.clone(),
            d.require.clone(),
        );
        let (new_episodes, resolution, others) = (d.new_episodes, d.resolution, d.others.clone());
        let picks = new_episodes != NewEpisodes::Never;
        let modes: Vec<(NewEpisodes, &'static str)> =
            NewEpisodes::ALL.iter().map(|n| (*n, n.label())).collect();
        let mode_picker = self.segmented(
            &theme,
            "tp-mode",
            &modes,
            new_episodes,
            |this, v, cx| {
                if let Some(d) = this.ui.prefs.as_mut() {
                    d.new_episodes = v;
                }
                cx.notify();
            },
            cx,
        );
        let res_picker = self.segmented(
            &theme,
            "tp-res",
            &RESOLUTIONS,
            resolution,
            |this, v, cx| {
                if let Some(d) = this.ui.prefs.as_mut() {
                    d.resolution = v;
                }
                cx.notify();
            },
            cx,
        );
        let preview = self.prefs_preview(&theme, cx);
        let release =
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(layout::SPACE_MD))
                        .child(input_field(&theme, "Release group", &group).flex_1().child(
                            caption(&theme, "For example SubsPlease. Empty = any group."),
                        ))
                        .child(labeled(&theme, "Resolution", res_picker)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(layout::SPACE_MD))
                        .child(input_field(&theme, "Words to leave out", &exclude).flex_1())
                        .child(input_field(&theme, "Words that must appear", &require).flex_1()),
                )
                .child(caption(
                    &theme,
                    "Separate words with commas; they are looked for in the torrent name.",
                ));
        let card = dialog_card(&theme)
            .w(px(600.0))
            .id("tor-prefs")
            .child(dialog_title(&theme, "Torrent preferences"))
            .child(caption(&theme, title))
            .child(
                labeled(&theme, "Download new episodes", mode_picker)
                    .child(caption(&theme, new_episodes_caption(new_episodes))),
            )
            .when(picks, |el| el.child(release))
            .child(preview)
            .when(!others.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(layout::SPACE_SM))
                        .child(
                            caption(
                                &theme,
                                format!(
                                    "Other filters also decide for this anime: {}.",
                                    others.join(", ")
                                ),
                            )
                            .flex_1(),
                        )
                        .child(
                            btn_ghost(&theme, "Edit filters")
                                .id("tor-prefs-filters")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ui.prefs = None;
                                    cx.emit(PageEvent::OpenTorrentSettings(
                                        crate::pages::settings::TorrentTab::Filters,
                                    ));
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(layout::SPACE_SM))
                    .child(btn_ghost(&theme, "Cancel").id("tor-prefs-cancel").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.ui.prefs = None;
                            cx.notify();
                        }),
                    ))
                    .child(
                        btn_primary(&theme, "Save")
                            .id("tor-prefs-save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_torrent_prefs(cx))),
                    ),
            );
        Some(modal(
            "tor-prefs-modal",
            window.viewport_size(),
            div().child(card),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolutions_read_by_height() {
        assert_eq!(resolution_choice("1080p"), "1080p");
        assert_eq!(resolution_choice("1920x1080"), "1080p");
        assert_eq!(resolution_choice("3840x2160"), "2160p");
        assert_eq!(resolution_choice(""), "");
        assert_eq!(resolution_choice("576p"), "");
    }
}
