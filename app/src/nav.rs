//! Pages and browser-style navigation history (NAV-03).

/// The per-status children of "Anime List".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListStatus {
    Watching,
    Completed,
    Paused,
    Dropped,
    Planning,
}

impl ListStatus {
    pub const ALL: [ListStatus; 5] = [
        ListStatus::Watching,
        ListStatus::Completed,
        ListStatus::Paused,
        ListStatus::Dropped,
        ListStatus::Planning,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ListStatus::Watching => "Watching",
            ListStatus::Completed => "Completed",
            ListStatus::Paused => "Paused",
            ListStatus::Dropped => "Dropped",
            ListStatus::Planning => "Planning",
        }
    }

    /// Position in [`Self::ALL`], used to index count arrays.
    pub fn index(self) -> usize {
        self as usize
    }
}

/// A navigable page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Home,
    AnimeList(ListStatus),
    Schedule,
    Search,
    History,
    Library,
    Settings,
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::AnimeList(status) => status.label(),
            Page::Schedule => "Schedule",
            Page::Search => "Search",
            Page::History => "History",
            Page::Library => "Library",
            Page::Settings => "Settings",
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

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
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

    pub fn go_back(&mut self) -> bool {
        let Some(prev) = self.back.pop() else {
            return false;
        };
        self.forward.push(self.current);
        self.current = prev;
        true
    }

    pub fn go_forward(&mut self) -> bool {
        let Some(next) = self.forward.pop() else {
            return false;
        };
        self.back.push(self.current);
        self.current = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_and_forward_walk_the_stack() {
        let mut nav = NavHistory::new(1);
        nav.visit(2);
        nav.visit(3);
        assert!(nav.go_back() && nav.current() == 2);
        assert!(nav.go_back() && nav.current() == 1);
        assert!(!nav.go_back());
        assert!(nav.go_forward() && nav.current() == 2);
        assert!(nav.can_go_forward());
    }

    #[test]
    fn fresh_visit_clears_forward() {
        let mut nav = NavHistory::new(1);
        nav.visit(2);
        nav.go_back();
        nav.visit(3);
        assert!(!nav.can_go_forward());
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
}
