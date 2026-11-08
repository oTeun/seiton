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

/// The scroll offset that shows a row in full after a keyboard move, or `None` when the row
/// is already fully visible.
///
/// `view` and `row` are `(top, bottom)` in the same vertical coordinates (window pixels, as
/// laid out with the current `offset`). The offset follows gpui: 0 is scrolled to the top
/// and `-max_offset` to the end, so scrolling down makes it more negative. A row above the
/// view is aligned to its top edge, a row below to its bottom edge. A row taller than the
/// view shows its top. The result stays within `-max_offset..=0`.
pub fn reveal_offset(
    view: (f32, f32),
    row: (f32, f32),
    offset: f32,
    max_offset: f32,
) -> Option<f32> {
    let (view_top, view_bottom) = view;
    let (row_top, row_bottom) = row;
    let delta = if row_top < view_top {
        view_top - row_top
    } else if row_bottom > view_bottom {
        view_bottom - row_bottom
    } else {
        return None;
    };
    Some((offset + delta).clamp(-max_offset.max(0.0), 0.0))
}

/// The selection summary of the Anime List's batch bar (NAV-06): "3 selected · 36 episodes ·
/// avg 7.5". `entries` are the listed ones among the `selected` (progress, internal 0-100
/// score); the average counts scored entries only and is left out when none is scored.
pub fn selection_summary(
    selected: usize,
    entries: &[(u32, u8)],
    format: crate::ScoreFormat,
) -> String {
    let mut out = format!("{selected} selected");
    if entries.is_empty() {
        return out;
    }
    let episodes: u64 = entries.iter().map(|(p, _)| u64::from(*p)).sum();
    out.push_str(&format!(
        " · {episodes} episode{}",
        if episodes == 1 { "" } else { "s" }
    ));
    let scores: Vec<u32> = entries
        .iter()
        .filter(|(_, s)| *s > 0)
        .map(|(_, s)| u32::from(*s))
        .collect();
    if !scores.is_empty() {
        let n = scores.len() as u32;
        let mean = (scores.iter().sum::<u32>() + n / 2) / n;
        out.push_str(&format!(" · avg {}", format.format(mean as u8)));
    }
    out
}

/// "A, B, C and 4 more": the first `shown` of `titles`, then how many are left out.
pub fn title_list(titles: &[String], shown: usize) -> String {
    let shown = shown.max(1);
    match titles.len() {
        0 => String::new(),
        n if n <= shown => match titles {
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
            [] => String::new(),
        },
        n => format!("{} and {} more", titles[..shown].join(", "), n - shown),
    }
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

    // A 400 px view at window y 100..500, scrolled 200 px into 1000 px of overflow.
    const VIEW: (f32, f32) = (100.0, 500.0);

    #[test]
    fn visible_row_does_not_scroll() {
        assert_eq!(reveal_offset(VIEW, (200.0, 240.0), -200.0, 1000.0), None);
        // Touching an edge still counts as visible.
        assert_eq!(reveal_offset(VIEW, (100.0, 140.0), -200.0, 1000.0), None);
        assert_eq!(reveal_offset(VIEW, (460.0, 500.0), -200.0, 1000.0), None);
    }

    #[test]
    fn row_above_aligns_to_the_top() {
        // 40 px above the view: scroll up (offset toward 0) by 40.
        assert_eq!(
            reveal_offset(VIEW, (60.0, 100.0), -200.0, 1000.0),
            Some(-160.0)
        );
        // Partly cut off at the top.
        assert_eq!(
            reveal_offset(VIEW, (90.0, 130.0), -200.0, 1000.0),
            Some(-190.0)
        );
    }

    #[test]
    fn row_below_aligns_to_the_bottom() {
        assert_eq!(
            reveal_offset(VIEW, (500.0, 540.0), -200.0, 1000.0),
            Some(-240.0)
        );
        assert_eq!(
            reveal_offset(VIEW, (480.0, 520.0), -200.0, 1000.0),
            Some(-220.0)
        );
    }

    #[test]
    fn offset_is_clamped_to_the_scroll_range() {
        assert_eq!(reveal_offset(VIEW, (60.0, 100.0), -10.0, 1000.0), Some(0.0));
        assert_eq!(
            reveal_offset(VIEW, (520.0, 560.0), -990.0, 1000.0),
            Some(-1000.0)
        );
    }

    #[test]
    fn row_taller_than_the_view_shows_its_top() {
        assert_eq!(
            reveal_offset(VIEW, (50.0, 600.0), -200.0, 1000.0),
            Some(-150.0)
        );
    }

    #[test]
    fn selection_summary_counts_listed_entries_and_scored_average() {
        use crate::ScoreFormat::*;
        assert_eq!(selection_summary(2, &[], Point10Decimal), "2 selected");
        assert_eq!(
            selection_summary(1, &[(1, 0)], Point10Decimal),
            "1 selected · 1 episode"
        );
        // Unscored entries count for episodes but not for the average: (80 + 70) / 2.
        assert_eq!(
            selection_summary(4, &[(12, 80), (24, 70), (0, 0)], Point10Decimal),
            "4 selected · 36 episodes · avg 7.5"
        );
        assert_eq!(
            selection_summary(2, &[(1, 80), (1, 71)], Point100),
            "2 selected · 2 episodes · avg 76"
        );
    }

    #[test]
    fn title_list_names_the_first_few() {
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(title_list(&[], 3), "");
        assert_eq!(title_list(&t(&["A"]), 3), "A");
        assert_eq!(title_list(&t(&["A", "B", "C"]), 3), "A, B and C");
        assert_eq!(
            title_list(&t(&["A", "B", "C", "D", "E"]), 3),
            "A, B, C and 2 more"
        );
    }
}
