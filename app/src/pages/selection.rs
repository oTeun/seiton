//! Multi-selection in the Anime List (MEDIA-06/07): Ctrl+click toggles, Shift+click selects a
//! range from the anchor in the displayed order, Ctrl+A selects everything shown, and the
//! selection can be inverted. Pure, so the rules are unit-tested.

use seiton_core::AnimeId;

use crate::nav::Page;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// Selected ids in selection order (no duplicates).
    ids: Vec<AnimeId>,
    /// Where Shift+click ranges start.
    anchor: Option<AnimeId>,
}

impl Selection {
    pub fn clear(&mut self) {
        self.ids.clear();
        self.anchor = None;
    }

    pub fn contains(&self, id: AnimeId) -> bool {
        self.ids.contains(&id)
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Only `id`.
    pub fn set_single(&mut self, id: AnimeId) {
        self.ids = vec![id];
        self.anchor = Some(id);
    }

    /// A click on `id` with the Ctrl (`toggle`) and Shift (`range`) modifiers. `order` is the
    /// list as displayed.
    pub fn click(&mut self, id: AnimeId, toggle: bool, range: bool, order: &[AnimeId]) {
        let anchor = self.anchor.filter(|a| order.contains(a));
        match (range, anchor) {
            (true, Some(anchor)) => {
                let (Some(a), Some(b)) = (
                    order.iter().position(|&x| x == anchor),
                    order.iter().position(|&x| x == id),
                ) else {
                    self.set_single(id);
                    return;
                };
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                if !toggle {
                    self.ids.clear();
                }
                for &x in &order[lo..=hi] {
                    if !self.ids.contains(&x) {
                        self.ids.push(x);
                    }
                }
                // The anchor stays put so further Shift+clicks re-span from it.
            }
            _ if toggle => {
                if let Some(i) = self.ids.iter().position(|&x| x == id) {
                    self.ids.remove(i);
                } else {
                    self.ids.push(id);
                }
                self.anchor = Some(id);
            }
            _ => self.set_single(id),
        }
    }

    /// Ctrl+A: everything shown.
    pub fn select_all(&mut self, order: &[AnimeId]) {
        self.ids = order.to_vec();
        self.anchor = order.first().copied();
    }

    /// Everything shown that is not selected (selected rows that are filtered out drop out).
    pub fn invert(&mut self, order: &[AnimeId]) {
        self.ids = order
            .iter()
            .copied()
            .filter(|id| !self.ids.contains(id))
            .collect();
        self.anchor = self.ids.first().copied();
    }

    /// The selected ids among `order`, in displayed order.
    pub fn in_order(&self, order: &[AnimeId]) -> Vec<AnimeId> {
        order
            .iter()
            .copied()
            .filter(|id| self.ids.contains(id))
            .collect()
    }
}

/// The anime the shell's keyboard actions (Ctrl+0..9, Ctrl+=/-, Ctrl+N, Enter, Delete, Ctrl+C)
/// act on: `selected`, but only while the page shown has it (#98), so an entry selected on the
/// list does not follow to e.g. Torrents. `listed` tells whether the page's anime (the list rows
/// shown, the search results, the season) include an id. The anime page acts on its own anime,
/// whichever page it was opened from.
pub fn page_selection(
    page: Page,
    selected: Option<AnimeId>,
    listed: impl FnOnce(AnimeId) -> bool,
) -> Option<AnimeId> {
    let lists_anime = match page {
        Page::Anime(own) => return Some(own),
        Page::AnimeList(_) | Page::Search | Page::Seasons => true,
        Page::Home
        | Page::NowPlaying
        | Page::Schedule
        | Page::History
        | Page::Statistics
        | Page::Library
        | Page::Torrents
        | Page::Settings => false,
    };
    selected.filter(|&id| lists_anime && listed(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::ListGroup;

    fn ids(v: &[u32]) -> Vec<AnimeId> {
        v.iter().map(|&x| AnimeId(x)).collect()
    }

    const ORDER: [AnimeId; 5] = [AnimeId(1), AnimeId(2), AnimeId(3), AnimeId(4), AnimeId(5)];

    #[test]
    fn plain_and_ctrl_clicks() {
        let mut s = Selection::default();
        assert!(s.is_empty());
        s.click(AnimeId(2), false, false, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[2]));
        s.click(AnimeId(4), true, false, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[2, 4]));
        s.click(AnimeId(2), true, false, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[4]));
        s.click(AnimeId(5), false, false, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[5]));
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn shift_ranges() {
        let mut s = Selection::default();
        s.click(AnimeId(2), false, false, &ORDER);
        s.click(AnimeId(4), false, true, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[2, 3, 4]));
        // Re-span from the same anchor, upwards.
        s.click(AnimeId(1), false, true, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[1, 2]));
        // Ctrl+Shift adds the range to the selection.
        s.click(AnimeId(5), true, false, &ORDER);
        s.click(AnimeId(4), true, true, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[1, 2, 4, 5]));
        // Shift without an anchor (or one filtered out) selects just the row.
        let mut t = Selection::default();
        t.click(AnimeId(3), false, true, &ORDER);
        assert_eq!(t.in_order(&ORDER), ids(&[3]));
        t.click(AnimeId(5), false, true, &ids(&[4, 5]));
        assert_eq!(t.in_order(&ORDER), ids(&[5]));
    }

    #[test]
    fn all_invert_clear() {
        let mut s = Selection::default();
        s.select_all(&ORDER);
        assert_eq!(s.len(), 5);
        s.click(AnimeId(3), true, false, &ORDER);
        s.invert(&ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[3]));
        // Invert against a filtered view drops hidden selections.
        s.set_single(AnimeId(1));
        s.invert(&ids(&[2, 3]));
        assert_eq!(s.in_order(&ORDER), ids(&[2, 3]));
        assert!(s.contains(AnimeId(2)));
        s.clear();
        assert!(s.is_empty());
    }

    #[test]
    fn selection_only_on_its_page() {
        let sel = Some(AnimeId(7));
        let listed = |id: AnimeId| id == AnimeId(7);
        let unlisted = |_: AnimeId| false;
        // Pages that show the entry act on it; the same pages without it do not.
        for page in [
            Page::AnimeList(ListGroup::Watching),
            Page::Search,
            Page::Seasons,
        ] {
            assert_eq!(page_selection(page, sel, listed), sel, "{page:?}");
            assert_eq!(page_selection(page, sel, unlisted), None, "{page:?}");
        }
        // The anime page acts on its own anime, selected or not.
        assert_eq!(page_selection(Page::Anime(AnimeId(7)), sel, unlisted), sel);
        assert_eq!(
            page_selection(Page::Anime(AnimeId(8)), sel, listed),
            Some(AnimeId(8))
        );
        assert_eq!(
            page_selection(Page::Anime(AnimeId(8)), None, unlisted),
            Some(AnimeId(8))
        );
        // #98: a stale list selection is ignored elsewhere.
        for page in [
            Page::Home,
            Page::NowPlaying,
            Page::Schedule,
            Page::History,
            Page::Statistics,
            Page::Library,
            Page::Torrents,
            Page::Settings,
        ] {
            assert_eq!(page_selection(page, sel, listed), None, "{page:?}");
        }
        assert_eq!(page_selection(Page::Search, None, listed), None);
    }
}
