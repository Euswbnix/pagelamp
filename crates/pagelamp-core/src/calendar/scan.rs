//! The deterministic syllabus scan (docs/design/v0.3-course-calendar.md §7.2): no model, the
//! same output shape as a reader, checked by the same validator. It works for every course,
//! including `prohibited` ones (rule 8 is about AI reading text; this is local).
//!
//! - A line (or a table row) with a keyword class and a date gives one claim per keyword:
//!   first class ("classes begin", "first lecture", "开课"), last class ("last day of classes",
//!   "classes end"), break ("reading week", "study break", "no class", "holiday", "阅读周"),
//!   exam period ("final exam period", "exam period", "考试周"; needs a range) and final exam
//!   ("final exam" with one date). A keyword takes the first date after it, else the nearest
//!   before it, and never one beside a deadline (`wording`). Running text that a page wraps
//!   into lines is read sentence by sentence. The quote is the sentence (or the part of it
//!   around the keyword and the date, up to 300 characters).
//! - Schedule rows give week/date pairs: a line starting with a week token ("Week 3 (Sept
//!   21)"), or a bare leading number under a header line naming the Week column. Tables from
//!   HTML pages have one cell per line ("Week", "Topic", "Date", "1", "Demo basics", "Sept
//!   8"); their cells are joined back into rows by the header's column count and the next week
//!   number, since a row may have fewer cells (quote matching treats line breaks as spaces).
//!   Week 0 is accepted; a break's row needs no number.
//! - The stated term: the first "Fall 2026"-style phrase.

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use regex::Regex;

use super::MAX_BREAK_DAYS;
use super::extraction::{
    CalendarExtraction, ClaimKind, ExtractedClaim, ExtractedWeek, NotFound, StatedTerm, WeekKind,
};
use super::text::TextPart;
use super::validate::{MAX_QUOTE_CHARS, MIN_QUOTE_CHARS, SourceMaterial, days_to};
use super::wording;
use crate::dates::parse::{
    DateMention, NumericOrder, PartialDate, find_dates, normalise, numeric_order, week_number,
};

/// How far (in bytes of the line) a keyword looks for its date.
const KEYWORD_REACH: usize = 80;
/// Context kept on each side when a long line is cut to a quote.
const QUOTE_CONTEXT: usize = 40;
/// Header cells of a one-cell-per-line table: at most this many, each this short.
const MAX_HEADER_CELLS: usize = 6;
const MAX_HEADER_CELL_CHARS: usize = 40;
/// Highest week a scanned row may name.
const MAX_ROW_WEEK: u32 = 40;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid scan regex")
}

/// Keyword classes, tried on every line. Word boundaries are ASCII-only so Chinese text next
/// to a keyword doesn't hide it.
static KEYWORDS: LazyLock<Vec<(ClaimKind, Regex)>> = LazyLock::new(|| {
    vec![
        (
            ClaimKind::FirstClass,
            regex(
                r"(?i)(?-u:\b)(?:class(?:es)?\s+(?:begin|start)s?|first\s+(?:class|lecture|day\s+of\s+class(?:es)?|meet(?:s|ing)?|session|seminar)|meet\s+for\s+the\s+first\s+time|lectures?\s+(?:begin|start))(?-u:\b)|开课|第一次课|首次课",
            ),
        ),
        (
            ClaimKind::LastClass,
            regex(
                r"(?i)(?-u:\b)(?:last\s+day\s+of\s+class(?:es)?|(?:last|final)\s+(?:(?:fall|autumn|winter|spring|summer)\s+)?(?:class|lecture|meeting|session|seminar)|classes\s+end|lectures\s+end)(?-u:\b)|最后一次课|最后一节课",
            ),
        ),
        (
            ClaimKind::ExamPeriod,
            regex(
                r"(?i)(?-u:\b)(?:(?:final\s+)?exam(?:ination)?\s+(?:period|weeks?)|final\s+assessment\s+period)(?-u:\b)|期末考试周|考试周|考試週",
            ),
        ),
        (
            ClaimKind::FinalExam,
            regex(r"(?i)(?-u:\b)final\s+exam(?:ination)?(?-u:\b)|期末考试"),
        ),
        (
            ClaimKind::Break,
            regex(
                r"(?i)(?-u:\b)(?:reading\s+(?:weeks?|break)|study\s+break|fall\s+break|winter\s+break|spring\s+break|mid-?(?:term|semester)\s+(?:break|recess)|no\s+(?:class|classes|lectures?|teaching)|holiday|thanksgiving|family\s+day)(?-u:\b)|阅读周|閱讀週|放假|停课",
            ),
        ),
    ]
});

/// How many keyword-class phrases `text` has (candidate scoring counts them as calendar words).
pub(super) fn keyword_count(text: &str) -> usize {
    KEYWORDS
        .iter()
        .map(|(_, keyword)| keyword.find_iter(text).count())
        .sum()
}

/// The words of `text` that name a break or a day without class.
pub(super) fn break_phrase(text: &str) -> Option<&str> {
    let breaks = KEYWORDS
        .iter()
        .filter(|(kind, _)| *kind == ClaimKind::Break);
    breaks
        .filter_map(|(_, keyword)| keyword.find(text))
        .map(|found| found.as_str())
        .next()
}

/// "Fall 2026", "Winter term 2027", "Fall/Winter 2026-27", "2026 Fall", "Automne 2026".
static STATED_TERM: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:(?-u:\b)(?:(?:fall|autumn|automne)\s*(?:/|-|–|&|and|et)\s*)?(?:fall|autumn|winter|spring|summer|automne|hiver|printemps)|été)",
        r"(?:\s+(?:term|semester|session|trimester|quarter))?\s+(?:19|20)\d{2}(?:\s?[-–/]\s?(?:20)?\d{2})?(?-u:\b)",
        r"|(?-u:\b)(?:19|20)\d{2}\s+(?:fall|autumn|winter|spring|summer)(?-u:\b)|(?:19|20)\d{2}\s*年?\s*[秋冬春夏]",
    ))
});

/// A row that starts with a week token.
static ROW_WEEK_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*(?:(?:week|wk|semaine|sem\.)\s*[-–—.:#]?\s*\d{1,2}(?-u:\b)|第\s*\d{1,2}\s*[周週])",
    )
});

/// A bare leading number.
static ROW_NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(\d{1,2})(?:\s|$|[.)|:\t])"));

/// A one-line header naming the week column, with other columns after a separator.
static HEADER_LINE: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)^\s*(?:week|wk|semaine|sem\.?|周次|周|週)(?-u:\b)?\s*(?:\||\t|\s{2,}|,)\s*\S")
});

/// Whether a line names the week column and others after it.
pub(super) fn heads_columns(line: &str) -> bool {
    HEADER_LINE.is_match(line)
}

/// The first cell of a one-cell-per-line table's header.
static HEADER_CELL: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^\s*(?:week|wk|semaine|sem\.?|周次|周|週)\s*$"));

/// The terms a text states ("Fall 2026").
pub(super) fn stated_terms(text: &str) -> impl Iterator<Item = &str> {
    STATED_TERM.find_iter(text).map(|found| found.as_str())
}

/// Scan `sources` (keyed by the handle the claims will name, e.g. the material id).
pub fn scan(sources: &HashMap<String, SourceMaterial>) -> CalendarExtraction {
    let mut claims: Vec<ExtractedClaim> = Vec::new();
    let mut weeks: Vec<ExtractedWeek> = Vec::new();
    let mut stated_term = StatedTerm::default();
    let mut keys: Vec<&String> = sources.keys().collect();
    keys.sort();
    for key in keys {
        let source = &sources[key];
        let all_text = all_text(source);
        let order = numeric_order(&all_text);
        if stated_term.text.is_none()
            && let Some(found) = STATED_TERM.find(&all_text)
        {
            stated_term = StatedTerm {
                text: Some(found.as_str().to_string()),
                quote: Some(found.as_str().to_string()),
                source: Some(key.clone()),
            };
        }
        for part in &source.parts {
            // Normalised first: a month name may be broken at a line end.
            let text = normalise(&part.text);
            let lines: Vec<&str> = text.lines().collect();
            let mut index = 0;
            let mut header: Option<String> = None;
            let mut rows = Rows {
                order,
                source: key,
                weeks: &mut weeks,
                claims: &mut claims,
            };
            while index < lines.len() {
                let line = lines[index].trim();
                // A one-cell-per-line table: "Week" followed by its other header cells.
                if let Some((header_cells, cells)) = cell_table(&lines, index, order) {
                    index += header_cells.len();
                    for row in cells {
                        rows.push(&row.join("\n"), Some(&header_cells.join("\n")));
                        index += row.len();
                    }
                    continue;
                }
                if line.is_empty() {
                    header = None;
                } else if HEADER_LINE.is_match(line) || heads_rows(&lines, index, order) {
                    header = Some(line.to_string());
                } else if ROW_WEEK_TOKEN.is_match(line) {
                    rows.push(line, None);
                } else if header.is_some() && ROW_NUMBER.is_match(line) {
                    rows.push(line, header.as_deref());
                } else if header.is_some() && wording::names_break(line) == Some(true) {
                    rows.push_break(line, header.as_deref());
                } else {
                    header = None;
                    // Running text that the page cut into lines is one line again.
                    let starts_row = |line: &str| {
                        let first = line.chars().find(|c| c.is_alphabetic());
                        !first.is_some_and(char::is_lowercase)
                            && (HEADER_LINE.is_match(line)
                                || HEADER_CELL.is_match(line)
                                || ROW_WEEK_TOKEN.is_match(line))
                    };
                    let count = wording::wrapped(&lines[index..], starts_row);
                    let text: Vec<&str> = lines[index..index + count]
                        .iter()
                        .map(|l| l.trim())
                        .collect();
                    let text = text.join(" ");
                    for sentence in wording::sentences(&text) {
                        rows.claims.extend(line_claims(sentence, order, key));
                        rows.claims.extend(stated_breaks(sentence, order, key));
                    }
                    index += count;
                    continue;
                }
                index += 1;
            }
        }
    }
    dedupe(&mut claims);
    let not_found = not_found(&claims, &weeks);
    CalendarExtraction {
        stated_term,
        claims,
        weeks,
        not_found,
    }
}

/// How many weeks of a schedule with dates of their own a text has.
pub(super) fn dated_weeks(parts: &[TextPart], is_near: impl Fn(i32) -> bool) -> usize {
    let source = SourceMaterial {
        material_id: String::new(),
        title: String::new(),
        url: None,
        published_at: None,
        parts: parts.to_vec(),
    };
    let found = scan(&HashMap::from([(String::new(), source)]));
    // ("2026-09-08" or "09-08": `date_text`)
    let year = |date: &str| date.get(..4)?.parse::<i32>().ok();
    let dated = found.weeks.iter().filter(|row| {
        let date = row.starts_on.as_deref();
        date.is_some_and(|date| year(date).is_none_or(&is_near))
    });
    dated.map(|row| row.week).collect::<BTreeSet<_>>().len()
}

/// What the materials state in plain words, as a second look at another reader's answer: fewer
/// claims than the scan's, and surer. The first and last classes with the date right after the
/// keyword and at most small words in between ("Classes begin on Tuesday, September 8", "Last
/// class: Dec 1"); breaks of a week or more ("Reading week: October 26 to 30"); and the rows of
/// the schedule.
pub fn plain_statements(sources: &HashMap<String, SourceMaterial>) -> CalendarExtraction {
    static BETWEEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:[\s:|(（：–—-]|(?-u:\b)(?:is|are|will|be|held|on|of|the|this|our|course|term|year|class|classes|day|date|in|for)(?-u:\b)|日期|时间|時間|是|为|於|于|在)*$",
        )
    });
    static SCHOOL: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:university|college|school|campus|faculty)"));
    let mut extraction = scan(sources);
    extraction.claims.retain(|claim| {
        if claim.kind == ClaimKind::Break {
            let order = sources
                .get(&claim.source)
                .and_then(|source| numeric_order(&all_text(source)));
            let sure = stated_breaks(&claim.quote, order, &claim.source);
            return sure.iter().any(|sure| sure.date == claim.date);
        }
        if !matches!(claim.kind, ClaimKind::FirstClass | ClaimKind::LastClass) {
            return false;
        }
        // The quote is normalised text, so positions in it are the scan's own.
        let Some(after) = claim
            .quote
            .find(&claim.label)
            .map(|at| at + claim.label.len())
        else {
            return false;
        };
        let order = sources
            .get(&claim.source)
            .and_then(|source| numeric_order(&all_text(source)));
        // "The university's last day of classes" isn't the course's.
        let before = &claim.quote[..after];
        !SCHOOL.is_match(before)
            && find_dates(&claim.quote, order)
                .iter()
                .find(|mention| mention.range.start >= after)
                .is_some_and(|mention| {
                    date_text(&mention.start) == claim.date
                        && BETWEEN.is_match(&claim.quote[after..mention.range.start])
                })
    });
    extraction
}

fn all_text(source: &SourceMaterial) -> String {
    let parts: Vec<&str> = source.parts.iter().map(|p| p.text.as_str()).collect();
    parts.join("\n")
}

/// Whether the line at `index` heads a table whose columns can't be told apart ("Week
/// Wednesday Topic"): it has no number, and the next line starts with one and a date.
pub(super) fn heads_rows(lines: &[&str], index: usize, order: Option<NumericOrder>) -> bool {
    static WEEK_FIRST: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)^\s*(?:week|wk|semaine|sem\.?|周次|周|週)(?-u:\b)?[^\d]*$"));
    let next = lines.get(index + 1).copied().unwrap_or_default();
    WEEK_FIRST.is_match(lines[index])
        && ROW_NUMBER.is_match(next)
        && find_dates(next, order)
            .iter()
            .any(|date| wording::is_after_number(next, date))
}

/// The one-cell-per-line table that starts at `index` ("Week"): the cells of its header, and of
/// each row.
pub(super) fn cell_table<'a>(
    lines: &[&'a str],
    index: usize,
    order: Option<NumericOrder>,
) -> Option<(Vec<&'a str>, Vec<Vec<&'a str>>)> {
    let first = lines[index].trim();
    let header = HEADER_CELL
        .is_match(first)
        .then(|| cell_header(lines, index))??;
    let cells = &lines[index + header.len()..];
    let blank = cells.iter().position(|cell| cell.trim().is_empty());
    let rows = cell_rows(&cells[..blank.unwrap_or(cells.len())], header.len(), order);
    Some((header, rows))
}

/// The header of a one-cell-per-line table starting at `index` ("Week"): its cells, when rows
/// follow.
fn cell_header<'a>(lines: &[&'a str], index: usize) -> Option<Vec<&'a str>> {
    let mut cells = vec![lines[index].trim()];
    for line in lines.iter().skip(index + 1).take(MAX_HEADER_CELLS) {
        let cell = line.trim();
        if cell.is_empty()
            || wording::is_date_cell(cell, None)
            || wording::cell_number(cell).is_some()
            || cell.chars().count() > MAX_HEADER_CELL_CHARS
        {
            break;
        }
        cells.push(cell);
    }
    let first_row = lines.get(index + cells.len())?.trim();
    (cells.len() >= 2 && wording::cell_number(first_row).is_some()).then_some(cells)
}

/// The rows of a one-cell-per-line table: each starts with its week's number. A row may have
/// fewer cells than the heading (empty or joined ones are left out), and a break's row may have
/// no number: the next number in the count shows where a row ends.
fn cell_rows<'a>(
    lines: &[&'a str],
    columns: usize,
    order: Option<NumericOrder>,
) -> Vec<Vec<&'a str>> {
    let number = |at: usize| wording::cell_number(lines.get(at)?).filter(|n| *n <= MAX_ROW_WEEK);
    let no_number = |at: usize| {
        let cell = lines.get(at).map(|cell| cell.trim()).unwrap_or_default();
        matches!(cell, "-" | "–" | "—" | "*") || wording::is_date_cell(cell, order)
    };
    let names_break =
        |from: usize, to: usize| wording::names_break(&lines[from..to].join("\n")) == Some(true);
    let mut rows = Vec::new();
    let mut at = 0;
    let mut last: Option<u32> = None;
    while at < lines.len() {
        let own = number(at);
        let follows = |next: u32| match own.or(last) {
            Some(week) => next == week || next == week + 1 || next == week + 2 || next <= 1,
            None => true,
        };
        let goes_on =
            |next: &usize| number(*next).is_some_and(|n| Some(n) == own.or(last).map(|w| w + 1));
        let full = at + columns;
        let end = if own.is_some() && number(full).is_some_and(follows) {
            full
        } else {
            (at + 1..lines.len().min(at + 2 * columns + 1))
                .find(goes_on)
                .unwrap_or(if own.is_some() { full } else { lines.len() })
                .min(lines.len())
        };
        // A break's row without a number, alone or after a numbered one.
        let from = if own.is_some() { at + 2 } else { at };
        // (It starts after a full row, else with its dash, else with its first date.)
        let is_dash = |at: &usize| matches!(lines[*at].trim(), "-" | "–" | "—" | "*");
        let starts = (from..end).filter(|at| own.is_some() && *at == full);
        let mut starts = starts.chain((from..end).filter(is_dash)).chain(from..end);
        let loose = starts.find(|start| no_number(*start) && names_break(*start, end));
        match (own, loose) {
            (None, Some(start)) if start == at => {}
            (None, _) => break,
            (Some(_), Some(start)) => rows.push(lines[at..start].to_vec()),
            (Some(_), None) => rows.push(lines[at..end.min(full)].to_vec()),
        }
        match loose {
            Some(start) => rows.push(lines[start..end].to_vec()),
            // Cells that belong to no row: the table isn't read further.
            None if end > full => break,
            None => {}
        }
        last = own.or(last);
        at = end;
    }
    rows
}

/// Where the schedule rows of one material go.
struct Rows<'a> {
    order: Option<NumericOrder>,
    source: &'a str,
    weeks: &'a mut Vec<ExtractedWeek>,
    claims: &'a mut Vec<ExtractedClaim>,
}

impl Rows<'_> {
    /// One schedule row (and any keyword claims on it); a table's cells may be one a line.
    fn push(&mut self, cells: &str, header: Option<&str>) {
        let cells = cells.trim();
        let row = cells.replace('\n', " ");
        let headings = header.and_then(wording::headings);
        let bare = || header.and_then(|_| ROW_NUMBER.captures(&row)?[1].parse::<u32>().ok());
        let own = wording::row_number(&row, headings.as_deref()).or_else(bare);
        // "3 | Sept 22 | Quiz 1 (week 1)": a week named later in the row isn't its own.
        let opening = wording::row_number(&row, None);
        let token = opening.or_else(|| week_number(&row).filter(|_| own.is_none()));
        let Some(week) = token.or(own) else {
            return self.push_break(cells, header);
        };
        let mut claims = line_claims(&row, self.order, self.source);
        let exam =
            |c: &ExtractedClaim| matches!(c.kind, ClaimKind::ExamPeriod | ClaimKind::FinalExam);
        let own = wording::week_dates(cells, headings.as_deref(), self.order);
        let names_break = wording::names_break(cells) == Some(true);
        let kind = if names_break || wording::names_week_off(cells, self.order) {
            WeekKind::Break
        } else if claims.iter().any(exam) {
            WeekKind::Exam
        } else {
            WeekKind::Teaching
        };
        // "Week 2 | Sep 7–11 | … | Monday: no class": the row's own days are no break.
        let own: Vec<String> = own
            .dates
            .iter()
            .map(|date| date_text(&date.start))
            .collect();
        claims.retain(|claim| {
            kind == WeekKind::Break || claim.kind != ClaimKind::Break || !own.contains(&claim.date)
        });
        if week <= MAX_ROW_WEEK && self.add(cells, week, kind, header.filter(|_| token.is_none())) {
            self.claims.extend(claims);
        }
    }

    /// A break's row without a week number.
    fn push_break(&mut self, cells: &str, header: Option<&str>) {
        let row = cells.trim().replace('\n', " ");
        if self.add(cells.trim(), 0, WeekKind::Break, header) {
            self.claims
                .extend(line_claims(&row, self.order, self.source));
        }
    }

    fn add(&mut self, cells: &str, week: u32, kind: WeekKind, header: Option<&str>) -> bool {
        let quote = cells.replace('\n', " ");
        if !(MIN_QUOTE_CHARS..=MAX_QUOTE_CHARS).contains(&quote.chars().count()) {
            return false;
        }
        let headings = header.and_then(wording::headings);
        let dates = wording::week_dates(cells, headings.as_deref(), self.order).dates;
        self.weeks.push(ExtractedWeek {
            week: i64::from(week),
            starts_on: dates.first().map(|mention| date_text(&mention.start)),
            kind,
            topic: None,
            quote,
            header_quote: header.map(|header| header.replace('\n', " ")),
            source: self.source.to_string(),
        });
        true
    }
}

/// The breaks of a week or more that a sentence states.
fn stated_breaks(sentence: &str, order: Option<NumericOrder>, source: &str) -> Vec<ExtractedClaim> {
    let mentions = find_dates(sentence, order);
    // A range this long is a term's, not a break's.
    let long_enough = |mention: &DateMention| {
        let Some(end) = &mention.end else { return true };
        days_to(&mention.start, end).is_some_and(|days| (2..=MAX_BREAK_DAYS).contains(&days))
    };
    let stated = mentions.iter().filter(|mention| {
        long_enough(mention) && wording::is_breaks_date(sentence, mention, &mentions)
    });
    let claims = stated.filter_map(|mention| {
        let label = name_of_week_off(sentence, mention)
            .or_else(|| break_phrase(sentence))
            .or_else(|| wording::break_week(sentence));
        Some(ExtractedClaim {
            kind: ClaimKind::Break,
            date: date_text(&mention.start),
            end_date: mention.end.as_ref().map(date_text),
            label: label.unwrap_or_default().to_string(),
            quote: quote_around(sentence, mention.range.start, mention.range.end)?,
            source: source.to_string(),
        })
    });
    claims.collect()
}

/// The name of a break that takes the whole week: "Term break: October 19–23, no classes" keeps
/// it, and so does "No classes October 19–23 (reading week)".
fn name_of_week_off<'a>(line: &'a str, mention: &DateMention) -> Option<&'a str> {
    let takes_week = mention.end.is_some() || wording::is_week_of(line, mention);
    wording::break_week(line).filter(|_| takes_week)
}

/// The claims of one line: each keyword with its date.
fn line_claims(line: &str, order: Option<NumericOrder>, source: &str) -> Vec<ExtractedClaim> {
    static MIDTERM: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)mid-?\s?terms?\s+$|期中$"));
    let line = line.trim();
    let mentions = find_dates(line, order);
    if mentions.is_empty() {
        return Vec::new();
    }
    // "The week after reading week" names no break.
    let own = wording::without_references(line);
    let mut keywords: Vec<(ClaimKind, std::ops::Range<usize>, String)> = Vec::new();
    for (kind, pattern) in KEYWORDS.iter() {
        for found in pattern.find_iter(&own) {
            // "Midterm exam week" isn't the exam period.
            if *kind == ClaimKind::ExamPeriod && MIDTERM.is_match(&own[..found.start()]) {
                continue;
            }
            // "final exam period" is the exam period, not a final exam.
            let covered = keywords
                .iter()
                .any(|(_, range, _)| range.start <= found.start() && found.end() <= range.end);
            if !covered {
                keywords.push((*kind, found.range(), found.as_str().to_string()));
            }
        }
    }
    keywords.sort_by_key(|(_, range, _)| range.start);
    let is_class = |kind: ClaimKind| matches!(kind, ClaimKind::FirstClass | ClaimKind::LastClass);
    let classes: Vec<(ClaimKind, usize)> = keywords
        .iter()
        .filter(|(kind, ..)| is_class(*kind))
        .map(|(kind, range, _)| (*kind, range.start))
        .collect();
    let mut used: BTreeSet<usize> = BTreeSet::new();
    let mut out = Vec::new();
    for (kind, range, label) in keywords {
        // A day on which something is due is no class and no break; a date past the words for
        // the last class isn't the first one's.
        let others = |m: &DateMention| {
            let between = range.end.min(m.range.end)..range.start.max(m.range.start);
            let mut classes = classes.iter();
            is_class(kind) && classes.any(|(other, at)| *other != kind && between.contains(at))
        };
        let own = |m: &DateMention| !wording::is_deadline_for(kind, line, m) && !others(m);
        let after = mentions.iter().enumerate().find(|(i, m)| {
            !used.contains(i)
                && own(m)
                && m.range.start >= range.end
                && m.range.start - range.end <= KEYWORD_REACH
        });
        let before = || {
            mentions.iter().enumerate().rev().find(|(i, m)| {
                !used.contains(i)
                    && own(m)
                    && m.range.end <= range.start
                    && range.start - m.range.end <= KEYWORD_REACH
            })
        };
        let Some((index, mention)) = after.or_else(before) else {
            continue;
        };
        let kind = match (kind, mention.end.is_some()) {
            (ClaimKind::ExamPeriod, false) => continue,
            // "Moved from December 1 to December 8": which of them is it?
            (ClaimKind::FirstClass | ClaimKind::LastClass, true) => continue,
            (ClaimKind::FinalExam, true) => ClaimKind::ExamPeriod,
            (kind, _) => kind,
        };
        // "No class on October 13 and 15", "Oct 13 and 15: no class": each day of the list.
        let listed = |pair: &&[DateMention]| {
            kind == ClaimKind::Break && wording::is_listed_after(line, &pair[1], &pair[0])
        };
        let rest = mentions[index..].windows(2).take_while(listed).count();
        let first = mentions[..=index].windows(2).rev().take_while(listed);
        let days = index - first.count()..=index + rest;
        for (at, mention) in mentions.iter().enumerate() {
            if !days.contains(&at) {
                continue;
            }
            let Some(quote) = quote_around(
                line,
                range.start.min(mention.range.start),
                range.end.max(mention.range.end),
            ) else {
                continue;
            };
            used.insert(at);
            let name = match kind {
                ClaimKind::Break if wording::break_week(&label).is_none() => {
                    name_of_week_off(line, mention)
                }
                _ => None,
            };
            out.push(ExtractedClaim {
                kind,
                date: date_text(&mention.start),
                end_date: mention.end.as_ref().map(date_text),
                label: name.unwrap_or(&label).to_string(),
                quote,
                source: source.to_string(),
            });
        }
    }
    out
}

/// The line, or the part of it around `start..end` (plus some context), as a quote of at most
/// `MAX_QUOTE_CHARS` characters; None when even the core is too long or too short.
fn quote_around(line: &str, start: usize, end: usize) -> Option<String> {
    let length = line.chars().count();
    if length <= MAX_QUOTE_CHARS {
        return (length >= MIN_QUOTE_CHARS).then(|| line.to_string());
    }
    let mut from = start.saturating_sub(QUOTE_CONTEXT);
    while !line.is_char_boundary(from) {
        from -= 1;
    }
    let mut to = (end + QUOTE_CONTEXT).min(line.len());
    while !line.is_char_boundary(to) {
        to += 1;
    }
    let quote = line[from..to].trim();
    let chars = quote.chars().count();
    (MIN_QUOTE_CHARS..=MAX_QUOTE_CHARS)
        .contains(&chars)
        .then(|| quote.to_string())
        .or_else(|| {
            let core = line.get(start..end)?.trim();
            let chars = core.chars().count();
            (MIN_QUOTE_CHARS..=MAX_QUOTE_CHARS)
                .contains(&chars)
                .then(|| core.to_string())
        })
}

/// "2026-09-08" or "09-08".
fn date_text(date: &PartialDate) -> String {
    match date.year {
        Some(year) => format!("{year:04}-{:02}-{:02}", date.month, date.day),
        None => format!("{:02}-{:02}", date.month, date.day),
    }
}

/// The same claim found twice (e.g. a heading and its paragraph) is one claim.
fn dedupe(claims: &mut Vec<ExtractedClaim>) {
    let mut seen = BTreeSet::new();
    claims.retain(|c| seen.insert((c.kind, c.date.clone(), c.end_date.clone(), c.source.clone())));
}

fn not_found(claims: &[ExtractedClaim], weeks: &[ExtractedWeek]) -> Vec<NotFound> {
    let has = |kind: ClaimKind| claims.iter().any(|c| c.kind == kind);
    let mut out = Vec::new();
    if !has(ClaimKind::FirstClass) {
        out.push(NotFound::FirstClass);
    }
    if !has(ClaimKind::LastClass) {
        out.push(NotFound::LastClass);
    }
    if !has(ClaimKind::Break) {
        out.push(NotFound::Breaks);
    }
    if !has(ClaimKind::ExamPeriod) {
        out.push(NotFound::ExamPeriod);
    }
    if !has(ClaimKind::FinalExam) {
        out.push(NotFound::FinalExam);
    }
    if weeks.is_empty() {
        out.push(NotFound::Weeks);
    }
    out
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;
    use crate::calendar::assemble::{AssembleInput, Assembled, CrossChecks, DateKind, assemble};
    use crate::calendar::proof::{NotShownCode, facts};
    use crate::calendar::text::TextPart;
    use crate::calendar::validate::{ValidationContext, validate};
    use crate::term::{BreakKind, CoursePhase};

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn only_days_off_come_in_lists() {
        for (line, expected) in [
            ("Oct 13 and 15: no class", vec!["10-13", "10-15"]),
            (
                "No class on October 13, 15 and 20",
                vec!["10-13", "10-15", "10-20"],
            ),
            ("First class: September 8 and 10", vec!["09-08"]),
            ("Final exam: December 10 and 12", vec!["12-10"]),
        ] {
            let claims = line_claims(line, None, "outline");
            let dates: Vec<_> = claims.into_iter().map(|claim| claim.date).collect();
            assert_eq!(dates, expected, "{line}");
        }
    }

    /// The second look at another reader's answer takes only a date right after its keyword.
    #[test]
    fn plain_statements_are_the_sure_ones() {
        let stated = |text: &str| -> Vec<(ClaimKind, String)> {
            let part = TextPart {
                locator: None,
                text: text.into(),
            };
            let sources = HashMap::from([material("outline", vec![part])]);
            let claims = plain_statements(&sources).claims;
            claims.into_iter().map(|c| (c.kind, c.date)).collect()
        };
        for (text, kind, on) in [
            (
                "Classes begin on Tuesday, September 8, 2026.",
                ClaimKind::FirstClass,
                "2026-09-08",
            ),
            (
                "Last class of the term: Dec 1",
                ClaimKind::LastClass,
                "12-01",
            ),
            (
                "The last class is on Decem-\nber 2.",
                ClaimKind::LastClass,
                "12-02",
            ),
            ("开课日期：9月14日", ClaimKind::FirstClass, "09-14"),
            ("Reading week: October 26-30", ClaimKind::Break, "10-26"),
            (
                "There are no classes on Tuesdays or Thursdays during reading\nweek, from October 26 to October 30.",
                ClaimKind::Break,
                "10-26",
            ),
            (
                "Nov 23–27 Thanksgiving recess, no classes all week",
                ClaimKind::Break,
                "11-23",
            ),
            (
                "Exams are December 9 to 22, the fall break is October 13 to 16.",
                ClaimKind::Break,
                "10-13",
            ),
        ] {
            assert_eq!(stated(text), [(kind, on.to_string())], "{text}");
        }
        // The scan takes the nearest date for these; they don't say it is the first class's.
        for text in [
            "9月14日开课，12月7日结课",
            "Orientation is on September 3. Because of the long weekend, our first class is on",
            "First class test: October 5",
            "The first lecture is recorded. The drop deadline is September 20.",
            // The school's dates, a term with a break in it, a day off, and work that is due.
            "The university's last day of classes is Tuesday, April 6.",
            "We meet every Thursday from January 14 to April 8, except in reading week.",
            "No class on Monday, October 12 (Thanksgiving).",
            "Essays are due in reading week, by October 28.",
        ] {
            assert_eq!(stated(text), [], "{text}");
        }
    }

    fn material(id: &str, parts: Vec<TextPart>) -> (String, SourceMaterial) {
        (
            id.to_string(),
            SourceMaterial {
                material_id: id.to_string(),
                title: id.to_string(),
                url: None,
                published_at: None,
                parts,
            },
        )
    }

    fn text(id: &str, body: &str) -> (String, SourceMaterial) {
        material(
            id,
            vec![TextPart {
                locator: Some("p. 1".into()),
                text: body.into(),
            }],
        )
    }

    fn context() -> ValidationContext {
        ValidationContext {
            today: Some(date(2026, 9, 28)),
            first_class: None,
            outer_frame: None,
            session_start: Some(date(2026, 9, 1)),
            week_one_monday: None,
            lms_term_start: None,
        }
    }

    /// Scan → validate → assemble.
    fn calendar_of(sources: &HashMap<String, SourceMaterial>, today: NaiveDate) -> Assembled {
        let extraction = scan(sources);
        let validated = validate(&extraction, sources, &context());
        assemble(&AssembleInput {
            validated: &validated,
            checks: CrossChecks {
                facts: facts(sources, date(2026, 9, 8)),
                ..CrossChecks::default()
            },
            current: None,
            current_week: None,
            current_phase: CoursePhase::Unknown,
            today,
            full_year: false,
        })
        .unwrap_or_else(|_| panic!("bad output: {extraction:#?} {validated:#?}"))
    }

    fn open(a: &Assembled) -> Vec<NotShownCode> {
        a.not_shown.iter().map(|what| what.code).collect()
    }

    const OUTLINE: &str = "DEM332H5 Demo Methods — Fall 2026\n\
        Instructor: Dr. Demo. Office hours: Tue 2-4pm.\n\
        Important dates\n\
        Classes begin: Tuesday, September 8\n\
        Thanksgiving (no class): October 12\n\
        Reading week: Oct 26–30\n\
        Last day of classes: Dec 8; final exam period: Dec 10–22\n\
        Assignment 1 due Oct 9 at 11:59pm.";

    #[test]
    fn an_outline_scans_into_a_calendar() {
        let sources = HashMap::from([text("outline", OUTLINE)]);
        let extraction = scan(&sources);
        assert_eq!(extraction.stated_term.text.as_deref(), Some("Fall 2026"));
        let kinds: Vec<ClaimKind> = extraction.claims.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            [
                ClaimKind::FirstClass,
                ClaimKind::Break,
                ClaimKind::Break,
                ClaimKind::LastClass,
                ClaimKind::ExamPeriod
            ]
        );
        assert!(extraction.not_found.contains(&NotFound::Weeks));
        let a = calendar_of(&sources, date(2026, 10, 28));
        assert_eq!(a.calendar.segments[0].first_class, date(2026, 9, 8));
        assert_eq!(a.calendar.segments[0].last_class, Some(date(2026, 12, 8)));
        assert_eq!(
            a.calendar.exam_period.map(|p| p.end),
            Some(date(2026, 12, 22))
        );
        let kinds: Vec<BreakKind> = a.calendar.breaks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [BreakKind::Holiday, BreakKind::ReadingWeek]);
        assert!(a.conflicts.is_empty(), "{:?}", a.conflicts);
        // Nothing but the week numbers is open: the outline has none.
        assert_eq!(open(&a), [NotShownCode::WeekAfterBreak]);
        assert_eq!(a.resulting_phase, CoursePhase::Break);
    }

    /// CAL-37 (the scan part): an HTML schedule table, one cell per line.
    #[test]
    fn an_html_schedule_table_gives_week_rows() {
        let segments = pagelamp_extract::extract_html(
            "<h2>Schedule</h2><table><tr><th>Week</th><th>Topic</th><th>Date</th></tr>\
             <tr><td>0</td><td>Orientation</td><td>Sept 8</td></tr>\
             <tr><td>1</td><td>Demo basics</td><td>Sept 15</td></tr>\
             <tr><td>2</td><td>Sampling</td><td>Sept 22</td></tr>\
             <tr><td>3</td><td>Methods</td><td>Sept 29</td></tr></table>",
        );
        let parts: Vec<TextPart> = segments
            .into_iter()
            .map(|s| TextPart {
                locator: s.locator,
                text: s.text,
            })
            .collect();
        let sources = HashMap::from([
            material("schedule", parts),
            text(
                "outline",
                "Classes begin: Tuesday, September 8. Last day of classes: Dec 8.",
            ),
        ]);
        let extraction = scan(&sources);
        let rows: Vec<(i64, Option<&str>)> = extraction
            .weeks
            .iter()
            .map(|w| (w.week, w.starts_on.as_deref()))
            .collect();
        assert_eq!(
            rows,
            [
                (0, Some("09-08")),
                (1, Some("09-15")),
                (2, Some("09-22")),
                (3, Some("09-29"))
            ]
        );
        assert_eq!(
            extraction.weeks[0].header_quote.as_deref(),
            Some("Week Topic Date")
        );
        let a = calendar_of(&sources, date(2026, 9, 28));
        assert_eq!(a.calendar.weeks.len(), 4);
        assert_eq!(a.calendar.segments[0].first_week_number, 0);
        assert_eq!(a.resulting_week_today, Some(3));
    }

    #[test]
    fn text_tables_and_week_tokens_give_rows() {
        let body = "Week  Topic  Date\n1  Demo basics  Sept 8\n2  Sampling  Sept 15\n\
                    Week 3 (Sept 22): Methods\nWeek 8 Reading week (Oct 26–30)\n\
                    Classes begin September 8";
        let sources = HashMap::from([text("schedule", body)]);
        let extraction = scan(&sources);
        let rows: Vec<(i64, WeekKind, bool)> = extraction
            .weeks
            .iter()
            .map(|w| (w.week, w.kind, w.header_quote.is_some()))
            .collect();
        assert_eq!(
            rows,
            [
                (1, WeekKind::Teaching, true),
                (2, WeekKind::Teaching, true),
                (3, WeekKind::Teaching, false),
                (8, WeekKind::Break, false)
            ]
        );
        let a = calendar_of(&sources, date(2026, 9, 28));
        assert!(a.calendar.breaks.iter().any(|b| b.numbered));
        assert!(
            a.dates
                .iter()
                .any(|d| d.kind == DateKind::WeekStart && d.week == Some(8))
        );
        assert_eq!(open(&a), [NotShownCode::Year, NotShownCode::LastClass]);
        // Numbers that the dates don't bear out: September 8 is week 1, October 26 week 8.
        let sources = HashMap::from([text("schedule", &body.replace("Week 8", "Week 7"))]);
        let a = calendar_of(&sources, date(2026, 9, 28));
        assert!(open(&a).contains(&NotShownCode::WeekDoesNotFit));
    }

    #[test]
    fn a_chinese_outline_scans() {
        let body = "课程安排（2026 秋季）\n开课：9月8日（周二）\n阅读周：10月26日至30日\n\
                    最后一次课：12月8日\n期末考试周：12月10日-22日";
        let sources = HashMap::from([text("大纲", body)]);
        let a = calendar_of(&sources, date(2026, 9, 28));
        assert_eq!(a.calendar.segments[0].first_class, date(2026, 9, 8));
        assert_eq!(a.calendar.segments[0].last_class, Some(date(2026, 12, 8)));
        assert_eq!(a.calendar.breaks[0].kind, BreakKind::ReadingWeek);
        assert_eq!(
            a.calendar.exam_period.map(|p| p.start),
            Some(date(2026, 12, 10))
        );
    }

    #[test]
    fn noise_gives_no_claims() {
        let body = "No class quiz next week.\nAssignment 1 due Oct 9.\nOffice hours Tue 2-4pm.\n\
                    The final exam is worth 40%.\nExam period details will follow.";
        let extraction = scan(&HashMap::from([text("notes", body)]));
        assert!(extraction.claims.is_empty(), "{:?}", extraction.claims);
        assert!(extraction.weeks.is_empty());
        // A single date for an exam "period" isn't a period; a final exam on one day is.
        let extraction = scan(&HashMap::from([text(
            "notes",
            "Exam period begins Dec 10.\nFinal exam: December 15, 9am",
        )]));
        let kinds: Vec<ClaimKind> = extraction.claims.iter().map(|c| c.kind).collect();
        assert_eq!(kinds, [ClaimKind::FinalExam]);
    }

    #[test]
    fn long_lines_are_quoted_around_the_date() {
        let filler = "Please read the course policies carefully before the term starts. ".repeat(6);
        let body = format!("{filler}Classes begin Tuesday, September 8 in room DH 2060. {filler}");
        let extraction = scan(&HashMap::from([text("outline", &body)]));
        let claim = &extraction.claims[0];
        assert!(claim.quote.contains("Classes begin Tuesday, September 8"));
        assert!(claim.quote.chars().count() <= MAX_QUOTE_CHARS);
        assert!(body.contains(&claim.quote));
    }
}
