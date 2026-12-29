//! Pages and browser-style navigation history (NAV-03).

use seiton_core::AnimeId;
pub use seiton_core::ListGroup;

/// LIST-01: what the Anime List shows, every entry or one status group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListTab {
    All,
    Group(ListGroup),
}

impl ListTab {
    /// The tabs in sidebar and header order: All, then the status groups.
    pub const ALL: [ListTab; 6] = [
        ListTab::All,
        ListTab::Group(ListGroup::Watching),
        ListTab::Group(ListGroup::Completed),
        ListTab::Group(ListGroup::Paused),
        ListTab::Group(ListGroup::Dropped),
        ListTab::Group(ListGroup::Planning),
    ];

    pub const fn name(self) -> &'static str {
        match self {
            ListTab::All => "All",
            ListTab::Group(g) => g.name(),
        }
    }

    /// The status group, `None` for All.
    pub const fn group(self) -> Option<ListGroup> {
        match self {
            ListTab::All => None,
            ListTab::Group(g) => Some(g),
        }
    }

    /// Position in [`Self::ALL`].
    pub const fn index(self) -> usize {
        match self {
            ListTab::All => 0,
            ListTab::Group(g) => 1 + g as usize,
        }
    }

    /// How many entries the tab shows, from the per-group counts.
    pub fn count(self, counts: &[usize; 5]) -> usize {
        match self {
            ListTab::All => counts.iter().sum(),
            ListTab::Group(g) => counts[g as usize],
        }
    }
}

impl From<ListGroup> for ListTab {
    fn from(g: ListGroup) -> Self {
        ListTab::Group(g)
    }
}

/// A navigable page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Home,
    /// NAV-12: what is playing and how it was recognized.
    NowPlaying,
    /// Built-in libmpv video player (#408).
    Player,
    AnimeList(ListTab),
    Schedule,
    /// A season, or an AniList search over all of them (SRCH, SEAS).
    Browse,
    History,
    Statistics,
    Library,
    /// TOR-05: torrent feeds, downloads and automatic downloads.
    Torrents,
    Settings,
    /// One anime: information, list entry and episodes (issue #2, MEDIA-12).
    Anime(AnimeId),
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::NowPlaying => "Now Playing",
            Page::Player => "Player",
            Page::AnimeList(tab) => tab.name(),
            Page::Schedule => "Schedule",
            Page::Browse => "Browse",
            Page::History => "History",
            Page::Statistics => "Statistics",
            Page::Library => "Library",
            Page::Torrents => "Torrents",
            Page::Settings => "Settings",
            Page::Anime(_) => "Anime",
        }
    }
}

/// Back/forward stacks around a current entry. Visiting a page that is already
/// in the back stack moves it to the end instead of duplicating it, and any
/// fresh navigation clears the forward stack.
#[derive(Debug, Clone)]
pub struct NavHistory<T> {
    current: T,
    back: Vec<T>,
    forward: Vec<T>,
}

impl<T: Copy + PartialEq> NavHistory<T> {
    pub fn new(start: T) -> Self {
        Self {
            current: start,
            back: Vec::new(),
            forward: Vec::new(),
        }
    }

    pub fn current(&self) -> T {
        self.current
    }

    pub fn can_go_back_matching(&self, allow: impl Fn(T) -> bool) -> bool {
        self.back.iter().any(|&p| allow(p))
    }

    pub fn can_go_forward_matching(&self, allow: impl Fn(T) -> bool) -> bool {
        self.forward.iter().any(|&p| allow(p))
    }

    /// Navigate to `page`. Returns false (and changes nothing) if it is already
    /// current.
    pub fn visit(&mut self, page: T) -> bool {
        if page == self.current {
            return false;
        }
        self.back.retain(|p| *p != page);
        self.back.push(self.current);
        self.current = page;
        self.forward.clear();
        true
    }

    /// Replace the current page without pushing the old one onto the back stack.
    pub fn replace_current(&mut self, page: T) {
        self.back.retain(|p| *p != page);
        self.current = page;
        self.forward.clear();
    }

    /// Remove every occurrence of `page` from both stacks.
    pub fn drop_from_stacks(&mut self, page: T) {
        self.back.retain(|&p| p != page);
        self.forward.retain(|&p| p != page);
    }

    pub fn go_back_matching(&mut self, allow: impl Fn(T) -> bool) -> bool {
        while let Some(prev) = self.back.pop() {
            if allow(prev) {
                if allow(self.current) {
                    self.forward.push(self.current);
                }
                self.current = prev;
                return true;
            }
        }
        false
    }

    pub fn go_forward_matching(&mut self, allow: impl Fn(T) -> bool) -> bool {
        while let Some(next) = self.forward.pop() {
            if allow(next) {
                if allow(self.current) {
                    self.back.push(self.current);
                }
                self.current = next;
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_tabs_put_all_first_and_count_every_group() {
        for (i, tab) in ListTab::ALL.into_iter().enumerate() {
            assert_eq!(tab.index(), i);
        }
        assert_eq!(ListTab::All.group(), None);
        assert_eq!(ListTab::from(ListGroup::Paused).name(), "Paused");
        let counts = [3, 10, 1, 0, 6];
        assert_eq!(ListTab::All.count(&counts), 20);
        assert_eq!(ListTab::Group(ListGroup::Completed).count(&counts), 10);
    }

    #[test]
    fn back_and_forward_walk_the_stack() {
        let mut nav = NavHistory::new(1);
        nav.visit(2);
        nav.visit(3);
        assert!(nav.go_back_matching(|_| true) && nav.current() == 2);
        assert!(nav.go_back_matching(|_| true) && nav.current() == 1);
        assert!(!nav.go_back_matching(|_| true));
        assert!(nav.go_forward_matching(|_| true) && nav.current() == 2);
        assert!(nav.can_go_forward_matching(|_| true));
    }

    #[test]
    fn fresh_visit_clears_forward() {
        let mut nav = NavHistory::new(1);
        nav.visit(2);
        nav.go_back_matching(|_| true);
        nav.visit(3);
        assert!(!nav.can_go_forward_matching(|_| true));
    }

    #[test]
    fn duplicates_move_to_end_and_same_page_is_ignored() {
        let mut nav = NavHistory::new(1);
        nav.visit(2);
        nav.visit(3);
        assert!(!nav.visit(3));
        nav.visit(1); // 1 was in the back stack: moved, not duplicated
        assert_eq!(nav.back, vec![2, 3]);
    }

    #[test]
    fn matching_back_and_forward_skip_empty_now_playing() {
        let mut nav = NavHistory::new(Page::Home);
        nav.visit(Page::NowPlaying);
        nav.visit(Page::Browse);
        let allow = |p: Page| p != Page::NowPlaying;
        assert!(nav.can_go_back_matching(allow));
        assert!(nav.go_back_matching(allow));
        assert_eq!(nav.current(), Page::Home);
        assert!(nav.can_go_forward_matching(allow));
        assert!(nav.go_forward_matching(allow));
        assert_eq!(nav.current(), Page::Browse);
        assert!(!nav.can_go_forward_matching(allow));

        // An empty NowPlaying goes back to the page before it and leaves nothing of itself.
        nav.visit(Page::NowPlaying);
        nav.drop_from_stacks(Page::NowPlaying);
        assert!(nav.go_back_matching(allow));
        assert_eq!(nav.current(), Page::Browse);
        assert_eq!(nav.back, vec![Page::Home]);
        assert!(!nav.can_go_forward_matching(|_| true));
    }
}
