//! Which context menu items apply (#303): pure checks, so a menu never offers an action that
//! cannot work in the current state, and never leaves a dangling separator behind.

use seiton_core::AiringStatus;

/// What the shared anime context menu (MEDIA-01) knows about one anime.
#[derive(Clone, Debug, Default)]
pub(crate) struct AnimeMenuFacts<'a> {
    pub in_list: bool,
    /// The list progress, 0 when not on the list.
    pub progress: u32,
    /// The episode count, `None` or 0 when unknown.
    pub total: Option<u32>,
    pub status: Option<AiringStatus>,
    /// Episodes in the library.
    pub available: &'a [u32],
    /// A folder is known (per-anime setting or library), checked without disk access.
    pub has_folder: bool,
    /// The menu is the Anime page's own More menu for this anime.
    pub on_anime_page: bool,
}

/// The items of the shared anime context menu that apply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AnimeMenuItems {
    pub details: bool,
    /// "Play": the next episode, shown only when it is in the library.
    pub play: Option<u32>,
    pub watched_next: bool,
    pub undo_last: bool,
    pub groups: bool,
    pub open_folder: bool,
    pub find_torrents: bool,
    pub remove: bool,
}

/// LIBR-04: watched + 1, wrapping to 1 once past the episode count (Taiga
/// `nextEpisodeNumber`, as `seiton_library::next_episode_number`).
fn next_episode(progress: u32, total: Option<u32>) -> u32 {
    match total {
        Some(t) if t > 0 && progress + 1 > t => 1,
        _ => progress + 1,
    }
}

impl AnimeMenuFacts<'_> {
    pub(crate) fn items(&self) -> AnimeMenuItems {
        let on_page = self.on_anime_page;
        let next = next_episode(self.progress, self.total);
        let not_released = self.status == Some(AiringStatus::NotYetReleased);
        let total = self.total.filter(|&t| t > 0);
        let all_downloaded = total.is_some_and(|t| (1..=t).all(|ep| self.available.contains(&ep)));
        AnimeMenuItems {
            details: !on_page,
            play: (!on_page && self.available.contains(&next)).then_some(next),
            watched_next: !on_page
                && self.in_list
                && total.is_none_or(|t| self.progress < t)
                && !not_released,
            undo_last: !on_page && self.in_list && self.progress > 0,
            groups: !on_page,
            open_folder: self.has_folder,
            find_torrents: !on_page && !all_downloaded && !not_released,
            remove: !on_page && self.in_list,
        }
    }
}

/// Join menu sections with separators, skipping empty sections, so a separator only sits
/// between two sections that both show something.
pub(crate) fn join_sections<T>(sections: Vec<Vec<T>>, separator: impl Fn() -> T) -> Vec<T> {
    let mut out = Vec::new();
    for section in sections.into_iter().filter(|s| !s.is_empty()) {
        if !out.is_empty() {
            out.push(separator());
        }
        out.extend(section);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(available: &[u32]) -> AnimeMenuFacts<'_> {
        AnimeMenuFacts {
            total: Some(12),
            status: Some(AiringStatus::Finished),
            available,
            ..Default::default()
        }
    }

    #[test]
    fn not_in_list_without_files() {
        let items = facts(&[]).items();
        assert_eq!(
            items,
            AnimeMenuItems {
                details: true,
                groups: true,
                find_torrents: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn planning_with_no_files_offers_no_playback() {
        let f = AnimeMenuFacts {
            in_list: true,
            ..facts(&[])
        };
        let items = f.items();
        assert_eq!(items.play, None);
        assert!(items.watched_next);
        assert!(!items.undo_last);
        assert!(!items.open_folder);
        assert!(items.find_torrents);
    }

    #[test]
    fn watching_plays_only_a_downloaded_next_episode() {
        let watching = |available| AnimeMenuFacts {
            in_list: true,
            progress: 3,
            has_folder: true,
            ..facts(available)
        };
        let items = watching(&[3, 4, 5]).items();
        assert_eq!(items.play, Some(4));
        assert!(items.undo_last);
        assert!(items.groups);
        assert!(items.open_folder);
        assert!(items.remove);
        assert_eq!(watching(&[1, 2, 3, 5]).items().play, None);
    }

    #[test]
    fn all_downloaded_hides_find_torrents() {
        let all: Vec<u32> = (1..=12).collect();
        assert!(!facts(&all).items().find_torrents);
        assert!(facts(&all[1..]).items().find_torrents);
        // An unknown episode count never counts as complete.
        let unknown = AnimeMenuFacts {
            total: None,
            ..facts(&all)
        };
        assert!(unknown.items().find_torrents);
    }

    #[test]
    fn completed_cannot_go_past_the_last_episode() {
        let f = AnimeMenuFacts {
            in_list: true,
            progress: 12,
            ..facts(&[1])
        };
        let items = f.items();
        assert!(!items.watched_next);
        assert!(items.undo_last);
        // Play wraps to episode 1 for a rewatch.
        assert_eq!(items.play, Some(1));
    }

    #[test]
    fn not_yet_released_offers_no_progress_or_torrents() {
        let f = AnimeMenuFacts {
            in_list: true,
            total: None,
            status: Some(AiringStatus::NotYetReleased),
            ..facts(&[])
        };
        let items = f.items();
        assert!(!items.watched_next);
        assert!(!items.find_torrents);
    }

    #[test]
    fn anime_page_hides_actions_already_on_the_page() {
        let f = AnimeMenuFacts {
            in_list: true,
            progress: 3,
            has_folder: true,
            on_anime_page: true,
            ..facts(&[3, 4, 5])
        };
        assert_eq!(
            f.items(),
            AnimeMenuItems {
                open_folder: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn sections_never_leave_dangling_separators() {
        let join = |s: Vec<Vec<&'static str>>| join_sections(s, || "-");
        assert_eq!(
            join(vec![vec!["a"], vec![], vec!["b", "c"]]),
            ["a", "-", "b", "c"]
        );
        assert_eq!(join(vec![vec![], vec!["a"], vec![]]), ["a"]);
        assert!(join(vec![vec![], vec![]]).is_empty());
    }
}
