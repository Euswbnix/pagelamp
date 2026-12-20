//! Which tables of a Word file or a web page say something together in each row.

use std::collections::HashSet;

/// Word's own limit. Files may claim any number, and every column costs a tab.
pub(crate) const MAX_COLUMNS: usize = 63;

/// A cell with visible text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) row: usize,
    pub(crate) column: usize,
    /// Several paragraphs, or lines in one.
    pub(crate) has_lines: bool,
}

/// Whether a table with these cells (and no other table in one of them) has rows that say
/// something together. Others lay out the page: those of one row or column, and those of two
/// columns with several lines in a cell ("Important dates" beside a list of them), where each line
/// is a statement.
pub(crate) fn has_rows_to_read(cells: impl IntoIterator<Item = Place>) -> bool {
    let (mut rows, mut columns) = (HashSet::new(), HashSet::new());
    let mut has_lines = false;
    for cell in cells {
        rows.insert(cell.row);
        columns.insert(cell.column);
        has_lines |= cell.has_lines;
    }
    rows.len() > 1 && (columns.len() > 2 || columns.len() == 2 && !has_lines)
}
