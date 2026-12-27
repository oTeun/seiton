//! Table columns of the collection view (LIST-02, #111): order, visibility and widths as
//! persisted in `session.json` (`list.columns`, `browse.columns`, in display order), plus the
//! pure layout math behind header drag-reorder, "Move left/right", edge resize and "Reset to
//! defaults".

use seiton_core::query::SortKey;
use seiton_store::settings::ColumnState;

/// Optional table columns; Title is always shown first and takes the remaining width.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Column {
    Progress,
    Duration,
    Rewatches,
    Score,
    Average,
    Type,
    Season,
    Started,
    Completed,
    Updated,
    Notes,
    Episodes,
    Popularity,
    /// The list status and progress of an anime that may not be in the list.
    MyList,
}

/// The columns a collection offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColumnSet {
    /// The Anime List: the entry's own columns.
    List,
    /// Browse: what AniList knows, plus the list status.
    Remote,
}

impl ColumnSet {
    /// Every column of the set in default order (Taiga Qt for the list: Title, Progress,
    /// Duration, Rewatches, Score, Average, Type, Season, Started, Completed, Last updated,
    /// Notes).
    pub fn columns(self) -> &'static [Column] {
        match self {
            ColumnSet::List => &[
                Column::Progress,
                Column::Duration,
                Column::Rewatches,
                Column::Score,
                Column::Average,
                Column::Type,
                Column::Season,
                Column::Started,
                Column::Completed,
                Column::Updated,
                Column::Notes,
                Column::Episodes,
                Column::Popularity,
            ],
            ColumnSet::Remote => &[
                Column::Type,
                Column::Episodes,
                Column::Season,
                Column::Average,
                Column::Popularity,
                Column::Duration,
                Column::MyList,
            ],
        }
    }

    pub fn default_visible(self, column: Column) -> bool {
        match self {
            ColumnSet::List => matches!(column, Column::Progress | Column::Score | Column::Updated),
            // The line under the title has the format and season.
            ColumnSet::Remote => {
                !matches!(column, Column::Type | Column::Season | Column::Duration)
            }
        }
    }
}

impl Column {
    pub const ALL: [Column; 14] = [
        Column::Progress,
        Column::Duration,
        Column::Rewatches,
        Column::Score,
        Column::Average,
        Column::Type,
        Column::Season,
        Column::Started,
        Column::Completed,
        Column::Updated,
        Column::Notes,
        Column::Episodes,
        Column::Popularity,
        Column::MyList,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Column::Progress => "progress",
            Column::Duration => "duration",
            Column::Rewatches => "rewatches",
            Column::Score => "score",
            Column::Average => "average",
            Column::Type => "type",
            Column::Season => "season",
            Column::Started => "started",
            Column::Completed => "completed",
            Column::Updated => "updated",
            Column::Notes => "notes",
            Column::Episodes => "episodes",
            Column::Popularity => "popularity",
            Column::MyList => "my_list",
        }
    }

    pub fn from_id(id: &str) -> Option<Column> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Column::Progress => "Progress",
            Column::Duration => "Duration",
            Column::Rewatches => "Rewatches",
            Column::Score => "Score",
            Column::Average => "Avg score",
            Column::Type => "Format",
            Column::Season => "Season",
            Column::Started => "Started",
            Column::Completed => "Completed",
            Column::Updated => "Updated",
            Column::Notes => "Notes",
            Column::Episodes => "Episodes",
            Column::Popularity => "Popularity",
            Column::MyList => "My list",
        }
    }

    pub fn default_width(self) -> f32 {
        match self {
            Column::Progress => 220.0,
            Column::Score => 72.0,
            Column::Average => 60.0,
            Column::Duration | Column::Rewatches => 74.0,
            Column::Type => 64.0,
            Column::Season | Column::Started | Column::Completed => 110.0,
            Column::Updated => 110.0,
            Column::Notes => 180.0,
            Column::Episodes => 80.0,
            Column::Popularity => 90.0,
            Column::MyList => 150.0,
        }
    }

    /// Narrowest a drag can make the column.
    pub fn min_width(self) -> f32 {
        match self {
            // Room for the bar, label and +/- stepper without clipping (#348).
            Column::Progress => 150.0,
            Column::Notes => 60.0,
            _ => 40.0,
        }
    }

    /// The sort a header click picks; My list has none.
    pub fn sort_key(self) -> Option<SortKey> {
        Some(match self {
            Column::Progress => SortKey::Progress,
            Column::Duration => SortKey::Duration,
            Column::Rewatches => SortKey::Rewatches,
            Column::Score => SortKey::Score,
            Column::Average => SortKey::Average,
            Column::Type => SortKey::Type,
            Column::Season => SortKey::Season,
            Column::Started => SortKey::Started,
            Column::Completed => SortKey::Completed,
            Column::Updated => SortKey::Updated,
            Column::Notes => SortKey::Notes,
            Column::Episodes => SortKey::Episodes,
            Column::Popularity => SortKey::Popularity,
            Column::MyList => return None,
        })
    }
}

/// Widest a drag can make a column.
pub const MAX_WIDTH: f32 = 800.0;

/// One column's resolved state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnLayout {
    pub column: Column,
    pub visible: bool,
    pub width: f32,
}

/// `width` clamped to the column's range.
pub fn clamp_width(column: Column, width: f32) -> f32 {
    width.clamp(column.min_width(), MAX_WIDTH).round()
}

/// Every column of `set` in display order: saved columns first in their saved order
/// (unknown ids, other sets' columns and duplicates are dropped), then the ones missing from
/// the session in default order with default visibility. A saved width of 0 means the default
/// width.
pub fn resolve(set: ColumnSet, saved: &[ColumnState]) -> Vec<ColumnLayout> {
    let all = set.columns();
    let mut out: Vec<ColumnLayout> = Vec::with_capacity(all.len());
    for s in saved {
        let Some(column) = Column::from_id(&s.id).filter(|c| all.contains(c)) else {
            continue;
        };
        if out.iter().any(|l| l.column == column) {
            continue;
        }
        out.push(ColumnLayout {
            column,
            visible: s.visible,
            width: if s.width == 0 {
                column.default_width()
            } else {
                clamp_width(column, s.width as f32)
            },
        });
    }
    for &column in all {
        if !out.iter().any(|l| l.column == column) {
            out.push(ColumnLayout {
                column,
                visible: set.default_visible(column),
                width: column.default_width(),
            });
        }
    }
    out
}

/// The session form of a layout (all columns, in order; default widths stored as 0).
pub fn to_state(layout: &[ColumnLayout]) -> Vec<ColumnState> {
    layout
        .iter()
        .map(|l| ColumnState {
            id: l.column.id().into(),
            width: if (l.width - l.column.default_width()).abs() < 0.5 {
                0
            } else {
                l.width.round() as u32
            },
            visible: l.visible,
        })
        .collect()
}

/// Visible columns with their widths, in display order.
pub fn visible(layout: &[ColumnLayout]) -> Vec<(Column, f32)> {
    layout
        .iter()
        .filter(|l| l.visible)
        .map(|l| (l.column, l.width))
        .collect()
}

pub fn toggle_visible(layout: &mut [ColumnLayout], column: Column) {
    if let Some(l) = layout.iter_mut().find(|l| l.column == column) {
        l.visible = !l.visible;
    }
}

/// Set a width (clamped). Returns whether it changed.
pub fn set_width(layout: &mut [ColumnLayout], column: Column, width: f32) -> bool {
    let width = clamp_width(column, width);
    match layout.iter_mut().find(|l| l.column == column) {
        Some(l) if l.width != width => {
            l.width = width;
            true
        }
        _ => false,
    }
}

/// Drag-and-drop reorder: `column` takes `target`'s place (dropping on a column to the right
/// puts it after that column, to the left before it). Returns whether the order changed.
pub fn move_to(layout: &mut Vec<ColumnLayout>, column: Column, target: Column) -> bool {
    if column == target {
        return false;
    }
    let (Some(from), Some(to)) = (
        layout.iter().position(|l| l.column == column),
        layout.iter().position(|l| l.column == target),
    ) else {
        return false;
    };
    let item = layout.remove(from);
    layout.insert(to, item);
    true
}

/// "Move left" (`-1`) / "Move right" (`+1`): swap with the neighbouring *visible* column.
/// Returns whether the order changed.
pub fn move_by(layout: &mut Vec<ColumnLayout>, column: Column, delta: i32) -> bool {
    let visible: Vec<Column> = layout
        .iter()
        .filter(|l| l.visible)
        .map(|l| l.column)
        .collect();
    let Some(i) = visible.iter().position(|&c| c == column) else {
        return false;
    };
    let j = i as i64 + delta.signum() as i64;
    if delta == 0 || j < 0 || j as usize >= visible.len() {
        return false;
    }
    move_to(layout, column, visible[j as usize])
}

/// Whether "Move left"/"Move right" can apply.
pub fn can_move(layout: &[ColumnLayout], column: Column, delta: i32) -> bool {
    let mut copy = layout.to_vec();
    move_by(&mut copy, column, delta)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(id: &str, width: u32, visible: bool) -> ColumnState {
        ColumnState {
            id: id.into(),
            width,
            visible,
        }
    }

    fn order(layout: &[ColumnLayout]) -> Vec<Column> {
        layout.iter().map(|l| l.column).collect()
    }

    fn shown(layout: &[ColumnLayout]) -> Vec<Column> {
        visible(layout).into_iter().map(|(c, _)| c).collect()
    }

    #[test]
    fn defaults() {
        let l = resolve(ColumnSet::List, &[]);
        assert_eq!(order(&l), ColumnSet::List.columns());
        assert_eq!(
            shown(&l),
            [Column::Progress, Column::Score, Column::Updated]
        );
        assert_eq!(l[0].width, 220.0);
        // A table has no Sort button: every sort but relevance has a header, title its own.
        let sorts = |set: ColumnSet| set.columns().iter().filter_map(|c| c.sort_key()).count();
        assert_eq!(sorts(ColumnSet::List), SortKey::ALL.len() - 2);
        // Round trip stores zeros for default widths.
        let s = to_state(&l);
        assert!(s.iter().all(|c| c.width == 0));
        assert_eq!(resolve(ColumnSet::List, &s), l);
    }

    #[test]
    fn saved_order_widths_and_legacy_entries() {
        // Old sessions only listed toggled columns; unknown/duplicate ids are dropped.
        let saved = [
            state("updated", 150, true),
            state("bogus", 10, true),
            state("average", 0, true),
            state("updated", 99, false),
            state("score", 5, true),
        ];
        let l = resolve(ColumnSet::List, &saved);
        assert_eq!(
            &order(&l)[..3],
            [Column::Updated, Column::Average, Column::Score]
        );
        assert_eq!(l.len(), ColumnSet::List.columns().len());
        assert_eq!(l[0].width, 150.0);
        assert_eq!(l[1].width, Column::Average.default_width());
        assert_eq!(l[2].width, 40.0); // clamped to the minimum
        assert!(l[1].visible);
        // The rest follow in default order with default visibility.
        assert_eq!(l[3].column, Column::Progress);
        assert!(
            !l.iter()
                .find(|x| x.column == Column::Notes)
                .unwrap()
                .visible
        );
    }

    #[test]
    fn widths() {
        let mut l = resolve(ColumnSet::List, &[]);
        assert!(set_width(&mut l, Column::Score, 90.4));
        assert_eq!(l[3].width, 90.0);
        assert!(!set_width(&mut l, Column::Score, 90.0));
        assert!(set_width(&mut l, Column::Progress, 1.0));
        assert_eq!(l[0].width, Column::Progress.min_width());
        assert!(set_width(&mut l, Column::Progress, 5000.0));
        assert_eq!(l[0].width, MAX_WIDTH);
        let s = to_state(&l);
        assert_eq!(s[3].width, 90);
        assert_eq!(s[0].width, 800);
        assert_eq!(resolve(ColumnSet::List, &s), l);
    }

    #[test]
    fn reorder() {
        let mut l = resolve(ColumnSet::List, &[]);
        // Drag Updated onto Progress: goes first.
        assert!(move_to(&mut l, Column::Updated, Column::Progress));
        assert_eq!(
            shown(&l),
            [Column::Updated, Column::Progress, Column::Score]
        );
        // Drag Updated onto Score (to the right): lands after Score.
        assert!(move_to(&mut l, Column::Updated, Column::Score));
        assert_eq!(
            shown(&l),
            [Column::Progress, Column::Score, Column::Updated]
        );
        assert!(!move_to(&mut l, Column::Type, Column::Type));
    }

    #[test]
    fn move_left_right_skips_hidden() {
        let mut l = resolve(ColumnSet::List, &[]);
        // Score's hidden neighbours (Duration, Rewatches) are skipped.
        assert!(move_by(&mut l, Column::Score, -1));
        assert_eq!(&shown(&l)[..2], [Column::Score, Column::Progress]);
        assert!(!move_by(&mut l, Column::Score, -1));
        assert!(!can_move(&l, Column::Score, -1));
        assert!(can_move(&l, Column::Score, 1));
        assert!(move_by(&mut l, Column::Progress, 1));
        assert_eq!(shown(&l).last(), Some(&Column::Progress));
        assert!(!move_by(&mut l, Column::Progress, 1));
        assert!(!move_by(&mut l, Column::Notes, 1)); // hidden
        assert!(!move_by(&mut l, Column::Type, 0));
    }

    #[test]
    fn sets_keep_their_own_columns() {
        let l = resolve(
            ColumnSet::Remote,
            &[state("progress", 0, true), state("my_list", 90, true)],
        );
        assert_eq!(l[0].column, Column::MyList);
        assert!(!l.iter().any(|x| x.column == Column::Progress));
        assert_eq!(
            shown(&l),
            [
                Column::MyList,
                Column::Episodes,
                Column::Average,
                Column::Popularity
            ]
        );
        assert_eq!(Column::MyList.sort_key(), None);
        assert_eq!(Column::Episodes.sort_key(), Some(SortKey::Episodes));
        for c in Column::ALL {
            assert_eq!(Column::from_id(c.id()), Some(c));
        }
    }

    #[test]
    fn toggle() {
        let mut l = resolve(ColumnSet::List, &[]);
        toggle_visible(&mut l, Column::Notes);
        assert_eq!(shown(&l).last(), Some(&Column::Notes));
        toggle_visible(&mut l, Column::Notes);
        assert!(!shown(&l).contains(&Column::Notes));
    }
}
