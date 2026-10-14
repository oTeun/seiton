//! Keyboard selection movement in a list or table (arrow keys, Home/End, PageUp/PageDown).
//!
//! Used by the torrent feed table (#7). The UI maps keys to a [`SelectionMove`] and turns the
//! visible rows into a slice; this module only does the index math.

/// One step of keyboard navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionMove {
    /// Up arrow.
    Prev,
    /// Down arrow.
    Next,
    /// PageUp: one page of rows up.
    PageUp,
    /// PageDown: one page of rows down.
    PageDown,
    /// Home.
    First,
    /// End.
    Last,
}

/// The index selected after `mv`, among `len` rows with `current` selected.
///
/// Movement stops at the ends (no wrap-around), like a Windows list view. With nothing
/// selected (or a selection that is no longer visible), End picks the last row and every
/// other move picks the first. `page` is the number of rows one PageUp/PageDown moves; zero
/// counts as one. Returns `None` only when there are no rows.
pub fn move_selection(
    current: Option<usize>,
    len: usize,
    mv: SelectionMove,
    page: usize,
) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let page = page.max(1);
    let Some(cur) = current else {
        return Some(match mv {
            SelectionMove::Last => last,
            _ => 0,
        });
    };
    let cur = cur.min(last);
    Some(match mv {
        SelectionMove::Prev => cur.saturating_sub(1),
        SelectionMove::Next => (cur + 1).min(last),
        SelectionMove::PageUp => cur.saturating_sub(page),
        SelectionMove::PageDown => cur.saturating_add(page).min(last),
        SelectionMove::First => 0,
        SelectionMove::Last => last,
    })
}

#[cfg(test)]
mod tests {
    use super::SelectionMove::*;
    use super::*;

    #[test]
    fn empty_list_has_no_selection() {
        for mv in [Prev, Next, PageUp, PageDown, First, Last] {
            assert_eq!(move_selection(None, 0, mv, 10), None);
            assert_eq!(move_selection(Some(3), 0, mv, 10), None);
        }
    }

    #[test]
    fn nothing_selected_starts_at_an_end() {
        assert_eq!(move_selection(None, 5, Next, 10), Some(0));
        assert_eq!(move_selection(None, 5, Prev, 10), Some(0));
        assert_eq!(move_selection(None, 5, PageDown, 10), Some(0));
        assert_eq!(move_selection(None, 5, PageUp, 10), Some(0));
        assert_eq!(move_selection(None, 5, First, 10), Some(0));
        assert_eq!(move_selection(None, 5, Last, 10), Some(4));
    }

    #[test]
    fn arrows_step_one_and_stop_at_the_ends() {
        assert_eq!(move_selection(Some(2), 5, Next, 10), Some(3));
        assert_eq!(move_selection(Some(2), 5, Prev, 10), Some(1));
        assert_eq!(move_selection(Some(4), 5, Next, 10), Some(4));
        assert_eq!(move_selection(Some(0), 5, Prev, 10), Some(0));
    }

    #[test]
    fn home_and_end() {
        assert_eq!(move_selection(Some(2), 5, First, 10), Some(0));
        assert_eq!(move_selection(Some(2), 5, Last, 10), Some(4));
    }

    #[test]
    fn pages_move_by_page_size_and_clamp() {
        assert_eq!(move_selection(Some(2), 30, PageDown, 10), Some(12));
        assert_eq!(move_selection(Some(25), 30, PageDown, 10), Some(29));
        assert_eq!(move_selection(Some(12), 30, PageUp, 10), Some(2));
        assert_eq!(move_selection(Some(5), 30, PageUp, 10), Some(0));
        // A zero page still moves.
        assert_eq!(move_selection(Some(5), 30, PageDown, 0), Some(6));
        assert_eq!(move_selection(Some(5), 30, PageUp, 0), Some(4));
        assert_eq!(move_selection(Some(5), 30, PageDown, usize::MAX), Some(29));
    }

    #[test]
    fn stale_index_is_clamped_first() {
        assert_eq!(move_selection(Some(9), 3, Prev, 10), Some(1));
        assert_eq!(move_selection(Some(9), 3, Next, 10), Some(2));
    }

    #[test]
    fn single_row() {
        for mv in [Prev, Next, PageUp, PageDown, First, Last] {
            assert_eq!(move_selection(Some(0), 1, mv, 10), Some(0));
        }
    }
}
