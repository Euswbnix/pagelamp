//! What the words around a date say it is for (docs/design/v0.3-course-calendar.md §7.5 V4).
//!
//! - A date beside "due", "quiz" or "exam" is no week's start, no first or last class and no
//!   break, unless the row's own date column gives it.
//! - Words that name a break: one that takes a whole week ("Reading week"), or any. A name that
//!   only dates something else ("the week after reading week") or counts ("Autumn Week 1",
//!   "Reading Week 1") names none.
//!
//! Positions are bytes of text that `dates::parse::normalise` has been through.

use std::ops::Range;
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, Weekday};
use regex::{Match, Regex};

use super::extraction::{ClaimKind, WeekKind};
use super::scan::break_phrase;
use crate::dates::add_days;
use crate::dates::parse::{
    DateMention, NumericOrder, Placement, dates_in, normalise, numeric_order, place_after,
    place_end, week_number, with_bars,
};

/// A heading line longer than this is no table's.
const MAX_HEADER_CHARS: usize = 120;
/// Heading cells of a one-cell-per-line table: at most this many.
const MAX_HEADER_CELLS: usize = 6;
/// Words a row may have besides those that name a break, and still be about the break only.
const MAX_OTHER_WORDS: usize = 2;

/// The line above a schedule is its title when it is at most this long.
const MAX_TITLE_CHARS: usize = 60;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid wording regex")
}

/// Work that is due and tests, in the languages course materials are written in.
static DEADLINE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:due|deadlines?|quiz(?:zes)?|tests?|mid-?\s?terms?|exams?|examinations?|drop|withdraw(?:al)?|submit(?:ted)?|submissions?|hand(?:ed)?[-\s]?in|last\s+day\s+to|remises?|remettre|rendre|date\s+limite|examens?|intra|abandon|soumettre|soumissions?|abgabe(?:n|termin|frist)?|frist(?:en)?|einreich(?:en|ung)|klausur(?:en)?|pr[üu]fung(?:en)?|a[bn]meldung)(?-u:\b)|[ée]ch[ée]ance|contr[ôo]les?(?-u:\b)|d[ée]p[ôo]ts?(?-u:\b)|截止|提交|上交|交作[业業]|测验|測驗|小测|小測|考试|考試|期中|退课|退課|退选|退選",
    )
});

/// After such a word: a stretch of days, or something that isn't the test itself.
static NO_DEADLINE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^(?:\s+(?:breaks?|recess|vacation|holidays?|periods?|weeks?|season|reviews?|preparation)(?-u:\b)|[周週])",
    )
});

/// Words between a date and the words it belongs to ("Quiz 1 is on", "Last class:").
static ONLY_LINKS: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^(?:[\s:：()（）\-–—#.~*_]|(?-u:\b)(?:is|are|will|be|held|on|by|at|in|the|of|for|no|week|\d{1,2})(?-u:\b)|日期|时间|時間|是|为|為|在|于|於)*$",
    )
});

/// What a first class, a last class or a row of the schedule is called.
static CLASS: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:first|last|class(?:es)?|lectures?|tutorials?|seminars?|labs?|sessions?|meetings?|instruction|teaching|week\s+of|begins?|beginning|starts?|starting|ends?|cours|rentr[ée]e|d[ée]but|fin|premi[eè]re?|derni[eè]re?|reprise|s[ée]ances?|vorlesung(?:en|sbeginn|sende)?|sitzung(?:en)?|veranstaltung(?:en)?|termin|beginn(?:t|en)?|ende[nt]?|erste[rns]?|letzte[rns]?)(?-u:\b)|开课|開課|上课|上課|结课|結課|首次|第一次|最后|最後",
    )
});

/// A break that takes a whole week. ("Midterm week" and "Spring Week 5" have classes.)
static BREAK_WEEK: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:(?:reading|study)\s+(?:weeks?|breaks?|recess)|(?:mid-?\s?)?(?:term|semester|session)\s+(?:breaks?|recess)|(?:fall|autumn|spring)\s+(?:breaks?|recess)|half[-\s]term|(?:break|recess)\s+week|weeks?\s+off|semaines?\s+de\s+(?:lecture|cong[ée]s?|rel[âa]che)|lesewoche|vorlesungsfreie\s+woche|(?:herbst|pfingst)(?:pause|ferien|woche))(?-u:\b)|阅读周|閱讀週",
    )
});

/// Of these, the ones some schools give a day or two ("Fall break: Friday, October 16").
static SHORT_BREAK: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(?:fall|autumn|spring)\s+(?:breaks?|recess)$"));

/// A break's name that only dates something else: "the week after reading week", "before
/// Thanksgiving", "阅读周后".
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?-u:\b)(?:after|before|following|follows|since|until|till|preceding|precedes|prior\s+to|apr[èe]s|avant|depuis|jusqu['’][àa])\s+",
        r"(?:(?:the|our|your|this|la|le|les|notre)\s+|l['’])?(?:(?:fall|autumn|winter|spring|mid-?\s?term|reading|study|term|semester|christmas|easter|summer)\s+)*",
        r"(?:weeks?|breaks?|recess|vacations?|holidays?|half[-\s]term|thanksgiving|easter|christmas|semaines?\s+de\s+(?:lecture|cong[ée]s?|rel[âa]che)|vacances|rel[âa]che)(?-u:\b)",
        r"|(?:阅读周|閱讀週|假期|放假)\s*(?:之?[前后後])",
    ))
});

/// A cell that names a piece of work after a break: "Reading week reflection", "5%". ("Reading
/// week" and "Essay 1" may be two cells, with a tab or a line's end between them.)
static WORK_IN_A_BREAK: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:(?:fall|autumn|winter|spring|mid-?\s?term|reading|study) +)*(?:weeks?|breaks?|recess|holidays?) +(?:reflections?|journals?|quiz(?:zes)?|tests?|papers?|essays?|reports?|posts?|responses?|exercises?|surveys?|assignments?|homework) *[\t|]",
    )
});

/// Any word for days without class. Wider than the scan's keywords: what it finds may also be
/// about something else ("loops and break statements"). "No tutorials" isn't one: the lectures
/// go on.
static BREAK_WORD: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:breaks?|recess|vacations?|holidays?|closed|closure|no\s+(?:class(?:es)?|lectures?|teaching|instruction|meetings?|school|sessions?)|class(?:es)?\s+(?:is\s+|are\s+)?cancell?ed|(?:do|does|will)\s+not\s+meet|(?:do|does|wo)n['’]t\s+meet|study\s+(?:weeks?|days?)|reading\s+(?:weeks?|days?)|day\s+off|days\s+off|week\s+off|thanksgiving|easter|good\s+friday|labou?r\s+day|family\s+day|remembrance\s+day|christmas|new\s+year|vacances|pause|pas\s+de\s+cours|rel[âa]che|semaines?\s+de\s+lecture|pas\s+d(?:e\s+|['’])(?:s[ée]ance|s[ée]minaire|atelier|classe|rencontre)|lesewoche|vorlesungsfrei(?:e[rnsm]?)?|keine?\s+(?:vorlesung|sitzung|veranstaltung|seminar|lehrveranstaltung|unterricht)(?:en)?|feiertag|ferien|(?:weihnachts|herbst|oster|pfingst)(?:pause|ferien|woche)|entf[äa]llt)(?-u:\b)|(?-u:\b)cong[ée]s?|(?-u:\b)f[ée]ri[ée]s?|阅读周|閱讀週|放假|停课|停課|假期|寒假|春假|休息|国庆|國慶|中秋",
    )
});

/// Words that go with a break's name and say nothing of their own.
static BREAK_FILLER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:fall|autumn|winter|spring|reading|study|mid-?term|the|and|or|university|campus|college|is|on|from|to|all|week|wk|semaine|woche|kw|lectures?|tutorials?|seminars?|labs?|class(?:es)?|no)(?-u:\b)",
    )
});

/// A week's number at the start of a row (or of a heading or a list's line), with what may stand
/// before the row's own date.
static BEFORE_OWN_DATE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^[\s|#*_+•·–—-]*(?:(?:(?:week|wk|semaine|(?:semester|vorlesungs)?woche)\s*[-–—.:#]?\s*)?\d{1,2}(?-u:\b)|第\s*\d{1,2}\s*[周週])(?:\*\*|__)?(?:[\s|:：.,·()（）\-–—]|(?-u:\b)(?:week|of|the|starting|starts|beginning|begins|from|du|le)(?-u:\b))*$",
    )
});

/// The week's number a row starts with.
static BEFORE_OWN_DATE_START: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^[\s|#*_+•·–—-]*(?:(?:week|wk|semaine|(?:semester|vorlesungs)?woche)\s*[-–—.:#]?\s*\d{1,2}(?-u:\b)|第\s*\d{1,2}\s*[周週])",
    )
});

/// A column that holds each week's own date.
static DATE_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:dates?|days?|when|week\s+of|mon(?:day)?s?|tue(?:s(?:day)?)?s?|wed(?:nesday)?s?|thu(?:rs(?:day)?)?s?|fri(?:day)?s?|lectures?|class(?:es)?|jours?|datum|tage?|termine?)(?-u:\b)|日期|时间|時間",
    )
});

/// A heading cell that makes a line the heading of a schedule.
static SCHEDULE_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^[\s*_]*(?:(?:week|wk|dates?|semaine|sem|woche|datum)(?-u:\b)|日期|周次|[周週][\s*_]*$)",
    )
});

/// The column of the weeks' numbers.
static WEEK_COLUMN: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^[\s*_#]*(?:(?:week|wk|semaine|sem|(?:semester|vorlesungs)?woche)(?-u:\b)[\s.*_#]*(?:no\.?|nr\.?|number|num[ée]ro|n°)?|周次|[周週]数?|週數)[\s.*_#]*$",
    )
});

/// A column of dates, as the heading before the weeks' numbers.
static DAYS_COLUMN: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)^[\s*_]*(?:days?|dates?|week\s+of|jours?|datum|tage|日期)[\s*_]*$")
});

/// Whether a cell is only the heading over a column of dates.
pub(super) fn is_days_column(cell: &str) -> bool {
    DAYS_COLUMN.is_match(cell)
}

/// A cell that holds only a week's number.
static NUMBER_CELL: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^[\s*_]*(?:(?:week|wk|semaine|sem\.?|woche)\s*)?(?P<n>\d{1,2})[\s.*_)]*$|^\s*第\s*(?P<zh>\d{1,2})\s*[周週]\s*$",
    )
});

/// The first cell of a one-cell-per-line row: only a week's number, or a dash for none.
static FIRST_CELL: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)^\s*(?:(?:(?:week|wk)\s*)?\d{1,2}|第\s*\d{1,2}\s*[周週]|[-–—])\s*$")
});

/// The cells of a schedule row or heading (byte ranges, trimmed): split at bars, else at tabs,
/// else at line ends when the first line is only a number, a date before one, or a break's name
/// before a date, else at wide gaps.
fn cells(text: &str) -> Vec<Range<usize>> {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    let one_a_line =
        FIRST_CELL.is_match(first) || lines.next().is_some_and(|next| heads_cells(first, next));
    cells_by(text, one_a_line)
}

/// Whether a row with one cell a line starts with its date: the next cell is its week's number,
/// a dash for none, or the words of a break. Those can also stand first, before the date.
fn heads_cells(first: &str, next: &str) -> bool {
    if names_break(first) == Some(true) && is_any_date_cell(next) {
        return true;
    }
    (FIRST_CELL.is_match(next) || cell_number(next).is_some() || names_break(next) == Some(true))
        && is_any_date_cell(first)
}

/// The orders in which a material may write "13.10.2026".
const ORDERS: [Option<NumericOrder>; 3] = [
    None,
    Some(NumericOrder::MonthFirst),
    Some(NumericOrder::German),
];

/// Whether a cell is a date, in whatever order the material writes it.
fn is_any_date_cell(cell: &str) -> bool {
    ORDERS.iter().any(|order| is_date_cell(cell, *order))
}

/// A line without the spaces around it. The tabs before its first words stay where it has others:
/// they are the empty cells at the start of a table's row ("", "2", "Sept 15" below "Unit 1").
pub(super) fn row_of(line: &str) -> &str {
    let line = line.trim_end();
    let words = line.trim_start();
    match line.find('\t') {
        Some(tab) if words.contains('\t') => &line[tab.min(line.len() - words.len())..],
        _ => words,
    }
}

/// A line below the heading of a table: one date behind empty cells is a row of it, too.
pub(super) fn row_below(line: &str) -> &str {
    match row_of(line) {
        row if line.starts_with('\t') && !row.is_empty() && !row.contains('\t') => line.trim_end(),
        row => row,
    }
}

/// The cells of a row of the table with these `headings`: also one a line.
fn row_cells(row: &str, headings: Option<&[String]>) -> Vec<Range<usize>> {
    let one_a_line = headings.is_some_and(|headings| headings.len() == row.lines().count());
    if one_a_line {
        return cells_by(row, true);
    }
    let mut cells = cells(row);
    let Some(headings) = headings.filter(|headings| headings.len() != cells.len()) else {
        return cells;
    };
    let week = week_column(headings);
    let number_at = |cells: &[Range<usize>], at: usize| {
        let cell = cells.get(at).map(|cell| &row[cell.clone()]);
        cell.and_then(cell_number).is_some()
    };
    let has_its_number = |cells: &[Range<usize>]| week.is_some_and(|at| number_at(cells, at));
    if row.contains('|') {
        // The bar after an empty first cell looks like one that opens the row.
        let opens = row.trim_start().starts_with('|') && cells.len() < headings.len();
        let empty = 0..0;
        let with_first = [&[empty], &cells[..]].concat();
        if opens && (has_its_number(&with_first) || !row.trim_end().ends_with('|')) {
            return with_first;
        }
    } else if row.contains('\t') {
        // The empty cells at a row's end are left out, those at its start aren't. (A row that has
        // its number in its place has none there.)
        if cells.len() < headings.len() && (row.starts_with('\t') || has_its_number(&cells)) {
            cells.resize(headings.len(), row.len()..row.len());
        } else if row.starts_with('\t') && cells.len() > headings.len() {
            // A table that is indented below its heading. Not where the dates are in place without
            // that: a column further on has no heading.
            let is_date = |at: usize| {
                let cell = cells.get(at).map(|cell| &row[cell.clone()]);
                cell.is_some_and(is_any_date_cell)
            };
            let dated = |by: usize| {
                let columns = headings.iter().enumerate();
                let dated = columns.filter(|(at, h)| DATE_HEADING.is_match(h) && is_date(at + by));
                dated.count()
            };
            if dated(1) >= dated(0) {
                cells.remove(0);
            }
        }
    }
    cells
}

/// Whether a row calls off only a part of the course beside its classes: it says "No meeting" below
/// "Tutorial", or "no seminar" behind another topic ("Lecture as usual, no seminar").
pub(super) fn calls_off_a_part(
    row: &str,
    headings: Option<&[String]>,
    order: Option<NumericOrder>,
) -> bool {
    static PART: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^no\s+(?:seminar|workshop)s?$"));
    let names = names_of_days_off(row);
    let Some(start) = names.iter().map(|name| name.start).min() else {
        return false;
    };
    let before = without_dates(row[..start].to_string(), order);
    let has_topic = || {
        FILLER
            .replace_all(&before, " ")
            .contains(char::is_alphabetic)
    };
    let is_part = |name: &Range<usize>| PART.is_match(&row[name.clone()]);
    if names.iter().all(is_part) && has_topic() {
        return true;
    }
    let cells = row_cells(row, headings);
    let Some(columns) = headings.filter(|headings| headings.len() == cells.len()) else {
        return false;
    };
    // (Not "Lecture / Lab".)
    let is_beside = |heading: &str| {
        let rest = BESIDE_CLASSES.replace_all(heading, " ");
        rest != heading && !rest.contains(char::is_alphabetic)
    };
    names.iter().all(|name| {
        let at = cells.iter().position(|cell| cell.contains(&name.start));
        at.is_some_and(|at| is_beside(&columns[at]))
    })
}

/// The statements of a schedule row: the sentences of its cells.
pub(super) fn row_statements(row: &str, headings: Option<&[String]>) -> Vec<Range<usize>> {
    let cells = row_cells(row, headings).into_iter();
    let statements = cells.flat_map(|cell| {
        let of = move |sentence: &str| {
            let at = sentence.as_ptr() as usize - row.as_ptr() as usize;
            at..at + sentence.len()
        };
        sentences(&row[cell])
            .into_iter()
            .map(of)
            .collect::<Vec<_>>()
    });
    statements.collect()
}

/// The heading of the column that a date of a row is in.
pub(super) fn heading_of<'h>(
    row: &str,
    headings: Option<&'h [String]>,
    mention: &DateMention,
) -> Option<&'h str> {
    let cells = row_cells(row, headings);
    let columns = headings.filter(|headings| headings.len() == cells.len())?;
    let at = cells.iter().position(|cell| holds(cell, mention))?;
    Some(&columns[at])
}

/// The cells of a table's heading as the material writes it.
pub(super) fn heading_cells(heading: &str) -> Option<Vec<String>> {
    let heading = row_of(heading);
    let cells = cells_by(heading, true);
    (cells.len() > 1).then(|| {
        cells
            .into_iter()
            .map(|cell| heading[cell].to_string())
            .collect()
    })
}

/// The week's number by the table's own column for it, wherever that is ("Sep 8–11 | 1 |
/// Soap" under "Days | Week | Topic"); in a row without cells, right after the dates it opens
/// with.
pub(super) fn week_cell(row: &str, headings: Option<&[String]>) -> Option<u32> {
    static AFTER_DATES: LazyLock<Regex> =
        LazyLock::new(|| regex(r"^[\s|]*(?P<n>\d{1,2})(?:[\s|]|$)"));
    let headings = headings?;
    let column = week_column(headings)?;
    let cells = row_cells(row, Some(headings));
    if cells.len() > 1 {
        return cell_number(&row[cells.get(column)?.clone()]);
    }
    let first = dates_in(row, None).into_iter().next()?;
    let opens = !row[..first.range.start].chars().any(char::is_alphanumeric);
    if !(opens && column == 1 && DATE_HEADING.is_match(&headings[0])) {
        return None;
    }
    let number = AFTER_DATES.captures(&row[first.range.end..])?;
    number["n"].parse().ok()
}

/// Whether a line below a table's `header` is the heading of another table ("Lab | Held on |
/// Topic"): several cells with words, also where the week's number would stand, and none with a
/// number or a day. (A unit's name has the row for itself, or a number: "Part II | Fire". The
/// week's second class has no words there.)
pub(super) fn heads_another_table(row: &str, header: &str) -> bool {
    static ROMAN: LazyLock<Regex> = LazyLock::new(|| regex(r"(?-u:\b)[IVX]+(?-u:\b)"));
    let Some(headings) = headings(header) else {
        return false;
    };
    let cells = row_cells(row, Some(&headings));
    let has_words = |cell: &Range<usize>| row[cell.clone()].contains(char::is_alphabetic);
    let week = week_column(&headings).and_then(|at| cells.get(at));
    cells.iter().filter(|cell| has_words(cell)).count() > 1
        && week.is_some_and(has_words)
        && !row.contains(char::is_numeric)
        && !ROMAN.is_match(row)
}

/// Whether a row of the table with these `headings` is none of its weeks, as it may stand right
/// below them: a unit's name with nothing beside it, or a row with an empty cell for the week's
/// number ("Sept 1", "", "Orientation").
pub(super) fn comes_before_weeks(row: &str, headings: &[String]) -> bool {
    if week_cell(row, Some(headings)).is_some() {
        return false;
    }
    let cells = row_cells(row, Some(headings));
    let is_filled = |cell: &&Range<usize>| row[(*cell).clone()].contains(char::is_alphanumeric);
    let week = week_column(headings).and_then(|at| cells.get(at));
    cells.iter().filter(is_filled).count() == 1 || week.is_some_and(|week| !is_filled(&week))
}

/// Whether a row of the schedule with these `headings` has a date of its own and no number of a
/// week: the week's second class ("", "Sept 10", "Ash"), or a row that lost its first cell. Not one
/// that says there is no class. In a table without headings only an empty first cell shows a row.
pub(super) fn is_dated_without_number(
    row: &str,
    headings: Option<&[String]>,
    order: Option<NumericOrder>,
) -> bool {
    if !headings.map_or(row.starts_with('\t'), |columns| !lists_work(columns))
        || row_number(row, headings).is_some()
        || says_no_classes(row, order)
        || names_days_off(row).is_some_and(|named| named.own)
    {
        return false;
    }
    // (Of a row whose other cells are empty the file has the date alone, in the first column.)
    let is_first = || headings.is_some_and(|columns| DATE_HEADING.is_match(&columns[0]));
    let found = week_dates(row, headings, order);
    !found.dates.is_empty() && (found.own || is_first() && is_date_cell(row, order))
}

type DayNames = [&'static str; 7];

/// The weekdays from Monday on, in the languages whose short names are known ("Th", "jeu.", "Do").
const WEEKDAYS: [DayNames; 3] = [
    [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ],
    [
        "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche",
    ],
    [
        "montag",
        "dienstag",
        "mittwoch",
        "donnerstag",
        "freitag",
        "samstag",
        "sonntag",
    ],
];

/// The words of a row of the schedule, in lower case and without its dates.
pub(super) struct RowWords {
    cells: Vec<CellWords>,
}

struct CellWords {
    /// Its place in the row, where only cells at the end are missing.
    at: usize,
    /// Under a heading for work ("Homework").
    of_work: bool,
    /// The weekday of a date in it.
    weekday: Option<Weekday>,
    /// Up to a colon, a comma, a dash or a bracket each.
    parts: Vec<Vec<String>>,
}

impl RowWords {
    /// Without the cells about the readings, the place or the teacher of the class.
    pub(super) fn of(
        row: &str,
        headings: Option<&[String]>,
        order: Option<NumericOrder>,
    ) -> RowWords {
        static PART: LazyLock<Regex> = LazyLock::new(|| regex(r"[:：,，;；(（\[–—]|\s-\s"));
        static DETAILS: LazyLock<Regex> = LazyLock::new(|| {
            regex(concat!(
                r"(?i)(?-u:\b)(?:rooms?|locations?|places?|where|buildings?|times?|instructors?|lecturers?|teachers?|prof(?:essor)?s?|speakers?|staff|who",
                r"|salles?|local|lieu|heures?|enseignante?s?|raum|ort|uhrzeit|zeit|dozent(?:in)?)(?-u:\b)|教室|地[点點]|[時时][间間]|教[师師]|老[师師]|主[讲講]",
            ))
        });
        let cells = row_cells(row, headings);
        let columns = headings.filter(|headings| headings.len() == cells.len());
        let is_about =
            |at: usize, what: fn(&str) -> bool| columns.is_some_and(|all| what(&all[at]));
        let is_detail = |heading: &str| names_readings(heading) || DETAILS.is_match(heading);
        let cells = cells.into_iter().enumerate();
        let cells = cells.filter(|(at, _)| !is_about(*at, is_detail));
        let cells = cells.map(|(at, cell)| {
            let text = row[cell].to_lowercase();
            let mut dates = dates_in(&text, order).into_iter();
            let weekday = dates.find_map(|date| date.start.weekday);
            let text = without_dates(text, order);
            let words = |part: &str| -> Vec<String> {
                let words = part.split(|c: char| !c.is_alphanumeric());
                let words = words.filter(|word| !word.is_empty());
                words.map(str::to_string).collect()
            };
            CellWords {
                at,
                of_work: is_about(at, heads_work),
                weekday,
                parts: PART.split(&text).map(words).collect(),
            }
        });
        RowWords {
            cells: cells.collect(),
        }
    }

    /// What the cells of the week's second row say, and its `numbered` row doesn't, to find rows that
    /// say the same: the words of each one up to a colon, a comma, a dash or a bracket, without
    /// numbers and weekdays. Nothing for a cell that only names the class ("Lecture 5", "Seminar:
    /// Maps", "continued"). A cell about work counts where the others are empty.
    ///
    /// `on`, `its_day`: the weekdays that the two rows are on. "Th" is a weekday where both rows name
    /// theirs in that column: "TU" below "LE" is a tutorial, also on a Tuesday.
    pub(super) fn says_beside(
        &self,
        on: Weekday,
        numbered: &RowWords,
        its_day: Weekday,
    ) -> Vec<String> {
        let mut said = self.says(on, numbered, its_day);
        if !said.is_empty() {
            let known = numbered.says(its_day, self, on);
            said.retain(|said| !known.contains(said));
        }
        said
    }

    fn says(&self, on: Weekday, other: &RowWords, its_day: Weekday) -> Vec<String> {
        let said = self.cells.iter().filter_map(|cell| {
            let beside = other.cells.iter().find(|beside| beside.at == cell.at);
            let names_its_day = |names: &DayNames| {
                beside.is_some_and(|beside| {
                    beside.weekday == Some(its_day) || beside.names(its_day, names)
                })
            };
            // ("TU" behind "Tue, Sep 8" isn't the day again.)
            let names = WEEKDAYS.iter().filter(|_| cell.weekday.is_none());
            let names = names.filter(|names| cell.names(on, names) && names_its_day(names));
            let names: Vec<&DayNames> = names.collect();
            let is_day = |word: &str| names.iter().any(|names| is_name_of(word, on, names));
            cell.says(is_day).map(|said| (cell.of_work, said))
        });
        let (work, others): (Vec<_>, Vec<_>) = said.partition(|(of_work, _)| *of_work);
        let said = if others.is_empty() { work } else { others };
        said.into_iter()
            .map(|(_, said)| said)
            .filter(|said| !said.iter().all(|word| only_names_class(word)))
            .map(|said| said.join(" "))
            .collect()
    }
}

impl CellWords {
    /// Whether a word of the cell names this day, with one of these `names`.
    fn names(&self, on: Weekday, names: &DayNames) -> bool {
        let mut words = self.parts.iter().flatten();
        words.any(|word| is_name_of(word, on, names))
    }

    /// The words of its first part that has any. A letter counts where it is the name of the class
    /// ("T", "T session"), not in "Lab A".
    fn says(&self, is_day: impl Fn(&str) -> bool) -> Option<Vec<String>> {
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
            regex(concat!(
                r"(?i)^(?:\d+[a-z]{0,2}|[ivx]+|am|pm|uhr|weeks?|wk|woche|semaine",
                r"|(?:mon|tues?|wed(?:nes)?|thu(?:rs?)?|fri|sat(?:ur)?|sun)(?:day)?s?|(?:lun|mar|mercre|jeu|vendre|same)di|dimanche",
                r"|(?:mon|diens|donners|frei|sams|sonn)tag|mittwoch)$|第|[周週星]期?[一二三四五六日天]|[\d一二三四五六七八九十]+[次回]?",
            ))
        });
        let said = self.parts.iter().map(|part| {
            let words = part.iter().filter(|word| !is_day(word));
            let words = words.map(|word| NUMBER.replace_all(word, "").into_owned());
            let mut words: Vec<String> = words.filter(|word| !word.is_empty()).collect();
            let is_named = |rest: &[String]| rest.iter().all(|word| only_names_class(word));
            if !words.get(1..).is_some_and(is_named) {
                words.retain(|word| !matches!(word.as_bytes(), [b'a'..=b'z']));
            }
            words
        });
        let mut said = said.filter(|part| !part.is_empty());
        said.next()
    }
}

/// Whether a word is the name of this weekday or its beginning, or a letter for it ("T" and "R").
fn is_name_of(word: &str, on: Weekday, names: &DayNames) -> bool {
    names[on.num_days_from_monday() as usize].starts_with(word)
        || names == &WEEKDAYS[0] && matches!((word, on), ("r", Weekday::Thu) | ("u", Weekday::Sun))
}

/// Whether a word says no more than that there is a class, or that it goes on: "lecture", "part",
/// "continued". ("习题课" is a class of its own kind.)
pub(super) fn only_names_class(word: &str) -> bool {
    static CLASS: LazyLock<Regex> = LazyLock::new(|| {
        let more = concat!(
            "parts?|chapters?|lessons?|topics?|s[ée]minaires?|chapitres?|le[çc]ons?|kapitel|lektion|thema|teil",
            "|continued|cont|contd|suite|fortsetzung|[讲講章续續]|[上讲講授][课課]",
        );
        regex(&format!("(?i)^(?:{CLASS_NAMES}|{more})$"))
    });
    CLASS.is_match(word)
}

/// The column of the weeks' numbers.
pub(super) fn week_column(headings: &[String]) -> Option<usize> {
    headings.iter().position(|h| WEEK_COLUMN.is_match(h))
}

/// Whether a heading cell names the column of the weeks' numbers.
pub(super) fn is_week_heading(cell: &str) -> bool {
    WEEK_COLUMN.is_match(cell)
}

/// Whether a heading cell names a column of dates.
pub(super) fn is_date_heading(cell: &str) -> bool {
    DATE_HEADING.is_match(cell) && !DEADLINE.is_match(cell)
}

/// The cells of a line that heads a table of weeks: several, without a number, one of them for
/// the weeks' numbers.
pub(super) fn table_heading(line: &str) -> Option<Vec<String>> {
    let cells = cells(line);
    if cells.len() < 2 || line.chars().any(char::is_numeric) {
        return None;
    }
    let headings: Vec<String> = cells.into_iter().map(|c| line[c].to_string()).collect();
    week_column(&headings).is_some().then_some(headings)
}

/// Lines of running text at least this long may be cut by the page rather than by the writer.
const WRAPPED_CHARS: usize = 45;
/// Context kept on each side of a quote.
const CONTEXT_CHARS: usize = 200;

/// Whether the statement in `line` may go on in the next one: a long line of running text that
/// no punctuation ends.
pub(super) fn runs_on(line: &str) -> bool {
    let line = line.trim_end();
    line.chars().count() >= WRAPPED_CHARS
        && cells(line).len() == 1
        && !line.ends_with(['.', '!', '?', ':', ';', '。', '；', '：'])
}

/// Whether a line starts something of its own: a list item, a heading or a table row.
fn starts_anew(line: &str) -> bool {
    static MARK: LazyLock<Regex> =
        LazyLock::new(|| regex(r"^\s*(?:[-–—*+•·#>|]|\d{1,2}[.)]\s|\*\*)"));
    line.trim().is_empty() || MARK.is_match(line) || cells(line).len() > 1
}

/// Whether the statement in `line` goes on in `next`, the line below it. "October 26–30: Reading
/// week, no classes" may be one wide cell of a web table: it has its days, and a date alone below
/// it is the next row's.
fn goes_on_in(line: &str, next: &str) -> bool {
    static OPEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:[,&(/–—-]|(?-u:\b)(?:and|or|on|of|from|to|until|et|ou|le|du|au|und|oder|am|vom|bis)(?-u:\b)|和|及|或)\s*$",
        )
    });
    let has_its_days = || {
        let own = sentences(line).pop().unwrap_or_default();
        let mut dates = ORDERS.iter().flat_map(|order| dates_in(own, *order));
        names_break(own) == Some(true) && dates.next().is_some() && !OPEN.is_match(own)
    };
    let next_row = || is_any_date_cell(next.lines().next().unwrap_or_default());
    runs_on(line) && !starts_anew(next) && !(next_row() && has_its_days())
}

/// How many of `lines`, from the first one, are one wrapped line of running text; a line that
/// `starts_row` isn't.
pub(super) fn wrapped(lines: &[&str], starts_row: impl Fn(&str) -> bool) -> usize {
    let more = lines
        .windows(2)
        .take_while(|pair| goes_on_in(pair[0], pair[1]) && !starts_row(pair[1]));
    1 + more.count()
}

/// The sentences of one line of running text.
pub(super) fn sentences(line: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut from = 0;
    for (index, c) in line.char_indices() {
        if ends_statement(line, index, c) {
            sentences.push(line[from..index + c.len_utf8()].trim());
            from = index + c.len_utf8();
        }
    }
    sentences.push(line[from..].trim());
    sentences.retain(|sentence| !sentence.is_empty());
    sentences
}

/// The statement a quote is part of, in the words of the material around it.
pub(super) fn statement(before: &str, quote: &str, after: &str) -> String {
    let skip = before.chars().count().saturating_sub(CONTEXT_CHARS);
    let from = before.char_indices().nth(skip).map_or(0, |(at, _)| at);
    let mut lead = &before[from..];
    for (index, c) in before.char_indices().skip(skip) {
        let cut = if c == '\n' {
            let line = before[..index].lines().next_back().unwrap_or_default();
            let next = before[index + 1..].lines().next().unwrap_or(quote);
            !goes_on_in(line, next)
        } else {
            ends_statement(before, index, c)
        };
        if cut {
            lead = &before[index + c.len_utf8()..];
        }
    }
    let mut tail = after;
    for (index, c) in after.char_indices().take(CONTEXT_CHARS) {
        let whole_line = || {
            let start = lead.rfind('\n').map_or(lead, |at| &lead[at + 1..]);
            let line = format!("{start}{quote}{}", &after[..index]);
            line.lines().next_back().unwrap_or_default().to_string()
        };
        let cut = if c == '\n' {
            let next = after[index + 1..].lines().next().unwrap_or_default();
            !goes_on_in(&whole_line(), next)
        } else {
            ends_statement(after, index, c)
        };
        if cut {
            tail = &after[..index];
            break;
        }
    }
    let end = tail
        .char_indices()
        .nth(CONTEXT_CHARS)
        .map_or(tail.len(), |(at, _)| at);
    format!("{lead}{quote}{}", &tail[..end])
}

fn cells_by(text: &str, one_a_line: bool) -> Vec<Range<usize>> {
    static BAR: LazyLock<Regex> = LazyLock::new(|| regex(r"\|"));
    static TAB: LazyLock<Regex> = LazyLock::new(|| regex(r"\t"));
    static LINE: LazyLock<Regex> = LazyLock::new(|| regex(r"\n"));
    static GAP: LazyLock<Regex> = LazyLock::new(|| regex(r" {2,}"));
    let separator: &Regex = if text.contains('|') {
        &BAR
    } else if text.contains('\t') {
        &TAB
    } else if text.contains('\n') && one_a_line {
        &LINE
    } else {
        &GAP
    };
    let mut cells = Vec::new();
    let mut from = 0;
    for found in separator.find_iter(text) {
        cells.push(from..found.start());
        from = found.end();
    }
    cells.push(from..text.len());
    // A bar may open and close the row.
    if text.contains('|') {
        let blank = |cell: &Range<usize>| text[cell.clone()].trim().is_empty();
        if cells.len() > 1 && blank(&cells[0]) {
            cells.remove(0);
        }
        if cells.len() > 1 && cells.last().is_some_and(blank) {
            cells.pop();
        }
    }
    let trimmed = cells.into_iter().map(|cell| {
        let cut = &text[cell.clone()];
        let start = cell.start + (cut.len() - cut.trim_start().len());
        start..start.max(cell.start + cut.trim_end().len())
    });
    trimmed.collect()
}

/// The headings of the table a row belongs to, from the text before it: the nearest line
/// without a number whose cells head a schedule, or "Week" alone and the lines after it (one
/// cell a line).
pub(super) fn headings(before: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = before.lines().collect();
    (0..lines.len())
        .rev()
        .find_map(|at| headings_at(&lines, at))
}

/// `headings` for this `row`: a line without cells ("Week 1: Clay (Sept 8)") has none from a
/// table, nor has one that names its week ("Week 1", "Clay", "Sept 8") from a table that has ended.
pub(super) fn headings_of(row: &str, before: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = before.lines().collect();
    let found = |at: usize| headings_at(&lines, at).map(|headings| (at, headings));
    let (at, headings) = (0..lines.len()).rev().find_map(found)?;
    let has_cells = |text: &str| text.contains(['|', '\t']);
    let is_line = !has_cells(row) && !row.trim().contains('\n');
    let goes_on = || !is_line && !(has_ended(&lines[at + 1..]) && names_its_week(row));
    (!has_cells(lines[at]) || goes_on()).then_some(headings)
}

/// Whether the table whose heading stands above these lines has ended: a blank line comes after its
/// rows. (One right below the heading says nothing.)
pub(super) fn has_ended(below: &[&str]) -> bool {
    let mut are_blank = below.iter().map(|line| line.trim().is_empty());
    let has_rows = are_blank.by_ref().any(|is_blank| !is_blank);
    has_rows && are_blank.any(|is_blank| is_blank)
}

/// Whether a row says itself which week it is of: "Week 3", not only "3".
pub(super) fn names_its_week(row: &str) -> bool {
    BEFORE_OWN_DATE_START.is_match(row)
}

/// The line above a schedule in the text before one of its rows ("Lab schedule"): above its
/// heading, or above its first row.
pub(super) fn title(before: &str) -> Option<&str> {
    let lines: Vec<&str> = before.lines().collect();
    let heads = |at: &usize| headings_at(&lines, *at).is_some();
    let heading = (0..lines.len()).rev().find(heads);
    title_at(&lines, heading.unwrap_or(lines.len()))
}

/// The line above the schedule whose heading, or one of whose rows, is at `at`.
pub(super) fn title_at<'a>(lines: &[&'a str], at: usize) -> Option<&'a str> {
    let is_row = |line: &&str| {
        let is_table = line.contains(['|', '\t']) || DAYS_COLUMN.is_match(line);
        line.is_empty() || is_table || row_number(line, None).is_some()
    };
    let mut above = lines[..at].iter().rev().map(|line| line.trim());
    let title = above.find(|line| !is_row(line))?;
    // "Dec 9 (week 14): Lab report 5 due" is a point of another list.
    let is_point = week_number(title).is_some() && !dates_in(title, None).is_empty();
    if is_point {
        return None;
    }
    (title.chars().count() <= MAX_TITLE_CHARS && !title.ends_with(['.', '。'])).then_some(title)
}

/// The line right above a list, or above its headings, by the text before its first row: its
/// title, or the end of what stands before it.
pub(super) fn line_above(before: &str) -> Option<&str> {
    let lines: Vec<&str> = before.lines().collect();
    let filled = |lines: &[&str]| lines.iter().rposition(|line| !line.trim().is_empty());
    let last = filled(&lines)?;
    let is_row = |line: &str| line.contains(['|', '\t']) || row_number(line, None).is_some();
    let heads = |at: &usize| {
        let cells = headings_at(&lines, *at).map_or(0, |cells| cells.len());
        let rows = lines[*at..=last].iter().filter(|l| !l.trim().is_empty());
        cells > 0 && (rows.clone().count() == 1 || rows.count() == cells)
    };
    let mut near = (last.saturating_sub(MAX_HEADER_CELLS)..=last).rev();
    let above = &lines[..near.find(heads).unwrap_or(last + 1)];
    let line = above[filled(above)?].trim();
    let is_line = line.chars().count() <= MAX_HEADER_CHARS && !is_row(line);
    (is_line && dates_in(line, None).is_empty()).then_some(line)
}

/// Whether a line above a list is its title, and no sentence.
pub(super) fn is_title(line: &str) -> bool {
    line.chars().count() <= MAX_TITLE_CHARS && !line.ends_with(['.', '。', ';', ','])
}

/// The headings that start at the line `at`, if any do.
pub(super) fn headings_at(lines: &[&str], at: usize) -> Option<Vec<String>> {
    let line = lines[at];
    if line.chars().count() > MAX_HEADER_CHARS || line.chars().any(char::is_numeric) {
        return None;
    }
    let in_line: Vec<String> = cells(line)
        .into_iter()
        .map(|cell| line[cell].to_string())
        .collect();
    if !in_line.iter().any(|cell| SCHEDULE_HEADING.is_match(cell)) {
        return None;
    }
    if in_line.len() > 1 {
        return Some(in_line);
    }
    let is_heading =
        |line: &&str| !line.is_empty() && cell_number(line).is_none() && !is_any_date_cell(line);
    // "Week" / "Date" / "Topic": at "Date", the heading began further up.
    let above = lines[..at].iter().rev().map(|line| line.trim());
    let mut above = above.take(MAX_HEADER_CELLS).take_while(is_heading);
    if above.any(|line| WEEK_COLUMN.is_match(line)) {
        return None;
    }
    // "Days" / "Week" / "Topic": the weeks' days come first.
    let days_first = at > 0 && WEEK_COLUMN.is_match(line) && DAYS_COLUMN.is_match(lines[at - 1]);
    let at = at - usize::from(days_first);
    let alone: Vec<String> = lines[at..]
        .iter()
        .take(MAX_HEADER_CELLS)
        .map(|line| line.trim())
        .take_while(is_heading)
        .map(str::to_string)
        .collect();
    (alone.len() > 1).then_some(alone)
}

/// Whether one of a table's columns is for the weeks' numbers.
pub(super) fn heads_week(headings: &[String]) -> bool {
    headings.iter().any(|heading| WEEK_COLUMN.is_match(heading))
}

/// The dates of a schedule row that may be its week's.
pub(super) struct WeekDates {
    pub dates: Vec<DateMention>,
    /// They are the row's own: in its date column, right after its number, or a cell by
    /// themselves. Else they only occur in its words ("Week 1: Introduction, tutorials start
    /// Sept 17").
    pub own: bool,
    /// By when something is due, where that stands right after the number: "Week | Due | Topic".
    pub due: Option<DateMention>,
}

/// Whether one of these headings is that of the weeks' dates.
pub(super) fn heads_dates(headings: &[String]) -> bool {
    let is_one = |heading: &String| DATE_HEADING.is_match(heading) && !heads_work(heading);
    headings.iter().any(is_one)
}

/// The dates of a schedule row that may be the start of its week: those of its own date column,
/// or right after the week's number; without any, those that aren't a deadline's.
pub(super) fn week_dates(
    row: &str,
    headings: Option<&[String]>,
    order: Option<NumericOrder>,
) -> WeekDates {
    let mentions = dates_in(row, order);
    let cells = row_cells(row, headings);
    let columns = headings.filter(|headings| headings.len() == cells.len());
    let in_deadline_column = |mention: &DateMention| {
        let cell = cells.iter().position(|cell| holds(cell, mention));
        columns
            .zip(cell)
            .is_some_and(|(columns, at)| heads_work(&columns[at]))
    };
    // ("Week | Due | Date": the day something is due may stand first.)
    let is_due =
        |mention: &&DateMention| is_after_number(row, mention) && in_deadline_column(mention);
    let due = mentions.iter().find(is_due).cloned();
    let is_after_number =
        |mention: &DateMention| is_after_number(row, mention) && !in_deadline_column(mention);
    if let Some(columns) = columns {
        let dated = |at: usize| DATE_HEADING.is_match(&columns[at]) && !heads_work(&columns[at]);
        if (0..columns.len()).any(dated) {
            // ("Final paper due Dec 8" may stand there, too.)
            let is_weeks = |at: usize, mention: &DateMention| {
                let start = cells[at].start;
                let words = &row[start..mention.range.end];
                let range = mention.range.start - start..words.len();
                let within = DateMention {
                    range,
                    ..mention.clone()
                };
                dated(at) && !is_deadline(words, &within, &CLASS)
            };
            let in_column = mentions.into_iter().filter(|mention| {
                let cell = cells.iter().position(|cell| holds(cell, mention));
                cell.is_some_and(|at| is_weeks(at, mention)) || is_after_number(mention)
            });
            return WeekDates {
                dates: in_column.collect(),
                own: true,
                due,
            };
        }
    }
    let own = |mention: &DateMention| {
        is_after_number(mention)
            || is_before_number(row, mention)
            || is_whole_cell(row, &cells, mention, columns)
            || ends_row_under_date(row, mention, headings)
    };
    let (own, others): (Vec<_>, Vec<_>) = mentions.into_iter().partition(own);
    if !own.is_empty() {
        return WeekDates {
            dates: own,
            own: true,
            due,
        };
    }
    let others = others
        .into_iter()
        .filter(|mention| !in_deadline_column(mention) && !is_deadline(row, mention, &CLASS));
    WeekDates {
        dates: others.collect(),
        own: false,
        due,
    }
}

/// German names of work, by their last part: "Übungsblatt", "Hausaufgaben", "Serie".
const GERMAN_WORK: &str = r"\b\w*(?:aufgaben?|bl[äa]tt(?:er)?|zettel|serien?|übung(?:en)?|protokolle?|testate?|leistung(?:en)?|auftr[aä]ge?)\b";

/// Whether a column is about work that is due or tests.
pub(super) fn heads_work(heading: &str) -> bool {
    is_about_work(heading) || super::forms::is_name_of_work(heading)
}

/// Whether words say that work is due, or name some that always is.
pub(super) fn is_about_work(words: &str) -> bool {
    static WORK: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?-u:\b)(?:homework|hw|assignments?|problem\s+sets?|exercises?|(?:lab|work|exercise|problem)\s*sheets?|essays?|read(?:ings?)?\s+by|devoirs?|travaux|lektüre(?:\s+bis)?|lesen\s+bis|fällig(?:keit)?|abzugeben|einzureichen|abgabedatum)(?-u:\b)|{GERMAN_WORK}|作业|作業"
        ))
    });
    DEADLINE.is_match(words) || WORK.is_match(words)
}

static TOPIC: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:topics?|subjects?|contents?|them[ea]|thèmes?|sujets?|inhalte?)(?-u:\b)|主题|主題|内容|內容",
    )
});

/// What a class, or the part of a course that one is about, is called.
const CLASS_NAMES: &str = r"(?-u:\b)(?:class(?:es)?|lectures?|sessions?|meetings?|seminars?|units?|modules?|months?|days?|cours|s[ée]ances?|unit[ée]s?|mois|jours?|vorlesung(?:en)?|sitzung(?:en)?|einheit(?:en)?|monat|tag)(?-u:\b)|[课課]|单元|單元|月";

/// Whether words name a class or a part of the course: "Lecture 5", "Chapitre 2".
pub(super) fn names_class(words: &str) -> bool {
    static CLASS: LazyLock<Regex> = LazyLock::new(|| {
        let more = r"(?-u:\b)(?:chapters?|s[ée]minaires?|chapitres?|kapitel)(?-u:\b)|[讲講章]";
        regex(&format!("(?i){CLASS_NAMES}|{more}"))
    });
    CLASS.is_match(words) || TOPIC.is_match(words)
}

/// Whether a table may list something else than classes: a column before the one of the weeks'
/// numbers has a heading that isn't known ("Component | Week | Date"), or the one right after it
/// names work or a part of the course and is dated ("Week | Tutorial | Date"; the date of "Week |
/// Date | Lab" is the week's). And none says that the rows are classes or what they are about.
pub(super) fn may_list_work(headings: &[String]) -> bool {
    static CLASS: LazyLock<Regex> = LazyLock::new(|| regex(&format!("(?i){CLASS_NAMES}")));
    let Some(week) = week_column(headings) else {
        return false;
    };
    let says = |h: &String| TOPIC.is_match(h) || CLASS.is_match(h);
    let is_open = |h: &String| h.contains(char::is_alphabetic) && !is_date_heading(h);
    let dated = headings.iter().position(|h| is_date_heading(h));
    let names_work =
        dated > Some(week + 1) && headings.get(week + 1).is_some_and(|h| names_item(h));
    (names_work || headings[..week].iter().any(is_open)) && !headings.iter().any(says)
}

/// Whether a column's heading says that its cells are pieces of work or a part of the course:
/// "Assessment", "Tutorial", "Quiz".
fn names_item(heading: &str) -> bool {
    static ITEM: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)^[\s*_]*(?:(?:assessments?|assignments?|components?|items?|activit(?:y|ies)|requirements?|tasks?|deliverables?|coursework|homework|labs?|tutorials?|leistung(?:en)?|aufgaben?|übung(?:en)?|[ée]valuations?|travaux)(?-u:\b)|作业|作業|考核|(?:{GERMAN_WORK}|praktikum|[习習][题題]|[练練][习習]|[报報]告|[测測][验驗]|[实實][验驗])[\s*_]*$)"
        ))
    });
    ITEM.is_match(heading) || super::forms::is_name_of_work(heading)
}

/// Whether a table with a column of week numbers lists work or groups, not the course's weeks:
/// "Assessment | Week | Due date", "Tutorial | Week | Date".
///
/// (One under a heading that isn't known: `may_list_work`.)
pub(super) fn lists_work(headings: &[String]) -> bool {
    let Some(week @ 1..) = week_column(headings) else {
        return false;
    };
    let only_due = headings.iter().any(|h| heads_work(h))
        && !headings
            .iter()
            .any(|h| is_date_heading(h) || TOPIC.is_match(h));
    headings[..week].iter().any(|h| names_item(h)) || only_due
}

fn holds(cell: &Range<usize>, mention: &DateMention) -> bool {
    cell.start <= mention.range.start && mention.range.start < cell.end
}

/// "Week 3 (Sept 21)", "3 | Sept 21".
pub(super) fn is_after_number(row: &str, mention: &DateMention) -> bool {
    BEFORE_OWN_DATE.is_match(&row[..mention.range.start])
}

/// "January 8 (week 1): Lines", "- Sept 8 - Week 1": the date opens the row, and the week's number
/// comes right after it.
pub(super) fn is_before_number(row: &str, mention: &DateMention) -> bool {
    static OPENING: LazyLock<Regex> =
        LazyLock::new(|| regex(r"^\s*(?:#{1,6}\s+|[-*+•·]\s+)?(?:\*\*|__)?\s*$"));
    static WEEK: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\.?(?:\*\*|__)?[\s|(（\[,:·–—-]{1,3}(?:(?:week|wk|semaine|woche)\s*\d{1,2}(?-u:\b)|第\s*\d{1,2}\s*[周週])",
        )
    });
    OPENING.is_match(&row[..mention.range.start]) && WEEK.is_match(&row[mention.range.end..])
}

/// A cell of its own, whose heading (if known) isn't about deadlines, and that no "due" before
/// it asks for.
fn is_whole_cell(
    row: &str,
    cells: &[Range<usize>],
    mention: &DateMention,
    columns: Option<&[String]>,
) -> bool {
    let Some(at) = cells.iter().position(|cell| holds(cell, mention)) else {
        return false;
    };
    let cell = &cells[at];
    let around = [
        cell.start..mention.range.start,
        mention.range.end.min(cell.end)..cell.end,
    ];
    let alone = around
        .into_iter()
        .all(|part| !row[part].chars().any(char::is_alphanumeric));
    let asked_for = row[..cell.start]
        .trim_end_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
        .ends_with("due");
    cells.len() > 1
        && alone
        && !asked_for
        && !columns.is_some_and(|columns| heads_work(&columns[at]))
}

/// The last thing in a row whose cells can't be told apart, under a last heading for dates.
fn ends_row_under_date(row: &str, mention: &DateMention, headings: Option<&[String]>) -> bool {
    let last = headings.and_then(|headings| headings.last());
    last.is_some_and(|last| DATE_HEADING.is_match(last) && !heads_work(last))
        && !row[mention.range.end..].chars().any(char::is_alphanumeric)
}

/// Whether the words beside a date say something is due or tested then, rather than what a
/// `claim` (or a schedule row) is about.
pub(super) fn is_deadline_for(claim: ClaimKind, text: &str, mention: &DateMention) -> bool {
    match claim {
        ClaimKind::FirstClass | ClaimKind::LastClass => {
            is_deadline(text, mention, &CLASS)
                || is_exam_periods(text, mention)
                || is_beside_a_break(text, mention)
        }
        ClaimKind::Break => is_return(text, mention) || is_deadline(text, mention, &BREAK_WORD),
        _ => false,
    }
}

/// "The first class after reading week is November 3": a day in the middle of the course. (The
/// last one before the winter break is the term's.)
pub(super) fn is_beside_a_break(text: &str, mention: &DateMention) -> bool {
    static BESIDE: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:(?:first|next|last|final)\s+(?:class(?:es)?|lecture|meeting|session|seminar)\s+(?:after|before|following|preceding)",
            r"|(?:premi[eè]re?|prochaine?|derni[eè]re?)\s+(?:s[ée]ance|cours|classe)\s+(?:apr[eè]s|avant))\s+",
            r"(?:(?:the|our|this|la|le)\s+)?(?:(?:fall|autumn|spring|mid-?\s?term|reading|study)\s+)*(?:weeks?|breaks?|recess|easter|thanksgiving|half[-\s]term|semaine\s+de\s+(?:lecture|rel[âa]che)|rel[âa]che)(?-u:\b)",
        ))
    });
    BESIDE.is_match(&text[clause(text, &mention.range)])
}

/// "Exam period: December 9 to 22", with no word about classes: no first or last class.
fn is_exam_periods(text: &str, mention: &DateMention) -> bool {
    static EXAMS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:exam(?:ination)?s?|assessment)\s+(?:periods?|weeks?|session)(?-u:\b)|p[ée]riode\s+d['’]examens?|考试周|考試週",
        )
    });
    let clause = clause(text, &mention.range);
    let around = [
        &text[clause.start..mention.range.start],
        &text[mention.range.end.min(clause.end)..clause.end],
    ];
    around.iter().any(|words| EXAMS.is_match(words))
        && !around.iter().any(|words| CLASS.is_match(words))
}

/// Whether something is due or tested on a date, by the words beside it.
pub(super) fn is_due(text: &str, mention: &DateMention) -> bool {
    is_deadline(text, mention, &CLASS)
}

/// The words right beside the date decide, those before it first; else the nearest before it,
/// else the nearest after it. Only in the date's own cell, sentence and line; where that says
/// nothing, the end of the cell or the line before ("Quiz 1 is due" / "Sept 14").
fn is_deadline(text: &str, mention: &DateMention, subject: &Regex) -> bool {
    let clause = clause(text, &mention.range);
    let before = without_asides(&text[clause.start..mention.range.start]);
    let after = &text[mention.range.end.min(clause.end)..clause.end];
    let last = |words: Vec<Range<usize>>| words.last().cloned();
    let first = |words: Vec<Range<usize>>| words.first().cloned();
    let beside_before = |word: &Option<Range<usize>>| {
        word.as_ref()
            .is_some_and(|word| ONLY_LINKS.is_match(&before[word.end..]))
    };
    let beside_after = |word: &Option<Range<usize>>| {
        word.as_ref()
            .is_some_and(|word| ONLY_LINKS.is_match(&after[..word.start]))
    };
    let named = |text: &str| -> Vec<Range<usize>> {
        subject.find_iter(text).map(|found| found.range()).collect()
    };
    let (due, about) = (last(deadlines(&before)), last(named(&before)));
    let (due_after, about_after) = (first(deadlines(after)), first(named(after)));
    static BY: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)(?-u:\b)(?:by|before|no\s+later\s+than|avant\s+le|au\s+plus\s+tard\s+le)\s*$")
    });
    // "HW 1 (Sep 15)", "Problem set 3, Sept 22".
    static NUMBERED_WORK: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:(?-u:\b)(?:hw|homework|assignment|problem\s+set|pset|devoir)|作业|作業)\s*(?:#|no\.?\s*)?\d{1,2}\s*[(（:：,，–—-]?\s*$",
        )
    });
    if BY.is_match(&before) || NUMBERED_WORK.is_match(&before) {
        return true;
    }
    if beside_before(&about) && !ends_later(&due, &about) {
        return false;
    }
    if beside_before(&due) {
        return true;
    }
    match (beside_after(&due_after), beside_after(&about_after)) {
        (true, false) => return true,
        (false, true) => return false,
        _ => {}
    }
    if due.is_some() || about.is_some() {
        return ends_later(&due, &about);
    }
    if due_after.is_some() || about_after.is_some() {
        return match (due_after, about_after) {
            (Some(due), Some(about)) => due.start < about.start,
            (due, _) => due.is_some(),
        };
    }
    let before = words_before(text, clause.start);
    last(deadlines(before)).is_some_and(|due| ONLY_LINKS.is_match(&before[due.end..]))
}

/// The cell before the one that starts at `at`, or the line before: "Essay 1 due | Nov 2".
fn words_before(text: &str, at: usize) -> &str {
    let cells = cells(text);
    if let Some(index) = cells.iter().position(|cell| cell.start == at)
        && index > 0
    {
        return &text[cells[index - 1].clone()];
    }
    let before = &text[..at];
    if !before.ends_with('\n') {
        return "";
    }
    before.trim_end().lines().next_back().unwrap_or_default()
}

/// Whether `a` is nearer to what follows than `b`.
fn ends_later(a: &Option<Range<usize>>, b: &Option<Range<usize>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.end > b.end,
        (a, _) => a.is_some(),
    }
}

fn deadlines(text: &str) -> Vec<Range<usize>> {
    DEADLINE
        .find_iter(text)
        .filter(|found| !NO_DEADLINE.is_match(&text[found.end()..]))
        .map(|found| found.range())
        .collect()
}

/// "December 3 and 4": two days, not those from one to the other ("between December 3 and 8").
pub(super) fn is_two_days(text: &str, mention: &DateMention) -> bool {
    static AND: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:and|et|und)(?-u:\b)|&|和|及"));
    static BETWEEN: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:between|entre|zwischen)\s*(?:the|le|dem)?\s*$"));
    AND.is_match(&text[mention.range.clone()])
        && !text
            .get(..mention.range.start)
            .is_some_and(|before| BETWEEN.is_match(before))
}

/// `text` with what stands in closed brackets blanked ("Last class (quiz 5)").
pub(super) fn without_asides(text: &str) -> String {
    static ASIDE: LazyLock<Regex> = LazyLock::new(|| regex(r"\([^()]*\)|（[^（）]*）"));
    ASIDE
        .replace_all(text, |found: &regex::Captures<'_>| {
            " ".repeat(found[0].len())
        })
        .into_owned()
}

/// The part of `text` around `at` that one statement may fill: its cell, line and sentence.
pub(super) fn clause(text: &str, at: &Range<usize>) -> Range<usize> {
    let cell = cells(text)
        .into_iter()
        .find(|cell| cell.start <= at.start && at.start < cell.end)
        .unwrap_or(0..text.len());
    let (mut start, mut end) = (cell.start, cell.end.max(at.end));
    let ends_here = |index: usize, c: char| c == '\n' || ends_statement(text, index, c);
    for (index, c) in text[..at.start].char_indices() {
        if index >= start && ends_here(index, c) {
            start = index + c.len_utf8();
        }
    }
    for (index, c) in text[at.end..].char_indices() {
        if at.end + index < end && ends_here(at.end + index, c) {
            end = at.end + index;
        }
    }
    start..end
}

/// Whether the mark `c` at `index` ends a statement.
fn ends_statement(text: &str, index: usize, c: char) -> bool {
    match c {
        ';' | '；' | '。' => true,
        '.' | '!' | '?' => {
            let after = &text[index + c.len_utf8()..];
            let rest = after.trim_start();
            let starts = rest.len() < after.len() && rest.starts_with(char::is_uppercase);
            starts && !(c == '.' && is_shortened(&text[..index], rest))
        }
        _ => false,
    }
}

/// Whether the dot after `before` ends a shortened word ("Sept.", "p.m.", "vol.") or a German
/// ordinal ("10. November"), and no statement.
fn is_shortened(before: &str, after: &str) -> bool {
    static SHORTENED: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?:^|[^\p{L}])(?:\p{L}|jan|feb|mar|apr|jun|jul|aug|sept?|oct|nov|dec|mon|tues?|wed|thu(?:rs?)?|fri|sat|sun",
            r"|janv|f[ée]vr?|avr|juil|d[ée]c|lun|mer|jeu|ven|sam|dim|okt|dez|mrz",
            r"|no|nos|nr|vol|ch|chs|pp|eds?|dr|mrs?|ms|prof|st|wk|sem|lect?|rm|bldg|approx|incl|vs|fig|eq|bzw|ca|etc|e\.g|i\.e)$",
        ))
    });
    static MONTH: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"^(?:Januar|Februar|März|April|Mai|Juni|Juli|August|September|Oktober|November|Dezember|(?:Pr[üu]fungs|Klausur)\w+)(?:\W|$)",
        )
    });
    let is_number = before.ends_with(|c: char| c.is_ascii_digit());
    SHORTENED.is_match(before) || is_number && MONTH.is_match(after)
}

/// Whether a schedule row is a break's by its words: they name a break and little else. `None`
/// when they mention one among other things ("Review; no class on Monday").
pub(super) fn names_break(row: &str) -> Option<bool> {
    let row = &*without_references(row);
    if !BREAK_WORD.is_match(row) && break_phrase(row).is_none() {
        return Some(false);
    }
    let rest = BREAK_WORD.replace_all(row, " ");
    let rest = BREAK_FILLER.replace_all(&rest, " ");
    let dates = dates_in(&rest, None);
    let in_date = |at: usize| dates.iter().any(|date| date.range.contains(&at));
    let words = rest
        .split(|c: char| !c.is_alphabetic())
        .filter(|word| word.chars().count() > 1)
        .filter(|word| !in_date(word.as_ptr() as usize - rest.as_ptr() as usize));
    // "Break" alone may be about something else ("Loops and break"), and so may a lesson's topic.
    let named = (break_week(row).is_some() || break_phrase(row).is_some()) && !is_topic(row);
    let most = if named { MAX_OTHER_WORDS } else { 0 };
    (words.count() <= most).then_some(true)
}

/// Whether the only words for a break in a row may be a lesson's topic: "Unité 5 : Les vacances",
/// "Lesson 5: 假期", "Bachmann, Osterwoche". Not "Vacances d'automne", nor "Feiertag (keine
/// Vorlesung)".
fn is_topic(row: &str) -> bool {
    static TOPIC: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:vacances|假期|feiertag|ferien|(?:weihnachts|herbst|oster|pfingst)(?:pause|ferien|woche))$",
        )
    });
    static OF_THE_YEAR: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:^|[^\p{L}\s]\s*)vacances\s*(?:[(（]\s*|d(?:['’]\s*|[ue]\s+))(?:automne|hiver|printemps|no[ëe]l|p[âa]ques|(?:la\s+)?toussaint|f[ée]vrier|octobre|carnaval|mi-session|fin\s+d['’]ann[ée]e)\b",
        )
    });
    let mut names = BREAK_WORD.find_iter(row).peekable();
    names.peek().is_some()
        && names.all(|name| TOPIC.is_match(name.as_str()))
        && !OF_THE_YEAR.is_match(row)
}

/// Whether a schedule row's week is off, whatever else the row says ("Week 8 (Oct 26): Mid-term
/// break. Catch up on the novels"): one of its cells, or the statement right after its number and
/// date, is only a week off's name.
pub(super) fn names_week_off(row: &str, order: Option<NumericOrder>) -> bool {
    let is_name = |part: &str| names_break(part) == Some(true) && break_week(part).is_some();
    let cells = cells(row);
    if is_name(row) || cells.len() > 1 && cells.iter().any(|cell| is_name(&row[cell.clone()])) {
        return true;
    }
    let dates = dates_in(row, order);
    let after_date = dates.iter().find(|date| is_after_number(row, date));
    let number = || BEFORE_OWN_DATE_START.find(row).map(|found| found.end());
    let Some(from) = after_date.map(|date| date.range.end).or_else(number) else {
        return false;
    };
    let rest = row[from..].trim_start_matches(|c: char| !c.is_alphanumeric());
    let first = sentences(rest).into_iter().next().unwrap_or_default();
    let parts = first.split([',', ':', '(', '–', '—']);
    is_name(first) || parts.into_iter().next().is_some_and(is_name)
}

/// Whether a schedule row's week is off, by its words and what the reader made of it; `None`
/// where they leave it open ("Thanksgiving, no class": a day; or a review week with a holiday).
pub(super) fn week_off(kind: WeekKind, row: &str) -> Option<bool> {
    static WEEKS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:breaks?|recess|vacations?|vacances|rel[âa]che|pause)(?-u:\b)|放假|寒假|春假",
        )
    });
    match (kind, names_break(row)) {
        (WeekKind::Break, Some(true) | None) => {
            (break_week(row).is_some() || WEEKS.is_match(row)).then_some(true)
        }
        (WeekKind::Teaching | WeekKind::Exam, Some(false)) => Some(false),
        // A week of classes with a day off.
        (WeekKind::Teaching, None) => {
            (break_week(row).is_none() && !WEEKS.is_match(row)).then_some(false)
        }
        _ => None,
    }
}

/// Whether the words say there is no class at all (any language the materials are in).
pub(super) fn mentions_break(text: &str) -> bool {
    let own = without_references(text);
    BREAK_WORD.is_match(&own) || break_phrase(&own).is_some()
}

/// The name of a break that takes a whole week.
pub(super) fn break_week(text: &str) -> Option<&str> {
    let name = week_names(text).into_iter().next()?;
    Some(&text[name])
}

/// "The weeks are counted from 1 again": a second half that doesn't go on counting.
pub(super) fn says_restarts(text: &str) -> bool {
    static RESTARTS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)weeks?(?-u:\b)[^.!?;]{0,60}(?-u:\b)(?:(?:from|at|with)\s+(?:week\s+)?(?:1|one)\s+again|again\s+(?:from|at|with)\s+(?:week\s+)?(?:1|one)|start(?:s|ing)?\s+(?:again|over|anew)|restart(?:s|ed|ing)?)(?-u:\b)|重新从第?\s*[1一]\s*[周週]|重新(?:编号|計數|计数)",
        )
    });
    let joined = text.replace('\n', " ");
    RESTARTS.is_match(&joined)
}

/// `text` with the break names that only date something else, or name a piece of work, blanked
/// (positions stay).
pub(super) fn without_references(text: &str) -> String {
    let blank = |found: &regex::Captures<'_>| {
        // (Not the border of the cell.)
        let words = found[0].trim_end_matches(['\t', '|']);
        format!("{}{}", " ".repeat(words.len()), &found[0][words.len()..])
    };
    let text = REFERENCE.replace_all(text, blank);
    WORK_IN_A_BREAK.replace_all(&text, blank).into_owned()
}

/// Where a break that takes a whole week is named.
fn week_names(text: &str) -> Vec<Range<usize>> {
    let own = without_references(text);
    let names: Vec<Range<usize>> = BREAK_WEEK.find_iter(&own).map(|m| m.range()).collect();
    if names.is_empty() {
        return names;
    }
    // "Reading Week 3" is the third of them; "Reading week 26–30 October" and a number in the next
    // cell aren't.
    static COUNTED: LazyLock<Regex> = LazyLock::new(|| regex(r"^[^\S\t]+\d{1,2}(?-u:\b)"));
    let dates = dates_in(text, None);
    let counted = |name: &Range<usize>| {
        COUNTED.find(&text[name.end..]).is_some_and(|number| {
            let digits = number.as_str().trim_start().len();
            let at = name.end + number.end() - digits;
            !dates.iter().any(|date| date.range.start == at)
        })
    };
    names.into_iter().filter(|name| !counted(name)).collect()
}

/// "The week of", "w/c": the date after it stands for its week.
static WEEK_OF: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?:(?-u:\b)week\s+(?:of|beginning|commencing|starting)|(?-u:\b)w/[cb]|(?-u:\b)semaine\s+du|(?-u:\b)week\s+that\s+(?:begins|starts)(?:\s+on)?)[\s:]*(?:the\s+)?$",
    )
});

/// "No class the week of October 12": the date names the whole week.
pub(super) fn is_week_of(text: &str, mention: &DateMention) -> bool {
    mention.end.is_none() && WEEK_OF.is_match(&text[..mention.range.start])
}

/// "Classes resume on November 2": no day of the break before it.
pub(super) fn is_return(text: &str, mention: &DateMention) -> bool {
    static RETURN: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:resum(?:e|es|ing)|return(?:s|ing)?|(?:begin|start|meet)s?\s+again|reprennent|reprend|reprise(?:\s+des\s+cours)?)(?-u:\b)[\s:]*(?:(?:on|le|the)\s+)?$",
        )
    });
    RETURN.is_match(&text[..mention.range.start])
}

/// Whether a date stands for the whole week of a break: its own statement names one that takes
/// a week, with no other date in between, or names the week by the date ("no class the week of
/// October 12"). "Fall break: Friday, October 16 (no class)" is that day.
pub(super) fn is_break_weeks_date(text: &str, mention: &DateMention, all: &[DateMention]) -> bool {
    if is_return(text, mention) {
        return false;
    }
    let clause = clause(text, &mention.range);
    let own = without_references(text);
    if is_week_of(text, mention) {
        return mentions_break(&text[clause]);
    }
    let one_day = || {
        static NO_CLASS: LazyLock<Regex> = LazyLock::new(|| {
            regex(r"(?i)(?-u:\b)(?:no\s+(?:class(?:es)?|lectures?)|closed)(?-u:\b)")
        });
        mention.start.weekday.is_some() || NO_CLASS.is_match(&own[clause.clone()])
    };
    week_names(text)
        .into_iter()
        .filter(|name| clause.start <= name.start && name.end <= clause.end)
        .filter(|name| !(SHORT_BREAK.is_match(&text[name.clone()]) && one_day()))
        .any(|name| {
            let between = name.end.min(mention.range.end)..name.start.max(mention.range.start);
            let mut others = all.iter().filter(|other| other.range != mention.range);
            // "No classes on October 12 or during reading week (October 26-30)".
            let is_beside = |date: &DateMention| {
                let between = match date.range.end <= name.start {
                    true => date.range.end..name.start,
                    false => name.end..date.range.start,
                };
                let words = text.get(between);
                words.is_some_and(|words| !words.chars().any(char::is_alphanumeric))
            };
            let has_its_own = |other: &DateMention| !is_beside(mention) && is_beside(other);
            !others.any(|other| between.contains(&other.range.start) || has_its_own(other))
        })
}

/// Whether the break a date is of by name always takes a whole week ("Reading week: October
/// 27"), so that one of its days stands for it; a "break" may be that day alone.
pub(super) fn is_named_week(text: &str) -> bool {
    static WEEK: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:weeks?|semaines?)(?-u:\b)|[周週]"));
    week_names(text)
        .into_iter()
        .any(|name| WEEK.is_match(&text[name]))
}

/// Whether the words are a schedule row that names a break's week, and the date is its own
/// ("8 | Oct 26 | Reading week, no classes").
pub(super) fn is_break_rows_date(
    text: &str,
    mention: &DateMention,
    order: Option<NumericOrder>,
) -> bool {
    cells(text).len() > 1
        && break_week(text).is_some()
        && week_dates(text, None, order).dates.contains(mention)
}

/// Whether the words name a break that takes `mention`'s days: the words before it, since the
/// date before; else those after it, when the words before name nothing else and no later date
/// takes them. One date needs a break that takes a whole week, or to name the week ("the week
/// of"). A date listed with the one before it ("October 12–16 and November 23–27") is of the
/// same kind.
pub(super) fn is_breaks_date(text: &str, mention: &DateMention, all: &[DateMention]) -> bool {
    let listed_before = all.iter().rfind(|other| {
        other.range.end <= mention.range.start
            && AND_ALSO.is_match(&text[other.range.end..mention.range.start])
    });
    if let Some(other) = listed_before {
        return is_breaks_date(text, other, all);
    }
    let own = without_references(text);
    let text = own.as_str();
    static STRETCH: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:breaks?|recess|vacations?|holidays?|no\s+(?:class(?:es)?|lectures?|teaching|instruction|meetings?|school|sessions?)|(?:do|does|will)\s+not\s+meet|(?:do|does|wo)n['’]t\s+meet|vacances|rel[âa]che|pas\s+de\s+cours)(?-u:\b)|(?-u:\b)cong[ée]s?|放假|停课|停課|寒假|春假",
        )
    });
    let whole_week = mention.end.is_some() || is_week_of(text, mention);
    let names = |words: &str| break_week(words).is_some() || whole_week && STRETCH.is_match(words);
    let end_before = |m: &DateMention| (m.range.end <= mention.range.start).then_some(m.range.end);
    let start_after =
        |m: &DateMention| (m.range.start >= mention.range.end).then_some(m.range.start);
    let before = &text[all.iter().filter_map(end_before).max().unwrap_or(0)..mention.range.start];
    if names(before) {
        return !is_deadline_for(ClaimKind::Break, text, mention);
    }
    static OTHER: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)(?-u:\b)(?:periods?|session|term|semester|examens?)(?-u:\b)|考试|考試")
    });
    if OTHER.is_match(before) || DEADLINE.is_match(before) || CLASS.is_match(before) {
        return false;
    }
    let next = all.iter().filter_map(start_after).min();
    names(&text[mention.range.end..next.unwrap_or(text.len())])
        && next.is_none()
        && !is_deadline_for(ClaimKind::Break, text, mention)
}

/// Whether a date is listed right after another one ("October 13 and 15", "Oct 12, Nov 11").
pub(super) fn is_listed_after(text: &str, mention: &DateMention, before: &DateMention) -> bool {
    before.range.end <= mention.range.start
        && AND_ALSO.is_match(&text[before.range.end..mention.range.start])
}

/// Between two dates of one list.
static AND_ALSO: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*(?:,|,?\s*(?-u:\b)(?:and|or|et|ou|und|oder)(?-u:\b)|&|和|及|或|、)\s*(?:(?:on|from|du|le)\s+)?$",
    )
});

/// Whether a statement lists both dates (month, day) one after the other: two breaks, not one
/// read twice.
pub(super) fn lists_both(text: &str, one: (u32, u32), other: (u32, u32)) -> bool {
    let text = normalise(text);
    let dates = dates_in(&text, numeric_order(&text));
    let is = |date: &DateMention, day| (date.start.month, date.start.day) == day;
    dates.windows(2).any(|pair| {
        (is(&pair[0], one) && is(&pair[1], other) || is(&pair[0], other) && is(&pair[1], one))
            && AND_ALSO.is_match(&text[pair[0].range.end..pair[1].range.start])
    })
}

/// The number in a cell that holds only a week's number ("3", "Week 3").
pub(super) fn cell_number(cell: &str) -> Option<u32> {
    let found = NUMBER_CELL.captures(cell)?;
    let number = found.name("n").or_else(|| found.name("zh"))?;
    number.as_str().parse().ok()
}

/// Whether nothing but marks stands before the first date of a line.
pub(super) fn opens_with_date(line: &str, order: Option<NumericOrder>) -> bool {
    let dates = dates_in(line, order);
    let first = dates.first();
    first.is_some_and(|date| !line[..date.range.start].chars().any(char::is_alphanumeric))
}

/// Whether a cell holds only a date (or a range of days).
pub(super) fn is_date_cell(cell: &str, order: Option<NumericOrder>) -> bool {
    let dates = dates_in(cell, order);
    let [date] = &dates[..] else { return false };
    let outside = [&cell[..date.range.start], &cell[date.range.end..]];
    !outside
        .iter()
        .any(|part| part.chars().any(char::is_alphanumeric))
}

/// "Week 7", "Wk. 7", "Week No. 7", "W7", "Week seven"; not "weeks 1–3" or "12 weeks".
static WEEK_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    let words = NUMBER_WORDS.join("|");
    regex(&format!(
        r"(?i)(?-u:\b)(?:(?:week|wk|semaine|woche)\b\.?\s*(?:(?:no|nr)\.?\s*|number\s+|#\s*)?|w|week|wk)(?:(?P<n>\d{{1,2}})|(?P<word>{words}))(?-u:\b)|第\s*(?P<zh>\d{{1,2}})\s*[周週]",
    ))
});

/// The numbers of weeks that are written out.
const NUMBER_WORDS: &[&str] = &[
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
    "twelve", "thirteen", "fourteen", "fifteen",
];

/// The weeks `text` names by number, with their places. ("Reading week 26 October" names none.)
pub(super) fn week_tokens(text: &str, dates: &[DateMention]) -> Vec<(u32, Range<usize>)> {
    static MORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)^\s*(?:[-–—/&,、]|to|and|et|à|至|到)\s*(?P<n>\d{1,2})(?:\D|$)")
    });
    let in_date = |at: usize| dates.iter().any(|date| date.range.contains(&at));
    // ("One post every week" and "10%" are two cells.)
    let text = &*with_bars(text);
    let tokens = WEEK_TOKEN.captures_iter(text).filter_map(|found| {
        let whole = found.get(0)?.range();
        if let Some(word) = found.name("word") {
            let is_word = |number: &&str| number.eq_ignore_ascii_case(word.as_str());
            let at = NUMBER_WORDS.iter().position(is_word)?;
            return Some((u32::try_from(at + 1).ok()?, whole));
        }
        let number = found.name("n").or_else(|| found.name("zh"))?;
        let more = MORE
            .captures(&text[whole.end..])
            .and_then(|more| more.name("n"));
        let stretch = more.is_some_and(|more| !in_date(whole.end + more.start()));
        let number = (!in_date(number.start()) && !stretch).then_some(number)?;
        Some((number.as_str().parse().ok()?, whole))
    });
    tokens.collect()
}

/// The week number that words give right beside a date: "Week 6 (2–6 November)", "February 5
/// (week 5): no class", "**Week 6** – 2 November".
pub(super) fn week_beside(text: &str, mention: &DateMention) -> Option<u32> {
    static BETWEEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:[\s(（)）\[\],:：·|*_–—-]|(?-u:\b)(?:of|on|from|the|is|starts|starting|begins|beginning|du|le|vom|am)(?-u:\b))*$",
        )
    });
    let dates = std::slice::from_ref(mention);
    let mut weeks = week_tokens(text, dates).into_iter();
    let beside = weeks.find(|(_, at)| {
        let between = if at.end <= mention.range.start {
            at.end..mention.range.start
        } else {
            mention.range.end..at.start
        };
        text.get(between)
            .is_some_and(|between| BETWEEN.is_match(between))
    });
    beside.map(|(number, _)| number)
}

/// The week's number that makes a line a row of a schedule: at its start, or in the column for
/// it under these `headings`.
pub(super) fn row_number(line: &str, headings: Option<&[String]>) -> Option<u32> {
    if let Some(start) = BEFORE_OWN_DATE_START.find(line) {
        let digits: String = start
            .as_str()
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        return digits.parse().ok();
    }
    static BARE: LazyLock<Regex> = LazyLock::new(|| regex(r"^[\s|]*(?P<n>\d{1,2})(?:[\s|.:)]|$)"));
    let headings = headings?;
    week_cell(line, Some(headings)).or_else(|| {
        // Cells that can't be told apart, under "Week".
        let dates = dates_in(line, None);
        let number = BARE.captures(line)?.name("n")?;
        let is_day = dates
            .iter()
            .any(|date| date.range.contains(&number.start()));
        (WEEK_COLUMN.is_match(&headings[0])
            && cells(line).len() == 1
            && !is_day
            && !dates.is_empty())
        .then(|| number.as_str().parse().ok())?
    })
}

/// A row without its first cell where that only says which part of the course the row belongs to:
/// "Unit 3 | Oct 26–30 | Reading week" under "Unit | Date | Topic".
pub(super) fn without_its_part<'a>(row: &'a str, headings: &[String]) -> &'a str {
    static PART: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^[\s*_]*(?:units?|modules?|parts?|themes?|blocks?|months?|unit[ée]s?|parties?|th[èe]mes?|blocs?|mois|einheit(?:en)?|module?n?|teile?|themen?|bl[öo]cke?|monate?|单元|單元|模块|模塊|部分|主题|主題|月份)[\s*_]*$",
        )
    });
    let opening = row.trim_start_matches([' ', '|']);
    let rest = opening.split_once(['\t', '|']).map(|(_, rest)| rest);
    let named = headings.first().is_some_and(|first| PART.is_match(first));
    rest.filter(|_| named).unwrap_or(row).trim()
}

/// Whether a row has something that looks like a date and isn't among the `dates` read in it.
pub(super) fn has_unread_date(row: &str, dates: &[DateMention]) -> bool {
    let row = &*with_bars(row);
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        let month = "jan(?:uary|vier|uar)?|feb(?:ruary|ruar)?|f[ée]v(?:r(?:ier)?)?|mar(?:ch|s)?|m[äa]rz|apr(?:il)?|avr(?:il)?|ma[iy]|jun[ei]?|juin|jul[yi]?|juil(?:let)?|aug(?:ust)?|ao[ûu]t|sep(?:t(?:ember|embre)?)?|o[ck]t(?:ober|obre)?|nov(?:ember|embre)?|de[cz](?:ember)?|d[ée]c(?:embre)?";
        regex(&format!(
            r"(?i)(?-u:\b)(?:(?:{month})\.?\s*[-–]?\s*\d{{1,2}}(?-u:\b)|\d{{1,2}}(?:st|nd|rd|th|er|\.)?\s*[-–]?\s*(?:of\s+)?(?:{month})(?:\W|$))|\d{{1,2}}\s*月\s*\d{{1,2}}"
        ))
    });
    static NUMBERS: LazyLock<Regex> =
        LazyLock::new(|| regex(r"^\s*\d{1,2}\s*[/.-]\s*\d{1,2}(?:\s*[/.-]\s*\d{2,4}|\.)?\s*$"));
    let is_read = |at: &Range<usize>| {
        let mut dates = dates.iter();
        dates.any(|date| date.range.start < at.end && at.start < date.range.end)
    };
    let mut named = NAMED.find_iter(row);
    let mut in_cells = cells(row).into_iter();
    // "1–18" may be the pages to read: numbers alone only where nothing else is a date.
    named.any(|found| !is_read(&found.range()))
        || dates.is_empty() && in_cells.any(|cell| NUMBERS.is_match(&row[cell]))
}

/// Words that name days off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NamedDaysOff {
    /// They are what the words are about; else they only date something else ("the week after
    /// reading week").
    pub own: bool,
    /// A break that takes a whole week.
    pub whole_week: bool,
}

/// Words for days off that `BREAK_WORD` doesn't have.
static DAYS_OFF: LazyLock<Regex> = LazyLock::new(|| {
    let class = "(?:class(?:es)?|lectures?|seminars?|sessions?|meetings?|teaching)";
    regex(&format!(
        concat!(
            r"(?i)(?-u:\b)(?:cancel(?:l?ed|l?ations?|s)?|called\s+off|postponed|(?:is|are|be)\s+off|suspended|skip(?:s|ped|ping)?|stops?\s+for|no\s+(?:seminars?|workshops?|lessons?)",
            r"|(?:not|never|{class}\s+isn['’]t)\s+(?:be\s+)?(?:held|taking\s+place|take\s+place|meet(?:ing)?|have\s+(?:a\s+)?{class}|in\s+session)",
            r"|\w*n['’]t\s+(?:be\s+)?(?:held|taking\s+place|take\s+place|meet(?:ing)?|have\s+(?:a\s+)?{class}|(?:any\s+|a\s+)?{class}|in\s+session)|without\s+(?:a\s+)?{class}",
            r"|(?:teaching|lecture|class)[-\s]free|non[-\s](?:teaching|contact|instructional)|(?:consolidation|activity|enrichment|flex(?:ible)?|catch[-\s]?up|independent\s+(?:work|study)|self[-\s]study)\s+weeks?|well(?:ness|[-\s]?being)\s+(?:days?|weeks?)",
            r"|pas\s+de\s+(?:s[ée]ance|s[ée]minaire|cours)",
            r"|keine?\s+(?:vorlesung(?:en)?|sitzung(?:en)?|(?:lehr)?veranstaltung(?:en)?|seminare?|lehre|unterricht)|(?:f[äa]llt|fallen)\s+(?:[\w.,]+\s+){{0,6}}aus|entf[äa]ll(?:t|en)",
            r"|find(?:et|en)\s+(?:[\w.,]+\s+){{0,8}}nicht\s+statt|find(?:et|en)\s+(?:[\w.,]+\s+){{0,6}}keine?\s+(?:\w+\s+){{1,3}}statt",
            r"|(?:vorlesungs|unterrichts)frei\w*|(?:vorlesungs|semester|weihnachts)pausen?|lesewochen?|\w*ferien|feiertage?)(?-u:\b)",
            r"|(?-u:\b)(?:neither\s+(?:[\w/]+,?\s+){{1,4}}|no\s+(?:(?:tutorials?|labs?|office\s+hours?),?\s+){{1,4}})n?or\s+{class}(?-u:\b)|(?-u:\b)neither\s+{class}\s+n?or(?-u:\b)|(?-u:\b)(?:ausgefallen|abgesagt)(?-u:\b)",
            r"|(?-u:\b)(?:(?:sin|no\s+(?:hay|habr[áa]))\s+clases?|se\s+(?:cancela|suspende)n?|(?:cancelad|suspendid)[ao]s?)(?-u:\b)",
            r"|(?-u:\b)(?:aucune?\s+(?:cours|s[ée]ance|s[ée]minaire)|n['’](?:a|ont|aura|auront)\s+pas\s+lieu)",
            r"|(?-u:\b)(?:annul[ée]|ferm(?:é|ee))|[不没沒]上[课課]|[无無][课課]|[没沒]有?[课課]|暂停|暫停|取消|[长長]假|[国國][庆慶]",
        ),
        class = class
    ))
});

/// `text` without "closed book", "a ten-minute break", what the marks are made of ("Auf die
/// Klausur entfallen 60 Prozent der Note") and the like (positions stay).
fn without_other_breaks(text: &str) -> String {
    static OTHER: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:closed[-\s]books?|break\s+(?:statements?|points?|down|up|out|even)|(?:(?:\d+|five|ten|fifteen)[-\s]?min(?:ute)?s?\.?|short|coffee|lunch|bathroom)\s+breaks?)(?-u:\b)",
        )
    });
    static SHARE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)entf[äa]ll(?:t|en)(?-u:\b)"));
    static ON: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?-u:\b)auf(?-u:\b)"));
    static OF_THE_MARK: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)%|(?-u:\b)prozent(?-u:\b)|(?:punkten?|noten?)(?-u:\b)"));
    // ("Die Sitzung 10.11. entfällt": no sign of a date, but it may be one.)
    static DAY: LazyLock<Regex> = LazyLock::new(|| regex(r"\d{1,2}\.\s?\d{1,2}\."));
    let blank = |found: &regex::Captures<'_>| " ".repeat(found[0].len());
    let mut own = OTHER.replace_all(text, blank).into_owned();
    if !SHARE.is_match(&own) {
        return own;
    }
    let is_share = |sentence: &&str| {
        SHARE.is_match(sentence)
            && ON.is_match(sentence)
            && OF_THE_MARK.is_match(sentence)
            && !DAY.is_match(sentence)
            && dates_in(sentence, Some(NumericOrder::German)).is_empty()
    };
    for sentence in sentences(text).into_iter().filter(is_share) {
        let at = sentence.as_ptr() as usize - text.as_ptr() as usize;
        for found in SHARE.find_iter(sentence) {
            own.replace_range(
                at + found.start()..at + found.end(),
                &" ".repeat(found.len()),
            );
        }
    }
    own
}

/// Where the words are that name days off (`names_days_off`).
pub(super) fn names_of_days_off(text: &str) -> Vec<Range<usize>> {
    let own = without_references(&without_other_breaks(text)).replace('_', " ");
    let mut names: Vec<Range<usize>> = [&BREAK_WORD, &DAYS_OFF]
        .iter()
        .flat_map(|words| words.find_iter(&own).map(|found| found.range()))
        .collect();
    let at = |name: &str| name.as_ptr() as usize - own.as_ptr() as usize;
    names.extend(break_phrase(&own).map(|name| at(name)..at(name) + name.len()));
    names
}

/// Whether a text names days off, in whatever words: a wide search, also for a break that only
/// dates something else.
pub(super) fn names_days_off(text: &str) -> Option<NamedDaysOff> {
    // ("_Cancelled_")
    let text = without_other_breaks(text).replace('_', " ");
    let names = |text: &str| {
        BREAK_WORD.is_match(text) || DAYS_OFF.is_match(text) || break_phrase(text).is_some()
    };
    let own = without_references(&text);
    if names(&own) {
        return Some(NamedDaysOff {
            own: true,
            whole_week: break_week(&own).is_some(),
        });
    }
    names(&text).then(|| NamedDaysOff {
        own: false,
        whole_week: BREAK_WEEK.is_match(&text),
    })
}

/// Whether a schedule row says that its week has no classes: "Reading week", "We do not meet",
/// "CANCELLED: Glaze". Narrower than `names_days_off`, as a topic can have such a word too ("Open
/// and closed sets", "Skip lists"), and a quiz, a tutorial or one day of the week can be off.
pub(super) fn says_no_classes(row: &str, order: Option<NumericOrder>) -> bool {
    says_no_classes_now(row, "", order)
}

/// The same for a row that had these words before (`was`, normalised): "Cancelled Walls" is then
/// the topic "Walls" that was called off, and no topic of its own ("Cancelled flights").
pub(super) fn says_no_classes_now(row: &str, was: &str, order: Option<NumericOrder>) -> bool {
    let cells = row.split(['\n', '\t', '|']);
    let mut statements = cells.flat_map(|cell| cell.split("  ")).flat_map(sentences);
    statements.any(|statement| calls_off_the_week(statement, was, order))
}

/// What isn't the class.
const BESIDE: &str = r"(?-u:\b)(?:tutorials?|labs?|laborator(?:y|ies)|recitations?|workshops?|office\s+hours?|sections?|td|tp|[üu]bung(?:en)?|tutori(?:um|en)|sprechstunden?)(?-u:\b)|实验|實驗|辅导|輔導|答疑";

static BESIDE_CLASSES: LazyLock<Regex> = LazyLock::new(|| regex(&format!("(?i){BESIDE}")));

static FILLER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:fall|autumn|winter|spring|summer|reading|study|mid-?\s?(?:term|semester)|semester|term|the|an?|and|or|of|our|we|is|are|will|be|has|have|been|on|from|to|until|for|all|both|this|no|weeks?|wk|days?|today|university|campus|college|public|national|statutory|bank|class(?:es)?|lectures?|begins?|starts?|ends?|semaine|woche|la|le|les|die|der|das)(?-u:\b)|本[周週]|[这這][周週]|[一两兩]次|全校",
    )
});

fn names_other(text: &str) -> bool {
    BESIDE_CLASSES.is_match(text) || is_about_work(text)
}

/// With spaces for its dates.
fn without_dates(mut text: String, order: Option<NumericOrder>) -> String {
    for date in dates_in(&text, order) {
        text.replace_range(date.range.clone(), &" ".repeat(date.range.len()));
    }
    text
}

/// Whether the title, the headings or the rows of a list name something beside the classes:
/// "Labs", "Tutorial sessions", "Due date; Assessment", "Quiz 3". Not "Lectures and labs".
pub(super) fn names_something_else(words: &str) -> bool {
    const OTHER: &str = concat!(
        r"(?-u:\b)(?:discussions?|assessments?|grading|rehearsals?|performances?|clinicals?|clinical\s+(?:days?|placements?|rotations?)|field\s*(?:trips?|work|days?)|excursions?|practic(?:um|a|als?)",
        r"|r[ée]p[ée]titions?|repr[ée]sentations?|sorties?|proben?|auff[üu]hrung(?:en)?|exkursion(?:en)?|praktik(?:um|a))(?-u:\b)|排[练練]|演出|[临臨]床|考察|[实實見见][习習]",
    );
    // "Tutorial sessions", "Quiz schedule".
    static OWN_NAME: LazyLock<Regex> = LazyLock::new(|| {
        let work = r"(?-u:\b)(?:assignments?|quiz(?:zes)?|exams?|tests?)";
        let more = "(?:sessions?|class(?:es)?|meetings?|days?|schedule)";
        regex(&format!(
            r"(?i)(?:{BESIDE}|{OTHER}|{work})\s+{more}(?-u:\b)"
        ))
    });
    static OTHERS: LazyLock<Regex> = LazyLock::new(|| regex(&format!("(?i){OTHER}")));
    static SCHEDULE: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)(?-u:\b)(?:schedule|calendar|outline|programme?|plan)(?-u:\b)")
    });
    let words = SECTION.replace_all(words, " ");
    let rest = OWN_NAME.replace_all(&words, "\u{1}");
    (rest.contains('\u{1}') || names_other(&words) || OTHERS.is_match(&words))
        && !names_class(&rest)
        && !SCHEDULE.is_match(&rest)
}

/// Whether the same words name readings: "Reading list".
pub(super) fn names_readings(words: &str) -> bool {
    static READINGS: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:readings?|lekt[üu]ren?)(?-u:\b)|[阅閱][读讀]"));
    READINGS.is_match(words) && !names_class(words)
}

/// Whether words name one of several groups that each have the class: "Section A", "Gruppe 1".
pub(super) fn names_section(words: &str) -> bool {
    SECTION.is_match(words)
}

static SECTION: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:sections?|groups?|gruppen?|groupes?)\s+(?:[a-z]|\d{1,3}|[ivx]+)(?-u:\b)|[A-Z一二三四1-4]\s*[组組班]",
    )
});

/// What the headings of a table say of its rows: not the weeks' numbers and the days.
pub(super) fn own_headings(headings: &[String]) -> String {
    let is_days = |cell: &String| WEEK_COLUMN.is_match(cell) || DAYS_COLUMN.is_match(cell);
    let own = headings.iter().filter(|cell| !is_days(cell));
    own.map(String::as_str).collect::<Vec<_>>().join("; ")
}

/// Whether a heading is a month ("September"), or a weekday.
pub(super) fn is_month(heading: &str) -> bool {
    dates_in(&format!("{heading} 2"), None).len() == 1
}

pub(super) fn is_weekday(heading: &str) -> bool {
    static DAY: LazyLock<Regex> =
        LazyLock::new(|| regex(&format!(r"(?i)^\W*{}s?\W*$", super::forms::WEEKDAY)));
    DAY.is_match(heading)
}

/// Whether a title or the headings of a table say no more than that these are the classes: "Course
/// schedule", "Lecture topics".
pub(super) fn names_only_classes(words: &str) -> bool {
    static KNOWN: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            concat!(
                r"(?i){names}|(?-u:\b)(?:courses?|weekly|weeks?|tentative|detailed|details|schedules?|calendar|outline|programme?|plan|overview|chapters?",
                r"|and|of|the|for|calendrier|semaines?|du|des|de|par|kurs|semester|termine?|[üu]bersicht|und|der|notes?)(?-u:\b)|[讲講章程表安排教學学进進度周週]",
            ),
            names = CLASS_NAMES
        ))
    });
    let rest = KNOWN.replace_all(words, " ");
    !TOPIC.replace_all(&rest, " ").contains(char::is_alphabetic)
}

/// The letters and digits of a title, without a day of the week: "Thursday lectures" is "lectures".
pub(super) fn without_weekdays(title: &str) -> String {
    static DAY: LazyLock<Regex> =
        LazyLock::new(|| regex(&format!(r"(?i)(?-u:\b){}s?(?-u:\b)", super::forms::WEEKDAY)));
    let rest = DAY.replace_all(title, " ").to_lowercase();
    let words = rest.split(|c: char| !c.is_alphanumeric());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

/// Whether a row with a day names only what isn't the class: "8 | Oct 30 | Essay 1 due", "Lab 5
/// (October 29): Titration", and not "8 | Oct 29 | Mammals (essay 1 due)".
pub(super) fn is_beside_classes(row: &str, order: Option<NumericOrder>) -> bool {
    let own = without_dates(row.to_string(), order);
    let parts = own.split([
        '\n', '\t', '|', ':', ';', ',', '(', ')', '：', '；', '，', '（', '）',
    ]);
    let mut named = parts.filter(|part| {
        let rest = FILLER.replace_all(part, " ");
        rest.contains(char::is_alphabetic)
    });
    let is_lab = |first: &str| BESIDE_CLASSES.is_match(first);
    let first = named.next();
    first.is_some_and(|first| is_lab(first) || names_other(first) && named.all(names_other))
}

/// "Class off campus", "class will not meet on campus", "… at the usual time"
static ELSEWHERE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:off|on|at)[-\s]+(?:campus|site|line|zoom|teams|(?:(?:the|our|its)\s+)?(?:usual|regular|normal))(?-u:\b)",
    )
});

static WEEKDAY: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:mon(?:day)?|tue(?:s(?:day)?)?|wed(?:nesday)?|thu(?:rs?(?:day)?)?|fri(?:day)?|lundi|mardi|mercredi|jeudi|vendredi|montag|dienstag|mittwoch|donnerstag|freitag)s?(?-u:\b)|(?:星期|[周週])[一二三四五]",
    )
});

/// The statements of a row that call its week off, or look like it, as they are compared with those
/// of a later version; and whether one leaves no doubt. `was`: as in `says_no_classes_now`.
pub(super) fn statements_off(
    row: &str,
    was: &str,
    headings: Option<&[String]>,
    day: NaiveDate,
    order: Option<NumericOrder>,
) -> (Vec<String>, bool) {
    let cells = row_cells(row, headings);
    let columns = headings.filter(|headings| headings.len() == cells.len());
    let (mut off, mut plainly) = (Vec::new(), false);
    for (at, cell) in cells.into_iter().enumerate() {
        // ("Cancelled" below "Lab" isn't the lecture's "Cancelled".)
        let heading = columns.map(|columns| columns[at].as_str());
        let beside = heading.filter(|heading| names_other(heading));
        let parts = row[cell].split(['\n', '\t', '|']);
        for statement in parts.flat_map(sentences) {
            if calls_off_the_week(statement, was, order) {
                plainly |= beside.is_none() && is_plainly_off(statement, day, order);
                off.push(format!("{}{statement}", beside.unwrap_or_default()).to_lowercase());
            }
        }
    }
    (off, plainly)
}

/// Whether a statement that calls off a week leaves no doubt about it. One part of it has only the
/// words for that, and stands first ("No class - faculty retreat") or calls off what is named
/// before it ("Mammals (class cancelled)"). Not "Guest speaker (no lecture)", "Midterm (no class)",
/// "No class (online)", "Fall break on Monday", "Reading week - class meets" or "Session cancelled".
fn is_plainly_off(statement: &str, day: NaiveDate, order: Option<NumericOrder>) -> bool {
    static MARK: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)[()（）\[\]【】:：–—]|\s(?:-|due\s+to|because(?:\s+of)?|wegen|en\s+raison)\s")
    });
    static CLASS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:class(?:es)?|lectures?|teaching|cours|vorlesung(?:en)?|unterricht|do|does|will)(?-u:\b)|[课課]程?",
        )
    });
    // Words that don't tell what is off.
    static CALLED_OFF: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)cancel|called\s+off|postpone|suspend|annul|entf[äa]ll|f[äa]llt|fallen|取消|[暂暫]停|停[课課]|session|meeting|seminar|workshop|s[ée]ance|s[ée]minaire|sitzung|veranstaltung",
        )
    });
    // Only a part of the week, another way to meet, or a class that isn't cancelled.
    static NOT_ALL: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)[?？]|(?-u:\b)(?:begins?|starts?|ends?|until|hours?|half|(?:not|isn['’]t|nicht|pas)\s+(?:been\s+)?(?:cancel\w*|annul\w*|aus|entf[äa]ll\w*))(?-u:\b)|[不未没沒][会會被有]?(?:取消|停[课課])|online|zoom|teams|virtual|remote|record|asynchron|video|instead|distanc|ligne|[线線]上|[网網]",
        )
    });
    let names = names_of_days_off(statement);
    let dates = dates_in(statement, order);
    let is_own =
        |date: &DateMention| (date.start.month, date.start.day) == (day.month(), day.day());
    let mut rest = without_dates(statement.to_string(), order);
    let doubts = [&WEEKDAY, &ELSEWHERE, &NOT_ALL];
    if !dates.iter().all(is_own) || doubts.iter().any(|words| words.is_match(&rest)) {
        return false;
    }
    for name in &names {
        rest.replace_range(name.clone(), &" ".repeat(name.len()));
    }
    let is_empty = |words: &str| {
        let words = CLASS.replace_all(words, " ");
        !FILLER
            .replace_all(&words, " ")
            .contains(char::is_alphabetic)
    };
    let marks = MARK.find_iter(statement).map(|mark| mark.range());
    let mut from = 0;
    let end = std::iter::once(statement.len()..statement.len());
    let parts = marks.chain(end).map(|mark| {
        let part = from..mark.start;
        from = mark.end;
        part
    });
    let of_part = |part: &Range<usize>| {
        let part = part.clone();
        names.iter().filter(move |name| part.contains(&name.start))
    };
    let (off, others): (Vec<_>, Vec<_>) = parts.partition(|part| of_part(part).next().is_some());
    let says_only_that = |part: &Range<usize>| {
        let words = &statement[part.clone()];
        let is_the_class = !dates.is_empty()
            || CLASS.is_match(words)
            || of_part(part).any(|name| !CALLED_OFF.is_match(&statement[name.clone()]));
        // ("Lecture 1 cancelled")
        is_the_class
            && is_empty(&rest[part.clone()])
            && !rest[part.clone()].contains(char::is_numeric)
            && (is_empty(&rest[..part.start]) || CALLED_OFF.is_match(words))
    };
    !names_other(&MARK.replace_all(&rest, " "))
        && !others.into_iter().any(|part| CLASS.is_match(&rest[part]))
        && off.iter().any(says_only_that)
}

/// Whether a part of a statement says that the class on a topic is off, with no mark in between:
/// "Walls cancelled", "CANCELLED Walls", "*Cancelled* Walls"; in small letters before the topic
/// ("Cancelled Walls") only where the row `was` about it. Not "Quiz 2 cancelled", "Cancelled
/// contracts" or "Why flights are cancelled"; and where a colon follows (`names_more`), only such a
/// topic, too: "Walls cancelled: instructor ill", not "Order cancelled: consumer law".
fn calls_off_its_topic(part: &str, names_more: bool, was: &str) -> bool {
    static BEHIND: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?P<topic>.*?\S)\s+[*_~]*(?P<is>(?:is|are|(?:has|have)\s+been|will\s+be)\s+)?[*_]*(?:cancell?ed|called\s+off)[*_]*(?:\s+(?:this\s+week|today))?[\s.!]*$|^(?P<chinese>.*\S)\s+取消\s*$",
        )
    });
    static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"^(?:\P{L}|(?i:week|wk)(?-u:\b))*?(?P<mark>[*_]*)(?P<word>(?i:cancell?ed))[*_]*\s+(?P<topic>\S.*)$",
        )
    });
    // "Walls not cancelled", "The show that was cancelled"
    static NOT_SO: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:not|never|unless|as\s+(?:usual|scheduled|planned|normal))(?-u:\b)|n['’]t(?-u:\b)|(?-u:\b)(?:was|were|gets?|got|being|be|that|which)\s*$",
        )
    });
    static QUESTION: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:if|when|why|how|what|which)(?-u:\b)"));
    // Another meeting than the class ("Review session"), or what belongs to it ("Readings", "Class
    // photo").
    static ELSE: LazyLock<Regex> = LazyLock::new(|| {
        let class = r"(?:class(?:es)?|lectures?|seminars?|sessions?|meetings?)";
        regex(&format!(
            concat!(
                r"(?i)(?-u:\b)(?:discussions?|q\s*&\s*a|field\s*trips?|excursions?|rehearsals?|sec\.?\s+\w+|l(?:ec)?\s?\d{{4}})(?:[-\s]+{class})?\s*$",
                r"|(?-u:\b)(?:tas?|reviews?|study|problems?|practice|help|mornings?|afternoons?|evenings?)[-\s]+{class}\s*$",
                r"|^\P{{L}}*(?:the\s+)?readings?\s*$",
                r"|(?-u:\b){class}\s+(?:notes?|slides?|recordings?|videos?|readings?|participation|photos?|halls?|tours?)(?-u:\b)",
            ),
            class = class
        ))
    });
    let is_topic = |words: &str| {
        words.contains(char::is_alphabetic) && !names_other(words) && !ELSE.is_match(words)
    };
    if let Some(found) = BEHIND.captures(part) {
        let topic = found.name("topic").or(found.name("chinese"));
        return topic.is_some_and(|topic| {
            let topic = topic.as_str().trim_end_matches([',', '，', ' ']);
            let is_said = found.name("is").is_none() || !QUESTION.is_match(topic);
            let is_its = !names_more || stood_there(topic, was);
            is_its && is_said && is_topic(topic) && !NOT_SO.is_match(topic)
        });
    }
    let Some(found) = BEFORE.captures(part) else {
        return false;
    };
    let (word, topic) = (&found["word"], &found["topic"]);
    // (Capitals say nothing where all words have them.)
    let stands_out = !found["mark"].is_empty()
        || !word.contains(char::is_lowercase) && topic.contains(char::is_lowercase);
    is_topic(topic) && (stands_out || stood_there(topic, was))
}

/// Whether a row `was` about a topic, which wasn't cancelled then.
fn stood_there(topic: &str, was: &str) -> bool {
    const OFF: [&str; 2] = ["cancelled", "canceled"];
    let is_end = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    let (was, topic) = (was.to_lowercase(), normalise(topic).to_lowercase());
    let mut found = was.match_indices(topic.trim());
    found.any(|(at, topic)| {
        let (before, behind) = (&was[..at], &was[at + topic.len()..]);
        let last = before.trim_end_matches(['*', '_', ' ']);
        let next = behind.trim_start_matches(['*', '_', ' ']);
        let is_off = OFF
            .iter()
            .any(|word| last.ends_with(word) || next.starts_with(word));
        is_end(before.chars().next_back()) && is_end(behind.chars().next()) && !is_off
    })
}

/// `was`: what the row said before (`says_no_classes_now`).
fn calls_off_the_week(statement: &str, was: &str, order: Option<NumericOrder>) -> bool {
    const CLASS: &str = "(?:class(?:es)?|lectures?|seminars?|sessions?|meetings?|teaching|instruction|lessons?|school)";
    // What makes a session another one than the class.
    const OTHER: &str = r"(?:tutorials?|labs?|laboratory|recitations?|workshops?|tas?|reviews?|discussions?|study|problems?|practice|help|q\s*&\s*a|mornings?|afternoons?|evenings?)";
    static NO_CLASS: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            concat!(
                r"(?i)(?:(?-u:\b)(?:no[-\s]+(?:{other}(?:\s*,\s*{other})*\s*(?:,?\s*n?or\s+|/\s*)(?:no\s+)?)?{class}",
                r"|(?:not|never)\s+have\s+(?:any\s+|a\s+)?{class}|without\s+(?:class(?:es)?|lectures?))",
                r"|n['’]t\s+(?:have\s+(?:any\s+|a\s+)?|any\s+){class}",
                r"|(?-u:\b)neither\s+(?:{class}\s+n?or|(?:{other}(?:\s*,\s*{other})*\s*,?\s*n?or\s+(?:a\s+|the\s+)?){class}))(?-u:\b)",
            ),
            class = CLASS,
            other = "(?:tutorials?|labs?|office\\s+hours?)",
        ))
    });
    // "课程取消", and not "实验课取消" (the lab) or "习题课取消" (the exercises), but "课程和实验课取消".
    static CHINESE_OFF: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?P<other>实验|實驗|辅导|輔導|习题|習題|答疑|讨论|討論|上机|上機)?[课課]程?(?:已经?|已經)?[都均]?(?:取消|暂停|暫停)",
        )
    });
    static CLASS_AND: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?P<other>实验|實驗|辅导|輔導|习题|習題|答疑|讨论|討論|上机|上機)?(?:[课課]程|(?:正|理论|理論|大|讲|講)[课課])\s*(?:以?及|和|与|與|跟|、)\s*$",
        )
    });
    // "No lecture notes", "no class participation marks". (With a capital, it is the next cell of a
    // table that lost its columns: "No class Assignment 2 due".)
    static OF_CLASS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"^(?:-|\s+)(?:notes?|slides?|recordings?|capture|videos?|readings?|materials?|handouts?|participation|attendance|marks?|tests?|quiz(?:zes)?|assignments?|homework|exercises?|activit(?:y|ies)|discussions?|presentations?)(?-u:\b)",
        )
    });
    // A week's name, and the words of other languages.
    static FREE_WEEK: LazyLock<Regex> = LazyLock::new(|| {
        let german = "(?:vorlesung(?:en)?|sitzung(?:en)?|(?:lehr)?veranstaltung(?:en)?|seminare?|lehre|unterricht)";
        regex(&format!(
            concat!(
                r"(?i)(?-u:\b)(?:(?:teaching|lecture|class)[-\s]free|non[-\s](?:teaching|contact|instructional)\s+weeks?",
                r"|(?:consolidation|activity|enrichment|flex(?:ible)?|catch[-\s]?up|independent\s+(?:work|study)|self[-\s]study|well(?:ness|[-\s]?being))\s+weeks?",
                r"|(?:pas\s+de|aucune?)\s+(?:cours|s[ée]ances?|s[ée]minaires?)",
                r"|keine?\s+{german}|{german}(?:\s*(?:/|&|und)\s*(?:[üu]bung(?:en)?|tutori(?:um|en)))?\s+(?:f[äa]llt|fallen|entf[äa]ll(?:t|en)|find(?:et|en)\s+nicht)",
                r"|(?:vorlesungs|unterrichts)frei\w*|lesewochen?)(?-u:\b)",
                r"|(?-u:\b)(?:cours|s[ée]ances?)(?:(?:\s*,\s*{french})*\s*(?:/|&|et|ou)\s*{french})?\s+(?:(?:est\s+|sont\s+)?annul[ée]|n['’](?:a|ont|aura|auront)\s+pas\s+lieu(?:\s*(?:$|[^\s\p{{L}}])|\s+(?:cette|ce|le|pendant|pour)(?-u:\b)))",
                // (Not "sin clase de laboratorio".)
                r"|(?-u:\b)(?:clases?\s+(?:cancelad|suspendid)as?(?-u:\b)|(?:sin|no\s+(?:hay|habr[áa])|se\s+(?:cancela|suspende)n?(?:\s+las?)?)\s+clases?(?:\s*(?:$|[^\s\p{{L}}])|\s+(?:esta|por)(?-u:\b)))",
                r"|停[课課]|放假|期中假|[不没沒]上[课課]|[无無][课課]|[没沒]有?[课課]",
            ),
            german = german,
            french =
                r"(?:les?\s+|la\s+)?(?:td|tp|labos?|laboratoires?|travaux|ateliers?|tutorats?)",
        ))
    });
    // Also with other parts of the course ("Lecture and tutorial cancelled").
    static CLASS_OFF: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            concat!(
                r"(?i)(?-u:\b){class}(?:(?:\s*,\s*{part})*\s*,?\s*(?:/|&|and|or)\s*{part})?",
                r"(?:\s+(?:(?:(?:for|of|in)\s+)?(?:this|the)\s+week|today|on))?\s+(?:(?:is|are|has|have|will|be|been)\s+)*(?:cancell?ed|called\s+off|postponed|suspended|off)(?-u:\b)",
            ),
            class = CLASS,
            part = format!(
                r"(?:the\s+)?(?:(?:{OTHER}\s+)?{CLASS}|tutorials?|labs?|laborator(?:y|ies)|recitations?|workshops?|sections?|office\s+hours?)"
            ),
        ))
    });
    static NOT_HELD: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:(?-u:\b)not|n['’]t)\s+(?:be\s+)?(?:meet(?:ing)?|held|tak(?:e|ing)\s+place|in\s+session)(?:\s+(?:this|today|during|on|at|for|as|the\s+week|until\s+(?:after|the)|in\s+(?:observance|honou?r|(?:the\s+)?(?:\w+\s+)?weeks?))(?-u:\b)|\s+(?:in|until)\s{2,}|\s+(?:in|until)\s*$|\s*[.,!;；]|\s*$)",
        )
    });
    // "We will not meet in class this week", and not "… in class, but on Zoom".
    static NOT_IN_CLASS: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?:(?-u:\b)not|n['’]t)\s+meet(?:ing)?\s+in\s+class(?-u:\b)"));
    static INSTEAD: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:but\s+(?:rather\s+|instead\s+)?(?:at|in|on|via|over|online)|meet(?:ing|s)?\s+(?:at|in|on)|(?:on|via|over)\s+(?:zoom|teams)|zoom\s+(?:class|lecture|session|meeting))(?-u:\b)",
        )
    });
    static UNTIL: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?-u:\b)until(?-u:\b)"));
    // "Class does not meet until 2:15"
    static LATER_THAT_DAY: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)until\s+(?:the\s+(?:morning|afternoon|evening|second)(?-u:\b)|\d{1,2}(?:[:.]\d{2}|\s*[ap]\.?m))",
        )
    });
    // "Online review session, we do not meet"
    static WE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?-u:\b)we(?:['’]\w+|\s+\w+)?\s*$"));
    static NOT: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?:(?-u:\b)not|n['’]t)(?-u:\b)"));
    static ANY_CLASS: LazyLock<Regex> =
        LazyLock::new(|| regex(&format!(r"(?i)(?-u:\b){CLASS}(?-u:\b)")));
    // "Lab session", "review session", "evening class", "section L0201 class"
    static OTHER_MEETING: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?:{BESIDE}|(?-u:\b)(?:{OTHER}|sec(?:tion|\.)?\s+\w+|l(?:ec)?\s?\d{{4}}))(?:-|\s+)$"
        ))
    });
    // "Morning and afternoon classes"
    static WHOLE_DAY: LazyLock<Regex> = LazyLock::new(|| {
        let time = "(?:mornings?|afternoons?|evenings?)";
        regex(&format!(r"(?i)(?-u:\b){time}\s*(?:/|&|and)\s*{time}\s+$"))
    });
    const PART: &str =
        r"(?:(?:labos?|laboratoires?|quiz(?:zes)?|tests?|homework|assignments?)(?-u:\b))";
    const DISCUSSION: &str = r"(?:discussions?(?:\s+sections?)?)";
    // "(No lecture, )tutorial, or office hours on (Friday)"
    static OTHERS_TOO: LazyLock<Regex> = LazyLock::new(|| {
        let part = format!("(?:{CLASS}|{BESIDE}|{PART})");
        regex(&format!(
            r"(?i)^(?:\s*{part}\s*[,，]?)*\s*(?:or|nor|ou|oder)\s+(?:no\s+|the\s+)?{part}\s+(?:(?:on|this|le|am)\s+)?$"
        ))
    });
    const A_DAYS: &str = r"(?:(?:mon|tues?|wed(?:nes)?|thu(?:rs?)?|fri)(?:day)?(?:['’]s)?\s+)?";
    // "(Cancelled: )lab session and (lecture)", "tutorials and Tuesday (lecture)"
    static TOGETHER_WITH: LazyLock<Regex> = LazyLock::new(|| {
        let part = format!(
            r"(?:the\s+)?(?:{OTHER}\s+{CLASS}|{DISCUSSION}|{CLASS}|{BESIDE}|{PART})(?:\s+\d+)?"
        );
        regex(&format!(
            r"(?i)^\s*(?:(?:both|all|this\s+week['’]s)\s+)?(?:{part}\s*[,，]?\s*)+(?:(?:and|&|et|\+)\s+(?:the\s+)?|/\s*){A_DAYS}$"
        ))
    });
    // "(Cancelled: )tutorial, (lecture)": the list ends with it, or goes on.
    static LISTED_WITH: LazyLock<Regex> = LazyLock::new(|| {
        let part = format!(r"(?:{OTHER}\s+{CLASS}|{DISCUSSION}|{BESIDE}|{PART})(?:\s+\d+)?");
        regex(&format!(r"(?i)^\s*(?:{part}\s*[,，]\s*)+{A_DAYS}$"))
    });
    static LIST_GOES_ON: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:$|[,，])"));
    static JOINED: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?-u:\b){CLASS}\s*(?:and|&|/)\s*(?:the\s+)?{BESIDE}"
        ))
    });
    static TO_DAY: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^\s*(?:(?:on|this|next)\s+)?$"));
    static IN: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?-u:\b)in[-\s]+$"));
    static OTHER_WEEK: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:next|last|previous)\s+(?:weeks?|time|class|lecture)(?-u:\b)|semaine\s+(?:prochaine|derni[èe]re)|n[äa]chste[nr]?\s+woche|[上下][个個]?(?:[周週]|星期)",
        )
    });
    // "(本周不上课，下周)补课"
    static GOES_ON: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:make[-\s]?up|resumes?)(?-u:\b)|[补補][课課]|照常|正常|恢[复復]|[继繼][续續]",
        )
    });
    static REASON: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:due\s+to|because|owing\s+to|en\s+raison|wegen|por|debido\s+a)(?-u:\b)[^:：;()（）–—]*",
        )
    });
    // "Cancelled: quiz 2"
    static CALLED_OFF: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)cancel|postpone|annul|取消"));
    // What is said of something else: "(Cancelled - )tutorials run as usual", "quiz 2 moved to …",
    // "see the announcement about quiz 2".
    static REMARK: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s*(?:please\s+)?(?:see|check)(?-u:\b)|(?-u:\b)(?:(?:moved|due|postponed|rescheduled|as\s+(?:usual|scheduled|planned|normal)|still|comme\s+d['’]habitude|wie\s+gewohnt)(?-u:\b)|go(?:es)?\s+(?:on|ahead)(?-u:\b))|照常",
        )
    });
    // "Both Tue and Thu (sessions cancelled)": all classes of the week.
    static BOTH_DAYS: LazyLock<Regex> = LazyLock::new(|| {
        let day = r"(?:mon|tues?|wed(?:nes)?|thu(?:rs?)?|fri)(?:day)?";
        regex(&format!(
            r"(?i)(?-u:\b)both\s+{day}\s*(?:and|&|/)\s*{day}\s+(?P<class>{CLASS}(?-u:\b))"
        ))
    });
    let blank = |found: &regex::Captures<'_>| " ".repeat(found[0].len());
    let own = without_references(&without_other_breaks(statement));
    let own = BOTH_DAYS.replace_all(&own, |found: &regex::Captures<'_>| {
        let class = &found["class"];
        " ".repeat(found[0].len() - class.len()) + class
    });
    let own = without_dates(REASON.replace_all(&own, blank).into_owned(), order);
    // Whether the word for the class that starts there is another meeting's.
    let is_others = |at: usize| {
        let before = &own[..at];
        OTHER_MEETING.is_match(before) && !WHOLE_DAY.is_match(before)
    };
    // Whether the last class named up to there is another meeting than the class.
    let is_other = |until: usize| {
        let named = ANY_CLASS.find_iter(&own[..until]).last();
        named.is_some_and(|class| is_others(class.start()))
    };
    // Only a name of days off, and no topic that has the word. (What is said of the class has the
    // rules above.)
    let is_name = |part: &str| {
        if NOT.is_match(part) && ELSEWHERE.is_match(part) || CLASS_OFF.is_match(part) {
            return false;
        }
        let names = names_of_days_off(part);
        let mut rest = part.to_string();
        for name in &names {
            rest.replace_range(name.clone(), &" ".repeat(name.len()));
        }
        let rest = FILLER.replace_all(&rest, " ");
        !names.is_empty() && !rest.contains(char::is_alphabetic)
    };
    let week_until = break_week(&own).map(|name| {
        let at = name.as_ptr() as usize - own.as_ptr() as usize;
        at + name.len()
    });
    const COMMAS: [char; 2] = [',', '，'];
    const MARKS: [char; 14] = [
        ':', '：', '(', ')', '（', '）', '[', ']', '【', '】', '–', '—', ',', '，',
    ];
    let marks = own.match_indices(&MARKS[..]);
    let dashes = own.match_indices(" - ");
    let mut ends: Vec<(usize, usize)> = marks
        .chain(dashes)
        .map(|(at, mark)| (at, at + mark.len()))
        .collect();
    ends.push((own.len(), own.len()));
    ends.sort_unstable();
    let mut from = 0;
    for (end, next) in ends {
        let (start, part, rest) = (from, &own[from..end], &own[next..]);
        // What stands behind a part is another matter ("No class - essay due next week"), unless
        // it goes on after a comma ("No class, next Monday").
        let before = &own[..end];
        let is_comma = own[end..].starts_with(COMMAS);
        // ("No lecture, tutorial, or office hours on Friday", and not "No class this week, Friday
        // tutorials as usual" or "Class cancelled, next class November 3".)
        let goes_on = |words: &Regex| {
            words.find(rest).is_some_and(|day| {
                let (until, behind) = (&rest[..day.start()], &rest[day.end()..]);
                let mut words = behind.split(&[',', '，', ';', '；', '(', '（', '–', '—'][..]);
                let words = words.next().unwrap_or_default();
                let is_of_another = ANY_CLASS.is_match(day.as_str())
                    || ANY_CLASS.is_match(words)
                    || GOES_ON.is_match(words)
                    || names_other(words);
                (TO_DAY.is_match(until) || OTHERS_TOO.is_match(until)) && !is_of_another
            })
        };
        if is_comma && (goes_on(&WEEKDAY) || goes_on(&OTHER_WEEK)) {
            continue;
        }
        if OTHER_WEEK.is_match(before) {
            return false;
        }
        if week_until.is_some_and(|until| until <= end) {
            return true;
        }
        if !is_comma {
            from = next;
        }
        // ("Monday: no class")
        if WEEKDAY.is_match(before) {
            continue;
        }
        let is_class = |found: Match<'_>| !OF_CLASS.is_match(&part[found.end()..]);
        let is_here = |found: &Match<'_>| {
            let elsewhere = ELSEWHERE.find(&part[found.start()..]);
            elsewhere.is_none_or(|it| it.start() >= found.len())
        };
        // ("Lecture and lab sessions cancelled": one of them is the class.)
        let is_class_off = |found: Match<'_>| {
            let mut named = ANY_CLASS.find_iter(found.as_str());
            named.any(|class| !is_others(start + found.start() + class.start())) && is_here(&found)
        };
        let is_ours = |found: &Match<'_>| {
            WE.is_match(&part[..found.start()]) || !is_other(start + found.start())
        };
        // ("Presentations will not be held until November 10")
        let has_subject = |found: &Match<'_>| {
            let before = &part[..found.start()];
            !UNTIL.is_match(found.as_str()) || WE.is_match(before) || ANY_CLASS.is_match(before)
        };
        let is_not_held =
            |found: Match<'_>| is_ours(&found) && has_subject(&found) && is_here(&found);
        let is_not_in_class =
            |found: Match<'_>| is_ours(&found) && !INSTEAD.is_match(&own[start + found.end()..]);
        let is_class_in_chinese = |found: regex::Captures<'_>| {
            let Some(other) = found.name("other") else {
                return true;
            };
            let class = CLASS_AND.captures(&part[..other.start()]);
            class.is_some_and(|class| class.name("other").is_none())
        };
        let mut off_in_chinese = CHINESE_OFF.captures_iter(part);
        if FREE_WEEK.is_match(part)
            || off_in_chinese.any(is_class_in_chinese)
            || NO_CLASS.find_iter(part).any(is_class)
            || CLASS_OFF.find_iter(part).any(is_class_off)
        {
            return true;
        }
        // ("Lecture and tutorial will not be held")
        if names_other(&JOINED.replace_all(before, " ")) {
            continue;
        }
        // Behind a colon stands what is off: what is named first ("Cancelled: lab 3, class as usual"),
        // and what it is joined to. Behind a dash it can be a remark ("CANCELLED - watch the lecture
        // recording", "Cancelled - tutorials run as usual", "Cancelled - quiz 2 moved to November 3").
        let is_of_other = || {
            let what = rest
                .split(&['(', '（', '–', '—'][..])
                .next()
                .unwrap_or_default();
            let is_the_class = |class: Match<'_>| {
                let first = &what[..class.start()];
                !IN.is_match(first)
                    && !OTHER_MEETING.is_match(first)
                    && !OF_CLASS.is_match(&what[class.end()..])
                    && (!names_other(first)
                        || TOGETHER_WITH.is_match(first)
                        || LISTED_WITH.is_match(first)
                            && LIST_GOES_ON.is_match(&what[class.end()..]))
            };
            let names_class = ANY_CLASS.is_match(what);
            CALLED_OFF.is_match(part)
                && match own[end..].starts_with([':', '：']) {
                    true => {
                        (names_other(what) || names_class)
                            && !ANY_CLASS.find_iter(what).any(is_the_class)
                    }
                    false => names_other(what) && !names_class && !REMARK.is_match(what),
                }
        };
        // ("Cancelled, instructor away", and not "Holidays, feasts and glazes")
        let is_whole = !is_comma || CALLED_OFF.is_match(part);
        // (The colon of "2:15" ends a part too.)
        let later = LATER_THAT_DAY.find(&own[start..]);
        if later.is_some_and(|later| later.start() < part.len()) {
            continue;
        }
        if NOT_HELD.find_iter(part).any(is_not_held)
            || NOT_IN_CLASS.find_iter(part).any(is_not_in_class)
            || is_whole && is_name(part) && !is_other(start) && !is_of_other()
            || calls_off_its_topic(part, own[end..].starts_with([':', '：']), was)
        {
            return true;
        }
    }
    false
}

/// A day that a schedule row calls off in a week with classes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DayOff {
    pub day: OffDay,
    /// Right beside the words for it ("no class on Monday"); else it may be another matter's.
    pub beside: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum OffDay {
    /// "No class on October 12".
    Date(DateMention),
    /// "No class on Monday", of the row's week.
    Weekday(Weekday),
}

impl OffDay {
    /// Its first and its last day, in the week of `monday` or near it.
    pub(super) fn placed(&self, monday: NaiveDate) -> Option<(NaiveDate, Option<NaiveDate>)> {
        let date = match self {
            OffDay::Weekday(day) => {
                return Some((add_days(monday, day.num_days_from_monday().into()), None));
            }
            OffDay::Date(date) => date,
        };
        let Placement::Date(start) = place_after(date.start, monday) else {
            return None;
        };
        match date.end.map(|end| place_end(end, start)) {
            None => Some((start, None)),
            Some(Placement::Date(end)) => Some((start, Some(end))),
            Some(_) => None,
        }
    }
}

/// The days that a row with a date of its own calls off: "Week 6 (Oct 12–16): Cells;
/// no class on Monday". Such a week has classes. None for a week off by its name ("Reading
/// week, no class on Monday or Tuesday").
pub(super) fn days_off_in(
    row: &str,
    week_dates: &WeekDates,
    order: Option<NumericOrder>,
) -> Vec<DayOff> {
    static WEEKDAY: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:(?P<mo>mon(?:day)?|lun(?:di)?|montag)|(?P<tu>tue(?:s(?:day)?)?|mardi|dienstag)|(?P<we>wed(?:nesday)?|mercredi|mittwoch)",
            r"|(?P<th>thu(?:rs?(?:day)?)?|jeudi|donnerstag)|(?P<fr>fri(?:day)?|vendredi|freitag))(?-u:\b)",
            r"|(?:星期|[周週])(?:(?P<zmo>一)|(?P<ztu>二)|(?P<zwe>三)|(?P<zth>四)|(?P<zfr>五))",
        ))
    });
    static LINKS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:[\s,:&/·(（–—-]|['’]s|(?-u:\b)(?:on|the|this|that|for|is|are|and|class|classes|lecture|session|le|la|les|cours|et|am|und|mon(?:day)?|tue(?:s(?:day)?)?|wed(?:nesday)?|thu(?:rs?(?:day)?)?|fri(?:day)?)(?-u:\b))*$",
        )
    });
    if !week_dates.own || is_named_week(row) {
        return Vec::new();
    }
    let dates = dates_in(row, order);
    let mut out = Vec::new();
    let ends = |(at, c): (usize, char)| {
        (matches!(c, '|' | '\t' | '\n') || ends_statement(row, at, c)).then(|| at + c.len_utf8())
    };
    let mut from = 0;
    for end in row.char_indices().filter_map(ends).chain([row.len()]) {
        let (range, part) = (from..end, &row[from..end]);
        from = end;
        let names: Vec<Range<usize>> = [&BREAK_WORD, &DAYS_OFF]
            .iter()
            .flat_map(|words| words.find_iter(part))
            .map(|found| range.start + found.start()..range.start + found.end())
            .collect();
        if names.is_empty() || !names_days_off(part).is_some_and(|named| named.own) {
            continue;
        }
        let beside = |day: &Range<usize>| {
            names.iter().any(|name| {
                let between = name.end.min(day.end)..name.start.max(day.start);
                between.start >= between.end || LINKS.is_match(&row[between])
            })
        };
        let others = dates
            .iter()
            .filter(|date| range.contains(&date.range.start) && may_be_days_off(row, date));
        out.extend(others.map(|date| DayOff {
            day: OffDay::Date(date.clone()),
            beside: beside(&date.range),
        }));
        for found in WEEKDAY.captures_iter(part) {
            let at = found.get(0).map_or(0..0, |whole| whole.range());
            let at = range.start + at.start..range.start + at.end;
            if dates.iter().any(|date| date.range.contains(&at.start)) {
                continue;
            }
            let is = |names: [&str; 2]| names.iter().any(|name| found.name(name).is_some());
            let day = match () {
                () if is(["mo", "zmo"]) => Weekday::Mon,
                () if is(["tu", "ztu"]) => Weekday::Tue,
                () if is(["we", "zwe"]) => Weekday::Wed,
                () if is(["th", "zth"]) => Weekday::Thu,
                () => Weekday::Fri,
            };
            out.push(DayOff {
                day: OffDay::Weekday(day),
                beside: beside(&at),
            });
        }
    }
    out
}

/// Whether a date in words that name days off may be one of them: not when something is due or
/// the classes go on.
pub(super) fn may_be_days_off(text: &str, mention: &DateMention) -> bool {
    !is_deadline_for(ClaimKind::Break, text, mention)
}

/// "Reading week begins October 13"; also with the date in another cell of the row.
pub(super) fn says_begins(text: &str, mention: &DateMention) -> bool {
    static BEGINS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:(?-u:\b)(?:begins?|beginning|starts?|starting|from|commences?|d[ée]bute|d[ée]but|commence|[àa]\s+partir\s+du|du)(?-u:\b)[\s:]*(?:on\s+)?(?:the\s+|le\s+)?|从|從|自)\s*$",
        )
    });
    static WEEK_BEGINS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:week|break|recess|rel[âa]che|lecture)\s+(?:begins|starts|commences?|d[ée]bute)(?-u:\b)",
        )
    });
    BEGINS.is_match(&text[..mention.range.start]) || WEEK_BEGINS.is_match(text)
}

/// "… and ends on October 28", "until September 8".
pub(super) fn says_ends(text: &str, mention: &DateMention) -> bool {
    static ENDS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:(?-u:\b)(?:ends?|ending|until|till?|through|thru|finish(?:es)?|se\s+termine|jusqu['’]au|bis|endet)(?-u:\b)[\s:]*(?:(?:on|the|le|am|zum)\s+)*|[到至])\s*$",
        )
    });
    ENDS.is_match(&text[..mention.range.start])
}

/// The dates of a break row that may be the break's: in a cell that names the break, or in one
/// of their own (a schedule's date column), and no deadline's.
pub(super) fn break_dates(
    row: &str,
    headings: Option<&[String]>,
    order: Option<NumericOrder>,
) -> Vec<DateMention> {
    let cells = row_cells(row, headings);
    let own = week_dates(row, headings, order);
    let in_named_cell = |mention: &DateMention| {
        let cell = cells.iter().find(|cell| holds(cell, mention));
        cell.is_some_and(|cell| mentions_break(&row[cell.clone()]))
            && !is_deadline(row, mention, &BREAK_WORD)
    };
    dates_in(row, order)
        .into_iter()
        .filter(|mention| in_named_cell(mention) || own.dates.contains(mention))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::parse::find_dates;

    fn heading(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn a_week_and_its_number_stand_in_one_cell() {
        let weeks = |text: &str| -> Vec<u32> {
            let tokens = week_tokens(text, &dates_in(text, None));
            tokens.into_iter().map(|(number, _)| number).collect()
        };
        assert!(weeks("One post every week\t10%\tfrom Sept 14").is_empty());
        assert!(weeks("Draft, before reading week\t5%\tOct 23").is_empty());
        assert_eq!(weeks("Week 5\tOct 6"), [5]);
    }

    /// A row that leaves out its first or its last cells has those that it has in their columns.
    #[test]
    fn the_cells_of_a_row_that_leaves_some_out() {
        let found = |row: &str, names: &[&str]| -> Vec<String> {
            let cells = row_cells(row, Some(&heading(names))).into_iter();
            cells.map(|cell| row[cell].trim().to_string()).collect()
        };
        let units = &["Unit", "Week", "Date", "Topic"][..];
        let weeks = &["Week", "Date", "Topic", "Room"][..];
        for (names, row, cells) in [
            // The unit's cell goes on from the row above. Its bar looks like one before the row.
            (
                units,
                "| 2 | Sept 15 | Kilns",
                &["", "2", "Sept 15", "Kilns"][..],
            ),
            (&units[..3], "| 2 | Sept 15 |", &["", "2", "Sept 15"]),
            (
                weeks,
                "| Oct 27 | Reading week | DH 1",
                &["", "Oct 27", "Reading week", "DH 1"],
            ),
            // Closed by a bar and without its number, the row may lack any cell.
            (
                weeks,
                "| Oct 27 | Reading week |",
                &["Oct 27", "Reading week"],
            ),
            (
                weeks,
                "| 2 | Sept 15 | Kilns | DH 1 |",
                &["2", "Sept 15", "Kilns", "DH 1"],
            ),
            // With tabs, the last ones are left out, and the first ones are there.
            (
                weeks,
                "\tOct 27\tReading week",
                &["", "Oct 27", "Reading week", ""],
            ),
            (weeks, "2\tSept 15", &["2", "Sept 15", "", ""]),
            (weeks, "Oct 27\tReading week", &["Oct 27", "Reading week"]),
            (&weeks[..2], "\t2\tSept 15", &["2", "Sept 15"]),
        ] {
            assert_eq!(found(row, names), cells, "{row}");
        }
    }

    fn days(mentions: &[DateMention]) -> Vec<(u32, u32)> {
        mentions
            .iter()
            .map(|m| (m.start.month, m.start.day))
            .collect()
    }

    /// What a quote is part of ends at a wide cell that names a break and its days.
    #[test]
    fn a_date_below_a_break_with_its_days_is_another_statement() {
        let wide = "26–30 oct. : Semaine de lecture (aucun cours)";
        assert_eq!(statement("", wide, "\n2 nov.\n8\nPuits"), wide);
        for quote in ["2 nov.", "2 nov.\nPuits"] {
            assert_eq!(statement(&format!("{wide}\n"), quote, ""), quote);
        }
    }

    #[test]
    fn a_table_of_work_or_groups_is_no_schedule() {
        let lists = |line: &str| lists_work(&headings(line).unwrap());
        for heading in [
            "Assessment | Week | Due date | Weight",
            "Assignment | Week | Date",
            "Tutorial | Week | Date",
            "What | Week | Deadline",
            "Leistung | Woche | Datum",
        ] {
            assert!(lists(heading), "{heading}");
        }
        for heading in [
            "Week | Assignment | Due",
            "Week | Due date",
            "Topic | Week | Due",
            "What | Week | Date | Homework due",
            "Date | Week | Topic",
            "Woche | Datum | Thema | Übungsblatt",
        ] {
            assert!(!lists(heading), "{heading}");
        }
    }

    #[test]
    fn a_rows_own_date_is_its_date_columns() {
        let header = heading(&["Week", "Topic", "Date"]);
        let due = heading(&["Week", "Topic", "Essay", "Due"]);
        type Case<'a> = (&'a str, Option<&'a [String]>, &'a [(u32, u32)]);
        let cases: &[Case<'_>] = &[
            ("Week 3 (Sept 21): quiz 1", None, &[(9, 21)]),
            ("Week 9 (November 3): midterm in class.", None, &[(11, 3)]),
            ("Week 3 – 14 September", None, &[(9, 14)]),
            ("### Week 1 · May 11 · Seeds", None, &[(5, 11)]),
            ("- **Week 3** – 14 September: topic", None, &[(9, 14)]),
            ("3  Sept 21–25  Test review", None, &[(9, 21)]),
            ("第3周（9月21日）：测验", None, &[(9, 21)]),
            ("| 7 | Midterm | Oct 20 |", Some(&header), &[(10, 20)]),
            ("7 Midterm Oct 20", Some(&header), &[(10, 20)]),
            ("7\nMidterm\nOct 20", None, &[(10, 20)]),
            ("| 7 | Oct 20 | Midterm |", None, &[(10, 20)]),
            // The date first, then the number.
            (
                "- January 8 (week 1): Lines, quiz on Jan 11",
                None,
                &[(1, 8)],
            ),
            ("**Sept 8** – Week 1 – Maps", None, &[(9, 8)]),
            ("9 Sept. (Week 1): Maps", None, &[(9, 9)]),
            ("9 Sept. | Week 1 | Maps", None, &[(9, 9)]),
            ("9月21日（第3周）：测验", None, &[(9, 21)]),
            ("Quiz on January 11 (week 1)", None, &[]),
            ("January 11: quiz (week 1)", None, &[]),
            // Only the date column's.
            ("| 8 | Essay 1 (Nov 2) |  |", Some(&header), &[]),
            ("| 8 | Reading week | 1 | Nov 2 |", Some(&due), &[]),
            ("8 | Reading week | Essay 1 due | Nov 2", None, &[]),
            // Beside work that is due, or a test.
            ("Week 1: Introduction (quiz 1 due Sept 14)", None, &[]),
            ("Week 2: Sampling. Quiz Sept 22", None, &[]),
            ("Week 2: Sampling. Sept 22: quiz 1", None, &[]),
            ("Week 6: Exam 1 – 14 October", None, &[]),
            ("Week 2: Essay 1 is due\nSept 22", None, &[]),
            ("Semaine 3 : remise du devoir le 22 septembre", None, &[]),
            ("第3周：细胞，9月22日小测", None, &[]),
            // Another date of the row may be the lecture's.
            ("Week 2: quiz Sept 22, lecture Sept 15", None, &[(9, 15)]),
            ("Week 2: Sampling, Sept 15", None, &[(9, 15)]),
        ];
        for (row, columns, expected) in cases {
            let found = week_dates(row, *columns, None);
            assert_eq!(days(&found.dates), *expected, "{row}");
        }
    }

    #[test]
    fn a_shortened_word_ends_no_sentence() {
        for (text, count) in [
            ("We start on Sept. 8. Bring Prof. Demo's book, vol. 2.", 2),
            (
                "Am 10. November entfällt die Sitzung. Danach geht es weiter.",
                2,
            ),
            ("It is in Room 10. Bring a pen.", 2),
            ("There is no class. We go on later.", 2),
        ] {
            assert_eq!(sentences(text).len(), count, "{:?}", sentences(text));
        }
    }

    #[test]
    fn a_rows_date_that_cant_be_read_is_seen() {
        for (row, unread) in [
            ("Week 4 (Sept 31): topic", true),
            ("Week 4 | 31/9 | topic", true),
            ("Week 4 (Sept 29): topic", false),
            ("Week 4 (Sept 29): read pages 1-18", false),
            ("Week 4: topic, chapter 3", false),
            ("Week 4: marching on, 12 people", false),
            ("Cours annulé mar. 13", true),
        ] {
            let dates = find_dates(row, None);
            assert_eq!(has_unread_date(row, &dates), unread, "{row}: {dates:?}");
        }
    }

    #[test]
    fn headings_are_the_tables_own() {
        for before in [
            "Week | Topic | Date\n1 | Basics | Sept 8\n",
            "Grades\n\n| Week | Topic | Date |\n|---|---|---|\n",
            "Intro\nWeek\nTopic\nDate\n1\nBasics\nSept 8\n",
            "Week\tTopic\tDate\n",
        ] {
            assert_eq!(
                headings(before),
                Some(heading(&["Week", "Topic", "Date"])),
                "{before:?}"
            );
        }
        assert_eq!(headings("Essay | Weight\nWeek 1 (Sept 8)\n"), None);
        // One cell a line: a column of dates further on doesn't begin the heading.
        for names in [
            &["Week", "Date", "Topic"][..],
            &["Week", "Topic", "Date", "Reading"],
            &["Date", "Week", "Topic"],
            &["Date", "Topic"],
        ] {
            let before = format!("Lab plan\n\n{}\n1\nBasics\n", names.join("\n"));
            assert_eq!(headings(&before), Some(heading(names)), "{before:?}");
            assert_eq!(title(&before), Some("Lab plan"), "{before:?}");
        }
        // Another table's "Week" further up isn't this one's.
        let before = "Week\nTopic\n1\nBasics\nDate\nTopic\nSept 8\n";
        assert_eq!(headings(before), Some(heading(&["Date", "Topic"])));
        // A table that runs the other way: its first line is no heading of columns.
        assert_eq!(table_heading("Week | 1 | 2 | 3"), None);
        assert_eq!(
            table_heading("Date | Week | Topic"),
            Some(heading(&["Date", "Week", "Topic"]))
        );
    }

    #[test]
    fn the_words_beside_a_date_say_what_it_is_for() {
        let due = |kind: ClaimKind, text: &str| -> Vec<bool> {
            let mentions = find_dates(text, None);
            let deadline = mentions.iter().map(|m| is_deadline_for(kind, text, m));
            deadline.collect()
        };
        use ClaimKind::{Break, FirstClass, LastClass};
        for (kind, text, expected) in [
            (FirstClass, "Classes begin Tuesday, Sept. 8", vec![false]),
            (
                FirstClass,
                "Classes begin Sept 8. Drop deadline Sept 21",
                vec![false, true],
            ),
            (
                FirstClass,
                "Sept 8 classes begin, Sept 15 quiz 1",
                vec![false, true],
            ),
            (
                FirstClass,
                "Classes begin: Sept 8\nQuiz 1: Sept 15",
                vec![false, true],
            ),
            (LastClass, "Last class (quiz 5) Dec 1", vec![false]),
            (LastClass, "Last class, with quiz 5: Dec 1", vec![true]),
            (LastClass, "Last day to drop: Nov 9", vec![true]),
            (LastClass, "Dernier cours : 2 décembre", vec![false]),
            (LastClass, "Date limite d'abandon : 9 novembre", vec![true]),
            (
                LastClass,
                "最后一次课：12月1日；期中考试：10月20日",
                vec![false, true],
            ),
            (Break, "Reading week: Oct 26–30", vec![false]),
            (Break, "Midterm break Oct 26–30", vec![false]),
            (Break, "Reading week; essay 1 due Nov 2", vec![true]),
            (Break, "Take-home test, Nov 2–6", vec![true]),
        ] {
            assert_eq!(due(kind, text), expected, "{text}");
        }
    }

    #[test]
    fn a_break_row_names_the_break_and_little_else() {
        for (row, expected) in [
            ("Week 8: Reading week, no class", Some(true)),
            (
                "Week 8 (Oct 27): Fall break (no lectures or tutorials)",
                Some(true),
            ),
            ("Week 8: Break", Some(true)),
            ("Week 8: Fall recess", Some(true)),
            ("第8周：阅读周", Some(true)),
            ("Semaine 8 : relâche", Some(true)),
            ("Week 8: No class, Smith away", Some(true)),
            ("Week 8: No seminar, Smith away", Some(true)),
            ("Woche 8: Herbstferien", Some(true)),
            // A lesson's topic, too.
            ("Woche 8: Kapitel 5, Herbstferien", None),
            ("Semaine 8 : Les vacances", None),
            ("Week 4: loops, break and continue statements", None),
            ("Week 6: Cells and tissues; no class on Monday", None),
            ("Week 7: Midterm week", Some(false)),
            ("Week 3: Sampling", Some(false)),
        ] {
            assert_eq!(names_break(row), expected, "{row}");
        }
    }

    #[test]
    fn a_row_may_call_off_only_a_part_of_the_course() {
        let columns = |last: &str| ["Week", "Date", "Topic", last].map(String::from);
        for (row, last, expected) in [
            ("Week 6 (Oct 13): Lecture as usual, no seminar", "", true),
            ("6 | Oct 13 | Cells | No seminar", "Notes", true),
            ("6 | Oct 13 | Cells | No meeting", "Tutorial", true),
            ("6 | Oct 13 | Cells | No meeting", "Lab / Tutorial", true),
            ("6 | Oct 13 | Cells | No meeting", "Lecture / Lab", false),
            ("6 | Oct 13 | Cells | No meeting", "Notes", false),
            ("6 | Oct 13 | Reading week | No meeting", "Tutorial", false),
            ("Week 6 (Oct 13): No seminar, Smith away", "", false),
            ("Week 6 (Oct 13): Cells; no class", "", false),
            ("6 | Oct 13 | Cells | Titration", "Lab", false),
        ] {
            let columns = columns(last);
            let columns = (!last.is_empty()).then_some(&columns[..]);
            assert_eq!(calls_off_a_part(row, columns, None), expected, "{row}");
        }
    }

    #[test]
    fn a_row_calls_off_its_classes_and_not_what_is_beside_them() {
        let (mut silent, mut unasked, mut off) = (Vec::new(), Vec::new(), Vec::new());
        for off in [
            "Class will not meet in week 8",
            "Class will not meet in the eighth week",
            "Class will not meet on October 27",
            "Class will not meet in observance of the day of mourning",
            "Class does not meet, regular classes resume on November 3",
            "Class does not meet, Zoom office hours instead",
            "Class does not meet (conference)",
            "Class does not meet, review session online",
            "Lecture is off this week",
            "No class meeting",
            "No classes: conference",
            "No class, readings only",
            "No class Assignment 2 due",
            "We won't have class this week",
            "There isn't any class this week",
            // What comes behind it is about something else.
            "No class - essay due next week",
            "Class cancelled - make-up next week",
            "No class: catch up on last week's readings",
            "We do not meet this week, see you next week",
            "We do not meet - essay 1 due",
            "Reading week (midterm next week)",
            "Holiday - essay 1 due",
            "Holiday (no labs)",
            "We do not meet; work on your essays",
            "Class will not be held; watch the recording",
            "We will not meet in class this week",
            "Class will not meet in honor of the day of mourning",
            "Class does not meet the week of October 26",
            "Class does not meet until after the break",
            "The class will not be held until the following week",
            "Class does not meet until November 10",
            "Lecture and discussion session cancelled",
            "CANCELLED - quiz 2 moved to next class",
            "CANCELLED - watch the lecture recording",
            "We do not meet (I am in my office until 3 pm)",
            "Cancelled (lecture slides on Canvas)",
            "Cancelled, instructor away",
            "CANCELLED, I am at a conference",
            "Cancelled - tutorials run as usual",
            "Cancelled (the lab still meets)",
            "Cancelled: both lab and lecture",
            "Cancelled: lab + lecture",
            "No class this week, on Thursday office hours as usual",
            "Class cancelled this week, on Friday there is a lab",
            "课程和实验课取消",
            "本周理论课、习题课取消",
            "本周课程已取消",
            "We will not meet in class this week but read chapter 5",
            "The course does not meet the week of October 19",
            "The course does not meet; watch the recordings",
            "Class does not meet all week",
            "[Class does not meet]",
            "We do not meet in class; online module instead",
            "No class, office hours on Friday",
            "No lecture, tutorial, or office hours",
            "Class cancelled, next class November 3",
            "We do not meet this week, next class November 3",
            "No class this week, Friday tutorials run as usual",
            "No class this week, tutorials on Friday as usual",
            "No class this week, Friday class as usual",
            "Online review session, we do not meet",
            // With other parts of the course.
            "Lecture and tutorial cancelled",
            "Lecture and lab sessions cancelled",
            "Lecture/lab session cancelled",
            "All classes and lab sessions are cancelled",
            "Class and review session cancelled",
            "Morning and afternoon classes cancelled",
            "Classes, labs and tutorials are cancelled",
            "Lectures/labs cancelled",
            "Cancelled: lecture and tutorial",
            "Cancelled: lab session and lecture",
            "Cancelled: tutorial 3 and the lecture",
            "Cancelled: lecture and lab session",
            "Cancelled: class and quiz 2",
            "Cancelled: glaze",
            "Lab sessions and lectures cancelled",
            // What is elsewhere is another matter.
            "Lecture is cancelled this week but the recording is on Zoom",
            "Cours et TD annulés",
            "课程取消",
            "本周课程取消",
            "陶土课取消",
            "停课一周",
            "本周停课，实验照常",
            "實驗課照常，課程取消",
            "Instructor away, no class",
            "No lecture this week, online quiz instead",
            "No lecture notes, as there is no lecture",
            "DEMO101 class cancelled",
            "Labs as usual, class cancelled",
            "Evening and day: class cancelled",
            "Flex week activities",
            "Aucun cours",
            // The class stands behind other parts of the course.
            "Cancelled: tutorial, lecture",
            "Cancelled: tutorial, lecture, lab",
            "Cancelled: lab 3, lecture",
            "Cancelled: tutorials and Tuesday lecture",
            "Cancelled: tutorials and Tuesday's lecture",
            "Cancelled: labs, Tuesday lecture",
            "No tutorials or lectures",
            "No labs, tutorials, or classes",
            "Class and office hours are cancelled",
            "Lecture and tutorial will not be held",
            "Lecture and lab: cancelled",
            "Class and tutorials - cancelled",
            "Vorlesung und Übung fallen aus",
            "Le cours et le TD n'auront pas lieu",
            "理论课和实验课都取消",
            "理论课和实验课均取消",
            // What is said of something else.
            "Cancelled - quiz 2 moved to November 3",
            "Cancelled — quiz 2 moved to November 3",
            "Cancelled (quiz 2 moved to November 3)",
            "Cancelled, quiz 2 moved to November 3",
            "Cancelled - essay 1 due November 3",
            "Cancelled - see announcement about quiz 2",
            "Cancelled, please check the announcement about quiz 2",
            "Cancelled: discussion sections, lecture",
            "Cancelled: discussion sections and lecture",
            "Cancelled: review session, lecture",
            "Neither lecture nor tutorial this week",
            "Neither lecture nor lab",
            "Neither tutorials nor lectures",
            "Neither tutorials, labs nor classes",
            "本周不上课，下周补课",
            "本周停课，下周继续",
            "Class cancelled, next week we resume",
            // In brackets, beside the topic.
            "[CANCELLED] Lexical Analysis",
            "Glaze [CANCELLED]",
            "【取消】釉料",
            "[Fällt aus] Glasuren",
            "[Lecture cancelled] Lab as usual",
            // Both days of the week.
            "Both Tue and Thu sessions cancelled - no class this week",
            "Both Tuesday and Thursday lectures are cancelled",
            "Both classes this week are cancelled",
            "Both lectures this week are cancelled",
            "All classes for this week are cancelled",
            "Both classes on October 27 and October 29 are cancelled",
            "Lecture and lab this week are cancelled",
            // Nothing stands between the word and the topic.
            "Walls cancelled",
            "Walls CANCELLED",
            "Walls Canceled.",
            "Walls *cancelled*",
            "Walls **CANCELLED**",
            "~~Walls~~ cancelled",
            "Walls is cancelled",
            "Walls has been cancelled",
            "Walls called off",
            "Walls cancelled this week",
            "Walls cancelled (instructor ill)",
            "Walls cancelled - instructor ill",
            "Walls cancelled, see announcement",
            "Walls (part 2) cancelled",
            "Walls, cancelled",
            "Case study cancelled",
            "Literature review cancelled",
            "Ch. 5 cancelled",
            "CANCELLED Chapter 5: Walls",
            "How to fire clay cancelled",
            "Museum visit cancelled",
            "Lecture 8 cancelled",
            "CANCELLED Walls",
            "CANCELED Walls",
            "*CANCELLED* Walls",
            "**Cancelled** Walls",
            "_Cancelled_ Walls",
            "CANCELLED Walls: an introduction",
            "CANCELLED Walls - read ch. 5 at home",
            "釉料 取消",
            // Other languages.
            "Gastvortrag und Seminar fallen aus (kein Unterricht)",
            "Le cours n'aura pas lieu",
            "Le cours n'aura pas lieu en raison d'un congrès",
            "Clase cancelada por congreso",
            "Clases suspendidas",
            "(sin clase - congreso)",
            "No hay clase esta semana",
            "No hay clases",
            "No habrá clase por huelga",
            "Se cancela la clase",
            "Se cancelan las clases esta semana",
            "Cancelada",
            "Cancelada por congreso",
            "Ausgefallen wegen Krankheit",
            "Abgesagt",
            "暂停一次",
        ] {
            for row in [
                format!("Week 8 (October 27): {off}"),
                format!("8\t{off}"),
                format!("8\tOct 27\t{off}\tch. 5"),
                format!("8 | Oct 27 | {off} | ch. 5"),
            ] {
                if !says_no_classes(&row, None) {
                    silent.push(row);
                }
            }
            // (A first reading asks about the week: every word that a sync knows has to do that.)
            if !names_days_off(off).is_some_and(|named| named.own) {
                unasked.push(off);
            }
        }
        assert!(silent.is_empty(), "{silent:#?}");
        assert!(unasked.is_empty(), "{unasked:#?}");
        assert!(says_no_classes("Tuesday, October 27: No class", None));
        for on in [
            // Another meeting.
            "Glaze; lab session cancelled",
            "Glaze. Tutorial sessions are cancelled this week.",
            "Glaze (lab class cancelled)",
            "Glaze; TA session cancelled",
            "Glaze; review session postponed",
            "Glaze; the review session will not take place",
            "Glaze; the review session will not meet in class",
            "Review session: cancelled",
            "Glaze; help session is cancelled",
            "Glaze; Q&A session cancelled",
            "Glaze; section L0201 class cancelled",
            "Glaze; LEC 0201 class cancelled",
            "Glaze - evening class cancelled, afternoon class as usual",
            "Glaze; tutorial and lab cancelled",
            "Lecture as usual, tutorial cancelled",
            "Cancelled: quiz 2",
            "Cancelled - quiz 2",
            "Cancelled: quiz 2, lab 3",
            "Cancelled: tutorials",
            "Cancelled: tutorial, lab",
            "Cancelled: tutorial, lecture as usual",
            "Cancelled: tutorials, Tuesday lecture as usual",
            "Cancelled: tutorial, lecture moved to Wednesday",
            "Cancelled: tutorials, quiz in lecture",
            "Cancelled: tutorial, lecture quiz",
            "Cancelled: lab, lecture hall B",
            "Quiz 2 cancelled - moved to November 3",
            "Lab 3 cancelled - report moved to November 3",
            "Lab 3 - cancelled, report due November 3",
            "[Lab cancelled] Glaze",
            "Glaze [quiz 2 cancelled]",
            "Glaze [lab: cancelled]",
            "No tutorials or office hours",
            "No labs, lecture as usual",
            "No tutorial or lecture notes",
            "Both Tue and Thu labs cancelled",
            "Both Tue and Thu review sessions cancelled",
            "Both Tue and Thu classes meet",
            "Tue lecture meets as usual; Thu session cancelled",
            "Review session and lab will not be held",
            "Review session and lab: cancelled",
            "Lecture and lab as usual (quiz cancelled)",
            "Lecture and lab (break at noon)",
            "Übung fällt aus, Vorlesung wie gewohnt",
            "Le TD n'aura pas lieu",
            "实验课和习题课都取消",
            "Sin clase de laboratorio",
            "No hay clases de laboratorio",
            "Se cancela la clase de laboratorio",
            "Se cancela el laboratorio",
            "Laboratorio cancelado",
            // Beside the word stands something else than the topic.
            "Quiz 2 cancelled",
            "Essay 1 is cancelled",
            "CANCELLED Quiz 2",
            "*Cancelled* tutorial",
            "Walls and tutorial cancelled",
            "Walls, quiz cancelled",
            "Review session cancelled",
            "Midterm review cancelled",
            "Evening class cancelled",
            "L0201 cancelled",
            "CANCELLED Review session",
            "Field trip cancelled",
            "Field trip, cancelled",
            "Readings cancelled",
            "Class photo cancelled",
            "Lecture recording cancelled",
            "Walls not cancelled",
            "Walls isn't cancelled",
            "Walls as usual, film cancelled",
            "Why flights are cancelled",
            "What happens when a show is cancelled",
            "The show that was cancelled",
            "How shows get cancelled",
            "Order cancelled: consumer law",
            "Walls and cancelled contracts",
            "Cancelled Walls",
            "Cancelled flights: a case study",
            "CANCELLED FLIGHTS",
            "The cancelled dam project",
            "Walls cancelled?",
            "作业 取消",
            "Neither lecture notes nor slides",
            "Neither lab nor tutorial",
            "Neither quiz nor essay",
            "Cancelled - quiz 2, see announcement",
            "Cancelled: discussion sections",
            "Cancelled: discussion sections, lecture as usual",
            "Glaze. Cancelled: lab session",
            "Cancelled: review session",
            "Cancelled: lab 3, class as usual",
            "Glaze (cancelled: quiz 2 in class)",
            "Cancelled: in-class quiz",
            "Cancelled: in-class debate",
            "Cancelled: lecture quiz 3",
            "Review session: will not take place",
            "Cancelled this week: office hours and review session",
            "Tutorial and review session cancelled",
            "实验课取消",
            "釉料；辅导课取消",
            "釉料（习题课取消）",
            "釉料；答疑课取消",
            "釉料；討論課暫停",
            "釉料；上机课程取消",
            // Another week, or one day.
            "Holidays, feasts and glazes",
            "Reading week is next week",
            "Reading week, next week",
            "下周不上课，本周照常",
            "哺乳动物，下周停课",
            "Next week: reading week",
            "No class next week",
            "No class, Monday",
            "No class, next Monday",
            "No class, Monday (labs as usual)",
            "Glaze; no lecture, tutorial, or office hours on Friday",
            "Glaze; no class, lab or office hours next week",
            "Glaze; no lecture, lab or quiz this Friday",
            "Émaux ; pas de cours, TD ou labo lundi",
            // Something of the class.
            "Glaze; no lecture notes will be posted",
            "Glaze; no lecture slides this week",
            "Glaze; no class participation marks this week",
            "Glaze; no session notes",
            "Glaze (no lecture recording)",
            "Glaze; we do not have class readings",
            // Another room or time.
            "Class will not be held in person",
            "Glaze; the lecture is not held in the usual room",
            "Class will not meet in SS 1069 but in BA 1130",
            "Class will not meet on campus",
            "Class will not meet at the usual time",
            "Glaze; class off campus",
            "Classes are off campus this week",
            "Class off-site: the kiln",
            "Glaze: classes are offline",
            "Glaze: classes are off-line",
            "Lecture will not be in session format",
            "We will not meet in class but on Zoom",
            "We will not meet in class, but on Zoom",
            "We will not meet in class this week - Zoom lecture",
            "Glaze; we will not meet in class, we meet in the lab",
            "Presentations will not be held until November 10",
            "Presentations will not be held until the following week",
            "Class does not meet until 2:15",
            "We will not meet until the afternoon",
            "Glaze; discussion session cancelled",
            "Glaze; discussion session and lab session cancelled",
            "Problem session cancelled",
            "实验课已取消",
            "辅导课和实验课取消",
            "辅导课程和实验课取消",
            "Cancelled (quiz 2)",
            "Cancelled, quiz 2",
            "Quiz 2: cancelled, see the forum",
            "Glaze; lab session cancelled, class as usual",
            "课程照常，实验课取消",
            "No class, Monday, labs as usual",
        ] {
            for row in [format!("Week 8 (October 27): {on}"), format!("8\t{on}")] {
                if says_no_classes(&row, None) {
                    off.push(row);
                }
            }
        }
        assert!(off.is_empty(), "{off:#?}");
    }

    /// "Cancelled Walls" is the topic of the week, or a topic of its own.
    #[test]
    fn a_topic_that_stood_there_can_be_cancelled() {
        for (was, now, is_off) in [
            ("8 Oct 27 Walls ch. 8", "Cancelled Walls", true),
            ("8 Oct 27 Walls ch. 8", "canceled walls", true),
            ("8 Oct 27 walls ch. 8", "CANCELLED WALLS", true),
            ("Week 8 (Oct 27): Walls", "Cancelled Walls", true),
            (
                "8 Oct 27 Walls, part 2 ch. 8",
                "Cancelled Walls, part 2",
                true,
            ),
            (
                "8 Oct 27 Walls ch. 8",
                "Cancelled Walls (instructor ill)",
                true,
            ),
            (
                "8 Oct 27 Walls ch. 8",
                "Walls cancelled: instructor ill",
                true,
            ),
            (
                "8 Oct 27 Walls ch. 8",
                "Order cancelled: consumer law",
                false,
            ),
            (
                "8 Oct 27 Order cancelled: consumer law",
                "Order cancelled: consumer law",
                false,
            ),
            ("8 Oct 27 Walls ch. 8", "Cancelled flights", false),
            ("8 Oct 27 Wallsend ch. 8", "Cancelled Walls", false),
            ("8 Oct 27 Drywalls ch. 8", "Cancelled Walls", false),
            (
                "8 Oct 27 Cancelled flights ch. 8",
                "Cancelled flights",
                false,
            ),
            ("8 Oct 27 Quiz 2 ch. 8", "Cancelled quiz 2", false),
        ] {
            let was = normalise(was);
            for row in [
                format!("Week 8 (Oct 27): {now}"),
                format!("8\tOct 27\t{now}\tch. 8"),
            ] {
                let says = says_no_classes_now(&row, &was, None);
                assert_eq!(says, is_off, "{was:?} {row:?}");
            }
        }
    }

    #[test]
    fn a_row_with_a_weeks_number_is_one_of_the_weeks() {
        let headings = ["Date", "Week", "Topic"].map(String::from);
        for (row, expected) in [
            ("Part I: Earth", true),
            ("| Part I: Earth | | |", true),
            ("Sept 1\t\tOrientation", true),
            ("| Sept 1 | – | Orientation |", true),
            ("Sept 8\t1\tClay", false),
            ("\t1\t", false),
            ("| | 1 | |", false),
            ("Sept 8\tall\tClay", false),
            ("", false),
        ] {
            assert_eq!(comes_before_weeks(row, &headings), expected, "{row}");
        }
    }

    #[test]
    fn a_dated_row_without_a_number_may_be_the_weeks_second_class() {
        let weeks = Some("Week | Date | Topic");
        for (heading, row, expected) in [
            (weeks, "| | Sept 10 | Kilns |", true),
            (weeks, "\tSept 10\tKilns", true),
            (weeks, "\tSept 10", true),
            (weeks, "1 | Sept 10 | Kilns", false),
            (weeks, "| | Sept 10 | No class |", false),
            (weeks, "| | Sept 10 | Thanksgiving |", false),
            // (The date of something else.)
            (weeks, "| | Essay 1 due Sept 10 | Kilns |", false),
            (Some("Week | Topic"), "| | Kilns (Sept 10) |", false),
            (Some("Week | Topic"), "Sept 10", false),
            (weeks, "| | | Kilns |", false),
            (Some("Date | Week | Topic"), "Sept 10", true),
            // A list of what is due has no classes, whatever its weeks.
            (
                Some("Assignment | Week | Date"),
                "Essay 1 | | Sept 10",
                false,
            ),
            (Some("Class | Date | Topic"), "| | Sept 10 | Kilns |", true),
            (None, "\tSept 10\tKilns", true),
            (None, "Sept 10\tKilns", false),
            (None, "Sept 10: Kilns", false),
        ] {
            let headings = heading.map(|heading| headings(heading).unwrap());
            let found = is_dated_without_number(row, headings.as_deref(), None);
            assert_eq!(found, expected, "{heading:?} {row:?}");
        }
    }

    #[test]
    fn a_breaks_dates_stand_with_its_name_or_alone() {
        for (row, expected) in [
            ("– | Reading week | Essay 1 due Nov 2", vec![]),
            ("8 | Reading week | Take-home test, Nov 2–6", vec![]),
            (
                "– | Thanksgiving, no class Monday | Quiz 3 due Oct 16",
                vec![],
            ),
            ("8 | Oct 26–30 | Reading week", vec![(10, 26)]),
            (
                "8 | Reading week (Oct 26–30) | Essay due Nov 2",
                vec![(10, 26)],
            ),
            ("Week 8 (Oct 27): Reading week", vec![(10, 27)]),
        ] {
            assert_eq!(days(&break_dates(row, None, None)), expected, "{row}");
        }
    }
}
