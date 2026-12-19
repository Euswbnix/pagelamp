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

use chrono::{NaiveDate, Weekday};
use regex::Regex;

use super::extraction::{ClaimKind, WeekKind};
use super::scan::break_phrase;
use crate::dates::add_days;
use crate::dates::parse::{
    DateMention, NumericOrder, PartialDate, Placement, find_dates, normalise, numeric_order,
    place_after, place_end,
};

/// A heading line longer than this is no table's.
const MAX_HEADER_CHARS: usize = 120;
/// Heading cells of a one-cell-per-line table: at most this many.
const MAX_HEADER_CELLS: usize = 6;
/// Words a row may have besides those that name a break, and still be about the break only.
const MAX_OTHER_WORDS: usize = 2;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid wording regex")
}

/// Work that is due and tests, in the languages course materials are written in.
static DEADLINE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:due|deadlines?|quiz(?:zes)?|tests?|mid-?\s?terms?|exams?|examinations?|drop|withdraw(?:al)?|submit(?:ted)?|submissions?|hand(?:ed)?[-\s]?in|last\s+day\s+to|remises?|remettre|rendre|date\s+limite|examens?|intra|abandon|soumettre|soumissions?)(?-u:\b)|[ée]ch[ée]ance|contr[ôo]les?(?-u:\b)|d[ée]p[ôo]ts?(?-u:\b)|截止|提交|上交|交作[业業]|测验|測驗|小测|小測|考试|考試|期中|退课|退課|退选|退選",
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
        r"(?i)(?-u:\b)(?:first|last|class(?:es)?|lectures?|tutorials?|seminars?|labs?|sessions?|meetings?|instruction|teaching|week\s+of|begins?|beginning|starts?|starting|ends?|cours|rentr[ée]e|d[ée]but|fin|premi[eè]re?|derni[eè]re?)(?-u:\b)|开课|開課|上课|上課|结课|結課|首次|第一次|最后|最後",
    )
});

/// A break that takes a whole week. ("Midterm week" and "Spring Week 5" have classes.)
static BREAK_WEEK: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:(?:reading|study)\s+(?:weeks?|breaks?|recess)|(?:mid-?\s?)?(?:term|semester|session)\s+(?:breaks?|recess)|(?:fall|autumn|spring)\s+(?:breaks?|recess)|half[-\s]term|(?:break|recess)\s+week|weeks?\s+off|semaines?\s+de\s+(?:lecture|cong[ée]s?|rel[âa]che))(?-u:\b)|阅读周|閱讀週",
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

/// Any word for days without class. Wider than the scan's keywords: what it finds may also be
/// about something else ("loops and break statements"). "No tutorials" isn't one: the lectures
/// go on.
static BREAK_WORD: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:breaks?|recess|vacations?|holidays?|closed|closure|no\s+(?:class(?:es)?|lectures?|teaching|instruction|meetings?|school|sessions?)|class(?:es)?\s+(?:is\s+|are\s+)?cancell?ed|(?:do|does|will)\s+not\s+meet|(?:do|does|wo)n['’]t\s+meet|study\s+(?:weeks?|days?)|reading\s+(?:weeks?|days?)|day\s+off|days\s+off|week\s+off|thanksgiving|easter|good\s+friday|labou?r\s+day|family\s+day|remembrance\s+day|christmas|new\s+year|vacances|pause|pas\s+de\s+cours|rel[âa]che|semaines?\s+de\s+lecture)(?-u:\b)|(?-u:\b)cong[ée]s?|(?-u:\b)f[ée]ri[ée]s?|阅读周|閱讀週|放假|停课|停課|假期|寒假|春假|休息|国庆|國慶|中秋",
    )
});

/// Words that go with a break's name and say nothing of their own.
static BREAK_FILLER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:fall|autumn|winter|spring|reading|study|mid-?term|the|and|or|university|campus|college|is|on|from|to|all|week|wk|semaine|lectures?|tutorials?|seminars?|labs?|class(?:es)?|no)(?-u:\b)",
    )
});

/// A week's number at the start of a row (or of a heading or a list's line), with what may stand
/// before the row's own date.
static BEFORE_OWN_DATE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^[\s|#*_+•·–—-]*(?:(?:(?:week|wk|semaine|woche)\s*[-–—.:#]?\s*)?\d{1,2}(?-u:\b)|第\s*\d{1,2}\s*[周週])(?:\*\*|__)?(?:[\s|:：.,·()（）\-–—]|(?-u:\b)(?:week|of|the|starting|starts|beginning|begins|from|du|le)(?-u:\b))*$",
    )
});

/// The week's number a row starts with.
static BEFORE_OWN_DATE_START: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^[\s|#*_+•·–—-]*(?:(?:week|wk|semaine|woche)\s*[-–—.:#]?\s*\d{1,2}(?-u:\b)|第\s*\d{1,2}\s*[周週])",
    )
});

/// A column that holds each week's own date.
static DATE_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:dates?|days?|when|week\s+of|mon(?:day)?s?|tue(?:s(?:day)?)?s?|wed(?:nesday)?s?|thu(?:rs(?:day)?)?s?|fri(?:day)?s?|lectures?|class(?:es)?|jours?)(?-u:\b)|日期|时间|時間",
    )
});

/// A heading cell that makes a line the heading of a schedule.
static SCHEDULE_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)^[\s*_]*(?:(?:week|wk|dates?|semaine|sem)(?-u:\b)|日期|周次|[周週][\s*_]*$)")
});

/// The column of the weeks' numbers.
static WEEK_COLUMN: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^[\s*_#]*(?:(?:week|wk|semaine|sem)(?-u:\b)[\s.*_#]*(?:no\.?|number|num[ée]ro|n°)?|周次|[周週]数?|週數)[\s.*_#]*$",
    )
});

/// A cell that holds only a week's number.
static NUMBER_CELL: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)^[\s*_]*(?:(?:week|wk|semaine|sem\.?)\s*)?(?P<n>\d{1,2})[\s.*_)]*$")
});

/// The first cell of a one-cell-per-line row: only a week's number, or a dash for none.
static FIRST_CELL: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)^\s*(?:(?:(?:week|wk)\s*)?\d{1,2}|第\s*\d{1,2}\s*[周週]|[-–—])\s*$")
});

/// The cells of a schedule row or heading (byte ranges, trimmed): split at bars, else at tabs,
/// else at line ends when the first line is only a number, else at wide gaps.
fn cells(text: &str) -> Vec<Range<usize>> {
    let first_line = text.lines().next().unwrap_or_default();
    cells_by(text, FIRST_CELL.is_match(first_line))
}

/// The cells of a row of the table with these `headings`: also one a line.
fn row_cells(row: &str, headings: Option<&[String]>) -> Vec<Range<usize>> {
    let one_a_line = headings.is_some_and(|headings| headings.len() == row.lines().count());
    if one_a_line {
        cells_by(row, true)
    } else {
        cells(row)
    }
}

/// The cells of a table's heading as the material writes it.
pub(super) fn heading_cells(heading: &str) -> Option<Vec<String>> {
    let heading = heading.trim();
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
    let column = headings.iter().position(|h| WEEK_COLUMN.is_match(h))?;
    let cells = row_cells(row, Some(headings));
    let number = |found: regex::Captures<'_>| found["n"].parse::<u32>().ok();
    if cells.len() > 1 {
        return number(NUMBER_CELL.captures(&row[cells.get(column)?.clone()])?);
    }
    let first = find_dates(row, None).into_iter().next()?;
    let opens = !row[..first.range.start].chars().any(char::is_alphanumeric);
    if !(opens && column == 1 && DATE_HEADING.is_match(&headings[0])) {
        return None;
    }
    number(AFTER_DATES.captures(&row[first.range.end..])?)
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

/// How many of `lines`, from the first one, are one wrapped line of running text; a line that
/// `starts_row` isn't.
pub(super) fn wrapped(lines: &[&str], starts_row: impl Fn(&str) -> bool) -> usize {
    let more = lines
        .windows(2)
        .take_while(|pair| runs_on(pair[0]) && !starts_anew(pair[1]) && !starts_row(pair[1]));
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
            !runs_on(line) || starts_anew(next)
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
            !runs_on(&whole_line()) || starts_anew(next)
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
    let no_digit = |line: &str| !line.chars().any(char::is_numeric);
    (0..lines.len()).rev().find_map(|at| {
        let line = lines[at];
        if line.chars().count() > MAX_HEADER_CHARS || !no_digit(line) {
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
        let alone: Vec<String> = lines[at..]
            .iter()
            .take(MAX_HEADER_CELLS)
            .map(|line| line.trim())
            .take_while(|line| {
                !line.is_empty() && cell_number(line).is_none() && !is_date_cell(line, None)
            })
            .map(str::to_string)
            .collect();
        (alone.len() > 1).then_some(alone)
    })
}

/// The dates of a schedule row that may be its week's.
pub(super) struct WeekDates {
    pub dates: Vec<DateMention>,
    /// They are the row's own: in its date column, right after its number, or a cell by
    /// themselves. Else they only occur in its words ("Week 1: Introduction, tutorials start
    /// Sept 17").
    pub own: bool,
}

/// The dates of a schedule row that may be the start of its week: those of its own date column,
/// or right after the week's number; without any, those that aren't a deadline's.
pub(super) fn week_dates(
    row: &str,
    headings: Option<&[String]>,
    order: Option<NumericOrder>,
) -> WeekDates {
    let mentions = find_dates(row, order);
    let cells = row_cells(row, headings);
    let columns = headings.filter(|headings| headings.len() == cells.len());
    if let Some(columns) = columns {
        let dated = |at: usize| DATE_HEADING.is_match(&columns[at]) && !heads_work(&columns[at]);
        if (0..columns.len()).any(dated) {
            let in_column = mentions.into_iter().filter(|mention| {
                let cell = cells.iter().position(|cell| holds(cell, mention));
                cell.is_some_and(dated) || is_after_number(row, mention)
            });
            return WeekDates {
                dates: in_column.collect(),
                own: true,
            };
        }
    }
    let own = |mention: &DateMention| {
        is_after_number(row, mention)
            || is_whole_cell(row, &cells, mention, columns)
            || ends_row_under_date(row, mention, headings)
    };
    let (own, others): (Vec<_>, Vec<_>) = mentions.into_iter().partition(own);
    if !own.is_empty() {
        return WeekDates {
            dates: own,
            own: true,
        };
    }
    let in_deadline_column = |mention: &DateMention| {
        let cell = cells.iter().position(|cell| holds(cell, mention));
        columns
            .zip(cell)
            .is_some_and(|(columns, at)| heads_work(&columns[at]))
    };
    let others = others
        .into_iter()
        .filter(|mention| !in_deadline_column(mention) && !is_deadline(row, mention, &CLASS));
    WeekDates {
        dates: others.collect(),
        own: false,
    }
}

/// Whether a column is about work that is due or tests.
fn heads_work(heading: &str) -> bool {
    static WORK: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:homework|hw|assignments?|problem\s+sets?|exercises?|(?:lab|work|exercise)\s*sheets?|devoirs?|travaux)(?-u:\b)|作业|作業",
        )
    });
    DEADLINE.is_match(heading) || WORK.is_match(heading)
}

fn holds(cell: &Range<usize>, mention: &DateMention) -> bool {
    cell.start <= mention.range.start && mention.range.start < cell.end
}

/// "Week 3 (Sept 21)", "3 | Sept 21".
pub(super) fn is_after_number(row: &str, mention: &DateMention) -> bool {
    BEFORE_OWN_DATE.is_match(&row[..mention.range.start])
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
fn is_beside_a_break(text: &str, mention: &DateMention) -> bool {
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

/// Whether a text says that its classes are on Mondays (not its office hours).
pub(super) fn says_mondays(text: &str) -> bool {
    static MONDAYS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:mondays|mon\s*(?:/|,|&|and)|lundis|(?:every|each|on)\s+monday|monday,?\s+(?:from\s+)?\d{1,2}(?:[:.]\d{2}|\s*(?:[-–]|to|a\.?m|p\.?m))|tous\s+les\s+lundis|le\s+lundi|(?-i:M/?[WT]/?F?)(?-u:\b))|(?:每?[周週]|星期)一",
        )
    });
    static CLASSES: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:class(?:es)?|lectures?|seminars?|sessions?|meets?|meeting|course|cours|s[ée]ances?)(?-u:\b)|[课課]",
        )
    });
    static OTHER: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)(?-u:\b)(?:office|drop-?in|tutorials?|labs?|bureau|permanence)(?-u:\b)|答疑")
    });
    let statements = text.lines().flat_map(sentences);
    statements.into_iter().any(|statement| {
        MONDAYS.is_match(statement)
            && CLASSES.is_match(statement)
            && !OTHER.is_match(statement)
            && !DEADLINE.is_match(statement)
    })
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
fn clause(text: &str, at: &Range<usize>) -> Range<usize> {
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
            r"^(?:Januar|Februar|März|April|Mai|Juni|Juli|August|September|Oktober|November|Dezember)(?:\W|$)",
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
    let dates = find_dates(&rest, None);
    let in_date = |at: usize| dates.iter().any(|date| date.range.contains(&at));
    let words = rest
        .split(|c: char| !c.is_alphabetic())
        .filter(|word| word.chars().count() > 1)
        .filter(|word| !in_date(word.as_ptr() as usize - rest.as_ptr() as usize));
    // "Break" alone may be about something else ("Loops and break").
    let named = break_week(row).is_some() || break_phrase(row).is_some();
    let most = if named { MAX_OTHER_WORDS } else { 0 };
    (words.count() <= most).then_some(true)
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
    let dates = find_dates(row, order);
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

/// `text` with the break names that only date something else blanked (positions stay).
pub(super) fn without_references(text: &str) -> String {
    REFERENCE
        .replace_all(text, |found: &regex::Captures<'_>| {
            " ".repeat(found[0].len())
        })
        .into_owned()
}

/// Where a break that takes a whole week is named.
fn week_names(text: &str) -> Vec<Range<usize>> {
    let own = without_references(text);
    let names: Vec<Range<usize>> = BREAK_WEEK.find_iter(&own).map(|m| m.range()).collect();
    if names.is_empty() {
        return names;
    }
    // "Reading Week 3" is the third of them; "Reading week 26–30 October" isn't.
    static COUNTED: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s+\d{1,2}(?-u:\b)"));
    let dates = find_dates(text, None);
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
    let dates = find_dates(&text, numeric_order(&text));
    let is = |date: &DateMention, day| (date.start.month, date.start.day) == day;
    dates.windows(2).any(|pair| {
        (is(&pair[0], one) && is(&pair[1], other) || is(&pair[0], other) && is(&pair[1], one))
            && AND_ALSO.is_match(&text[pair[0].range.end..pair[1].range.start])
    })
}

/// The number in a cell that holds only a week's number ("3", "Week 3").
pub(super) fn cell_number(cell: &str) -> Option<u32> {
    let number = NUMBER_CELL.captures(cell)?;
    number["n"].parse().ok()
}

/// Whether nothing but marks stands before the first date of a line.
pub(super) fn opens_with_date(line: &str, order: Option<NumericOrder>) -> bool {
    let dates = find_dates(line, order);
    let first = dates.first();
    first.is_some_and(|date| !line[..date.range.start].chars().any(char::is_alphanumeric))
}

/// Whether a cell holds only a date (or a range of days).
pub(super) fn is_date_cell(cell: &str, order: Option<NumericOrder>) -> bool {
    let dates = find_dates(cell, order);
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
        let dates = find_dates(line, None);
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

/// Whether a row has something that looks like a date and isn't among the `dates` read in it.
pub(super) fn has_unread_date(row: &str, dates: &[DateMention]) -> bool {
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

/// Whether a text has numbers that may be a date and aren't among the `dates` read in it
/// ("13.10", "10-13-2026", or "11/10" where nothing tells the month from the day). Not a time, a
/// percentage or an amount.
pub(super) fn has_unread_numbers(text: &str, dates: &[DateMention]) -> bool {
    static NUMBERS: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?P<a>\d{1,4})\s?[-./]\s?(?P<b>\d{1,2})(?:\s?[-./]\s?(?P<c>\d{2,4}))?")
    });
    static NO_DATE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)^(?::\d|\d|\s*(?:%|[ap]\.?m(?-u:\b)|h(?-u:\b)|uhr|percent))"));
    NUMBERS.captures_iter(text).any(|found| {
        let whole = found.get(0).map_or(0..0, |whole| whole.range());
        let is_read = dates
            .iter()
            .any(|date| date.range.start < whole.end && whole.start < date.range.end);
        let part = |name: &str| {
            found
                .name(name)
                .and_then(|n| n.as_str().parse::<u32>().ok())
        };
        let parts = match (part("a"), part("b"), part("c")) {
            // The year first.
            (Some(32..), Some(b), Some(c)) => Some((b, c)),
            (Some(a), Some(b), _) => Some((a, b)),
            _ => None,
        };
        let is_date = |(a, b): (u32, u32)| {
            (1..=12).contains(&a) && (1..=31).contains(&b)
                || (1..=12).contains(&b) && (1..=31).contains(&a)
        };
        parts.is_some_and(is_date)
            && !is_read
            && !text[..whole.start].ends_with([':', '$', '€', '£'])
            && !NO_DATE.is_match(&text[whole.end..])
    })
}

/// Whether the words besides the `dates` say when something is: "the last Tuesday of October",
/// "that week".
pub(super) fn says_when(text: &str, dates: &[DateMention]) -> bool {
    static WHEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:(?:mon|tues|wednes|thurs|fri)day|(?:january|february|march|april|june|july|august|september|october|november|december)",
            r"|(?:that|this|first|second|third|last|one|next|same|following|thanksgiving|easter|christmas|election|labou?r\s+day|golden|conference)\s+(?:\w+\s+)?(?:week|day|class|lecture|session)|the\s+(?:week|day|class|lecture|session)\s+(?:of|after|before|following|when)",
            r"|(?:lun|mar|mercre|jeu|vendre)di|janvier|f[ée]vrier|avril|juillet|septembre|octobre|novembre|d[ée]cembre|(?:la|cette|une)\s+(?:\w+\s+)?semaine",
            r"|(?:mon|diens|donners|frei)tag|mittwoch|(?:der|die|in\s+der)\s+(?:\w+\s+)?woche)(?-u:\b)",
            r"|[周週][一二三四五]|星期[一二三四五]|[那这這本][一个個]*[周週]|月|期[间間]",
        ))
    });
    let mut from = 0;
    let end = text.len()..text.len();
    let between = dates.iter().map(|date| date.range.clone());
    between.chain(std::iter::once(end)).any(|date| {
        let words = text.get(from..date.start).unwrap_or_default();
        from = date.end;
        WHEN.is_match(words)
    })
}

/// A statement about the first or the last class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ClassStatement {
    pub last: bool,
    pub on: PartialDate,
    /// The classes go on then, after a break or in a second half.
    pub again: bool,
}

/// What a text says of its `dates`: "Our first class is on September 8", "We start on September
/// 10 and finish on December 3", "September 8: first class", "Classes run from September 9 to
/// December 9", "9月14日（星期一）开课". The words stand right beside the date, with small words at
/// most in between; those about the school's classes, or the tutorials, don't count.
pub(super) fn class_statements(text: &str, dates: &[DateMention]) -> Vec<ClassStatement> {
    const COURSE: &str = r"(?:(?:we|(?:the|this|our)\s+(?:course|class|seminar|module|unit|workshop))(?:\s+will)?|lectures?|class(?:es)?|teaching)";
    const CLASS: &str = r"(?:class(?:es)?|lecture|meeting|session|seminar)(?:\s+of\s+(?:the\s+)?(?:fall|autumn|winter|spring|summer|year|term|course)(?:\s+(?:half|term|semester))?)?";
    static FIRST: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?-u:\b)(?:first\s+(?:day\s+of\s+)?{CLASS}|{COURSE}\s+(?:first\s+meets?|(?:begins?|starts?)(?:\s+again)?|resumes?|(?:meets?|comes?|are)\s+(?:again|back)|meets?\s+for\s+the\s+first\s+time)|(?:winter|spring|second)\s+half\s+(?:begin|start)s|(?:premi[eè]re?)\s+(?:s[ée]ance|cours|rencontre|classe)|(?:les?\s+cours|le\s+s[ée]minaire|l['’]atelier)\s+(?:commence|d[ée]bute)(?:nt)?|d[ée]but\s+des\s+cours|rentr[ée]e\s+des\s+cours|reprise(?:\s+des\s+cours)?|vorlesungsbeginn|erste[rns]?\s+(?:sitzung|vorlesung|veranstaltung|termin))(?-u:\b)|开课|開課|(?:第一次|首次|第一堂|第一[节節])上?[课課]"
        ))
    });
    static LAST: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?-u:\b)(?:(?:last|final)\s+(?:day\s+of\s+)?(?:(?:fall|autumn|winter|spring|summer)\s+)?{CLASS}|{COURSE}\s+(?:ends?|finish(?:es)?|stops?)|last\s+(?:evening|morning|afternoon|day)\s+together|the\s+last\s+(?:one\s+)?of\s+the\s+(?:fall|autumn|winter|spring|summer|year|term)(?:\s+(?:half|term))?|derni[eè]re?\s+(?:s[ée]ance|cours|rencontre|classe)|fin\s+(?:des\s+cours|du\s+(?:cours|s[ée]minaire)|de\s+l['’]atelier)|(?:les?\s+cours|le\s+s[ée]minaire|l['’]atelier)\s+(?:se\s+termine|finit|prend\s+fin|finissent)(?:nt)?|vorlesungsende|letzte[rns]?\s+(?:sitzung|vorlesung|veranstaltung|termin))(?-u:\b)|[结結][课課]|最[后後]一(?:次|[节節]|堂)上?[课課]"
        ))
    });
    // "We start on September 10 and finish on December 3", "…, our last is on December 8".
    static THEN_LAST: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:[\s,;(（).）]*|[^.!?;]{0,60}?(?-u:\b)(?:and|then|et|und)\s+)(?:(?:we|it|they|the|our|its|la|le|il|elle|ils|die)\s+)*(?:will\s+)?(?:ends?|finish(?:es)?|stops?|(?:go(?:es)?|runs?)\s+(?:on\s+)?(?:until|to|through)|last(?:\s+one)?|(?:se\s+)?termine(?:nt)?|finit|finissent|derni[eè]re?|end(?:et|en)|letzte)(?-u:\b)",
        )
    });
    static RUNS: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?-u:\b)(?:{COURSE}\s+(?:(?:is|are)\s+held|runs?|meets?)|cours\s+ont\s+lieu|(?:cours|s[ée]minaire)\s+a\s+lieu|vorlesungszeit)(?-u:\b)(?:[\s,:]|(?-u:\b)(?:from|the|every|each|on|once|twice|a|week|weekly|and|du|le|les|tous|chaque|vom|(?:mon|tues|wednes|thurs|fri|satur|sun)days?|(?:lun|mar|mercre|jeu|vendre|same)dis?)(?-u:\b))*$"
        ))
    });
    static SMALL: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:[\s:：|·,(（–—-]|(?-u:\b)(?:is|are|will|be|held|on|of|the|this|our|course|term|year|class|classes|lecture|seminar|session|tutorial|meets|day|date|in|for|am|den|est|le|du|before\s+the\s+(?:(?:winter|christmas)\s+)?(?:holidays?|vacation)|before\s+the\s+(?:winter|christmas)\s+break|avant\s+l['’]interruption\s+de\s+fin\s+d['’]ann[ée]e|(?:mon|tues|wednes|thurs|fri|satur|sun)day|(?:lun|mar|mercre|jeu|vendre|same)di)(?-u:\b)|日期|时间|時間|是|为|為|[于於在])*$",
        )
    });
    // A day may stand between the date and its words: "9月14日（星期一）开课".
    static BESIDE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s*(?:[（(][^()（）]{1,12}[)）]\s*)?[\s:：|·,(（–—-]*(?:(?-u:\b)(?:a|the|our|is|are|le|la|est)\s+)*$",
        )
    });
    static SCHOOL: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:university|college|school|campus|faculty|universit[ée]|tutorials?|labs?)",
        )
    });
    static COURSE_ZH: LazyLock<Regex> =
        LazyLock::new(|| regex(r"本(?:[课課]程?|门[课課]|門課)|上[课課]"));
    static AGAIN: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:again|back|resumes?|reprise|(?:winter|spring|second)\s+half)(?-u:\b)",
        )
    });
    let mut out: Vec<ClassStatement> = Vec::new();
    let mut began = false;
    // Words that belong to the date before them.
    let mut used = 0;
    for (index, date) in dates.iter().enumerate() {
        let from = index.checked_sub(1).map_or(0, |at| dates[at].range.end);
        let from = from.max(used).min(date.range.start);
        let until = dates
            .get(index + 1)
            .map_or(text.len(), |next| next.range.start);
        let (Some(before), Some(after)) = (
            text.get(from..date.range.start),
            text.get(date.range.end..until),
        ) else {
            continue;
        };
        let says = |words: &str, last: bool| ClassStatement {
            last,
            on: date.start,
            again: AGAIN.is_match(words),
        };
        if let Some(end) = date.end
            && RUNS.is_match(before)
            && !SCHOOL.is_match(before)
        {
            out.push(says("", false));
            out.push(ClassStatement {
                on: end,
                ..says("", true)
            });
            continue;
        }
        let beside = |words: &'static LazyLock<Regex>| {
            let found = words.find_iter(before).last()?;
            let close = SMALL.is_match(&before[found.end()..]);
            (close && !SCHOOL.is_match(&before[..found.start()])).then_some(found)
        };
        let following = |words: &'static LazyLock<Regex>| {
            let found = words.find(after)?;
            BESIDE.is_match(&after[..found.start()]).then_some(found)
        };
        let zh = |ends: &str| {
            let rest = after.trim_start_matches(|c: char| c.is_whitespace());
            let rest = match rest.strip_prefix(['（', '(']) {
                Some(aside) => aside.split_once(['）', ')']).map_or("", |(_, rest)| rest),
                None => rest,
            };
            COURSE_ZH.is_match(&text[..date.range.start])
                && ends
                    .split('|')
                    .any(|word| rest.trim_start().starts_with(word))
        };
        let began_here = began;
        began = false;
        let found = match (beside(&FIRST), beside(&LAST)) {
            (Some(first), Some(last)) if last.start() > first.start() => Some(says("", true)),
            (Some(first), _) => Some(says(first.as_str(), false)),
            (None, Some(_)) => Some(says("", true)),
            (None, None) if began_here => THEN_LAST
                .find(before)
                .filter(|found| SMALL.is_match(&before[found.end()..]))
                .map(|_| says("", true)),
            _ => None,
        };
        let found = found
            .or_else(|| {
                let (words, last) = match (following(&LAST), following(&FIRST)) {
                    (Some(words), _) => (words, true),
                    (None, words) => (words?, false),
                };
                used = date.range.end + words.end();
                Some(says(words.as_str(), last))
            })
            .or_else(|| zh("开始|開始|起").then(|| says("", false)))
            .or_else(|| zh("结束|結束").then(|| says("", true)));
        if let Some(found) = found {
            began = !found.last;
            out.push(found);
        }
    }
    out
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
            r"|pas\s+de\s+(?:s[ée]ance|s[ée]minaire|cours)|keine?\s+(?:vorlesung|sitzung|veranstaltung|seminar|lehre)|f[äa]llt\s+(?:\w+\s+){{0,4}}aus|entf[äa]llt|vorlesungsfrei\w*|\w*ferien|feiertage?)(?-u:\b)",
            r"|(?-u:\b)(?:annul[ée]|ferm(?:é|ee))|[不没沒]上[课課]|[无無][课課]|[没沒]有?[课課]|暂停|暫停|取消|[长長]假|[国國][庆慶]",
        ),
        class = class
    ))
});

/// Whether a text names days off, in whatever words: a wide search, also for a break that only
/// dates something else.
pub(super) fn names_days_off(text: &str) -> Option<NamedDaysOff> {
    static OTHER: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:closed[-\s]books?|break\s+(?:statements?|points?|down|up|out|even)|(?:(?:\d+|five|ten|fifteen)[-\s]?min(?:ute)?s?\.?|short|coffee|lunch|bathroom)\s+breaks?)(?-u:\b)",
        )
    });
    let text = OTHER.replace_all(text, |found: &regex::Captures<'_>| {
        " ".repeat(found[0].len())
    });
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
    let dates = find_dates(row, order);
    let mut out = Vec::new();
    let ends = |(at, c): (usize, char)| {
        (matches!(c, '|' | '\n') || ends_statement(row, at, c)).then(|| at + c.len_utf8())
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

/// Whether a date is only where days off begin or end ("Fall break begins October 26", "no class
/// until September 8").
pub(super) fn is_one_end(text: &str, mention: &DateMention) -> bool {
    mention.end.is_none() && (says_begins(text, mention) || says_ends(text, mention))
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
    find_dates(row, order)
        .into_iter()
        .filter(|mention| in_named_cell(mention) || own.dates.contains(mention))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heading(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn days(mentions: &[DateMention]) -> Vec<(u32, u32)> {
        mentions
            .iter()
            .map(|m| (m.start.month, m.start.day))
            .collect()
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
    fn words_that_call_a_day_the_first_or_the_last_class() {
        let said = |text: &str| -> Vec<(bool, u32, u32, bool)> {
            let found = class_statements(text, &find_dates(text, None)).into_iter();
            found
                .map(|s| (s.last, s.on.month, s.on.day, s.again))
                .collect()
        };
        let (first, last) = ((false, 9, 8, false), (true, 12, 8, false));
        for (text, expected) in [
            ("Our first class is on September 8.", vec![first]),
            ("September 8: first class", vec![first]),
            ("September 8 first class, October 20 test", vec![first]),
            (
                "We meet for the first time on Tuesday, September 8.",
                vec![first],
            ),
            ("First lecture of the term: September 8", vec![first]),
            (
                "We start on September 8 and finish on December 8.",
                vec![first, last],
            ),
            (
                "The course begins on September 8 with section 1 and ends on December 8.",
                vec![first, last],
            ),
            (
                "Classes run from September 8 to December 8.",
                vec![first, last],
            ),
            (
                "The last meeting before the break is on December 8.",
                vec![],
            ),
            ("Last class before the winter break: December 8", vec![last]),
            ("Le cours commence le 8 septembre.", vec![first]),
            ("Première séance : 8 septembre", vec![first]),
            ("Dernier cours : 8 décembre", vec![last]),
            ("Erste Sitzung: September 8", vec![first]),
            ("本课9月8日（星期二）开课，12月8日结课。", vec![first, last]),
            ("We meet again on September 8.", vec![(false, 9, 8, true)]),
            ("Classes resume on September 8.", vec![(false, 9, 8, true)]),
            // Nothing of the sort, or not this course's.
            ("We meet on Tuesday, September 8.", vec![]),
            ("The first essay is due on September 8.", vec![]),
            ("The first class is fun. Essay 1: September 8.", vec![]),
            ("Tutorials begin on September 8.", vec![]),
            (
                "The university's last day of classes is December 8.",
                vec![],
            ),
        ] {
            assert_eq!(said(text), expected, "{text}");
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
        for (text, unread) in [
            ("No class on 10-13-2026.", true),
            ("No class on 13.10 and on 14.10", true),
            ("No class on 6/10", true),
            ("2026.10.13停课", true),
            ("10.1-10.7国庆放假", true),
            ("No class on October 13, 10.30 am to 12.00 pm", false),
            ("No class at 10:15-11:45", false),
            ("No class: 2.5 % of the grade, or $10.25", false),
            ("No class on 2026-10-13", false),
        ] {
            let dates = find_dates(text, None);
            assert_eq!(
                has_unread_numbers(text, &dates),
                unread,
                "{text}: {dates:?}"
            );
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
            ("Week 4: loops, break and continue statements", None),
            ("Week 6: Cells and tissues; no class on Monday", None),
            ("Week 7: Midterm week", Some(false)),
            ("Week 3: Sampling", Some(false)),
        ] {
            assert_eq!(names_break(row), expected, "{row}");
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
