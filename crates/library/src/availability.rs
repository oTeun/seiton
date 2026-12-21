//! List decorations from the library (LIST-11, LIST-12): progress bar segments for episodes
//! in the library and the aired estimate, and "next episode available".

use seiton_core::{ListEntry, ListStatus};

/// Fractions (0..=1) of the progress bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BarSegments {
    pub watched: f32,
    /// How far the anime has aired (drawn behind the watched part).
    pub aired: f32,
    /// Ranges of episodes after the watched ones that are in the library.
    pub available: Vec<(f32, f32)>,
}

/// Segments of a progress bar. With an unknown total the largest known number fills 80 %
/// of the bar (the list's convention for unknown totals).
pub fn bar_segments(
    progress: u32,
    total: Option<u32>,
    aired: u32,
    available: &[u32],
) -> BarSegments {
    let strictly_sorted = available.windows(2).all(|w| w[0] < w[1]);
    let max_avail = if strictly_sorted {
        available.last().copied().unwrap_or(0)
    } else {
        available.iter().copied().max().unwrap_or(0)
    };
    let scale = match total.filter(|&t| t > 0) {
        Some(t) => t as f32,
        None => {
            let m = progress.max(aired).max(max_avail);
            if m == 0 {
                return BarSegments::default();
            }
            m as f32 / 0.8
        }
    };
    let frac = |n: u32| (n as f32 / scale).clamp(0.0, 1.0);
    let mut available_ranges: Vec<(f32, f32)> = Vec::new();
    let mut push_range = |start: u32, end: u32| {
        let (a, b) = (frac(start - 1), frac(end));
        if b > a {
            available_ranges.push((a, b));
        }
    };
    if strictly_sorted {
        let first = available.partition_point(|&n| n <= progress);
        let mut cur: Option<(u32, u32)> = None;
        for &n in &available[first..] {
            match cur {
                Some((start, end)) if end + 1 == n => cur = Some((start, n)),
                Some((start, end)) => {
                    push_range(start, end);
                    cur = Some((n, n));
                }
                None => cur = Some((n, n)),
            }
        }
        if let Some((start, end)) = cur {
            push_range(start, end);
        }
    } else {
        let mut eps: Vec<u32> = available
            .iter()
            .copied()
            .filter(|&n| n > progress)
            .collect();
        eps.sort_unstable();
        eps.dedup();
        let mut cur: Option<(u32, u32)> = None;
        for n in eps {
            match cur {
                Some((start, end)) if end + 1 == n => cur = Some((start, n)),
                Some((start, end)) => {
                    push_range(start, end);
                    cur = Some((n, n));
                }
                None => cur = Some((n, n)),
            }
        }
        if let Some((start, end)) = cur {
            push_range(start, end);
        }
    }
    BarSegments {
        watched: frac(progress),
        aired: frac(aired),
        available: available_ranges,
    }
}

/// LIST-12: the entry's next episode (watched + 1) is in the library. Completed and dropped
/// entries never count. `available` is expected sorted (as returned by `LibraryIndex::episodes`).
pub fn next_available(entry: &ListEntry, total: Option<u32>, available: &[u32]) -> bool {
    if matches!(entry.status, ListStatus::Completed | ListStatus::Dropped) {
        return false;
    }
    let next = entry.progress + 1;
    if total.is_some_and(|t| t > 0 && next > t) {
        return false;
    }
    available.binary_search(&next).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::AnimeId;

    #[test]
    fn segments() {
        let s = bar_segments(2, Some(10), 5, &[1, 2, 3, 4, 7]);
        assert_eq!(s.watched, 0.2);
        assert_eq!(s.aired, 0.5);
        assert_eq!(s.available, [(0.2, 0.4), (0.6, 0.7)]);
        // Unknown total: the largest number fills 80 %.
        let u = bar_segments(4, None, 0, &[5]);
        assert!((u.available[0].1 - 0.8).abs() < 1e-6);
        assert_eq!(bar_segments(0, None, 0, &[]), BarSegments::default());
        // Numbers past the total are clamped.
        assert_eq!(bar_segments(0, Some(2), 0, &[3]).available, Vec::new());
    }

    #[test]
    fn next() {
        let mut e = ListEntry::new(AnimeId(1));
        e.status = ListStatus::Current;
        e.progress = 3;
        assert!(next_available(&e, Some(12), &[4]));
        assert!(!next_available(&e, Some(12), &[3, 5]));
        assert!(!next_available(&e, Some(3), &[4]));
        e.status = ListStatus::Completed;
        assert!(!next_available(&e, Some(12), &[4]));
    }

    #[test]
    fn bar_segments_matches_between_sorted_and_unsorted_inputs() {
        let sorted = [1, 2, 3, 4, 7, 8, 12];
        let unsorted = [12, 4, 7, 2, 8, 3, 1, 7];
        assert_eq!(
            bar_segments(2, Some(12), 5, &sorted),
            bar_segments(2, Some(12), 5, &unsorted)
        );
        assert_eq!(
            bar_segments(2, None, 0, &sorted),
            bar_segments(2, None, 0, &unsorted)
        );
    }
}
