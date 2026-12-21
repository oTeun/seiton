//! Multi-selection in a collection (MEDIA-06/07, #104): a plain click opens unless something
//! is selected (then it toggles), Ctrl+click toggles, Shift+click selects a range from the
//! anchor in the displayed order, Ctrl+A selects everything shown, and the selection can be
//! inverted. Pure, so the rules are unit-tested.

use std::collections::HashSet;

use seiton_core::AnimeId;

use crate::nav::Page;

/// What a click on an item did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// Nothing was selected and no modifier held: open the item.
    Open,
    /// The selection changed.
    Selected,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// Selected ids (O(1) membership for per-frame rendering and bulk selection).
    ids: HashSet<AnimeId>,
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
        self.ids.clear();
        self.ids.insert(id);
        self.anchor = Some(id);
    }

    /// A click on `id` with the Ctrl (`toggle`) and Shift (`range`) modifiers. `order` is the
    /// collection as displayed. A plain click opens the item while nothing is selected and
    /// toggles it otherwise; Shift+click without an anchor selects just the item (#104).
    pub fn click(&mut self, id: AnimeId, toggle: bool, range: bool, order: &[AnimeId]) -> Click {
        let anchor = self.anchor.filter(|a| order.contains(a));
        match (range, anchor) {
            (true, Some(anchor)) => {
                let (Some(a), Some(b)) = (
                    order.iter().position(|&x| x == anchor),
                    order.iter().position(|&x| x == id),
                ) else {
                    self.set_single(id);
                    return Click::Selected;
                };
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                if !toggle {
                    self.ids.clear();
                }
                self.ids.extend(order[lo..=hi].iter().copied());
                // The anchor stays put so further Shift+clicks re-span from it.
            }
            (true, None) if !toggle => self.set_single(id),
            _ if toggle || range || !self.ids.is_empty() => self.toggle(id),
            _ => return Click::Open,
        }
        Click::Selected
    }

    /// Add or remove `id` and make it the anchor; an emptied selection has no anchor.
    pub fn toggle(&mut self, id: AnimeId) {
        if !self.ids.remove(&id) {
            self.ids.insert(id);
        }
        self.anchor = (!self.ids.is_empty()).then_some(id);
    }

    /// Keyboard Shift+arrow: select the range from the anchor (or `from` without one) to `to`.
    pub fn extend(&mut self, from: AnimeId, to: AnimeId, order: &[AnimeId]) {
        if self.anchor.is_none_or(|a| !order.contains(&a)) {
            self.anchor = Some(from);
        }
        let anchor = self.anchor;
        self.click(to, false, true, order);
        self.anchor = anchor;
    }

    /// Keep only ids still in `order` (the filter or the page changed).
    pub fn retain(&mut self, order: &[AnimeId]) {
        if self.ids.is_empty() && self.anchor.is_none() {
            return;
        }
        let shown: HashSet<AnimeId> = order.iter().copied().collect();
        self.ids.retain(|id| shown.contains(id));
        if self.anchor.is_some_and(|a| !shown.contains(&a)) || self.ids.is_empty() {
            self.anchor = order.iter().copied().find(|id| self.ids.contains(id));
        }
    }

    /// A marquee drag (MOTION.md G5): `base` (the selection kept with Shift) plus `hits`,
    /// filtered to `order`. The first hit anchors later Shift+clicks.
    pub fn set_marquee(&mut self, base: &[AnimeId], hits: &[AnimeId], order: &[AnimeId]) {
        self.ids.clear();
        self.ids.reserve(base.len() + hits.len());
        self.ids.extend(base.iter().copied());
        self.ids.extend(hits.iter().copied());
        if !order.is_empty() && self.ids.len() > order.len() {
            let shown: HashSet<AnimeId> = order.iter().copied().collect();
            self.ids.retain(|id| shown.contains(id));
        }
        self.anchor = hits.first().or(base.first()).copied();
    }

    /// Ctrl+A: everything shown.
    pub fn select_all(&mut self, order: &[AnimeId]) {
        self.ids.clear();
        self.ids.reserve(order.len());
        self.ids.extend(order.iter().copied());
        self.anchor = order.first().copied();
    }

    /// Everything shown that is not selected (selected rows that are filtered out drop out).
    pub fn invert(&mut self, order: &[AnimeId]) {
        let prev = std::mem::take(&mut self.ids);
        self.ids = order
            .iter()
            .copied()
            .filter(|id| !prev.contains(id))
            .collect();
        self.anchor = order.iter().copied().find(|id| self.ids.contains(id));
    }

    /// The selected ids among `order`, in displayed order.
    pub fn in_order(&self, order: &[AnimeId]) -> Vec<AnimeId> {
        if self.ids.is_empty() {
            return Vec::new();
        }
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
    fn plain_clicks_open_until_something_is_selected() {
        let mut s = Selection::default();
        assert!(s.is_empty());
        assert_eq!(s.click(AnimeId(2), false, false, &ORDER), Click::Open);
        assert!(s.is_empty());
        // Ctrl+click starts a selection; from then on plain clicks toggle.
        assert_eq!(s.click(AnimeId(2), true, false, &ORDER), Click::Selected);
        assert_eq!(s.click(AnimeId(4), false, false, &ORDER), Click::Selected);
        assert_eq!(s.in_order(&ORDER), ids(&[2, 4]));
        s.click(AnimeId(2), false, false, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[4]));
        // Toggling the last one off empties the selection: the next plain click opens.
        s.click(AnimeId(4), false, false, &ORDER);
        assert!(s.is_empty());
        assert_eq!(s.click(AnimeId(5), false, false, &ORDER), Click::Open);
    }

    #[test]
    fn ctrl_clicks_toggle_and_anchor() {
        let mut s = Selection::default();
        s.click(AnimeId(2), true, false, &ORDER);
        s.click(AnimeId(4), true, false, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[2, 4]));
        s.click(AnimeId(2), true, false, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[4]));
        // The last Ctrl+click (2, even unselected) is the anchor: Shift+click spans from it.
        s.click(AnimeId(4), false, true, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[2, 3, 4]));
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn shift_ranges() {
        let mut s = Selection::default();
        // Shift+click without an anchor selects the item and makes it the anchor.
        assert_eq!(s.click(AnimeId(2), false, true, &ORDER), Click::Selected);
        assert_eq!(s.in_order(&ORDER), ids(&[2]));
        s.click(AnimeId(4), false, true, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[2, 3, 4]));
        // Re-span from the same anchor, upwards.
        s.click(AnimeId(1), false, true, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[1, 2]));
        // Ctrl+Shift adds the range to the selection.
        s.click(AnimeId(5), true, false, &ORDER);
        s.click(AnimeId(4), true, true, &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[1, 2, 4, 5]));
        // An anchor that was filtered out counts as none.
        let mut t = Selection::default();
        t.click(AnimeId(3), false, true, &ORDER);
        t.click(AnimeId(5), false, true, &ids(&[4, 5]));
        assert_eq!(t.in_order(&ORDER), ids(&[5]));
    }

    #[test]
    fn keyboard_extend_and_retain() {
        let mut s = Selection::default();
        s.extend(AnimeId(2), AnimeId(3), &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[2, 3]));
        s.extend(AnimeId(3), AnimeId(4), &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[2, 3, 4]));
        s.extend(AnimeId(4), AnimeId(1), &ORDER);
        assert_eq!(s.in_order(&ORDER), ids(&[1, 2]));
        s.retain(&ids(&[2, 5]));
        assert_eq!(s.in_order(&ORDER), ids(&[2]));
        s.retain(&ids(&[5]));
        assert!(s.is_empty());
    }

    #[test]
    fn all_invert_clear() {
        let mut s = Selection::default();
        s.select_all(&ORDER);
        assert_eq!(s.len(), 5);
        s.toggle(AnimeId(3));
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
            Page::AnimeList(ListGroup::Watching.into()),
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

    #[test]
    fn marquee_and_large_selection_preserve_display_order() {
        let order: Vec<AnimeId> = (1..=500).map(AnimeId).collect();
        let mut s = Selection::default();
        s.set_marquee(&ids(&[400, 10]), &ids(&[250, 10, 3]), &order);
        assert_eq!(s.in_order(&order), ids(&[3, 10, 250, 400]));
        s.select_all(&order);
        assert_eq!(s.len(), 500);
        assert_eq!(s.in_order(&order), order);
        s.invert(&order);
        assert!(s.is_empty());
        assert!(s.in_order(&order).is_empty());
    }
}
