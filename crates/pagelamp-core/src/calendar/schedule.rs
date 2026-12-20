//! Whether a material that has changed still gives a week its day (docs/design/
//! v0.3-course-calendar.md §7.8). A teacher who fills in the topics of a schedule during the term
//! changes the words of its rows, and not the weeks.

use std::collections::BTreeMap;
use std::rc::Rc;

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

use super::scan::{cell_table, heads_columns, heads_rows};
use super::text::TextPart;
use super::validate::{DateEvidence, MAX_QUOTE_CHARS, heads_week_column};
use super::wording::{
    cell_number, heading_of, headings_at, heads_week, heads_work, is_about_work, is_before_number,
    is_beside_classes, names_its_week, row_number, row_of, says_no_classes, says_no_classes_now,
    statements_off, week_column, week_dates,
};
use crate::dates::parse::{
    DateMention, NumericOrder, find_dates, leading_week_number, normalise, numeric_order,
    week_number,
};

/// Between the number and the day of a row whose cells are one a line are at most so many lines.
const MAX_ROW_LINES: usize = 8;
/// So many days later or earlier, a week has moved. Less is another class of the same week, also
/// over a weekend; more is the other half of a full-year course, which counts from 1 again.
const MOVED_DAYS: std::ops::RangeInclusive<i64> = 7..=21;

/// What the rows of a week said of days off when an AI read them. It may quote a row only up to its
/// topic ("Week 8 (October 27)"), so the quote doesn't tell.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OffWhenRead {
    pub material_id: String,
    pub week: u32,
    pub day: NaiveDate,
    /// Each statement that calls off the week, or looks like it ("Lab: no session").
    pub words: Vec<String>,
    /// The week had no class, in plain words.
    pub plainly: bool,
}

/// The lines of a material, in which the rows of its schedule are looked for. Each is read once,
/// under the headings above it: a long material has thousands of them.
pub struct Schedule {
    lines: Vec<Line>,
    order: Option<NumericOrder>,
}

/// The lines that give a week its number and its day.
struct WeekRows {
    at: Vec<usize>,
    /// The day stands before the number.
    day_first: bool,
    /// Another row gives the week a day some weeks later or earlier.
    has_moved: bool,
}

/// A line, or a whole row of a table with one cell a line.
struct Line {
    text: String,
    after_blank: bool,
    /// The number of the week whose row this is.
    week: Option<u32>,
    /// That number stands where a row has it, and not somewhere in a sentence.
    is_row: bool,
    /// It is called a week's, or stands under a heading for weeks. Else it can be the number of a
    /// lab, a quiz or a page.
    is_weeks: bool,
    /// The days it gives as that week's, and not in its topic.
    days: Vec<DateMention>,
    /// Of these, the ones in its date column, beside its number or in a cell by themselves.
    own: Vec<DateMention>,
    /// All its dates.
    dates: Vec<DateMention>,
    /// It starts with a week's number ("Week 2: Cells") or has nothing else ("2"): also without
    /// headings above it.
    number: Option<u32>,
    /// It has only that number.
    is_number: bool,
    /// A cell with the day, for the number in another line.
    is_day: bool,
    /// How many cells a row has in the table with one cell a line that stands above.
    cells: Option<usize>,
    /// The headings above it.
    headings: Option<Rc<[String]>>,
}

impl Schedule {
    pub fn of(parts: &[TextPart]) -> Schedule {
        let texts: Vec<String> = parts.iter().map(|part| normalise(&part.text)).collect();
        let order = numeric_order(&texts.join("\n"));
        let texts: Vec<&str> = texts.iter().flat_map(|text| text.lines()).collect();
        let (mut headings, mut week_column): (Option<Rc<[String]>>, _) = (None, None);
        let mut cells = None;
        // The numbers under a heading for weeks go on counting; below them there can be another
        // table ("Lab | Date | Topic"), which starts from 1.
        let mut last_week: Option<u32> = None;
        let mut lines: Vec<Line> = Vec::new();
        let mut after_blank = false;
        // Below a heading with cells; whether rows follow it, and a blank line them (`has_ended`).
        let (mut in_table, mut has_rows, mut has_ended) = (false, false, false);
        let mut at = 0;
        while at < texts.len() {
            let heading = headings_at(&texts, at);
            cells = cells.filter(|_| heading.is_none());
            let is_below = heading.is_none();
            if !is_below {
                (in_table, has_rows) = (texts[at].contains(['|', '\t']), false);
                has_ended = false;
            }
            headings = heading.map(Rc::from).or(headings);
            // (The scan reads rows below a heading with a year in it, or a long one, too.)
            let heads_weeks = |line: &&str| {
                heads_week_column(line) || heads_columns(line) && row_number(line, None).is_none()
            };
            let is_heading = !ends_a_sentence(&texts, at);
            let heads_weeks = is_heading && heads_weeks(&texts[at]);
            if heads_weeks && starts_weeks(&texts, at, order)
                || is_heading && headings_at(&texts, at).is_some_and(|cells| heads_week(&cells))
            {
                last_week = Some(0);
            }
            week_column = heads_weeks.then_some(texts[at]).or(week_column);
            if let Some((heading, rows)) = cell_table(&texts, at, order) {
                let columns: Rc<[String]> = heading.iter().map(|cell| cell.to_string()).collect();
                cells = Some(heading.len());
                at += heading.len();
                for row in rows {
                    at += row.len();
                    let row = Line::of_cells(&row, &columns, order);
                    last_week = row.week.or(last_week);
                    lines.push(row);
                }
                continue;
            }
            // (No row that was quoted is longer.)
            let line = row_of(texts[at]).chars();
            let line: String = line.take(MAX_QUOTE_CHARS).collect();
            at += 1;
            if line.is_empty() {
                after_blank = true;
                has_ended |= has_rows;
                continue;
            }
            has_rows |= in_table && is_below;
            // ("Week 1", "Clay", "Sept 8" below a table of work that has ended.)
            let is_its = !(has_ended && names_its_week(&line));
            let headings = headings.clone().filter(|_| is_its);
            let line = Line::of(line, headings.as_deref(), week_column, order);
            let number = line.week.or(line.number);
            if number.is_some() {
                last_week = last_week.filter(|last| number >= Some(*last)).and(number);
            }
            lines.push(Line {
                is_weeks: line.is_weeks || number.is_some() && last_week.is_some(),
                after_blank,
                cells,
                headings,
                ..line
            });
            after_blank = false;
        }
        Schedule { lines, order }
    }

    /// Whether a row has this number and this day, whatever its topic is now. The row's `words` as
    /// they were tell which of the two comes first, and whether the day follows from the other
    /// rows: then one without a day of its own will do. A row that says now that there are no
    /// classes isn't the week's any more. Nor is any, if one gives the week a day some weeks later
    /// or earlier: the old day can still stand in a sentence, or in the table of the labs.
    pub fn has_week(&self, week: u32, day: NaiveDate, words: &DateEvidence) -> bool {
        self.gives_week(week, day, words, false)
    }

    /// The same where the week `was_off` already: then its row may say so now.
    pub fn gives_week(
        &self,
        week: u32,
        day: NaiveDate,
        words: &DateEvidence,
        was_off: bool,
    ) -> bool {
        let quote = normalise(words.quote.as_deref().unwrap_or_default());
        let rows = self.rows_of(week, day, words);
        let is_gone = |at: &usize| {
            let row = self.row_at(*at, rows.day_first, MAX_ROW_LINES);
            self.says_now_that_it_is_off(&row, &quote)
        };
        !rows.at.is_empty() && !rows.has_moved && (was_off || !rows.at.iter().all(is_gone))
    }

    /// Whether the week's rows say now that there are no classes, and neither its `words` nor the
    /// dates did before (`was_off`). They can say it behind the words as they were: "Mammals" became
    /// "Mammals - class cancelled".
    pub fn calls_off(
        &self,
        week: u32,
        day: NaiveDate,
        words: &DateEvidence,
        was_off: bool,
    ) -> bool {
        let quote = normalise(words.quote.as_deref().unwrap_or_default());
        let rows = self.rows_of(week, day, words);
        let is_gone = |at: &usize| {
            let row = self.row_with_its_cells(*at, rows.day_first);
            self.says_now_that_it_is_off(&row, &quote) && !self.has_another_class(week, day, *at)
        };
        !was_off && !rows.at.is_empty() && rows.at.iter().all(is_gone)
    }

    /// What the week's rows say of days off now, for a reading with these `words`.
    pub fn off_when_read(
        &self,
        week: u32,
        day: NaiveDate,
        words: &DateEvidence,
    ) -> Option<OffWhenRead> {
        let rows = self.rows_of(week, day, words);
        let (off, plainly) = self.statements_off(&rows, words, week, day);
        (!rows.at.is_empty()).then(|| OffWhenRead {
            material_id: words.material_id.clone(),
            week,
            day,
            words: off,
            plainly,
        })
    }

    /// Whether the rows of a week call it off now, and say so more often than when it was read, or
    /// in other words although it wasn't plainly off then. ("No class" alone can be the lab's, and
    /// "Class cancelled; No class" tells.) `is_quoted`: the words of the reading are still there, so
    /// another class of the week can stand below (`calls_off`).
    pub fn calls_off_since(
        &self,
        read: &OffWhenRead,
        words: &DateEvidence,
        is_quoted: bool,
    ) -> bool {
        let rows = self.rows_of(read.week, read.day, words);
        let quote = normalise(words.quote.as_deref().unwrap_or_default());
        let is_off = |at: &usize| {
            let row = self.row_with_its_cells(*at, rows.day_first);
            let has_another = || is_quoted && self.has_another_class(read.week, read.day, *at);
            says_no_classes_now(&row, &quote, self.order) && !has_another()
        };
        let (off, _) = self.statements_off(&rows, words, read.week, read.day);
        let has_others = || off.iter().any(|words| !read.words.contains(words));
        (off.len() > read.words.len() || !read.plainly && has_others())
            && rows.at.iter().all(is_off)
    }

    /// What the rows of a week say of days off, and whether one does so plainly; with what the rows
    /// of its other classes say ("8 | Oct 29 | Whales - class cancelled").
    fn statements_off(
        &self,
        rows: &WeekRows,
        words: &DateEvidence,
        week: u32,
        day: NaiveDate,
    ) -> (Vec<String>, bool) {
        let quote = normalise(words.quote.as_deref().unwrap_or_default());
        let of_row = |at: usize, row: &str| {
            let headings = self.lines[at].headings.as_deref();
            statements_off(row, &quote, headings, day, self.order)
        };
        let (mut off, mut plainly, mut others) = (Vec::new(), false, BTreeMap::new());
        for &at in &rows.at {
            let (words, is_plain) = of_row(at, &self.row_with_its_cells(at, rows.day_first));
            off.extend(words);
            plainly |= is_plain;
            others.extend(self.other_classes(week, day, at));
        }
        off.extend(others.iter().flat_map(|(at, row)| of_row(*at, row).0));
        (off, plainly)
    }

    /// (A row of its own between two weeks, such as "Reading week", is no cell of the first.)
    fn row_with_its_cells(&self, at: usize, day_first: bool) -> String {
        let more = self.lines[at].cells;
        let more = more.map_or(MAX_ROW_LINES, |cells| cells - 1);
        self.row_at(at, day_first, more)
    }

    /// Whether another class of the week takes place.
    fn has_another_class(&self, week: u32, day: NaiveDate, at: usize) -> bool {
        let others = self.other_classes(week, day, at);
        others
            .iter()
            .any(|(_, row)| !says_no_classes(row, self.order))
    }

    /// The week's other classes, on other days, in rows right below the one at `at`:
    /// "8 | Oct 29 | Mammals" below "8 | Oct 27 | Birds - class cancelled".
    fn other_classes(&self, week: u32, day: NaiveDate, at: usize) -> Vec<(usize, String)> {
        let is_near =
            |date: &DateMention| days_apart(date, day).is_some_and(|days| (1..7).contains(&days));
        // (Not the words above a day without a number: they are the other class's.)
        let row_at = |at: usize| {
            let starts_row = |line: &Line| {
                line.is_day || line.after_blank || line.week.or(line.number).is_some()
            };
            let rest = self.lines[at + 1..].iter().take(MAX_ROW_LINES);
            let cells = rest.take_while(|line| self.lines[at].is_day && !starts_row(line));
            let cells = std::iter::once(&self.lines[at]).chain(cells);
            let row: Vec<&str> = cells.map(|line| line.text.as_str()).collect();
            row.join("\n")
        };
        let is_its = |line: &Line| line.week.or(line.number).unwrap_or(week) == week;
        let gives_day = |line: &Line| line.days.iter().chain(&line.own).any(is_near);
        let below = (at + 1..self.lines.len()).take(MAX_ROW_LINES);
        below
            .map(|at| (at, &self.lines[at]))
            .take_while(|(_, line)| is_its(line))
            .filter(|(_, line)| (line.week == Some(week) || line.is_day) && gives_day(line))
            .map(|(at, _)| (at, row_at(at)))
            .filter(|(_, row)| !is_beside_classes(row, self.order))
            .collect()
    }

    /// Whether a row calls off its classes and the `quote` didn't. (A quote has the cells of a row in
    /// one line, so each of them is looked for in it.)
    fn says_now_that_it_is_off(&self, row: &str, quote: &str) -> bool {
        let is_off = |words: &str| says_no_classes_now(words, quote, self.order);
        let mut cells = row.split(['\n', '\t', '|']);
        !is_off(quote) && cells.any(|cell| is_off(cell) && !quote.contains(&normalise(cell)))
    }

    fn rows_of(&self, week: u32, day: NaiveDate, words: &DateEvidence) -> WeekRows {
        let is_it = |date: &DateMention| {
            (date.start.month, date.start.day) == (day.month(), day.day())
                && date.start.year.is_none_or(|year| year == day.year())
        };
        let quote = normalise(words.quote.as_deref().unwrap_or_default());
        let date = find_dates(&quote, self.order).into_iter().find(is_it);
        let day_first = date.is_some_and(|date| !has_number(&quote[..date.range.start], week));
        let number_at = |at: usize| self.number_beside(at, day_first);
        let is_weeks = |at: usize, line: &Line| {
            let beside = || number_at(at).and_then(|at| self.lines[at].number);
            line.week == Some(week) || line.is_day && beside() == Some(week)
        };
        let gives_it = |(at, line): &(usize, &Line)| {
            if line.days.iter().any(is_it) {
                return is_weeks(*at, line);
            }
            // "Week 5: Midterm test (October 6)": the test is on the day of the week.
            let is_tests = line.is_row && line.week == Some(week) && line.dates.iter().any(is_it);
            line.days.is_empty() && (is_tests || words.derived && self.has_undated(week, *at))
        };
        let has_moved = |(at, line): (usize, &Line)| {
            let moved = |date: &DateMention| {
                days_apart(date, day).is_some_and(|days| MOVED_DAYS.contains(&days))
            };
            // (Below the last row, there can be a table of other dates.)
            let is_next = |number: usize| {
                let is_beside = number.abs_diff(at) == 1;
                is_beside && self.lines[number].is_number && self.lines[number].is_weeks
            };
            let is_own = match line.is_day {
                true => number_at(at).is_some_and(is_next),
                false => line.is_weeks,
            };
            is_own
                && line.own.iter().any(moved)
                && !line.days.iter().any(is_it)
                && is_weeks(at, line)
        };
        let lines = || self.lines.iter().enumerate();
        let mut rows: Vec<(usize, &Line)> = lines().filter(gives_it).collect();
        // "The essay is due in Week 10" says nothing about a class next to the week's own row.
        let is_row = |(_, line): &(usize, &Line)| line.is_row || line.is_day;
        if rows.iter().any(is_row) {
            rows.retain(is_row);
        }
        WeekRows {
            at: rows.iter().map(|(at, _)| *at).collect(),
            day_first,
            has_moved: lines().any(has_moved),
        }
    }

    /// The line with the number of the row whose day is the line `at`, in a table with one cell a
    /// line.
    fn number_beside(&self, at: usize, day_first: bool) -> Option<usize> {
        let is_cell = |at: &usize| self.lines[*at].number.is_some() || self.lines[*at].is_day;
        let cell = match day_first {
            true => (at + 1..self.lines.len()).take(MAX_ROW_LINES).find(is_cell),
            false => (0..at).rev().take(MAX_ROW_LINES).find(is_cell),
        };
        cell.filter(|at| self.lines[*at].number.is_some())
    }

    /// Whether the line `at` starts a row with this number that has no day, also not in one of the
    /// lines before the next number.
    fn has_undated(&self, week: u32, at: usize) -> bool {
        let is_cell = |line: &&Line| line.number.is_some() || line.is_day;
        let mut after = self.lines[at + 1..].iter().take(MAX_ROW_LINES);
        let line = &self.lines[at];
        match line.number {
            Some(number) if line.is_number => {
                number == week && after.find(is_cell).is_none_or(|next| !next.is_day)
            }
            _ => line.week == Some(week),
        }
    }

    /// All words of the row in which the line `at` gives a week: in a table with one cell a line,
    /// up to the next row's first cell, and at most so many lines `more`.
    fn row_at(&self, at: usize, day_first: bool, more: usize) -> String {
        let line = &self.lines[at];
        if !line.is_day && !line.is_number {
            return line.text.clone();
        }
        let first = match line.is_day && !day_first {
            true => self.number_beside(at, day_first).unwrap_or(at),
            false => at,
        };
        let by_day = self.lines[first].is_day;
        let starts_row = |line: &&Line| {
            line.after_blank
                || if by_day {
                    line.is_day
                } else {
                    line.number.is_some()
                }
        };
        let rest = self.lines[first + 1..].iter().take(more);
        let rest = rest.take_while(|line| !starts_row(line));
        let cells = std::iter::once(&self.lines[first]).chain(rest);
        let cells: Vec<&str> = cells.map(|line| line.text.as_str()).collect();
        cells.join("\n")
    }
}

impl Line {
    fn of(
        line: String,
        columns: Option<&[String]>,
        week_column: Option<&str>,
        order: Option<NumericOrder>,
    ) -> Line {
        let dates = find_dates(&line, order);
        let (mut days, mut own) = Line::days_of(&line, columns, order);
        let opening = dates
            .first()
            .filter(|first| !line[..first.range.start].contains(char::is_alphanumeric));
        // "September 15: Week 2, quiz on November 30": no word about a quiz makes it a deadline.
        let before_number = opening.filter(|day| {
            let rest = line[day.range.end..].trim_start_matches(|c: char| !c.is_alphanumeric());
            row_number(rest, None).is_some() && !days.contains(day)
        });
        days.extend(before_number.cloned());
        // "28 oct. | Semaine de lecture": 28 is a day.
        let leading = leading_week_number(&line, week_column)
            .filter(|_| opening.is_none() || week_number(&line).is_some());
        let by_column = row_number(&line, columns);
        let week = by_column.or(leading);
        // "Sept 22", "Sept 22, Sept 24", "Sept 22, 10:00-12:00"
        let is_day = opening.is_some() && week.is_none();
        if is_day {
            // (Under headings with the date last, a row's last date is the only one.)
            days = week_dates(&line, None, order).dates;
            own = opening.cloned().into_iter().collect();
        }
        Line {
            week,
            is_row: by_column.is_some() || week.is_some() && week_number(&line).is_none(),
            is_weeks: row_number(&line, None).is_some(),
            days,
            own,
            dates,
            number: row_number(&line, None).or_else(|| cell_number(&line)),
            is_number: cell_number(&line).is_some(),
            is_day,
            cells: None,
            headings: None,
            after_blank: false,
            text: line,
        }
    }

    /// A row of a table with one cell a line, read as the scan reads it.
    fn of_cells(cells: &[&str], columns: &Rc<[String]>, order: Option<NumericOrder>) -> Line {
        let row = cells.join("\n");
        let number = cells.get(week_column(columns).unwrap_or(0));
        let number = number.and_then(|cell| cell_number(cell));
        let (days, own) = Line::days_of(&row, Some(columns), order);
        Line {
            week: number,
            is_row: true,
            is_weeks: true,
            days,
            own,
            dates: find_dates(&row, order),
            number,
            is_number: false,
            is_day: false,
            cells: None,
            headings: Some(Rc::clone(columns)),
            after_blank: false,
            text: row,
        }
    }

    /// The days a row gives as its week's, and of these its own.
    fn days_of(
        row: &str,
        columns: Option<&[String]>,
        order: Option<NumericOrder>,
    ) -> (Vec<DateMention>, Vec<DateMention>) {
        let found = week_dates(row, columns, order);
        let mut own = found.dates.clone();
        // ("Week | Due | Homework", "November 3: Week 8 homework due": what is due in a week can be
        // due in a later one.)
        let is_due = |day: &DateMention| {
            heading_of(row, columns, day).is_some_and(heads_work)
                || is_before_number(row, day) && is_about_work(&row[day.range.end..])
        };
        own.retain(|day| found.own && !is_due(day));
        (found.dates, own)
    }
}

/// Whether a line that begins with the word for week is a heading, and no sentence or title ("Week
/// numbers are those of the university calendar", "week, except during the exams", "周四实验安排").
fn starts_weeks(lines: &[&str], at: usize, order: Option<NumericOrder>) -> bool {
    let line = lines[at].trim();
    let mut start = line.chars();
    let is_weekday = matches!(start.next(), Some('周' | '週'))
        && start
            .next()
            .is_some_and(|day| "一二三四五六日天末".contains(day));
    let is_short = |cell: &str| cell.split_whitespace().count() <= 3;
    let has_columns =
        line.contains(['|', '\t']) || line.contains("  ") || line.split([',', '，']).all(is_short);
    heads_week(&[line.to_string()])
        || heads_columns(line) && has_columns
        || heads_rows(lines, at, order) && !is_weekday
}

/// Whether the line only ends the sentence of the one above: "The laboratory meets every" / "week,
/// on Thursdays."
fn ends_a_sentence(lines: &[&str], at: usize) -> bool {
    let line = lines[at].trim();
    let goes_on = at > 0 && !lines[at - 1].trim().is_empty();
    goes_on && line.starts_with(char::is_lowercase) && line.ends_with(['.', ':', ';', '!'])
}

/// How many days lie between the two, in the nearest year if the date has none.
fn days_apart(date: &DateMention, day: NaiveDate) -> Option<i64> {
    let date = date.start;
    let years = match date.year {
        Some(year) => year..=year,
        None => day.year() - 1..=day.year() + 1,
    };
    let dates = years.filter_map(|year| NaiveDate::from_ymd_opt(year, date.month, date.day));
    dates.map(|date| (date - day).num_days().abs()).min()
}

fn has_number(text: &str, number: u32) -> bool {
    let mut numbers = text.split(|c: char| !c.is_ascii_digit());
    numbers.any(|digits| digits.parse() == Ok(number))
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn schedule(text: &str) -> Schedule {
        Schedule::of(&[TextPart {
            locator: None,
            text: text.into(),
        }])
    }

    /// A row's words as a reader quoted them: its cells in one line.
    fn words(row: &str, derived: bool) -> DateEvidence {
        DateEvidence {
            material_id: "m".into(),
            title: "Outline".into(),
            locator: None,
            quote: Some(row.trim().replace('\n', " ")),
            url: None,
            derived,
        }
    }

    /// How a schedule can look: its heading, and a row with a number, a day and a topic.
    type Layout = (&'static str, fn(u32, NaiveDate, &str) -> String);
    const LAYOUTS: &[Layout] = &[
        ("Schedule\n\n", |week, on, topic| {
            format!("Week {week} ({}): {topic}\n", on.format("%B %-d, %Y"))
        }),
        (
            "| Week | Topic | Date |\n| --- | --- | --- |\n",
            |week, on, topic| format!("| {week} | {topic} | {} |\n", on.format("%b %-d")),
        ),
        (
            "| Week | Date | Topic |\n| --- | --- | --- |\n",
            |week, on, topic| format!("| Week {week} | {} | {topic} |\n", on.format("%b %-d")),
        ),
        ("Week  Date  Topic\n", |week, on, topic| {
            format!("{week}  {}  {topic}\n", on.format("%b %-d"))
        }),
        ("Schedule\n\n", |week, on, topic| {
            format!("{}: Week {week}, {topic}\n", on.format("%B %-d, %Y"))
        }),
        // The number is in the second column.
        (
            "| Date | Week | Topic |\n| --- | --- | --- |\n",
            |week, on, topic| format!("| {} | {week} | {topic} |\n", on.format("%b %-d")),
        ),
        // One cell a line.
        ("Week\nDate\nTopic\n", |week, on, topic| {
            format!("{week}\n{}\n{topic}\n", on.format("%b %-d"))
        }),
        ("Week\nTopic\nDate\n", |week, on, topic| {
            format!("{week}\n{topic}\n{}\n", on.format("%b %-d, %Y"))
        }),
        ("Date\nWeek\nTopic\n", |week, on, topic| {
            format!("{}\nWeek {week}\n{topic}\n", on.format("%A, %B %-d"))
        }),
        ("周次\n日期\n主题\n", |week, on, topic| {
            format!("第{week}周\n{}\n{topic}\n", on.format("%-m月%-d日"))
        }),
        // The cell has more than the day.
        ("Week\nDates\nTopic\n", |week, on, topic| {
            cells(&[&week.to_string(), &two_days(on), topic])
        }),
        ("Week\nTopic\nDates\n", |week, on, topic| {
            cells(&[&week.to_string(), topic, &two_days(on)])
        }),
        ("Week\nDate\nTopic\n", |week, on, topic| {
            let day = on.format("Week of %b %-d").to_string();
            cells(&[&week.to_string(), &day, topic])
        }),
        ("Week\nDate\nTopic\n", |week, on, topic| {
            let day = on.format("%b %-d, 10:00-12:00").to_string();
            cells(&[&week.to_string(), &day, topic])
        }),
        ("Week\nDate\nTopic\n", |week, on, topic| {
            let day = on.format("Lecture: %b %-d (online)").to_string();
            cells(&[&week.to_string(), &day, topic])
        }),
        // A number between the week's and the day.
        ("Week\nPage\nDate\nTopic\n", |week, on, topic| {
            let (page, day) = (week + 30, on.format("%b %-d").to_string());
            cells(&[&week.to_string(), &page.to_string(), &day, topic])
        }),
        // A heading with a number in it, and one longer than headings are elsewhere.
        ("Week\tDate (2026)\tTopic\n", |week, on, topic| {
            format!("{week}\t{}\t{topic}\n", on.format("%b %-d"))
        }),
        (
            "Week\tDate\tTopic\tReadings from the course book and the papers on the course page, \
             to be done before the class of that week in the order given here\n",
            |week, on, topic| format!("{week}\t{}\t{topic}\n", on.format("%b %-d")),
        ),
    ];

    /// What a row says when there are no classes in its week.
    const NO_CLASS: [&str; 17] = [
        "Reading week",
        "We do not meet this week",
        "No meeting this week",
        "CLASS CANCELLED - instructor sick",
        "CANCELLED: Glaze",
        "停课",
        "No class: instructor at a conference in Vienna",
        "Classes are cancelled this week because of the conference",
        "Cancelled due to illness",
        "Glaze (cancelled)",
        "Thanksgiving holiday",
        "Catch-up week",
        "Pas de cours",
        "Die Vorlesung fällt aus",
        "Séance annulée",
        "Mid-semester pause",
        "期中假期",
    ];

    /// Topics that only have such words, and what isn't the class, or not all of it.
    const TOPICS: [&str; 21] = [
        "Review of the weeks before the break",
        "Loops, break statements",
        "Loops: while, break and continue",
        "Open and closed sets",
        "Closed-form solutions",
        "Structural breaks in time series",
        "Skip lists",
        "Word2vec and skip-gram",
        "Cancellation and rounding errors",
        "Suspended sediments",
        "Easter Island: a case study",
        "Dickens, A Christmas Carol",
        "Ensembles ouverts et fermés",
        "Non-contact forces",
        "Groups that do not meet the axioms",
        "Mushrooms; tutorials cancelled",
        "Mushrooms (quiz 2 cancelled)",
        "Quiz 2: postponed",
        "Mushrooms; office hours cancelled",
        "The lab does not meet this week",
        "Make-up class for the cancelled lecture",
    ];
    /// One day of the week is off, or another week.
    const OTHER_DAYS: [&str; 3] = [
        "No class on Monday",
        "Monday: holiday",
        "Reminder: reading week is next week",
    ];

    /// Cells with a line each; an empty one leaves no line.
    fn cells(cells: &[&str]) -> String {
        let cells = cells.iter().filter(|cell| !cell.is_empty());
        cells.map(|cell| format!("{cell}\n")).collect()
    }

    /// "Sep 22, Sep 24"
    fn two_days(on: NaiveDate) -> String {
        let second = on + TimeDelta::days(2);
        format!("{}, {}", on.format("%b %-d"), second.format("%b %-d"))
    }

    /// A week's number, its day and its topic.
    type Row = (u32, NaiveDate, String);

    /// Twenty-four rows from September 8: a year's course.
    fn rows() -> Vec<Row> {
        let on = |week: u32| day("2026-09-08") + TimeDelta::weeks(i64::from(week) - 1);
        (1..=24)
            .map(|week| (week, on(week), format!("Topic {week}")))
            .collect()
    }

    #[test]
    fn a_week_is_there_while_a_row_gives_it_the_same_day() {
        for (heading, row) in LAYOUTS {
            let text = |rows: &[Row]| {
                let rows = rows.iter().map(|(week, on, topic)| row(*week, *on, topic));
                format!("{heading}{}", rows.collect::<String>())
            };
            let all = rows();
            for at in [1, 2, 9, 11, 16, 22] {
                let (week, on, topic) = all[at].clone();
                let before = words(&row(week, on, &topic), false);
                let has = |change: &dyn Fn(&mut Vec<Row>)| {
                    let mut rows = all.clone();
                    change(&mut rows);
                    schedule(&text(&rows)).has_week(week, on, &before)
                };
                let what = format!("{heading:?}, week {week}");
                assert!(has(&|_| {}), "{what}");
                // Another topic, none, and one with a date and numbers of its own.
                for topic in ["Cells and genes", "", "Quiz on November 30, chapter 3"] {
                    assert!(has(&|rows| rows[at].2 = topic.into()), "{what}: {topic:?}");
                    let has_others = |rows: &mut Vec<Row>| {
                        for row in rows {
                            row.2 = topic.into();
                        }
                    };
                    assert!(has(&has_others), "{what}: all {topic:?}");
                }
                // A second row with its number, before or after it.
                let second = (week, on + TimeDelta::days(2), "Lab".to_string());
                assert!(has(&|rows| rows.insert(at + 1, second.clone())), "{what}");
                assert!(has(&|rows| rows.insert(at, second.clone())), "{what}");

                // No classes in that week, where there were some, or as the row had said already.
                for topic in NO_CLASS {
                    assert!(!has(&|rows| rows[at].2 = topic.into()), "{what}: {topic:?}");
                    let said = words(&row(week, on, "Reading week"), false);
                    let mut rows = all.clone();
                    rows[at].2 = topic.into();
                    let is_there = schedule(&text(&rows)).has_week(week, on, &said);
                    // (With a number before the day, the scan takes such a row for one without a
                    // number, and quotes it for no week.)
                    assert!(is_there || heading.contains("Page"), "{what}: {topic:?}");
                }
                // The rows beside it say so, and topics that only have such words.
                assert!(
                    has(&|rows| {
                        rows[at - 1].2 = NO_CLASS[0].into();
                        rows[at + 1].2 = NO_CLASS[1].into();
                    }),
                    "{what}"
                );
                // (Right after the number, or with another number before the day, the scan takes
                // such cells for a row without a number.)
                let is_apart = heading.starts_with("Week\nTopic") || heading.contains("Page");
                let other_days = OTHER_DAYS.iter().filter(|_| !is_apart);
                for topic in TOPICS.iter().chain(other_days) {
                    assert!(
                        has(&|rows| rows[at].2 = (*topic).into()),
                        "{what}: {topic:?}"
                    );
                }

                // The row a week later, alone or with all that follow.
                let later = |row: &mut Row| row.1 += TimeDelta::weeks(1);
                assert!(!has(&|rows| later(&mut rows[at])), "{what}");
                assert!(
                    !has(&|rows| rows[at..].iter_mut().for_each(later)),
                    "{what}"
                );
                // Another number for the day, alone or with all that follow.
                let next = |row: &mut Row| row.0 += 1;
                assert!(!has(&|rows| next(&mut rows[at])), "{what}");
                assert!(!has(&|rows| rows[at..].iter_mut().for_each(next)), "{what}");
                // The row is gone.
                assert!(!has(&|rows| drop(rows.remove(at))), "{what}");
            }
        }
    }
    /// The day is in the material, and not as the day of the week it was quoted for.
    #[test]
    fn a_day_that_isnt_the_weeks_own_any_more_is_gone() {
        let rows = [
            // The row moved, and its topic names the old day.
            "Week 3 (September 29, 2026): quiz on September 22, 2026",
            "| 3 | Quiz on September 22, 2026 | September 29, 2026 |",
            "3\nSeptember 29, 2026\nQuiz on September 22, 2026",
            "3\nQuiz on September 22, 2026\nSeptember 29, 2026",
            "3\nTutorials start on September 22, 2026\nSeptember 29, 2026",
            // The week has another day, and the old one has no number.
            "3\nSeptember 15, 2026\nKiln\nSeptember 22, 2026\nGlaze",
            "3\nSeptember 24, 2026\nKiln\nSeptember 22, 2026\nGlaze",
            // Another year.
            "Week 3 (September 22, 2027): Kiln",
            "3\nSeptember 22, 2027\nKiln",
            // The row has no day any more.
            "Week 3: Kiln",
            "3\nKiln",
            "September 22, 2026: Kiln",
            "September 22, 2026\nKiln",
            "September 22, 2026: quiz about Week 3",
        ];
        for before in [
            "Week 3 (September 22, 2026): Kiln",
            "3\nKiln\nSeptember 22, 2026",
        ] {
            let has = |row: &str| {
                let text = format!("2\nClay\n{row}\n4\nFiring\n");
                schedule(&text).has_week(3, day("2026-09-22"), &words(before, false))
            };
            assert!(has("Week 3 (September 22, 2026): Glaze"));
            assert!(has("3\nGlaze\nSeptember 22, 2026"));
            for row in rows {
                assert!(!has(row), "{before:?}: {row:?}");
            }
        }
    }

    /// The day of a week follows from the other rows, and its row now says that there are no
    /// classes.
    #[test]
    fn a_week_without_a_day_is_gone_once_it_has_no_classes() {
        type Undated = (&'static str, fn(&str) -> String);
        let layouts: [Undated; 3] = [
            ("", |topic| format!("Week 3: {topic}")),
            ("Week\tTopic\n", |topic| format!("3\t{topic}")),
            ("Week\nTopic\n", |topic| format!("3\n{topic}")),
        ];
        for (heading, row) in layouts {
            let has = |before: &str, topic: &str, below: &str| {
                let text = format!(
                    "{heading}1\nSept 8\nClay\n2\nKiln\n{}\n4\nFiring\n\n{below}",
                    row(topic)
                );
                schedule(&text).has_week(3, day("2026-09-22"), &words(&row(before), true))
            };
            for topic in NO_CLASS {
                assert!(!has("Glass", topic, ""), "{heading:?} {topic:?}");
                assert!(has("Reading week", topic, ""), "{heading:?} {topic:?}");
                // A sentence that names the week says nothing about its classes.
                let essay = "The essay is handed out in Week 3.\n";
                assert!(!has("Glass", topic, essay), "{heading:?} {topic:?}");
            }
            assert!(has("Glass", "Glaze", ""), "{heading:?}");
        }
    }

    /// A second table still has a class on that day.
    #[test]
    fn a_week_without_lectures_is_there_while_the_labs_go_on() {
        let before = words("Week 3 (September 22): Glass", false);
        let has = |labs: &str| {
            let text = format!(
                "Lectures\nWeek 2 (September 15): Kiln\nWeek 3 (September 22): No class\n\
                 Labs\nWeek 2 (September 15): Lab 1\nWeek 3 (September 22): {labs}\n"
            );
            schedule(&text).has_week(3, day("2026-09-22"), &before)
        };
        assert!(has("Lab 2"));
        assert!(!has("No class"));
        // The same with a cell a line for the labs.
        let cells = |labs: &str| {
            let text = format!(
                "Lectures\nWeek 2 (September 15): Kiln\nWeek 3 (September 22): No class\n\
                 Labs\n2\nSeptember 15\nLab 1\n3\nSeptember 22\n{labs}\n"
            );
            schedule(&text).has_week(3, day("2026-09-22"), &before)
        };
        assert!(cells("Lab 2"));
        assert!(!cells("No class"));
    }

    /// The old words can still stand there, with more behind them.
    #[test]
    fn a_row_calls_off_its_week_behind_the_words_it_had() {
        let before = words("Week 3 (September 22): Glass", false);
        let calls_off = |text: &str, was_off: bool| {
            schedule(text).calls_off(3, day("2026-09-22"), &before, was_off)
        };
        let weeks = "Week 2 (September 15): Kiln\nWeek 3 (September 22): Glass";
        assert!(!calls_off(weeks, false));
        assert!(!calls_off(&format!("{weeks} (lab cancelled)"), false));
        let off = format!("{weeks} (class cancelled)\n");
        assert!(calls_off(&off, false));
        assert!(!calls_off(&off, true));
        let labs = |labs: &str| format!("{off}Labs\nWeek 3 (September 22): {labs}\n");
        assert!(!calls_off(&labs("Lab 2"), false));
        assert!(calls_off(&labs("No class"), false));
        // One of two classes a week, with a row each, isn't the week. (Work that is due is no class.)
        let next = |row: &str| format!("{off}{row}\nWeek 4 (September 29): Sand\n");
        for on in [
            "Week 3 (September 24): Sand",
            "Week 3 (September 24)",
            "Week 3 (September 24): Quiz 1, Sand",
            "September 24: Sand (essay 1 due)",
        ] {
            assert!(!calls_off(&next(on), false), "{on}");
        }
        for beside in [
            "Week 3 (September 24): no class",
            "Week 3 (September 25): essay 1 due",
            "September 25: essay 1 due",
            "Lab 5 (September 24)",
            "Week 3 (September 24): lab 5, cones",
            "September 29: Ash",
        ] {
            assert!(calls_off(&next(beside), false), "{beside}");
        }
        // The next week's class is none of this one, though only five days away.
        let only = words("Week 3 (September 24): Glass", false);
        let text = "Week 3 (September 24): Glass - class cancelled\nWeek 4 (September 29): Sand\n";
        assert!(schedule(text).calls_off(3, day("2026-09-24"), &only, false));
        // No row of the week, or one on another day: nothing is said about its classes.
        assert!(!calls_off(
            "Week 2 (September 15): class cancelled\n",
            false
        ));
        assert!(!calls_off(
            "Week 3 (September 24): class cancelled\n",
            false
        ));
        // "Reading week" between two weeks is no cell of the first, also where a topic above has two
        // lines, so that the rows below are read line by line.
        let cells = |topic: &str| {
            format!(
                "Week\nDate\nTopic\n2\nSeptember 15\nKiln\nQuiz 1\n3\nSeptember 22\n{topic}\n\
                 Reading week\n4\nOctober 6\nSand\n"
            )
        };
        let quote = words("3 September 22 Glass", false);
        let calls_off_in =
            |text: &str| schedule(text).calls_off(3, day("2026-09-22"), &quote, false);
        assert!(!calls_off_in(&cells("Glass")));
        assert!(calls_off_in(&cells("Glass - CANCELLED")));
        // The other class of a week has its own cells.
        let second = |topic: &str| cells("Glass - CANCELLED").replace("Reading week", topic);
        assert!(!calls_off_in(&second("3\nSeptember 24\nGlaze")));
        assert!(!calls_off_in(&second("September 24\nGlaze")));
        assert!(calls_off_in(&second("3\nSeptember 24\nCANCELLED")));
        // Nor has it the next week's, though that one is only five days away.
        let thursdays = cells("Glass - CANCELLED").replace("Reading week\n", "");
        let thursdays = thursdays.replace("September 22", "September 24");
        let thursdays = schedule(&thursdays.replace("October 6", "September 29"));
        let quote_of = words("3 September 24 Glass", false);
        assert!(thursdays.calls_off(3, day("2026-09-24"), &quote_of, false));
        // Work that is due, between the rows and without a number.
        let text = "Week\tDate\tTopic\n2\tSeptember 15\tKiln\n3\tSeptember 22\tGlass - CANCELLED\n\
                    \tSeptember 25\tEssay 1 due\n4\tSeptember 29\tSand\n";
        let row = words("3\tSeptember 22\tGlass", false);
        assert!(schedule(text).calls_off(3, day("2026-09-22"), &row, false));
        // A table of another kind above has other columns.
        let below = "Week\nDate\n1\nSeptember 8\n\nDate\nWeek\nTopic\nSeptember 15\n2\nKiln\n\
                     September 22\n3\nGlass - CANCELLED\n";
        let quote = words("September 22 3 Glass", false);
        assert!(schedule(below).calls_off(3, day("2026-09-22"), &quote, false));
        // A quote has the cells in one line.
        let quote = words("3 September 22 Glass - CANCELLED Chapter 3", false);
        let cells = "3\nSeptember 22\nGlass - CANCELLED\nChapter 3\n4\nSeptember 29\nSand\n";
        assert!(!schedule(cells).calls_off(3, day("2026-09-22"), &quote, false));
        assert!(calls_off(cells, false));
    }

    /// Rows with a cell a line, and no heading above them: the topic can stand between the number
    /// and the day.
    #[test]
    fn a_row_with_its_topic_before_the_day_says_that_there_are_no_classes() {
        let before = words("3\nKiln\nSeptember 22", false);
        let has = |topic: &str| {
            let text = format!("2\nClay\nSeptember 15\n3\n{topic}\nSeptember 22\n4\nFiring\n");
            schedule(&text).has_week(3, day("2026-09-22"), &before)
        };
        assert!(has("Glaze"));
        assert!(!has("No class"));
        // Below the last row and a blank line, a note is about other days.
        for row in ["3\nSeptember 22\nGlaze", "3\nGlaze\nSeptember 22"] {
            let text = format!("2\nSeptember 15\nClay\n{row}\n\nNo classes during exams.\n");
            assert!(
                schedule(&text).has_week(3, day("2026-09-22"), &before),
                "{row}"
            );
        }
    }

    /// One row gives the week a day some weeks from the old one, which still stands somewhere else.
    #[test]
    fn a_week_that_a_row_gives_another_day_is_gone() {
        let before = words("Week 8 (October 27): Glass", false);
        let has = |text: &str| schedule(text).has_week(8, day("2026-10-27"), &before);
        let with = |rows: &str, rest: &str| {
            has(&format!(
                "Week 7 (October 20): Kiln\n{rows}\nWeek 10 (November 17): Firing\n\n{rest}\n"
            ))
        };
        const MOVED: &str = "Week 8 (November 3): Glaze\nWeek 9 (November 10): Review";
        for old in [
            "Labs\nWeek 7 (October 20): Lab 5\nWeek 8 (October 27): Lab 6",
            "In Week 8 the tutorial of October 27 is online.",
            "October 27: Week 8, chapter 3",
        ] {
            assert!(with("Week 8 (October 27): Glaze", old), "{old}");
            assert!(!with(MOVED, old), "{old}");
            for (other, is_there) in [
                ("October 20", false),
                ("November 17", false),
                ("November 3, 2026", false),
                // Another class of that week, also over a weekend.
                ("October 29", true),
                ("November 2", true),
                // The second half of a full-year course, and another year's schedule.
                ("November 24", true),
                ("November 3, 2027", true),
            ] {
                let row = format!("Week 8 ({other}): Glaze");
                assert_eq!(with(&row, old), is_there, "{other} {old}");
            }
        }
        // What is due in a later week moves nothing, nor does the number of something else.
        const ROW: &str = "Week 8 (October 27): Glaze";
        for other in [
            "Week 8: Essay due November 6",
            "Week 8: Essay (hand in by November 6)",
            "Week 8: Glaze, the tutorials start on November 6",
            "Week\tDue\tHomework\n8\tNovember 6\tEssay",
            "Week 8 (October 27, November 3): Glaze, two classes",
            "Week\tDates\tTopic\n8\tOctober 27, November 3\tGlaze",
            "November 3: Week 8 homework due",
            "Week\tDate\tTopic\n8\tOctober 27\tGlaze\nNovember 3: Week 8 homework due",
            "Due\tWhat\nNovember 3\tWeek 8 homework",
            "Lab\tDate\tTopic\n7\tOctober 29\tKiln\n8\tNovember 5\tGlaze",
            "8. November 5: Quiz 8",
        ] {
            assert!(with(ROW, other), "{other}");
        }
        // One cell a line.
        let cells = |days: [&str; 2], rest: &str| {
            let [second, last] = days;
            has(&format!(
                "Week\nDate\nTopic\n7\nOct 20\nKiln\n8\n{second}\nGlaze\n9\n{last}\nReview\n\n{rest}"
            ))
        };
        const OLD: &str = "In Week 8 the tutorial of October 27 is online.";
        assert!(cells(["Oct 27", "Nov 3"], OLD));
        assert!(!cells(["Nov 3", "Nov 10"], OLD));
    }

    /// Below the schedule are tables of the labs, the quizzes and the work that is due, which count
    /// from 1 too: their numbers are no weeks'.
    #[test]
    fn the_numbers_of_another_table_move_no_week() {
        let one_line = |cells: [&str; 3]| cells.join("\t");
        let a_line_each = |cells: [&str; 3]| cells.join("\n");
        // (So a table comes out of a Word file.)
        let with_blanks = |cells: [&str; 3]| cells.join("\n\n") + "\n";
        let gaps = |cells: [&str; 3]| cells.join("   ");
        let layouts: [fn([&str; 3]) -> String; 4] = [one_line, a_line_each, with_blanks, gaps];
        let table = |row: fn([&str; 3]) -> String, heading: [&str; 3], from: &str, weeks: i64| {
            let on = |at: i64| {
                (day(from) + TimeDelta::weeks(at))
                    .format("%b %-d")
                    .to_string()
            };
            let rows = (0..weeks).map(|at| row([&(at + 1).to_string(), &on(at), "Glaze"]));
            let rows: Vec<String> = rows.collect();
            format!("{}\n{}\n", row(heading), rows.join("\n"))
        };
        let lists = [
            ["Lab", "Date", "Topic"],
            ["Quiz", "Date", "Weight"],
            ["Assignment", "Due date", "Weight"],
            ["Class", "Date", "Reading"],
        ];
        for row in layouts {
            let weeks = |from: &str| table(row, ["Week", "Date", "Topic"], from, 12);
            let has = |text: &str| {
                let before = words("3 Sep 22 Kiln", false);
                schedule(text).has_week(3, day("2026-09-22"), &before)
            };
            for heading in lists {
                let list = table(row, heading, "2026-09-17", 8);
                let (below, above) = (
                    format!("{}\nMore dates\n{list}", weeks("2026-09-08")),
                    format!("{list}\nSchedule\n{}", weeks("2026-09-08")),
                );
                assert!(has(&below), "{below}");
                assert!(has(&above), "{above}");
                // The weeks have moved, and the old day of week 3 is in the other list.
                let old = "In Week 3 the tutorial of September 22 is online.";
                let moved = format!("{}\nMore dates\n{list}\n{old}\n", weeks("2026-09-15"));
                assert!(!has(&moved), "{moved}");
            }
        }
        // Weeks in running text, and the numbers of pages. (A row with wide gaps is no heading.)
        for weeks in [
            "Week 2 (September 15): Clay\nWeek 3 (September 22): Glaze\n",
            "Week  2  September 15  Clay\nWeek  3  September 22  Glaze\n",
        ] {
            let before = weeks.lines().last().unwrap().replace("Glaze", "Kiln");
            let before = words(&before, false);
            for list in [
                "Lab\nDate\n3\nOct 1",
                "3\nOctober 1: Firing",
                "3. October 1: Quiz 3",
                "3  October 1  Firing",
            ] {
                let text = format!("{weeks}{list}\n");
                let schedule = schedule(&text);
                assert!(schedule.has_week(3, day("2026-09-22"), &before), "{text}");
            }
        }
    }

    /// A line between the weeks and the next table that begins with the word for week, and is no
    /// heading, gives the numbers below it to no week.
    #[test]
    fn a_sentence_about_weeks_heads_no_weeks() {
        let weeks = "Week\tDate\tTopic\n1\tSept 8\tClay\n2\tSept 15\tKiln\n3\tSept 22\tGlaze\n";
        let before = words("3\tSept 22\tGlass", false);
        let has = |between: &str, rows: &str| {
            let text = format!("{weeks}\n{between}\n{rows}\n");
            schedule(&text).has_week(3, day("2026-09-22"), &before)
        };
        let labs = "Lab\tDate\tTopic\n1\tSept 15\tCones\n2\tSept 22\tAsh\n3\tSept 29\tSalt";
        for between in [
            "Week numbers are those of the university calendar.",
            "Week-by-week labs",
            "The laboratory meets every\nweek except during the reading week.",
            "The laboratory meets every\nweek, except during the reading week.",
            "The laboratory meets every\nweek, except during the reading week",
            "The laboratory meets every\nweek.",
            "The laboratory meets every\nweek, on Thursdays.",
            "Les travaux pratiques ont lieu chaque\nsemaine.",
            "Semaine de lecture : aucun labo",
            "周四实验安排",
        ] {
            assert!(has(between, labs), "{between}");
        }
        // (Also without a blank line above the labs.)
        let text = format!("{weeks}\nThe laboratory meets every\nweek.\n{labs}\n");
        assert!(schedule(&text).has_week(3, day("2026-09-22"), &before));
        let bare = labs.split_once('\n').unwrap().1;
        assert!(has("周四实验安排", bare));
        // Another list of weeks says where they are now.
        let moved = bare.replace('\t', " ");
        for heading in [
            "Week",
            "Week Date Topic",
            "Week, Date, Topic",
            "Week  Date  Topic",
            "Where we are now\nweek, date, topic",
            "Where we are now\nWeek no.",
            "wk.",
        ] {
            assert!(!has(heading, &moved), "{heading}");
        }
        for heading in ["Week, Date, Topic", "Week  Date  Topic"] {
            assert!(!has(&format!("{heading}\n"), &moved), "{heading}");
        }
    }

    #[test]
    fn a_day_without_a_year_is_the_nearest_one() {
        let apart = |text: &str, from: &str| days_apart(&find_dates(text, None)[0], day(from));
        assert_eq!(apart("December 29", "2027-01-05"), Some(7));
        assert_eq!(apart("January 5", "2026-12-29"), Some(7));
        assert_eq!(apart("January 5, 2026", "2026-12-29"), Some(358));
    }

    /// The numbers can stand in the second column.
    #[test]
    fn a_week_moves_under_a_heading_that_starts_with_the_day() {
        let before = words("Sept 22\t3\tGlass", false);
        let has = |on: &str| {
            let rows = format!("Sept 15\t2\tClay\n{on}\t3\tGlaze\n");
            let old = "In Week 3 the tutorial of September 22 is online.";
            let text = format!("Date\tWeek\tTopic\n{rows}\n{old}\n");
            schedule(&text).has_week(3, day("2026-09-22"), &before)
        };
        assert!(has("Sept 22") && !has("Sept 29"));
    }

    /// Whether a row says now that there are no classes is asked only of a week that had some.
    #[test]
    fn a_week_that_was_off_is_there_whatever_its_row_says() {
        let before = words("Week 3 (September 22): tba", false);
        let gives = |row: &str, was_off: bool| {
            let text = format!("Week 2 (September 15): Clay\n{row}\n");
            schedule(&text).gives_week(3, day("2026-09-22"), &before, was_off)
        };
        let row = "Week 3 (September 22): Reading week";
        assert!(gives(row, true) && !gives(row, false));
        assert!(!gives("Week 3 (September 29): Reading week", true));
        assert!(!gives("Week 4 (September 22): Reading week", true));
        // The words it was quoted with hide nothing, if they were about the topic.
        let closed = words("Week 3 (September 22): Open and closed sets", false);
        let text = "Week 3 (September 22): We do not meet this week\n";
        assert!(!schedule(text).has_week(3, day("2026-09-22"), &closed));
    }

    /// What its row said when an AI read it is no news for a week, and neither is another wording of
    /// it, if the week was plainly off. Where it only looked like it, the real cancellation is.
    #[test]
    fn a_week_is_called_off_in_words_that_it_did_not_have() {
        let news = |row: &dyn Fn(&str) -> String, then: &str, now: &str| {
            let day = day("2026-10-27");
            let words = words("8 October 27", false);
            let read = schedule(&row(then)).off_when_read(8, day, &words).unwrap();
            let now = schedule(&row(now));
            let is_news = [true, false].map(|quoted| now.calls_off_since(&read, &words, quoted));
            assert_eq!(is_news[0], is_news[1], "{then:?}");
            is_news[0]
        };
        let line = |topic: &str| {
            format!(
                "Week 7 (October 20): Birds\nWeek 8 (October 27): {topic}\nWeek 9 (November 3): Fish\n"
            )
        };
        for (then, now, is_news) in [
            ("Mammals", "Mammals", false),
            ("Mammals", "Mammals - class cancelled", true),
            // It was plainly off, with or without a reason.
            (
                "Mammals - class cancelled",
                "Whales - class cancelled",
                false,
            ),
            ("Mammals (class cancelled)", "No class", false),
            ("No class", "Class cancelled (illness)", false),
            (
                "No class - faculty retreat",
                "Class cancelled - retreat",
                false,
            ),
            (
                "Class cancelled due to illness",
                "No class (illness)",
                false,
            ),
            (
                "Fall break - no class",
                "Fall recess (class cancelled)",
                false,
            ),
            ("Reading week", "Reading week - no class", false),
            ("No class October 27", "Class cancelled", false),
            ("cancelled", "class cancelled", false),
            ("Cours annulé (colloque)", "Pas de cours", false),
            ("Vorlesung fällt aus (Krankheit)", "Keine Vorlesung", false),
            ("停课（校运会）", "校运会放假停课", false),
            // The same words, whatever they mean.
            ("Midterm (no class)", "Midterm (no class)", false),
            (
                "Class does not meet until November 10",
                "Class does not meet until November 10",
                false,
            ),
            // It only looked like it.
            ("Midterm (no class)", "Class cancelled", true),
            ("Guest speaker (no lecture)", "Class cancelled", true),
            ("No class (Monday)", "Class cancelled", true),
            ("No class (on campus)", "Class cancelled", true),
            ("Mammals, fall break on Monday", "Class cancelled", true),
            ("Mammals (no class on October 29)", "Class cancelled", true),
            ("No classes October 26-27", "Class cancelled", true),
            (
                "Guest lecture, no class prep needed",
                "Class cancelled",
                true,
            ),
            ("Reading: No Class by J. Doe", "Class cancelled", true),
            ("Lab: no session", "Class cancelled", true),
            ("Session cancelled", "Class cancelled", true),
            ("Prepare for reading week", "Class cancelled", true),
            ("Reading week begins", "Class cancelled", true),
            ("Reading week - class meets", "Class cancelled", true),
            ("No class on campus (class online)", "Class cancelled", true),
            ("No class (on Zoom)", "Class cancelled", true),
            (
                "Class cancelled, Thursday lecture only",
                "All classes cancelled",
                true,
            ),
            ("Lecture 1 cancelled", "All classes cancelled", true),
            ("No class (first hour)", "Class cancelled", true),
            ("No class?", "Class cancelled", true),
            ("Vorlesung fällt nicht aus", "Vorlesung fällt aus", true),
            ("期中假前复习", "本周停课", true),
            // Beside the words that it had, others are news: those can be the lab's.
            ("Mammals; No class", "Class cancelled; No class", true),
            ("Mammals; No class", "Whales; No class", false),
        ] {
            assert_eq!(news(&line, then, now), is_news, "{then:?} -> {now:?}");
        }

        // Below which heading it stands tells whose it is, in both kinds of tables.
        for heading in ["Lab", "Tutorial", "Office hours", "Quiz", "Topic", "Notes"] {
            let table = |row: &str| {
                format!(
                    "Week\tDate\tTheme\t{heading}\n7\tOct 20\tBirds\tA\n8\tOct 27\t{row}\n9\tNov 3\tFish\tB\n"
                )
            };
            let cells = |row: &str| table(row).replace('\t', "\n");
            let is_beside = !["Topic", "Notes"].contains(&heading);
            for row in [&table as &dyn Fn(&str) -> String, &cells] {
                for (then, now, is_news) in [
                    ("Mammals\tNo class", "Mammals\tClass cancelled", is_beside),
                    ("Mammals\tNo class", "Class cancelled\tNo class", true),
                    ("Mammals\tNo class", "Whales\tNo class", false),
                    ("Mammals\tCancelled", "Mammals\tClass cancelled", true),
                    ("Mammals\tCancelled", "Cancelled\tA", is_beside),
                    ("No class\tA", "Class cancelled\tA", false),
                    ("Reading week\tA", "Reading week (no class)\tA", false),
                ] {
                    assert_eq!(
                        news(row, then, now),
                        is_news,
                        "{heading}: {then:?} -> {now:?}"
                    );
                }
            }
        }

        // Two classes a week, or two groups on one day, and one of them was off from the start.
        for other in ["Oct 29", "Oct 27"] {
            let two = |[one, two]: [&str; 2]| {
                format!("Week\tDate\tTopic\n8\tOct 27\t{one}\n8\t{other}\t{two}\n9\tNov 3\tFish\n")
            };
            let (day, words) = (day("2026-10-27"), words("8 October 27", false));
            let of = |rows: [&str; 2]| schedule(&two(rows));
            let off = "Birds - class cancelled";
            let read = of([off, "Birds"]).off_when_read(8, day, &words).unwrap();
            for (now, is_news) in [
                ([off, "Whales"], false),
                (["Ants - class cancelled", "Birds"], false),
                ([off, off], true),
                (["No class", "No class"], true),
            ] {
                let is_off = of(now).calls_off_since(&read, &words, true);
                assert_eq!(is_off, is_news, "{other} {now:?}");
            }
        }

        // No row, no note.
        let words = words("8 October 27", false);
        let of = |text: &str| schedule(text).off_when_read(8, day("2026-10-27"), &words);
        assert_eq!(of("Week 7 (October 20): Birds\n"), None);
        // A week with another class isn't off while its words are there; nor is the day when its
        // second group meets.
        for (other, is_quoted, is_news) in [
            ("Oct 29", true, false),
            ("Oct 29", false, true),
            ("Oct 27", true, false),
            ("Oct 27", false, false),
        ] {
            let two = |topic: &str| {
                format!("Week\tDate\tTopic\n8\tOct 27\t{topic}\n8\t{other}\tWhales\n")
            };
            let read = of(&two("Mammals")).unwrap();
            let now = schedule(&two("Class cancelled"));
            let is_off = now.calls_off_since(&read, &words, is_quoted);
            assert_eq!(is_off, is_news, "{other} {is_quoted}");
        }
    }

    /// In small letters before it, the word calls off only the topic that stood there.
    #[test]
    fn a_topic_that_stood_there_is_called_off() {
        for border in ["\t", " | "] {
            let row = |topic: &str| ["8", "Oct 27", topic, "ch. 8"].join(border);
            let table = |topic: &str| {
                let heading = ["Week", "Date", "Topic", "Reading"].join(border);
                let before = ["7", "Oct 20", "Birds", "ch. 7"].join(border);
                let after = ["9", "Nov 3", "Fish", "ch. 9"].join(border);
                format!("{heading}\n{before}\n{}\n{after}\n", row(topic))
            };
            let on = day("2026-10-27");
            for (before, now, is_off) in [
                ("Mammals", "Cancelled Mammals", true),
                ("Mammals", "Cancelled flights", false),
                ("Mammals", "Cancelled flights: a case study", false),
                ("Cancelled flights", "Cancelled flights", false),
                (
                    "Cancelled flights",
                    "Cancelled flights - class cancelled",
                    true,
                ),
                ("Flights cancelled", "Flights cancelled", false),
            ] {
                let words = words(&row(before), false);
                let read = schedule(&table(before)).off_when_read(8, on, &words);
                let read = read.unwrap();
                let later = schedule(&table(now));
                for quoted in [true, false] {
                    let is_news = later.calls_off_since(&read, &words, quoted);
                    assert_eq!(is_news, is_off, "{border:?} {before:?} {now:?} {quoted}");
                }
                let says_so = later.calls_off(8, on, &words, false);
                assert_eq!(says_so, is_off, "{border:?} {before:?} {now:?}");
                let gives = later.gives_week(8, on, &words, false);
                assert_eq!(gives, !is_off, "{border:?} {before:?} {now:?}");
            }
        }
    }

    /// The class can stand behind other parts of the course, and a remark on a quiz behind the word.
    #[test]
    fn a_cell_calls_off_the_class_among_other_things() {
        for border in ["\t", " | "] {
            let table = |topic: &str| {
                [
                    ["Week", "Date", "Topic", "Reading"],
                    ["7", "Oct 20", "Birds", "ch. 7"],
                    ["8", "Oct 27", topic, "ch. 8"],
                    ["9", "Nov 3", "Fish", "ch. 9"],
                ]
                .map(|row| row.join(border) + "\n")
                .concat()
            };
            let (day, words) = (day("2026-10-27"), words("8 October 27", false));
            let read = schedule(&table("Mammals"))
                .off_when_read(8, day, &words)
                .unwrap();
            for (topic, is_off) in [
                ("Cancelled: tutorial, lecture", true),
                ("Cancelled: tutorials and Tuesday lecture", true),
                ("Cancelled - quiz 2 moved to November 3", true),
                ("[CANCELLED] Mammals", true),
                ("Clase cancelada por congreso", true),
                ("Both classes this week are cancelled", true),
                // The topic stays, and only the word is added.
                ("Mammals cancelled", true),
                ("Mammals CANCELLED", true),
                ("Mammals *cancelled*", true),
                ("CANCELLED Mammals", true),
                ("CANCELED Mammals", true),
                ("*CANCELLED* Mammals", true),
                ("**Cancelled** Mammals", true),
                ("Cancelled flights", false),
                ("Mammals, quiz cancelled", false),
                ("Cancelled: quiz 2", false),
                ("Cancelled: tutorial, lecture as usual", false),
                ("[Quiz 2 cancelled] Mammals", false),
            ] {
                let now = schedule(&table(topic));
                for quoted in [true, false] {
                    let is_news = now.calls_off_since(&read, &words, quoted);
                    assert_eq!(is_news, is_off, "{border:?} {topic:?} {quoted}");
                }
            }
        }
    }

    /// The same where the table has a row with a line too many, and is read line by line: only a
    /// day next to the number is the week's, whichever comes first.
    #[test]
    fn a_day_next_to_the_number_moves_the_week() {
        let has = |before: &str, text: &str| {
            schedule(text).has_week(3, day("2026-09-22"), &words(before, false))
        };
        const OLD: &str = "Week 3 (September 22): Lab 2\n";
        for (before, rows) in [
            (
                "3 Sept 22 Glass",
                "2\nSept 15\nKiln\n3\nDAY\nGlaze\nChapter 3\n",
            ),
            (
                "Sept 22 3 Glass",
                "Sept 15\n2\nKiln\nDAY\n3\nGlaze\nChapter 3\n",
            ),
        ] {
            let with = |day: &str| {
                let heading = before.starts_with('3').then_some("Week\nDate\nTopic");
                let heading = heading.unwrap_or("Date\nWeek\nTopic");
                format!("{heading}\n{}\n{OLD}", rows.replace("DAY", day))
            };
            assert!(has(before, &with("Sept 22")), "{rows}");
            assert!(has(before, &with("Sept 24")), "{rows}");
            assert!(!has(before, &with("Sept 29")), "{rows}");
        }
        // Dates below the last row.
        let below = format!("2\nKiln\n3\nGlaze\nQuiz 1\nOctober 2\n\n{OLD}");
        assert!(has("Week 3 (September 22): Glass", &below));
        let headed = format!("Week\nTopic\n1\nClay\nChapter 1\n{below}");
        assert!(has("Week 3 (September 22): Glass", &headed));
        let last = "Week 2 (September 15): Kiln\nWeek 3 (September 22): Glaze\nOctober 6\nFiring\n";
        assert!(has("Week 3 (September 22): Glass", last));
    }

    /// Text that isn't a word of any language: an accent after an underscore.
    #[test]
    fn an_accent_without_its_letter_is_read_too() {
        let text = "Week\nDate\nTopic\n1\ne_\u{0301}Sep-1\nClay\n2\nSept 8\nKiln\n";
        let before = words("2 Sept 8 Glass", false);
        assert!(schedule(text).has_week(2, day("2026-09-08"), &before));
    }

    /// "10 Nov" starts with a day, also under "Week".
    #[test]
    fn a_day_at_the_start_of_a_line_is_no_number() {
        let has = |row: &str| {
            let text = format!("Week Topic\n9 Clay\n{row}\n11 Firing\n");
            let before = words("10 Nov 10 Kiln", false);
            schedule(&text).has_week(10, day("2026-11-10"), &before)
        };
        assert!(has("10 Nov 10 Glaze"));
        assert!(!has("10 Nov Glaze"));
        assert!(!has("10 Nov: Glaze"));
    }

    /// Under their headings, the cells of a row are told apart.
    #[test]
    fn a_cell_gives_the_day_of_the_week_only_in_its_column() {
        let has = |text: &str| {
            let before = words("3\nSept 22\nKiln", false);
            schedule(text).has_week(3, day("2026-09-22"), &before)
        };
        let dated = |row: &str| {
            has(&format!(
                "Week\nDate\nTopic\n2\nSept 15\nClay\n{row}\n4\nSept 29\nFiring\n"
            ))
        };
        assert!(dated("3\nSept 22\nQuiz on September 24"));
        assert!(!dated("3\nSept 24\nQuiz on September 22"));
        assert!(!dated("3\nSept 24\nTutorials start on September 22"));
        // The test of a week without another day.
        let undated = |row: &str| has(&format!("Week\nTopic\n2\nClay\n{row}\n4\nFiring\n"));
        assert!(undated("3\nMidterm test on September 22"));
        assert!(!undated("3\nMidterm test on September 24"));
    }

    /// The scan reads such a table only up to a row with a line too many. The rows below are read
    /// line by line.
    #[test]
    fn the_rows_below_a_topic_of_two_lines_are_read_too() {
        let day_second: fn(&str, &str) -> String = |topic, days| {
            format!(
                "Week\nDates\nTopic\n1\nSept 8, Sept 10\nClay\nReading: chapter 2\n\
                 2\nSept 15, Sept 17\nKiln\n3\n{days}\n{topic}\n4\nSept 29, Oct 1\nFiring\n"
            )
        };
        let day_last: fn(&str, &str) -> String = |topic, days| {
            format!(
                "Week\nTopic\nDates\n1\nClay\nReading: chapter 2\nSept 8, Sept 10\n\
                 2\nKiln\nSept 15, Sept 17\n3\n{topic}\n{days}\n4\nFiring\nSept 29, Oct 1\n"
            )
        };
        let has = |week: u32, on: &str, text: &str| {
            let before = words(&format!("{week}\n{}\nGlass", two_days(day(on))), false);
            schedule(text).has_week(week, day(on), &before)
        };
        for text in [day_second, day_last] {
            for days in [
                "Sept 22, Sept 24",
                "Sept 22, 10:00-12:00",
                "Sept 22 (online)",
            ] {
                let text = text("Glaze", days);
                assert!(has(3, "2026-09-22", &text), "{text}");
                assert!(has(4, "2026-09-29", &text), "{text}");
                assert!(!has(4, "2026-09-22", &text), "{text}");
                assert!(!has(3, "2026-09-29", &text), "{text}");
            }
            // The second of two days too, and no day that the topic names.
            assert!(has(3, "2026-09-24", &text("Glaze", "Sept 22, Sept 24")));
            let moved = text("Quiz on September 22", "Sept 24, Sept 25");
            assert!(!has(3, "2026-09-22", &moved), "{moved}");
            let moved = text("Glaze", "Sept 24: quiz on September 22");
            assert!(!has(3, "2026-09-22", &moved), "{moved}");
            // The second day of a row isn't where its week is now.
            let two = format!(
                "{}\nWeek 3 (September 22): Lab 2\n",
                text("Glaze", "Sept 24, Oct 1")
            );
            assert!(has(3, "2026-09-22", &two), "{two}");
        }
    }

    /// "Week 5: Midterm test (October 6)" is still week 5 on October 6. The day of a test or of work
    /// that is due says nothing about a week with another day.
    #[test]
    fn a_test_on_the_weeks_own_day_leaves_the_week_there() {
        let before = words("Week 5: Firing (October 6)", false);
        let has = |row: &str| {
            let text =
                format!("Week 4: Glazes (September 29)\n{row}\nWeek 6: Review (October 13)\n");
            schedule(&text).has_week(5, day("2026-10-06"), &before)
        };
        assert!(has("Week 5: Midterm test (October 6)"));
        assert!(has("Week 5: Quiz 1, glass (October 6)"));
        assert!(!has("Week 5: Midterm test (October 8)"));
        assert!(!has("Week 6: Midterm test (October 6)"));
        assert!(!has("Midterm test (October 6)"));
        // It moved, and its test is on the old day.
        assert!(!has("Week 5 (October 8): Midterm test on October 6"));
    }

    /// The day of a week follows from the other rows, and its topic has the day of a test or of
    /// work that is due; so does a table of those below the last row.
    #[test]
    fn the_day_of_a_test_is_no_other_day_for_the_week() {
        let has = |row: &str, below: &str| {
            let text = format!("Week 1 (Sept 8): Clay\nWeek 2: Kiln\n{row}\n{below}");
            let before = words("Week 3: Glass", true);
            schedule(&text).has_week(3, day("2026-09-22"), &before)
        };
        assert!(has("Week 3: Glaze", ""));
        assert!(has("Week 3: Midterm test (September 24)", ""));
        assert!(has("Week 3: Glaze. Assignment 1 due October 2", ""));
        assert!(has("Week 3: Glaze", "Quiz 1\nOctober 2\n"));
        assert!(!has("Week 3: Glaze (September 29)", ""));
        assert!(!has("Week 3 (September 29): Glaze", ""));
    }

    /// Only the first row has a date, and the others count from it.
    #[test]
    fn a_week_whose_day_follows_from_the_other_rows_needs_its_number_only() {
        let on = day("2026-09-22");
        let layouts = [
            (
                "",
                "Week 3: Kiln",
                ["Week 3: Glaze", "Week 3", "Week 4: Kiln"],
            ),
            ("Week\nTopic\n", "3\nKiln", ["3\nGlaze", "3", "4\nKiln"]),
            (
                "Week  Topic\n",
                "3  Kiln work",
                ["3  Glaze work", "3  Glazes", "4  Kiln work"],
            ),
            // Cells that can't be told apart.
            (
                "Week Topic\n",
                "3 Kiln work",
                ["3 Glaze work", "3 Glazes", "4 Kiln work"],
            ),
        ];
        for (heading, row, [other, short, renumbered]) in layouts {
            let before = words(row, true);
            let has = |row: &str| {
                let text = format!("{heading}1\nSept 8\nClay\n{row}\n5\nFiring\n");
                schedule(&text).has_week(3, on, &before)
            };
            for row in [row, other, short] {
                assert!(has(row), "{heading:?} {row:?}");
            }
            assert!(!has(renumbered) && !has(""), "{heading:?}");
            // It has a day of its own now: that one, or another.
            let dated = |day: &str| match heading {
                "Week\nTopic\n" => format!("3\nKiln\n{day}"),
                _ => format!("{row} {day}"),
            };
            assert!(has(&dated("(Sept 22)")), "{heading:?}");
            assert!(!has(&dated("(Sept 29)")), "{heading:?}");
        }
    }
}
