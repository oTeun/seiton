//! Which shows are on the Schedule's My list (AIR-01). Automatic downloads follow the same
//! answer (#438), so the two can never disagree.

use crate::ListStatus;

/// The statuses the Schedule can show, with their names in its status filter.
pub const STATUSES: [(ListStatus, &str); 3] = [
    (ListStatus::Current, "Watching"),
    (ListStatus::Planning, "Planning"),
    (ListStatus::Repeating, "Rewatching"),
];

/// Whether a list entry is on the Schedule. `hidden` are the statuses switched off in its
/// filter; `adult_hidden`: it is an adult show and those are not shown.
pub fn on_schedule(status: ListStatus, hidden: &[ListStatus], adult_hidden: bool) -> bool {
    !adult_hidden && STATUSES.iter().any(|(s, _)| *s == status) && !hidden.contains(&status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_and_adult_shows() {
        assert!(on_schedule(ListStatus::Current, &[], false));
        assert!(on_schedule(
            ListStatus::Planning,
            &[ListStatus::Current],
            false
        ));
        assert!(!on_schedule(
            ListStatus::Planning,
            &[ListStatus::Planning],
            false
        ));
        assert!(!on_schedule(ListStatus::Current, &[], true));
        assert!(!on_schedule(ListStatus::Paused, &[], false));
        assert!(!on_schedule(ListStatus::Completed, &[], false));
    }
}
