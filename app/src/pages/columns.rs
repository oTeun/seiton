//! Anime List table columns (LIST-02): order, visibility and widths as persisted in
//! `session.json` (`list.columns`, in display order), plus the pure layout math behind header
//! drag-reorder, "Move left/right", edge resize and "Reset to defaults".

use seiton_store::settings::ColumnState;

use super::list::SortKey;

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
}

impl Column {
    /// Default order (Taiga Qt: Title, Progress, Duration, Rewatches, Score, Average, Type,
    /// Season, Started, Completed, Last updated, Notes).
    pub const ALL: [Column; 11] = [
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
            Column::Average => "Average",
            Column::Type => "Type",
            Column::Season => "Season",
            Column::Started => "Started",
            Column::Completed => "Completed",
            Column::Updated => "Last updated",
            Column::Notes => "Notes",
        }
    }

    pub fn default_width(self) -> f32 {
        match self {
            Column::Progress => 170.0,
            Column::Score | Column::Average => 60.0,
            Column::Duration | Column::Rewatches => 74.0,
            Column::Type => 64.0,
            Column::Season | Column::Started | Column::Completed => 110.0,
            Column::Updated => 96.0,
            Column::Notes => 180.0,
        }
    }

    /// Narrowest a drag can make the column.
    pub fn min_width(self) -> f32 {
        match self {
            Column::Progress => 110.0,
            Column::Notes => 60.0,
            _ => 40.0,
        }
    }

    pub fn sort_key(self) -> SortKey {
        match self {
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
        }
    }

    pub fn default_visible(self) -> bool {
        !matches!(
            self,
            Column::Duration
                | Column::Rewatches
                | Column::Average
                | Column::Started
                | Column::Completed
                | Column::Notes
        )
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

/// Every column in display order: saved columns first in their saved order (unknown ids and
/// duplicates are dropped), then the ones missing from the session in default order with
/// default visibility. A saved width of 0 means the default width.
pub fn resolve(saved: &[ColumnState]) -> Vec<ColumnLayout> {
    let mut out: Vec<ColumnLayout> = Vec::with_capacity(Column::ALL.len());
    for s in saved {
        let Some(column) = Column::from_id(&s.id) else {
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
    for column in Column::ALL {
        if !out.iter().any(|l| l.column == column) {
            out.push(ColumnLayout {
                column,
                visible: column.default_visible(),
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
        let l = resolve(&[]);
        assert_eq!(order(&l), Column::ALL);
        assert_eq!(
            shown(&l),
            [
                Column::Progress,
                Column::Score,
                Column::Type,
                Column::Season,
                Column::Updated
            ]
        );
        assert_eq!(l[0].width, 170.0);
        // Round trip stores zeros for default widths.
        let s = to_state(&l);
        assert!(s.iter().all(|c| c.width == 0));
        assert_eq!(resolve(&s), l);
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
        let l = resolve(&saved);
        assert_eq!(
            &order(&l)[..3],
            [Column::Updated, Column::Average, Column::Score]
        );
        assert_eq!(l.len(), Column::ALL.len());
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
        let mut l = resolve(&[]);
        assert!(set_width(&mut l, Column::Score, 90.4));
        assert_eq!(l[3].width, 90.0);
        assert!(!set_width(&mut l, Column::Score, 90.0));
        assert!(set_width(&mut l, Column::Progress, 1.0));
        assert_eq!(l[0].width, 110.0);
        assert!(set_width(&mut l, Column::Progress, 5000.0));
        assert_eq!(l[0].width, MAX_WIDTH);
        let s = to_state(&l);
        assert_eq!(s[3].width, 90);
        assert_eq!(s[0].width, 800);
        assert_eq!(resolve(&s), l);
    }

    #[test]
    fn reorder() {
        let mut l = resolve(&[]);
        // Drag Updated onto Progress: goes first.
        assert!(move_to(&mut l, Column::Updated, Column::Progress));
        assert_eq!(
            shown(&l),
            [
                Column::Updated,
                Column::Progress,
                Column::Score,
                Column::Type,
                Column::Season
            ]
        );
        // Drag Updated onto Score (to the right): lands after Score.
        assert!(move_to(&mut l, Column::Updated, Column::Score));
        assert_eq!(
            shown(&l),
            [
                Column::Progress,
                Column::Score,
                Column::Updated,
                Column::Type,
                Column::Season
            ]
        );
        assert!(!move_to(&mut l, Column::Type, Column::Type));
    }

    #[test]
    fn move_left_right_skips_hidden() {
        let mut l = resolve(&[]);
        // Score's hidden neighbours (Duration, Rewatches) are skipped.
        assert!(move_by(&mut l, Column::Score, -1));
        assert_eq!(&shown(&l)[..2], [Column::Score, Column::Progress]);
        assert!(!move_by(&mut l, Column::Score, -1));
        assert!(!can_move(&l, Column::Score, -1));
        assert!(can_move(&l, Column::Score, 1));
        assert!(move_by(&mut l, Column::Season, 1));
        assert_eq!(shown(&l).last(), Some(&Column::Season));
        assert!(!move_by(&mut l, Column::Season, 1));
        assert!(!move_by(&mut l, Column::Notes, 1)); // hidden
        assert!(!move_by(&mut l, Column::Type, 0));
    }

    #[test]
    fn toggle() {
        let mut l = resolve(&[]);
        toggle_visible(&mut l, Column::Notes);
        assert_eq!(shown(&l).last(), Some(&Column::Notes));
        toggle_visible(&mut l, Column::Notes);
        assert!(!shown(&l).contains(&Column::Notes));
    }
}
