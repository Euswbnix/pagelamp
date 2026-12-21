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

/// Whether a table with these cells (and no other such table in one of them) has rows that say
/// something together. Others lay out the page: those of one row or column, and those of two
/// columns with several lines in a cell ("Important dates" beside a list of them), where each line
/// is a statement. (A row whose border is moved gives such a form no third column: `widths` are
/// the numbers of cells in each row, with those that a cell above covers.)
pub(crate) fn has_rows_to_read(cells: impl IntoIterator<Item = Place>, widths: &[usize]) -> bool {
    let (mut rows, mut columns) = (HashSet::new(), HashSet::new());
    let mut has_lines = false;
    for cell in cells {
        rows.insert(cell.row);
        columns.insert(cell.column);
        has_lines |= cell.has_lines;
    }
    let wide = widths.iter().filter(|width| **width > 2).count();
    let is_wide = columns.len() > 2 && wide * 2 > widths.len();
    rows.len() > 1 && (is_wide || columns.len() > 1 && !has_lines)
}
