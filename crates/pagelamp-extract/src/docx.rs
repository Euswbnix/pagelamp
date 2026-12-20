//! Word `.docx` → one segment per heading section, locator `"§ Heading"` (text before the
//! first heading has no locator).
//!
//! - Text comes from the main document part (`word/document.xml`, or whatever `_rels/.rels`
//!   names; its styles part is found the same way). Every `<w:p>` paragraph (including those
//!   inside text boxes) becomes one paragraph of output; `<w:t>` is text, `<w:tab/>` a tab,
//!   `<w:br/>`/`<w:cr/>` a line break. Deleted text (`<w:delText>`) and field codes
//!   (`<w:instrText>`) are not `<w:t>`, so they are skipped automatically.
//! - A table (`<w:tbl>`) becomes one paragraph with a line for each row and a tab between its
//!   cells, so that "3 | Sept 22 | Glass" stays together. A cell's own paragraphs, line breaks
//!   and tabs become a space. Cells without text, and the rest of merged cells, stay empty, so
//!   every cell keeps its column (but none at the end of a row). Rows without text are dropped, and
//!   so are the rows and cells that a tracked change deletes. Tables that only lay out the page
//!   give one paragraph for each paragraph in their cells (see `Table::has_rows_to_read`).
//! - `<mc:Fallback>` content is skipped: it is a second copy of text boxes for old readers.
//!   So are `<w:pPrChange>`, `<w:trPrChange>` and `<w:tcPrChange>` (tracked changes): they hold
//!   the *old* style of a paragraph and the old shape of a row or cell.
//! - Paragraphs without visible text are dropped.
//! - A paragraph is a heading when its style (`<w:pStyle w:val="…">`) is defined in
//!   `word/styles.xml` with the name "heading 1", "heading 2", "heading 3" or "Title"
//!   (names are language-independent; style *ids* are translated in non-English Word). Style
//!   ids missing from `styles.xml` fall back to their id: "Title", "Heading", "Heading1" …
//!   "Heading3" (case-insensitive). Level 4+ headings stay inside their section, as for
//!   Markdown and HTML. A heading style in a table with rows starts no section: it would cut the
//!   table in two.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::iter;

use quick_xml::events::{BytesStart, Event};

use crate::ooxml::{
    Package, attr, end_local_name, event_text, for_each_event, local_name, related_part,
};
use crate::util::{failed, heading_locator};
use crate::{ExtractError, Segment};

pub(crate) fn extract<R: Read + Seek>(
    mut package: Package<R>,
) -> Result<Vec<Segment>, ExtractError> {
    let document_part = related_part(&mut package, "", "officeDocument", "word/document.xml")?;
    let styles_part = related_part(&mut package, &document_part, "styles", "word/styles.xml")?;

    let document = package
        .read_text(&document_part)?
        .ok_or_else(|| failed(format!("not a Word document: {document_part} is missing")))?;
    let heading_styles = match package.read_text(&styles_part)? {
        Some(xml) => heading_styles(&xml, &styles_part)?,
        None => HashMap::new(),
    };
    let paragraphs = paragraphs(&document, &document_part)?;
    Ok(group_by_headings(paragraphs, &heading_styles))
}

/// One `<w:p>`: its style id (if any) and its text.
#[derive(Debug, Default, PartialEq)]
struct Paragraph {
    style: Option<String>,
    text: String,
    /// How many tables are around it.
    depth: usize,
    /// What a text box in it says, in a table's cell: it comes after the paragraph's own words.
    boxes: Vec<Paragraph>,
}

/// A `<w:tbl>` while it is read: its cells with visible text, in reading order. The last one may
/// be open still, and empty.
#[derive(Debug, Default)]
struct Table {
    cells: Vec<Cell>,
    /// The row being read, and the column where its next cell begins.
    row: usize,
    column: usize,
    /// How many columns the cell being read covers.
    span: usize,
    /// How many cells each row has.
    widths: Vec<usize>,
    /// A tracked change deletes the cell or the row being read.
    cell_is_deleted: bool,
    row_is_deleted: bool,
    /// One of its cells holds a table with rows to read.
    holds_a_table: bool,
}

#[derive(Debug)]
struct Cell {
    row: usize,
    column: usize,
    paragraphs: Vec<Paragraph>,
}

/// Word's own limit. Files may claim any number, and every column costs a tab.
const MAX_COLUMNS: usize = 63;

impl Table {
    fn start_row(&mut self) {
        self.row += 1;
        self.column = 0;
        self.widths.push(0);
        self.row_is_deleted = false;
    }

    fn end_row(&mut self) {
        if self.row_is_deleted {
            self.cells.retain(|cell| cell.row != self.row);
            self.widths.pop();
        }
    }

    fn start_cell(&mut self) {
        self.span = 1;
        self.cell_is_deleted = false;
        self.cells.push(Cell {
            row: self.row,
            column: self.column,
            paragraphs: Vec::new(),
        });
    }

    /// The shape of the row or cell being read: `<w:gridSpan w:val="2"/>`, with or without an end tag.
    fn read_shape(&mut self, e: &BytesStart<'_>, in_row_properties: bool) {
        let columns = || attr(e, "val")?.trim().parse::<usize>().ok();
        match local_name(e) {
            "gridSpan" => self.span = columns().unwrap_or(1).clamp(1, MAX_COLUMNS),
            // Columns that a row leaves out before its first cell.
            "gridBefore" => {
                let left_out = columns().unwrap_or(0).min(MAX_COLUMNS);
                self.column = self.column.max(left_out);
            }
            "cellDel" => self.cell_is_deleted = true,
            "del" if in_row_properties => self.row_is_deleted = true,
            _ => {}
        }
    }

    fn end_cell(&mut self) {
        if self.cell_is_deleted {
            self.cells.pop();
            return;
        }
        self.column += self.span;
        if let Some(width) = self.widths.last_mut() {
            *width += 1;
        }
        // (Empty cells only count as columns.)
        self.cells.pop_if(|cell| cell.paragraphs.is_empty());
    }

    /// Whether the table has rows that say something together. Others lay out the page: those of
    /// one row or column, those around another table with rows, and those of two columns with
    /// several lines in a cell ("Important dates" beside a list of them), where each line is a
    /// statement. (A row whose border is moved gives such a form no third column.)
    fn has_rows_to_read(&self) -> bool {
        let count = |place: fn(&Cell) -> usize| {
            let places: HashSet<usize> = self.cells.iter().map(place).collect();
            places.len()
        };
        let wide = self.widths.iter().filter(|width| **width > 2).count();
        let columns = match count(|cell| cell.column) {
            3.. if wide * 2 <= self.widths.len() => 2,
            columns => columns,
        };
        let has_lines = |cell: &Cell| {
            let [only] = &cell.paragraphs[..] else {
                return true;
            };
            only.text.trim().contains('\n')
        };
        !self.holds_a_table
            && count(|cell| cell.row) > 1
            && (columns > 2 || columns == 2 && !self.cells.iter().any(has_lines))
    }

    fn into_paragraphs(self) -> Vec<Paragraph> {
        if !self.has_rows_to_read() {
            return self.cells.into_iter().flat_map(|c| c.paragraphs).collect();
        }
        let mut text = String::new();
        for row in self.cells.chunk_by(|a, b| a.row == b.row) {
            if !text.is_empty() {
                text.push('\n');
            }
            let mut column = 0;
            for cell in row {
                text.extend(iter::repeat_n('\t', cell.column - column));
                column = cell.column;
                let words = cell.paragraphs.iter();
                let words: Vec<&str> = words.flat_map(|p| p.text.split_whitespace()).collect();
                text.push_str(&words.join(" "));
            }
        }
        vec![Paragraph {
            text,
            ..Paragraph::default()
        }]
    }
}

/// What is being read: the paragraphs and tables that are open, and the paragraphs before them.
#[derive(Debug, Default)]
struct Reading {
    finished: Vec<Paragraph>,
    /// Usually 0 or 1, but a text box inside a paragraph holds paragraphs of its own.
    paragraphs: Vec<Paragraph>,
    /// A table's cell may hold another table.
    tables: Vec<Table>,
}

impl Reading {
    fn end_paragraph(&mut self) {
        let Some(mut paragraph) = self.paragraphs.pop() else {
            return;
        };
        let boxes = std::mem::take(&mut paragraph.boxes);
        let words = iter::once(paragraph).filter(has_text).chain(boxes);
        // (A text box is inside a paragraph, and may hold a table itself.)
        let depth = self.tables.len();
        match self.paragraphs.last_mut() {
            Some(outer) if depth > 0 && outer.depth == depth => outer.boxes.extend(words),
            _ => self.place().extend(words),
        }
    }

    fn end_table(&mut self) {
        let Some(table) = self.tables.pop() else {
            return;
        };
        if let Some(outer) = self.tables.last_mut() {
            outer.holds_a_table |= table.holds_a_table || table.has_rows_to_read();
        }
        let paragraphs = table.into_paragraphs();
        self.place().extend(paragraphs);
    }

    /// Where finished paragraphs go: to the innermost open cell, or else to the document.
    fn place(&mut self) -> &mut Vec<Paragraph> {
        let mut tables = self.tables.iter_mut().rev();
        match tables.find_map(|table| table.cells.last_mut()) {
            Some(cell) => &mut cell.paragraphs,
            None => &mut self.finished,
        }
    }
}

/// All paragraphs of the main document part that have visible text (`part` is its name, for
/// error messages); a table with rows is one of them. Empty paragraphs are dropped right away:
/// they would only add blank lines, and a document of nothing but `<w:p/>` would otherwise cost
/// many times its size in memory.
fn paragraphs(xml: &str, part: &str) -> Result<Vec<Paragraph>, ExtractError> {
    let mut reading = Reading::default();
    let mut in_text = false; // inside <w:t>
    let mut in_tab_stops = false; // inside <w:tabs>, where <w:tab/> is a tab-stop definition
    let mut in_row_properties = false; // inside <w:trPr>, where <w:del/> deletes the row
    let mut skip_depth = 0usize; // inside elements whose content is ignored (see below)

    for_each_event(xml, part, |event| {
        if skip_depth == 0
            && let (Event::Start(e) | Event::Empty(e), Some(table)) =
                (&event, reading.tables.last_mut())
        {
            table.read_shape(e, in_row_properties);
        }
        match event {
            Event::Start(e) if is_skipped_element(local_name(e)) => skip_depth += 1,
            Event::End(e) if is_skipped_element(end_local_name(e)) => {
                skip_depth = skip_depth.saturating_sub(1);
            }
            _ if skip_depth > 0 => {}
            Event::Start(e) => match (local_name(e), reading.tables.last_mut()) {
                ("p", _) => reading.paragraphs.push(Paragraph {
                    depth: reading.tables.len(),
                    ..Paragraph::default()
                }),
                ("t", _) => in_text = true,
                ("tabs", _) => in_tab_stops = true,
                ("trPr", _) => in_row_properties = true,
                ("tbl", _) => reading.tables.push(Table::default()),
                ("tr", Some(table)) => table.start_row(),
                ("tc", Some(table)) => table.start_cell(),
                _ => {}
            },
            Event::End(e) => match (end_local_name(e), reading.tables.last_mut()) {
                ("p", _) => reading.end_paragraph(),
                ("t", _) => in_text = false,
                ("tabs", _) => in_tab_stops = false,
                ("trPr", _) => in_row_properties = false,
                ("tbl", _) => reading.end_table(),
                ("tr", Some(table)) => table.end_row(),
                ("tc", Some(table)) => table.end_cell(),
                _ => {}
            },
            Event::Empty(e) => match (local_name(e), reading.paragraphs.last_mut()) {
                ("pStyle", Some(paragraph)) => paragraph.style = attr(e, "val"),
                ("tab", Some(paragraph)) if !in_tab_stops => paragraph.text.push('\t'),
                ("br" | "cr", Some(paragraph)) => paragraph.text.push('\n'),
                _ => {}
            },
            other if in_text => {
                if let (Some(paragraph), Some(text)) =
                    (reading.paragraphs.last_mut(), event_text(other))
                {
                    paragraph.text.push_str(&text);
                }
            }
            _ => {}
        }
    })?;
    // Unclosed paragraphs cannot happen in well-formed XML, but keep their text if they do.
    while !reading.paragraphs.is_empty() {
        reading.end_paragraph();
    }
    while !reading.tables.is_empty() {
        reading.end_table();
    }
    Ok(reading.finished)
}

/// Elements whose whole content is ignored:
/// - `<mc:Fallback>`: a second copy of text boxes, for old readers;
/// - `<w:pPrChange>`, `<w:trPrChange>` and `<w:tcPrChange>`: the *old* properties of a paragraph,
///   row or cell with a tracked change (an old `<w:pStyle>` must not count as the paragraph's
///   style, nor an old `<w:gridSpan>` as the cell's width).
fn is_skipped_element(local_name: &str) -> bool {
    matches!(
        local_name,
        "Fallback" | "pPrChange" | "trPrChange" | "tcPrChange"
    )
}

fn has_text(paragraph: &Paragraph) -> bool {
    !paragraph.text.trim().is_empty()
}

/// Style id → whether it is a level 1–3 heading or title style, from `word/styles.xml`.
fn heading_styles(xml: &str, part: &str) -> Result<HashMap<String, bool>, ExtractError> {
    let mut styles = HashMap::new();
    let mut current_id: Option<String> = None;
    for_each_event(xml, part, |event| match event {
        Event::Start(e) | Event::Empty(e) if local_name(e) == "style" => {
            current_id = attr(e, "styleId");
        }
        Event::Start(e) | Event::Empty(e) if local_name(e) == "name" => {
            if let (Some(id), Some(name)) = (current_id.take(), attr(e, "val")) {
                styles.insert(id, is_heading_style_name(&name));
            }
        }
        Event::End(e) if end_local_name(e) == "style" => current_id = None,
        _ => {}
    })?;
    Ok(styles)
}

fn is_heading_style_name(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "heading 1" | "heading 2" | "heading 3" | "title"
    )
}

/// Fallback for style ids that `styles.xml` does not define.
fn is_heading_style_id(style_id: &str) -> bool {
    matches!(
        style_id.to_ascii_lowercase().as_str(),
        "title" | "heading" | "heading1" | "heading2" | "heading3"
    )
}

fn is_heading(paragraph: &Paragraph, heading_styles: &HashMap<String, bool>) -> bool {
    match paragraph.style.as_deref() {
        Some(id) => heading_styles
            .get(id)
            .copied()
            .unwrap_or_else(|| is_heading_style_id(id)),
        None => false,
    }
}

/// Start a new segment at every heading paragraph; paragraphs are separated by blank lines
/// so the chunker can use them as paragraph boundaries.
fn group_by_headings(
    paragraphs: Vec<Paragraph>,
    heading_styles: &HashMap<String, bool>,
) -> Vec<Segment> {
    let mut segments = vec![Segment {
        locator: None,
        text: String::new(),
    }];
    for paragraph in paragraphs {
        if is_heading(&paragraph, heading_styles)
            && let Some(locator) = heading_locator(&paragraph.text)
        {
            segments.push(Segment {
                locator: Some(locator),
                text: String::new(),
            });
        }
        if let Some(current) = segments.last_mut() {
            current.text.push_str(&paragraph.text);
            current.text.push_str("\n\n");
        }
    }
    segments
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::Limits;
    use crate::test_support::{document_xml, para, styles_xml, zip_text};

    fn extract_entries(entries: &[(&str, &str)]) -> Result<Vec<Segment>, ExtractError> {
        let package = Package::open(Cursor::new(zip_text(entries)), &Limits::DEFAULT)?;
        extract(package)
    }

    fn summary(segments: &[Segment]) -> Vec<(Option<String>, String)> {
        segments
            .iter()
            .map(|s| {
                (
                    s.locator.clone(),
                    crate::util::normalize_whitespace(&s.text),
                )
            })
            .collect()
    }

    #[test]
    fn groups_paragraphs_under_headings_from_styles_xml() {
        // Localised style ids: "berschrift1" is Word's German id for "heading 1".
        let body = [
            para(None, "Preface text"),
            para(Some("Titel"), "DEMO101 Intro to Demo Studies"),
            para(None, "Welcome to the course."),
            para(Some("berschrift1"), "Week 1"),
            para(Some("Normal"), "Demo basics."),
            para(Some("berschrift4"), "Minor heading"),
            para(None, "More detail."),
        ]
        .concat();
        let styles = styles_xml(&[
            ("Titel", "Title"),
            ("berschrift1", "heading 1"),
            ("berschrift4", "heading 4"),
            ("Normal", "Normal"),
        ]);
        let segments = extract_entries(&[
            ("word/document.xml", &document_xml(&body)),
            ("word/styles.xml", &styles),
        ])
        .unwrap();
        assert_eq!(
            summary(&segments),
            vec![
                (None, "Preface text".into()),
                (
                    Some("§ DEMO101 Intro to Demo Studies".into()),
                    "DEMO101 Intro to Demo Studies\n\nWelcome to the course.".into()
                ),
                (
                    Some("§ Week 1".into()),
                    "Week 1\n\nDemo basics.\n\nMinor heading\n\nMore detail.".into()
                ),
            ]
        );
    }

    #[test]
    fn falls_back_to_style_ids_without_styles_xml() {
        let body = [
            para(Some("Heading2"), "Section A"),
            para(None, "a"),
            para(Some("heading5"), "Not split"),
            para(Some("TITLE"), "Section B"),
        ]
        .concat();
        let segments = extract_entries(&[("word/document.xml", &document_xml(&body))]).unwrap();
        let locators: Vec<_> = segments.iter().map(|s| s.locator.as_deref()).collect();
        assert_eq!(
            locators,
            vec![None, Some("§ Section A"), Some("§ Section B")]
        );
        assert!(segments[1].text.contains("Not split"));
    }

    #[test]
    fn runs_tabs_breaks_tables_and_entities() {
        let body = r#"
            <w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs></w:pPr>
              <w:r><w:t>Name</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve">Value </w:t></w:r>
              <w:r><w:t>A&amp;B</w:t><w:br/><w:t>next line</w:t></w:r>
              <w:r><w:instrText> PAGE </w:instrText></w:r><w:del><w:r><w:delText>gone</w:delText></w:r></w:del>
            </w:p>
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell 1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Cell 2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            <w:p/>
        "#;
        let paragraphs = paragraphs(&document_xml(body), "word/document.xml").unwrap();
        let texts: Vec<&str> = paragraphs.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(
            texts,
            vec!["Name\tValue A&B\nnext line", "Cell 1", "Cell 2"]
        );
    }

    /// A `<w:tc>` with the given properties and paragraphs.
    fn cell(props: &str, paragraphs: &[&str]) -> String {
        let paragraphs: String = paragraphs.iter().map(|text| para(None, text)).collect();
        format!("<w:tc><w:tcPr>{props}</w:tcPr>{paragraphs}<w:p/></w:tc>")
    }

    /// A `<w:tbl>` of `<w:tr>` rows, each given by its cells.
    fn table(rows: &[String]) -> String {
        let rows: String = rows.iter().map(|r| format!("<w:tr>{r}</w:tr>")).collect();
        format!("<w:tbl><w:tblGrid/>{rows}</w:tbl>")
    }

    fn plain_row(cells: &[&str]) -> String {
        cells.iter().map(|text| cell("", &[text])).collect()
    }

    fn texts(body: &str) -> Vec<String> {
        let paragraphs = paragraphs(&document_xml(body), "word/document.xml").unwrap();
        paragraphs.into_iter().map(|p| p.text).collect()
    }

    #[test]
    fn a_table_is_a_line_for_each_row_with_tabs_between_its_cells() {
        let span = |n: u32| format!(r#"<w:gridSpan w:val="{n}"/>"#);
        let body = [
            para(None, "Schedule"),
            table(&[
                plain_row(&["Week", "Date", "Topic", "Reading"]),
                plain_row(&["1", "Sept 8", "Clay", ""]),
                // Empty cells stay: the date keeps its column.
                plain_row(&["", "Sept 10", "", "Chapter 1"]),
                // Several paragraphs, line breaks and tabs in a cell; a content control around it.
                cell("", &["2"])
                    + &cell("", &["Sept 15", "Sept 17"])
                    + "<w:sdt><w:sdtContent>"
                    + &cell("", &["Kiln</w:t><w:br/><w:tab/><w:t>  and fire"])
                    + "</w:sdtContent></w:sdt>"
                    + &cell("", &["Chapter 2"]),
                // Merged over all columns, over two of them, and over two rows.
                cell(&span(4), &["Reading week: no class"]),
                cell("", &["3"])
                    + &cell(&span(2), &["Sept 29: to be announced"])
                    + &cell("", &["Chapter 3"]),
                cell(r#"<w:vMerge w:val="restart"/>"#, &["4"])
                    + &plain_row(&["Oct 6", "Sand", "Chapter 4"]),
                cell("<w:vMerge/>", &[]) + &plain_row(&["Oct 8", "Ash", ""]),
                // No text, and a row that begins at the third column.
                plain_row(&["", "", "", ""]),
                r#"<w:trPr><w:gridBefore w:val="2"></w:gridBefore></w:trPr>"#.to_string()
                    + &plain_row(&["Glass", "Chapter 5"]),
            ]),
            para(None, "Topics may change."),
        ]
        .concat();
        let rows = [
            "Week\tDate\tTopic\tReading",
            "1\tSept 8\tClay",
            "\tSept 10\t\tChapter 1",
            "2\tSept 15 Sept 17\tKiln and fire\tChapter 2",
            "Reading week: no class",
            "3\tSept 29: to be announced\t\tChapter 3",
            "4\tOct 6\tSand\tChapter 4",
            "\tOct 8\tAsh",
            "\t\tGlass\tChapter 5",
        ];
        assert_eq!(
            texts(&body),
            ["Schedule", &rows.join("\n"), "Topics may change."]
        );
        let segments = extract_entries(&[("word/document.xml", &document_xml(&body))]).unwrap();
        let text = format!("Schedule\n\n{}\n\nTopics may change.", rows.join("\n"));
        assert_eq!(summary(&segments), [(None, text)]);
    }

    #[test]
    fn a_table_that_lays_out_the_page_stays_a_paragraph_each() {
        let two = |a: &[&str], b: &[&str]| cell("", a) + &cell("", b);
        let dates = ["First class: Sept 8", "Last class: Dec 1"];
        let inner = table(&[plain_row(&["1", "Sept 8"]), plain_row(&["2", "Sept 15"])]);
        let schedule = format!("<w:tc>{inner}<w:p/></w:tc>");
        for (what, rows, expected) in [
            (
                "one row",
                vec![plain_row(&["Name", "Room", "Hours"])],
                vec!["Name", "Room", "Hours"],
            ),
            (
                "one column",
                vec![plain_row(&["Note"]), plain_row(&["Bring a pen."])],
                vec!["Note", "Bring a pen."],
            ),
            // (The middle column only keeps the others apart.)
            (
                "one row with text",
                vec![plain_row(&["", "", ""]), plain_row(&["Name", "", "Room"])],
                vec!["Name", "Room"],
            ),
            (
                "a list of dates",
                vec![two(&["Grading"], &["See below"]), two(&["Dates"], &dates)],
                vec!["Grading", "See below", "Dates", dates[0], dates[1]],
            ),
            (
                "lines in a cell",
                vec![
                    two(&["Grading"], &["See below"]),
                    two(&["Dates"], &["Sept 8</w:t><w:br/><w:t>Dec 1"]),
                ],
                vec!["Grading", "See below", "Dates", "Sept 8\nDec 1"],
            ),
            (
                "a list beside an empty column",
                vec![
                    plain_row(&["Grading", "", "See below"]),
                    cell("", &["Dates"]) + &cell("", &[]) + &cell("", &dates),
                ],
                vec!["Grading", "See below", "Dates", dates[0], dates[1]],
            ),
            (
                "a table in a table",
                vec![
                    plain_row(&["Schedule", "Room 1", "Note"]),
                    plain_row(&["Classes", "Room 2"]) + &schedule,
                ],
                vec![
                    "Schedule",
                    "Room 1",
                    "Note",
                    "Classes",
                    "Room 2",
                    "1\tSept 8\n2\tSept 15",
                ],
            ),
        ] {
            assert_eq!(texts(&table(&rows)), expected, "{what}");
        }
        // (A line break with nothing behind it makes no second line.)
        let rows = [
            plain_row(&["1", "Sept 8"]),
            plain_row(&["2", "Sept 15</w:t><w:br/><w:t>"]),
        ];
        assert_eq!(texts(&table(&rows)), ["1\tSept 8\n2\tSept 15"]);
        // With three columns, the paragraphs of a cell belong to their row.
        let rows = [
            plain_row(&["1", "Sept 8", "Clay"]),
            plain_row(&["2", "Sept 15"]) + &cell("", &["Kiln", "Quiz 1"]),
        ];
        assert_eq!(
            texts(&table(&rows)),
            ["1\tSept 8\tClay\n2\tSept 15\tKiln Quiz 1"]
        );
    }

    /// One row whose border is moved makes a form of two columns no table of three.
    #[test]
    fn a_moved_border_is_no_third_column() {
        let span = |n: u32| format!(r#"<w:gridSpan w:val="{n}"/>"#);
        let dates = ["First class: Sept 8", "Last class: Dec 1"];
        let rows = [
            cell(&span(2), &["Instructor"]) + &cell("", &["Dr. Demo"]),
            cell("", &["Dates"]) + &cell(&span(2), &dates),
            cell(&span(2), &["Room"]) + &cell("", &["DH 2060"]),
        ];
        assert_eq!(
            texts(&table(&rows)),
            [
                "Instructor",
                "Dr. Demo",
                "Dates",
                dates[0],
                dates[1],
                "Room",
                "DH 2060"
            ]
        );
        // Merged cells take no column from a schedule.
        let unit = cell(&span(3), &["Unit 1"]);
        let rows = [
            plain_row(&["Week", "Date", "Topic"]),
            unit.clone(),
            cell("", &["1"]) + &cell("", &["Sept 8"]) + &cell("", &["Clay", "Quiz 1"]),
            plain_row(&["2", "Sept 15", "Kilns"]),
            unit,
        ];
        assert_eq!(
            texts(&table(&rows)),
            ["Week\tDate\tTopic\nUnit 1\n1\tSept 8\tClay Quiz 1\n2\tSept 15\tKilns\nUnit 1"]
        );
    }

    /// A table that only arranges words inside a cell leaves the rows around it as they are.
    #[test]
    fn a_small_table_in_a_cell_is_part_of_its_words() {
        let inner = table(&[plain_row(&["DH 2060"]), plain_row(&["2 pm"])]);
        let rows = [
            plain_row(&["Week", "Date", "Topic"]),
            plain_row(&["1", "Sept 8"])
                + &format!("<w:tc>{}{inner}<w:p/></w:tc>", para(None, "Clay")),
            plain_row(&["2", "Sept 15", "Kilns"]),
        ];
        assert_eq!(
            texts(&table(&rows)),
            ["Week\tDate\tTopic\n1\tSept 8\tClay DH 2060 2 pm\n2\tSept 15\tKilns"]
        );
        // A text box comes after the words that it is in.
        let boxed = format!(
            "<w:p><w:r><w:pict><w:txbxContent>{}</w:txbxContent></w:pict></w:r>\
             <w:r><w:t>Clay</w:t></w:r></w:p>",
            para(None, "Bring an apron")
        );
        let rows = [
            plain_row(&["1", "Sept 8"]) + &format!("<w:tc>{boxed}</w:tc>"),
            plain_row(&["2", "Sept 15", "Kilns"]),
        ];
        assert_eq!(
            texts(&table(&rows)),
            ["1\tSept 8\tClay Bring an apron\n2\tSept 15\tKilns"]
        );
    }

    #[test]
    fn deleted_rows_and_cells_take_no_place() {
        let deleted_row = "<w:trPr><w:del w:id=\"1\" w:author=\"A\"/></w:trPr>".to_string();
        let rows = [
            plain_row(&["Week", "Date", "Topic"]),
            cell(r#"<w:cellDel w:id="2" w:author="A"/>"#, &["0"])
                + &plain_row(&["1", "Sept 8", "Clay"]),
            deleted_row + &plain_row(&["2", "Sept 14", "Sand"]),
            plain_row(&["2", "Sept 15", "Kilns"]),
        ];
        assert_eq!(
            texts(&table(&rows)),
            ["Week\tDate\tTopic\n1\tSept 8\tClay\n2\tSept 15\tKilns"]
        );
    }

    #[test]
    fn a_table_with_rows_is_not_cut_at_its_headings() {
        let heading = |text: &str| format!("<w:tc>{}</w:tc>", para(Some("Heading2"), text));
        let body = [
            para(Some("Heading1"), "Schedule"),
            table(&[
                heading("Week") + &heading("Date"),
                plain_row(&["1", "Sept 8"]),
            ]),
            table(&[heading("Contact")]),
        ]
        .concat();
        let segments = extract_entries(&[("word/document.xml", &document_xml(&body))]).unwrap();
        let expected = [
            (None, String::new()),
            (
                Some("§ Schedule".into()),
                "Schedule\n\nWeek\tDate\n1\tSept 8".into(),
            ),
            (Some("§ Contact".into()), "Contact".into()),
        ];
        assert_eq!(summary(&segments), expected);
    }

    #[test]
    fn tables_with_tracked_changes_and_text_boxes() {
        let formerly_wide = r#"<w:tcPrChange w:id="1" w:author="Demo"><w:tcPr><w:gridSpan w:val="3"/></w:tcPr></w:tcPrChange>"#;
        let formerly_indented = r#"<w:trPr><w:trPrChange w:id="2" w:author="Demo"><w:trPr><w:gridBefore w:val="2"/></w:trPr></w:trPrChange></w:trPr>"#;
        let deleted = r#"<w:trPr><w:del w:id="3" w:author="Demo"/></w:trPr><w:tc><w:p><w:del><w:r><w:delText>gone</w:delText></w:r></w:del></w:p></w:tc>"#;
        let rows = [
            cell(formerly_wide, &["1"]) + &plain_row(&["Sept 8"]),
            deleted.to_string(),
            formerly_indented.to_string() + &plain_row(&["2", "Sept 15"]),
        ];
        assert_eq!(texts(&table(&rows)), ["1\tSept 8\n2\tSept 15"]);
        // A table in a text box comes before the paragraph that holds the box, as its text does.
        let boxed = format!(
            "<w:p><w:r><w:t>Before</w:t></w:r><w:r><w:txbxContent>{}<w:p/></w:txbxContent></w:r><w:r><w:t> and after</w:t></w:r></w:p>",
            table(&rows)
        );
        assert_eq!(texts(&boxed), ["1\tSept 8\n2\tSept 15", "Before and after"]);
    }

    /// A file that stops in the middle keeps the text it has.
    #[test]
    fn a_table_that_never_ends_keeps_its_text() {
        let whole = table(&[plain_row(&["1", "Sept 8"]), plain_row(&["2", "Sept 15"])]);
        let cut = whole.rfind("</w:p>").unwrap();
        let xml = format!(
            "<w:document><w:body>{}{}",
            para(None, "Classes"),
            &whole[..cut]
        );
        let found = paragraphs(&xml, "word/document.xml").unwrap();
        let found: Vec<&str> = found.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(found, ["Classes", "1\tSept 8\n2\tSept 15"]);
    }

    #[test]
    fn a_claimed_width_costs_no_memory() {
        for wide in ["4000000000", "99999999999999999999999", "0", "-1", "wide"] {
            let span = format!(r#"<w:gridSpan w:val="{wide}"/>"#);
            let before = format!(r#"<w:trPr><w:gridBefore w:val="{wide}"/></w:trPr>"#);
            let rows = [
                plain_row(&["a", "b"]),
                before + &cell(&span, &["c"]) + &cell("", &["d"]),
            ];
            let found = texts(&table(&rows));
            assert!(found[0].len() < 200, "{wide}: {} bytes", found[0].len());
            let cells = found[0].split(['\t', '\n']).filter(|text| !text.is_empty());
            assert_eq!(cells.collect::<Vec<_>>(), ["a", "b", "c", "d"], "{wide}");
        }
    }

    #[test]
    fn tracked_change_old_style_does_not_make_a_heading() {
        // A reviewer turned a "heading 1" paragraph back into normal text (Normal writes no
        // <w:pStyle>). Only the *old* style remains, inside <w:pPrChange>.
        let formerly_heading = r#"<w:p><w:pPr><w:pPrChange w:id="1" w:author="Demo"><w:pPr><w:pStyle w:val="Heading1"/></w:pPr></w:pPrChange></w:pPr><w:r><w:t>Formerly a heading</w:t></w:r></w:p>"#;
        let changed_to_normal = r#"<w:p><w:pPr><w:pStyle w:val="Normal"/><w:pPrChange w:id="2" w:author="Demo"><w:pPr><w:pStyle w:val="Heading1"/></w:pPr></w:pPrChange></w:pPr><w:r><w:t>Also normal now</w:t></w:r></w:p>"#;
        let body = [
            para(Some("Heading1"), "Real heading"),
            formerly_heading.to_string(),
            changed_to_normal.to_string(),
        ]
        .concat();
        let segments = extract_entries(&[
            ("word/document.xml", &document_xml(&body)),
            (
                "word/styles.xml",
                &styles_xml(&[("Heading1", "heading 1"), ("Normal", "Normal")]),
            ),
        ])
        .unwrap();
        let locators: Vec<_> = segments.iter().map(|s| s.locator.as_deref()).collect();
        assert_eq!(locators, vec![None, Some("§ Real heading")]);
        assert_eq!(
            crate::util::normalize_whitespace(&segments[1].text),
            "Real heading\n\nFormerly a heading\n\nAlso normal now"
        );
    }

    #[test]
    fn paragraphs_without_text_are_not_kept() {
        let body = format!(
            "{}<w:p></w:p><w:p><w:r><w:t> </w:t></w:r></w:p>{}",
            "<w:p/>".repeat(3),
            para(None, "Text")
        );
        let paragraphs = paragraphs(&document_xml(&body), "word/document.xml").unwrap();
        let texts: Vec<&str> = paragraphs.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, vec!["Text"]);
    }

    #[test]
    fn text_boxes_are_read_once() {
        let body = r#"<w:p><w:r><w:t>Before box.</w:t></w:r><w:r><mc:AlternateContent>
            <mc:Choice Requires="wps"><w:drawing><w:txbxContent><w:p><w:r><w:t>Box text</w:t></w:r></w:p></w:txbxContent></w:drawing></mc:Choice>
            <mc:Fallback><w:pict><w:txbxContent><w:p><w:r><w:t>Box text</w:t></w:r></w:p></w:txbxContent></w:pict></mc:Fallback>
            </mc:AlternateContent></w:r><w:r><w:t> After box.</w:t></w:r></w:p>"#;
        let all: String = paragraphs(&document_xml(body), "word/document.xml")
            .unwrap()
            .into_iter()
            .map(|p| p.text + "|")
            .collect();
        assert_eq!(all.matches("Box text").count(), 1, "{all}");
        assert!(all.contains("Before box. After box."), "{all}");
    }

    #[test]
    fn main_part_is_found_through_package_relationships() {
        let root_rels =
            crate::test_support::rels_xml(&[("rId1", "officeDocument", "/word/document2.xml")]);
        let segments = extract_entries(&[
            ("_rels/.rels", &root_rels),
            (
                "word/document2.xml",
                &document_xml(&para(None, "From document2")),
            ),
        ])
        .unwrap();
        assert_eq!(summary(&segments), vec![(None, "From document2".into())]);
    }

    #[test]
    fn missing_document_or_malformed_xml_is_failed() {
        assert!(matches!(
            extract_entries(&[("word/styles.xml", "<w:styles/>")]),
            Err(ExtractError::Failed(_))
        ));
        assert!(matches!(
            extract_entries(&[("word/document.xml", "<w:document><w:body><w:p></w:body>")]),
            Err(ExtractError::Failed(_))
        ));
    }
}
