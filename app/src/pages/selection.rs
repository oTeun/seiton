//! Multi-selection in the Anime List (MEDIA-06/07): Ctrl+click toggles, Shift+click selects a
//! range from the anchor in the displayed order, Ctrl+A selects everything shown, and the
//! selection can be inverted. Pure, so the rules are unit-tested.

use seiton_core::AnimeId;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
