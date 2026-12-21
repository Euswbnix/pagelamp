//! The tables of a web page: a line for each row and a tab between its cells, as for Word files
//! (`docx.rs`), so that "3 | Sept 22 | Glass" stays together.
//!
//! `html2text` writes what is in a cell (links, lists, images), but not where the cell stands. So
//! [`mark`] puts that into the page first, as private-use characters at the start of each cell,
//! and [`join_rows`] makes the rows of the rendered text. Tables that only lay out the page
//! (`table::has_rows_to_read`) get no marks: they stay one cell a line.

use std::collections::HashSet;
use std::ops::Deref;
use std::rc::Rc;

use html2text::{Comment, Element, Handle, RcDom};
use html5ever::interface::{NodeOrText, TreeSink};

use crate::html::strip_markers;
use crate::table::{self, MAX_COLUMNS, Place};

/// Where a node of the page is kept.
type NodeId = *const <Handle as Deref>::Target;

/// The first cell with text of a row.
const ROW: char = '\u{E002}';
/// The border between two columns.
const BORDER: char = '\u{E003}';
/// The end of a table.
const END: char = '\u{E004}';

/// Mark the cells of the tables whose rows are to be read.
///
/// (Without recursion: a page whose end tags don't match may be nested as deep as it likes.)
pub(crate) fn mark(dom: &RcDom) {
    let with_rows = with_rows(dom);
    let mut nodes = vec![dom.document.clone()];
    while let Some(node) = nodes.pop() {
        // In a quotation, every line would begin with its sign.
        if is_element(&node, &["blockquote"]) {
            continue;
        }
        if is_element(&node, &["table"]) {
            let table = Table::of(&node, &with_rows);
            if !table.holds_a_table() {
                mark_table(dom, &table);
                continue;
            }
        }
        nodes.extend(node.children.borrow().iter().cloned());
    }
}

/// The tables that have rows to read, or hold one that does.
fn with_rows(dom: &RcDom) -> HashSet<NodeId> {
    let (mut tables, mut nodes) = (Vec::new(), vec![dom.document.clone()]);
    while let Some(node) = nodes.pop() {
        nodes.extend(node.children.borrow().iter().cloned());
        if is_element(&node, &["table"]) {
            tables.push(node);
        }
    }
    let mut found = HashSet::new();
    // (The inner ones stand after those around them.)
    for node in tables.iter().rev() {
        let table = Table::of(node, &found);
        if table.holds_a_table() || table.has_rows_to_read() {
            found.insert(Rc::as_ptr(node));
        }
    }
    found
}

#[derive(Default)]
struct Table {
    cells: Vec<Cell>,
    /// How many cells each row has, with those that one above covers.
    widths: Vec<usize>,
}

struct Cell {
    node: Handle,
    row: usize,
    column: usize,
    content: Content,
}

/// What a cell shows: how many lines, and whether some of them are in another table's rows.
#[derive(Debug, Default, PartialEq)]
struct Content {
    lines: usize,
    holds_a_table: bool,
}

fn mark_table(dom: &RcDom, table: &Table) {
    let Some(last) = table.cells.last().filter(|_| table.has_rows_to_read()) else {
        return;
    };
    let mut before: Option<&Cell> = None;
    for cell in table.filled() {
        let mut mark = String::new();
        let mut column = 0;
        match before.filter(|before| before.row == cell.row) {
            Some(before) => column = before.column,
            None => mark.push(ROW),
        }
        mark.extend(std::iter::repeat_n(BORDER, cell.column - column));
        put_first(dom, &cell.node, &mark);
        before = Some(cell);
    }
    dom.append(&last.node, NodeOrText::AppendText(END.to_string().into()));
}

fn put_first(dom: &RcDom, node: &Handle, text: &str) {
    let text = NodeOrText::AppendText(text.into());
    let first = node.children.borrow().first().cloned();
    match first {
        Some(first) => dom.append_before_sibling(&first, text),
        None => dom.append(node, text),
    }
}

impl Table {
    /// The table's cells in reading order, each with its place. A cell that covers several columns
    /// or rows stands in the first of them; the others stay empty.
    fn of(table: &Handle, with_rows: &HashSet<NodeId>) -> Self {
        let parts = children(table, &["thead", "tbody", "tfoot"]);
        let rows = parts.iter().flat_map(|part| children(part, &["tr"]));
        let mut found = Table::default();
        // In how many of the next rows each column is taken by a cell above.
        let mut taken: Vec<usize> = Vec::new();
        for (row, node) in rows.enumerate() {
            let mut column = 0;
            let mut width = taken.iter().filter(|rows| **rows > 0).count();
            let mut below = taken.iter().map(|rows| rows.saturating_sub(1)).collect();
            for node in children(&node, &["td", "th"]) {
                while taken.get(column).is_some_and(|rows| *rows > 0) {
                    column += 1;
                }
                let (columns, rows) = (span(&node, "colspan"), span(&node, "rowspan"));
                let end = (column + columns).min(MAX_COLUMNS);
                take(&mut below, column..end, rows - 1);
                width += 1;
                found.cells.push(Cell {
                    content: content(&node, with_rows),
                    node,
                    row,
                    column,
                });
                column = end.max(column);
            }
            taken = below;
            found.widths.push(width);
        }
        found
    }

    fn filled(&self) -> impl Iterator<Item = &Cell> {
        self.cells.iter().filter(|cell| cell.content.lines > 0)
    }

    fn holds_a_table(&self) -> bool {
        self.cells.iter().any(|cell| cell.content.holds_a_table)
    }

    fn has_rows_to_read(&self) -> bool {
        let places = self.filled().map(|cell| Place {
            row: cell.row,
            column: cell.column,
            has_lines: cell.content.lines > 1,
        });
        table::has_rows_to_read(places, &self.widths)
    }
}

fn take(taken: &mut Vec<usize>, columns: std::ops::Range<usize>, rows: usize) {
    if rows > 0 && taken.len() < columns.end {
        taken.resize(columns.end, 0);
    }
    for column in columns.filter(|_| rows > 0) {
        taken[column] = rows;
    }
}

/// How many columns or rows a cell covers.
fn span(cell: &Handle, name: &str) -> usize {
    let said = attribute(cell, name).and_then(|value| value.trim().parse().ok());
    said.unwrap_or(1).max(1)
}

fn content(cell: &Handle, with_rows: &HashSet<NodeId>) -> Content {
    enum Step {
        Into(Handle),
        Break,
    }
    let mut content = Content::default();
    let mut in_line = false;
    let mut steps = vec![Step::Into(cell.clone())];
    while let Some(step) = steps.pop() {
        let Step::Into(node) = step else {
            in_line = false;
            continue;
        };
        let shows = match element_name(&node) {
            Some("script" | "style" | "template" | "head" | "title") => false,
            Some("br") => {
                in_line = false;
                false
            }
            Some("img") => attribute(&node, "alt").is_some_and(|alt| !alt.trim().is_empty()),
            Some(name) => {
                content.holds_a_table |= with_rows.contains(&Rc::as_ptr(&node));
                if BLOCKS.contains(&name) {
                    in_line = false;
                    steps.push(Step::Break);
                }
                let children = node.children.borrow();
                steps.extend(children.iter().rev().cloned().map(Step::Into));
                false
            }
            None => is_visible_text(&node),
        };
        if shows && !in_line {
            content.lines += 1;
            in_line = true;
        }
    }
    content
}

/// Elements whose content stands on lines of its own.
const BLOCKS: [&str; 30] = [
    "caption", "table", "td", "th", "address", "article", "aside", "center", "dd", "details",
    "div", "dl", "dt", "fieldset", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6",
    "header", "li", "ol", "p", "pre", "section", "ul",
];

fn children(node: &Handle, names: &[&str]) -> Vec<Handle> {
    let children = node.children.borrow();
    let wanted = children.iter().filter(|child| is_element(child, names));
    wanted.cloned().collect()
}

fn is_element(node: &Handle, names: &[&str]) -> bool {
    element_name(node).is_some_and(|name| names.contains(&name))
}

fn element_name(node: &Handle) -> Option<&str> {
    match &node.data {
        Element { name, .. } => Some(&name.local),
        _ => None,
    }
}

fn attribute(node: &Handle, name: &str) -> Option<String> {
    let Element { attrs, .. } = &node.data else {
        return None;
    };
    let attrs = attrs.borrow();
    let found = attrs.iter().find(|attr| &*attr.name.local == name);
    found.map(|attr| attr.value.to_string())
}

/// Whether a node that is no element is text one can see. (The library doesn't give the text
/// itself.)
fn is_visible_text(node: &Handle) -> bool {
    let mut html = Vec::new();
    !matches!(node.data, Comment { .. })
        && node.serialize(&mut html).is_ok()
        && !String::from_utf8_lossy(&html)
            .replace("&nbsp;", " ")
            .trim()
            .is_empty()
}

/// The rendered page, with each marked table as lines between two blank ones.
pub(crate) fn join_rows(rendered: &str) -> String {
    let mut text = String::with_capacity(rendered.len());
    let mut rest = rendered;
    while let Some((before, table)) = rest.split_once(ROW) {
        let (rows, after) = table.split_once(END).unwrap_or((table, ""));
        text.push_str(before);
        if before.ends_with('\n') {
            text.push('\n');
        }
        for row in rows.split(ROW) {
            for (column, cell) in row.split(BORDER).enumerate() {
                if column > 0 {
                    text.push('\t');
                }
                let cell = strip_markers(cell);
                let words: Vec<&str> = cell.split_whitespace().collect();
                text.push_str(&words.join(" "));
            }
            text.push('\n');
        }
        rest = after;
    }
    text.push_str(rest);
    text
}

#[cfg(test)]
mod tests {
    use crate::extract_html;

    fn text(html: &str) -> String {
        let texts: Vec<String> = extract_html(html).into_iter().map(|s| s.text).collect();
        texts.join("\n\n")
    }

    #[test]
    fn a_row_is_a_line_with_tabs() {
        let html = "<p>Schedule</p><table><caption></caption><thead><tr><th>Week</th><th>Date</th>\
            <th>Topic</th></tr></thead><tbody><tr><td>1</td><td>Sept 8</td><td>Clay</td></tr>\
            <tr><td></td><td>Oct 27</td><td>Reading week</td></tr>\
            <tr><td>2</td><td>Nov 3</td><td>&nbsp;</td></tr></tbody></table><p>Late work</p>";
        let rows = "Week\tDate\tTopic\n1\tSept 8\tClay\n\tOct 27\tReading week\n2\tNov 3";
        assert_eq!(text(html), format!("Schedule\n\n{rows}\n\nLate work"));
        // Also right after another table, without a paragraph between them.
        let (first, rest) = html.split_once("<table>").unwrap();
        let (table, _) = rest.split_once("</table>").unwrap();
        let twice = format!("{first}<table>{table}</table><table>{table}</table>Late work");
        assert_eq!(
            text(&twice),
            format!("Schedule\n\n{rows}\n\n{rows}\n\nLate work")
        );
    }

    #[test]
    fn a_cells_links_lists_and_headings_stay_in_its_row() {
        let html = "<h2>Plan</h2><table><tr><td><h3>Week 1</h3></td>\
            <td><p>Sept 8</p><p>&nbsp;</p></td>\
            <td><p><a href=\"https://example.edu/clay\">Clay</a><br>and <b>slip</b></p>\
            <ul><li>Read ch. 1</li><li>Bring tools</li></ul></td></tr>\
            <tr><td><h3>Week 2</h3></td><td>Sept 15</td><td><img src=k.png alt=\"A kiln\"></td>\
            </tr></table>";
        let segments = extract_html(html);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].locator.as_deref(), Some("§ Plan"));
        let first =
            "Week 1\tSept 8\tClay (https://example.edu/clay) and slip * Read ch. 1 * Bring tools";
        let second = "Week 2\tSept 15\t[image: A kiln]";
        assert_eq!(segments[0].text, format!("Plan\n\n{first}\n{second}"));
    }

    #[test]
    fn joined_cells_keep_the_columns() {
        // "Unit 1" stands beside two weeks, "Reading week" over two columns.
        let html = "<table><tr><th>Unit</th><th>Week</th><th>Date</th><th>Topic</th></tr>\
            <tr><td rowspan=2>Unit 1</td><td>1</td><td>Sept 8</td><td>Clay</td></tr>\
            <tr><td>2</td><td>Sept 15</td><td>Kilns</td></tr>\
            <tr><td></td><td colspan=\"2\">Reading week</td><td>No class</td></tr>\
            <tr><td colspan=4>Part II</td></tr>\
            <tr><td>Unit 2</td><td>3</td><td>Sept 29</td><td>Slips</td></tr></table>";
        let expected = "Unit\tWeek\tDate\tTopic\nUnit 1\t1\tSept 8\tClay\n\t2\tSept 15\tKilns\n\
            \tReading week\t\tNo class\nPart II\nUnit 2\t3\tSept 29\tSlips";
        assert_eq!(text(html), expected);
        // Cells that claim more than there is.
        let html = "<table><tr><td rowspan=0>a</td><td colspan=x>b</td><td rowspan=9>c</td></tr>\
            <tr><td>d</td><td>e</td></tr><tr><td>f</td><td colspan=999999999>g</td><td>h</td></tr>\
            </table>";
        let last = format!("f\tg{}h", "\t".repeat(62));
        assert_eq!(text(html), format!("a\tb\tc\nd\te\n{last}"));
    }

    #[test]
    fn tables_that_lay_out_the_page_stay_as_they_are() {
        for (html, expected) in [
            // One row, one column.
            (
                "<table><tr><td>Week</td><td>Date</td><td>Topic</td></tr></table>",
                "Week\nDate\nTopic",
            ),
            (
                "<table><tr><td>Welcome</td></tr><tr><td>Read ch. 1</td></tr></table>",
                "Welcome\nRead ch. 1",
            ),
            // A menu beside the text.
            (
                "<table><tr><td>Dates</td><td><p>Sept 8: first class</p><p>Dec 1: last class</p>\
                 </td></tr><tr><td>Contact</td><td>By e-mail</td></tr></table>",
                "Dates\nSept 8: first class\n\nDec 1: last class\nContact\nBy e-mail",
            ),
        ] {
            assert_eq!(text(html), expected, "{html}");
        }
        // Two columns with a line in each cell are rows; a table in a cell has its own.
        let inner = "<table><tr><td>Essay</td><td>Oct 9</td></tr><tr><td>Exam</td><td>Dec 9</td>\
            </tr></table>";
        let rows = "Essay\tOct 9\nExam\tDec 9";
        assert_eq!(text(inner), rows);
        let outer = format!(
            "<table><tr><td>Left</td><td>{inner}</td><td>Right</td></tr>\
             <tr><td>a</td><td>b</td><td>c</td></tr></table>"
        );
        assert_eq!(text(&outer), format!("Left\n\n{rows}\n\nRight\na\nb\nc"));
        // In a quotation, as before.
        let quoted = text(&format!("<blockquote>{inner}</blockquote>"));
        assert!(!quoted.contains('\t'), "{quoted}");
    }

    #[test]
    fn a_small_table_in_a_cell_is_part_of_its_row() {
        let room = "<table><tr><td>DH 2060</td></tr><tr><td>2 pm</td></tr></table>";
        let html = format!(
            "<table><tr><td>Week</td><td>Date</td><td>Topic</td></tr>\
             <tr><td>1</td><td>Sept 8</td><td>Clay{room}</td></tr>\
             <tr><td>2</td><td>Sept 15</td><td>Kilns</td></tr></table>"
        );
        let rows = "Week\tDate\tTopic\n1\tSept 8\tClay DH 2060 2 pm\n2\tSept 15\tKilns";
        assert_eq!(text(&html), rows);
        // Beside a title, its lines are statements.
        let html = format!(
            "<table><tr><td>Place</td><td>{room}</td></tr><tr><td>a</td><td>b</td></tr></table>"
        );
        assert!(!text(&html).contains('\t'), "{}", text(&html));
    }

    /// One row whose border is moved makes a form of two columns no table of three. A cell that
    /// covers the rows below it is one of theirs.
    #[test]
    fn a_moved_border_is_no_third_column() {
        let dates = "<p>First class: Sept 8</p><p>Last class: Dec 1</p>";
        let html = format!(
            "<table><tr><td colspan=2>Instructor</td><td>Dr. Demo</td></tr>\
             <tr><td>Dates</td><td colspan=2>{dates}</td></tr>\
             <tr><td colspan=2>Room</td><td>DH 2060</td></tr></table>"
        );
        assert!(!text(&html).contains('\t'), "{}", text(&html));
        let html = "<table><tr><td rowspan=3>Unit 1</td><td>1</td><td>Clay<br>Quiz 1</td></tr>\
            <tr><td>2</td><td>Kilns</td></tr><tr><td>3</td><td>Slips</td></tr></table>";
        assert_eq!(text(html), "Unit 1\t1\tClay Quiz 1\n\t2\tKilns\n\t3\tSlips");
    }

    #[test]
    fn a_table_in_a_list_is_read() {
        let html = "<ul><li>Dates<table><tr><td>Essay</td><td>Oct 9</td></tr><tr><td>Exam</td>\
            <td>Dec 9</td></tr></table></li><li>Contact</li></ul>";
        let found = text(html);
        assert!(found.contains("Essay\tOct 9\nExam\tDec 9\n"), "{found:?}");
    }

    /// End tags without a start keep the page under the limit of depth, however deep it is.
    #[test]
    fn a_deep_table_does_not_overflow_the_stack() {
        let deep = "<div></x>".repeat(3_000);
        let found = text(&format!(
            "<table><tr><td>{deep}Essay</td><td>Oct 9</td></tr><tr><td>Exam</td><td>Dec 9</td></tr></table>"
        ));
        assert!(found.contains("Essay\tOct 9\nExam\tDec 9"), "{found:?}");
    }

    #[test]
    fn marks_written_in_a_page_mean_nothing() {
        let html = "<p>\u{E002}a\u{E003}b\u{E004}</p><p>&#xE002;c&#xE003;d</p>";
        assert!(text(html).starts_with("ab"), "{}", text(html));
    }
}
