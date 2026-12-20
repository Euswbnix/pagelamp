//! What a course's materials show of a proposed calendar, and what they leave open (docs/design/
//! v0.3-course-calendar.md §7.6). Pure.
//!
//! Nothing is accepted unseen: this only tells the student where to look. A proposal passes
//! when nothing is left open:
//! - the first class is stated as such, or is the first row's own date in a schedule of class
//!   days; the last class is stated, or the schedule runs to the exam period; both fall on a
//!   weekday on which the outline says the class meets;
//! - rows show the week numbers on both sides of every break that takes a week and of the
//!   change between two halves; without a break, near the start and near the end;
//! - every place that names days off is covered by the calendar's breaks, every week number
//!   beside a date fits the count, and every row's date can be read;
//! - the year is in the words, and no date or term names another one.
//!
//! What is missing is listed (`NotShown`) for the student to compare with the outline. It is no
//! question: a question has two readings to choose from (`CalendarConflict`).
//!
//! `facts` reads the materials' text itself, whoever read the outline: a reader may have passed
//! over a row or a sentence. A statement proves something only when all of it fits a simple form
//! (`forms`); one that names the same thing in other words is listed.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, Weekday};
use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::forms::{TermWords, Work};
use super::lists::{self, RowPlace, Unclear};
use super::loose::Loose;
use super::numbering::{Numbering, Table};
use super::validate::{
    DateEvidence, SourceMaterial, ValidWeek, evidence, rows_monday, stated_term_start,
};
use super::wording::RowWords;
use super::{forms, scan, wording};
use crate::calendar::extraction::WeekKind;
use crate::dates::parse::{
    DateMention, NumericOrder, PartialDate, Placement, dates_in, normalise, numeric_order,
    place_after, place_end, place_first,
};
use crate::dates::{add_days, days_between, monday_of};
use crate::term::DateSpan;
use crate::term::phase::makes_break_week;

/// Weeks at the start and at the end of a half that no row needs to show.
const START_WEEKS: usize = 2;
const END_WEEKS: usize = 3;
/// A schedule runs to the exam period when its last row is at most this long before it.
pub(super) const TO_EXAMS_DAYS: i64 = 14;
/// Two first classes (or two last ones) nearer than this are of one half.
const SAME_HALF_DAYS: i64 = 84;
/// Later than this is another year's course.
const A_YEAR_DAYS: i64 = 365;
/// A date longer than this before the first class is another year's too.
const BEFORE_COURSE_DAYS: i64 = 240;
/// First classes of two schedules (lectures and labs) are at most this far apart.
const SAME_START_DAYS: i64 = 21;
/// A longer break needs both its ends in words, and numbers on both sides.
const LONG_BREAK_DAYS: i64 = 21;
/// A day off this near to the first or the last class may be outside the course.
const NEAR_COURSE_DAYS: i64 = 45;
/// So many lines that open with a date on one weekday, each with a topic, are a schedule of class
/// days.
const SCHEDULE_ROWS: usize = 3;
/// At most this many places of one kind are listed.
const MAX_PLACES: usize = 3;
/// A quoted place is at most this long.
const MAX_PLACE_CHARS: usize = 200;

/// What the materials don't show (UIs translate the code).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum NotShownCode {
    /// Dates of these materials fit another year (V5).
    AnotherYear,
    /// Nothing says which year the dates are of.
    Year,
    /// `date` isn't stated as the first class of `segment`.
    FirstClass,
    /// The last class of `segment` (`date`, when there is one) isn't stated.
    LastClass,
    /// No words call `date` the final exam.
    FinalExam,
    /// No dated rows with week numbers at the start and the end.
    WeekNumbers,
    /// Which number the week after a break (`date` to `end`) has; `week` is the one counted.
    WeekAfterBreak,
    /// Which number the second half starts with; `week` is the one counted.
    SecondHalfNumber,
    /// A break (`date` to `end`) that no words call one, or only one day of it.
    BreakNotStated,
    /// Words that name days off which the calendar doesn't have, or that say more about them.
    DaysOff,
    /// A week number beside a date (`week`, `date`) that the count doesn't give; without a date,
    /// the number of a week after the last class.
    WeekDoesNotFit,
    /// A class (`date`) in a reading week of the school's calendar: the dates don't have that
    /// week.
    ClassInReadingWeek,
    /// A row of the schedule whose date can't be read.
    UnreadDate,
    /// Dates that don't fit each other: a half that is too short or too long, an exam period
    /// before the last class, a break outside the course.
    DatesDontFit,
    /// The week numbers of the course's other materials differ (V8).
    NotesDisagree,
}

/// One thing the materials leave open. Flat: no nesting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotShown {
    pub code: NotShownCode,
    /// 0, or 1 for the second half of a full-year course.
    pub segment: u32,
    pub date: Option<NaiveDate>,
    pub end: Option<NaiveDate>,
    pub week: Option<u32>,
    /// The words it is about, or that the date comes from (material text, rule 8).
    pub evidence: Vec<DateEvidence>,
}

impl NotShown {
    pub(super) fn new(code: NotShownCode, half: usize) -> Self {
        NotShown {
            code,
            segment: u32::try_from(half).unwrap_or(0),
            date: None,
            end: None,
            week: None,
            evidence: Vec::new(),
        }
    }

    /// Whether it is about a material that this evidence is from.
    pub(super) fn is_about(&self, evidence: &[DateEvidence]) -> bool {
        let mut of = evidence.iter().map(|own| &own.material_id);
        of.any(|id| self.evidence.iter().any(|other| other.material_id == *id))
    }

    pub(super) fn on(self, date: NaiveDate) -> Self {
        NotShown {
            date: Some(date),
            ..self
        }
    }

    pub(super) fn during(self, span: DateSpan) -> Self {
        NotShown {
            date: Some(span.start),
            end: Some(span.end).filter(|end| *end != span.start),
            ..self
        }
    }

    pub(super) fn week(self, week: Option<u32>) -> Self {
        NotShown { week, ..self }
    }

    pub(super) fn with(self, evidence: Vec<DateEvidence>) -> Self {
        NotShown { evidence, ..self }
    }
}

/// A day of class, by words that give it no week number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatedClass {
    pub on: NaiveDate,
    pub evidence: DateEvidence,
}

/// A week number beside a date.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeekMark {
    pub week: u32,
    pub on: NaiveDate,
    /// The Mondays of the weeks the date may stand for: a Sunday may open or close one, and a
    /// week from Tuesday to Monday is none that the calendar can have.
    pub mondays: Vec<NaiveDate>,
    /// The number is right beside the date, or in its row, and nothing is due then; else it is
    /// only in the same statement.
    pub beside: bool,
    /// The number is right beside the date, and there is a class then: also a test, whose day
    /// proves no number.
    pub class: bool,
    /// It stands in a table that lists work, not classes ("Component | Week | Date").
    pub of_work: bool,
    pub evidence: DateEvidence,
}

impl WeekMark {
    /// The week it proves a number for.
    pub(super) fn proves(&self) -> Option<NaiveDate> {
        match self.mondays[..] {
            [monday] if self.beside => Some(monday),
            _ => None,
        }
    }

    /// The week it has a class in.
    pub(super) fn has_class(&self) -> Option<NaiveDate> {
        match self.mondays[..] {
            [monday] if self.class => Some(monday),
            _ => None,
        }
    }
}

/// A place that names days off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaysOff {
    /// It says nothing else (`forms::days_off`).
    pub simple: bool,
    /// The days it gives, if any.
    pub spans: Vec<DateSpan>,
    /// Without days of its own, the days of its row: some of them are off.
    pub within: Option<DateSpan>,
    /// The number of the week it is about, without days.
    pub week: Option<u32>,
    /// It names a break that takes a whole week.
    pub whole_week: bool,
    pub evidence: DateEvidence,
}

/// A day the text calls the first or the last class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatedClass {
    pub last: bool,
    pub on: NaiveDate,
    /// Of a part of the course: the classes go on then, or stop for the winter break.
    pub part: bool,
    /// The statement says so in a simple form; else it may be about this day.
    pub clear: bool,
    /// The day is that of the statement's row.
    pub of_row: bool,
    /// Of one module or unit.
    pub unit: bool,
    /// The words may give the term's dates.
    pub terms: Option<TermWords>,
    pub evidence: DateEvidence,
}

/// A row of the schedule that has a date and no number of a week: the week's second class, or
/// something else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LooseRow {
    pub on: NaiveDate,
    /// Its date is a stretch of days.
    pub is_long: bool,
    /// The day of the numbered row above it; of the first one, where it stands above that.
    pub beside: NaiveDate,
    /// It repeats the number above it ("5 | Sep 8 | Maps", "5 | Sep 10 | TA session").
    pub numbered: bool,
    /// Its weekday isn't that of its date, or it may have no date ("Do 10.9.").
    pub unsure: bool,
    /// What it says and the numbered row doesn't (`RowWords::says_beside`).
    pub says: Vec<String>,
    pub evidence: DateEvidence,
}

/// What the text says by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub classes: Vec<StatedClass>,
    /// The weekdays on which the class meets, where the text says so.
    pub weekdays: Vec<Weekday>,
    /// The weekdays on which it may meet: the text gives them without saying of what they are.
    pub bare_weekdays: Vec<Weekday>,
    pub marks: Vec<WeekMark>,
    /// Classes dated without a week number: the rows of a schedule of class days, and
    /// statements about one.
    pub dated_classes: Vec<DatedClass>,
    pub loose: Vec<LooseRow>,
    pub days_off: Vec<DaysOff>,
    /// The days of rows that say only that there is nothing ("Oct 12: OFF").
    pub off: Vec<NaiveDate>,
    /// Rows whose dates can't be read.
    pub unread: Vec<DateEvidence>,
    /// Terms and dates of another year.
    pub other_years: Vec<DateEvidence>,
    /// The weeks are counted from 1 again in the second half.
    pub restarts: bool,
    /// The materials that say the course has no final exam.
    pub no_final_exam: Vec<String>,
}

impl Facts {
    /// The weekdays on which a row may be a class.
    fn perhaps_weekdays(&self) -> Vec<Weekday> {
        [&self.weekdays[..], &self.bare_weekdays].concat()
    }

    /// The day the text plainly calls the first class of the course (or the last), if it is one
    /// day and no term's.
    pub(super) fn stated_class(&self, last: bool) -> Option<NaiveDate> {
        let is_so = |said: &&StatedClass| {
            said.last == last && said.clear && !said.part && !said.unit && said.terms.is_none()
        };
        let mut days = self.classes.iter().filter(is_so).map(|said| said.on);
        let day = days.next()?;
        days.all(|other| other == day).then_some(day)
    }
}

/// Read `sources`, with their dates near `first_class`.
pub(super) fn facts(sources: &HashMap<String, SourceMaterial>, first_class: NaiveDate) -> Facts {
    let mut facts = Facts::default();
    let mut sources: Vec<&SourceMaterial> = sources.values().collect();
    sources.sort_by(|a, b| a.material_id.cmp(&b.material_id));
    let mut lectures = false;
    for source in sources {
        let parts: Vec<String> = source
            .parts
            .iter()
            .map(|part| normalise(&part.text))
            .collect();
        let text = parts.join("\n");
        let order = numeric_order(&text);
        let weekdays = forms::class_weekdays(&text);
        if forms::says_no_final_exam(&text) {
            facts.no_final_exam.push(source.material_id.clone());
        }
        let heads_weeks = |line: &str| {
            let headings = wording::headings(line);
            headings.is_some_and(|headings| heads_schedule(&headings))
        };
        let heads_weeks = text.lines().any(heads_weeks);
        let mut own = Facts::default();
        let mut days = Vec::new();
        for (index, text) in parts.iter().enumerate() {
            facts.restarts |= wording::says_restarts(text);
            let place = Place {
                source,
                part: index,
                order,
                first_class,
                heads_weeks,
            };
            days.extend(place.read(text, &mut own));
        }
        // The rows' dates stand for their weeks: "Last class" in one gives no day.
        if forms::are_weeks(&days, &weekdays) {
            own.classes.retain(|said| !said.of_row);
        }
        // One unit's days, of several.
        let units = forms::has_units(&text);
        own.classes.retain(|said| !(said.unit && units));
        facts.classes.append(&mut own.classes);
        facts.marks.append(&mut own.marks);
        facts.dated_classes.append(&mut own.dated_classes);
        facts.loose.append(&mut own.loose);
        facts.days_off.append(&mut own.days_off);
        facts.off.append(&mut own.off);
        facts.unread.append(&mut own.unread);
        facts.other_years.append(&mut own.other_years);
        facts.weekdays.extend(weekdays);
        facts.bare_weekdays.extend(forms::bare_weekdays(&text));
        lectures |= forms::has_lectures(&text);
    }
    for place in facts.days_off.iter_mut().filter(|_| lectures) {
        place.simple &= !forms::is_only_no_seminar(&place.evidence.words());
    }
    facts
}

/// Whether a table with these headings is a schedule with a column for its weeks.
fn heads_schedule(headings: &[String]) -> bool {
    wording::week_column(headings).is_some() && !wording::lists_work(headings)
}

/// The date of a row beside a numbered one, and its words.
struct Unplaced {
    date: DateMention,
    /// It may be something else than a date ("Do 3.4.", "Di 13.09.").
    unsure: bool,
    words: RowWords,
    evidence: DateEvidence,
}

/// A row with a number: the number, its day and its words.
struct Numbered {
    week: u32,
    day: NaiveDate,
    words: RowWords,
}

impl Unplaced {
    /// Its date is near the day of the `numbered` row beside it.
    fn beside(self, numbered: &Numbered, is_numbered: bool) -> Option<LooseRow> {
        let Unplaced {
            date,
            unsure,
            words,
            evidence,
        } = self;
        let day = numbered.day;
        let place = |date| match place_first(date, day) {
            Placement::Date(on) => Some(on),
            _ => None,
        };
        let of_date = PartialDate {
            weekday: None,
            ..date.start
        };
        let sure = place(date.start).filter(|_| !unsure);
        let near = || place(of_date).filter(|on| days_between(day, *on).abs() < 7);
        let on = sure.or_else(near)?;
        Some(LooseRow {
            on,
            is_long: date
                .end
                .is_some_and(|end| place_end(end, on) != Placement::Date(on)),
            beside: day,
            numbered: is_numbered,
            unsure: sure.is_none(),
            says: words.says_beside(on.weekday(), &numbered.words, day.weekday()),
            evidence,
        })
    }
}

/// Where a statement is, and how its dates are read.
struct Place<'a> {
    source: &'a SourceMaterial,
    part: usize,
    order: Option<NumericOrder>,
    first_class: NaiveDate,
    /// Whether the material has a schedule with a column for its weeks.
    heads_weeks: bool,
}

impl Place<'_> {
    /// Read `text`; the days its schedule's rows give.
    fn read(&self, text: &str, facts: &mut Facts) -> Vec<NaiveDate> {
        let lines: Vec<&str> = text.lines().collect();
        let mut days = Vec::new();
        let mut schedule: Vec<DatedClass> = Vec::new();
        let mut headings: Option<Vec<String>> = None;
        let mut title: Option<&str> = None;
        // The table's last row with a new number, and the rows without one above the first.
        let mut numbered: Option<Numbered> = None;
        let mut above: Vec<Unplaced> = Vec::new();
        let mut at = 0;
        while at < lines.len() {
            let row = wording::row_of(lines[at]);
            let line = row.trim_start();
            // A blank line ends the table.
            if line.is_empty() {
                (headings, numbered, above) = (None, None, Vec::new());
            }
            facts.other_years.extend(self.another_year(line));
            // A table with one cell a line.
            if let Some((heading, rows)) = scan::cell_table(&lines, at, self.order) {
                let columns: Vec<String> = heading.iter().map(|cell| cell.to_string()).collect();
                let title = wording::title_at(&lines, at);
                at += heading.len();
                for row in rows {
                    at += row.len();
                    let row = row.join("\n");
                    facts.other_years.extend(self.another_year(&row));
                    days.extend(self.read_row(&row, Some(&columns), title, facts));
                }
                headings = None;
                continue;
            }
            if let Some(found) = wording::headings(row) {
                headings = Some(found);
                (numbered, above) = (None, Vec::new());
                title = wording::title_at(&lines, at);
                at += 1;
                continue;
            }
            let columns = headings.as_deref();
            if let Some(week) = wording::row_number(row, columns) {
                let title = title.or_else(|| wording::title_at(&lines, at));
                days.extend(self.read_row(row, columns, title, facts));
                let again = numbered.as_ref().filter(|above| above.week == week);
                if let Some(above) = again {
                    let row = self.unplaced(row, columns, |_| true);
                    facts
                        .loose
                        .extend(row.and_then(|row| row.beside(above, true)));
                } else if let Some(own) = self.unplaced(row, columns, |order| order == self.order)
                    && let Some(day) = self.span(&own.date)
                {
                    let row = Numbered {
                        week,
                        day: day.start,
                        words: own.words,
                    };
                    let rows = above.drain(..);
                    facts
                        .loose
                        .extend(rows.filter_map(|above| above.beside(&row, false)));
                    numbered = Some(row);
                }
                at += 1;
                continue;
            }
            let count = wording::wrapped(&lines[at..], |line| {
                wording::row_number(line, columns).is_some()
            });
            for line in &lines[at..at + count] {
                let row = self.loose_row(wording::row_below(line), columns);
                match &numbered {
                    Some(numbered) => facts
                        .loose
                        .extend(row.and_then(|row| row.beside(numbered, false))),
                    None => above.extend(row),
                }
            }
            let text: Vec<&str> = lines[at..at + count].iter().map(|l| l.trim()).collect();
            let text = match columns {
                Some(columns) if count == 1 => wording::without_its_part(row, columns).to_string(),
                _ => text.join(" "),
            };
            let sentences = wording::sentences(&text);
            for (index, sentence) in sentences.iter().enumerate() {
                self.read_sentence(sentence, facts);
                let goes_on = |sentence: &&&str| sentence.ends_with([';', '；']);
                let rest = &sentences[index..];
                let listed = rest.iter().take_while(goes_on).count() + 1;
                self.read_list_of_days_off(&rest[..listed.min(rest.len())], facts);
            }
            let next = lines.get(at + count).copied().unwrap_or_default();
            if let Some((on, row, words)) = self.dated_row(&text, next) {
                facts.off.extend(forms::is_off(&words).then_some(on));
                schedule.extend(forms::holds_class(&words).then(|| DatedClass {
                    on,
                    evidence: self.quote(&row),
                }));
            }
            let heading = at + count - 1;
            let is_date = |line: &&&str| wording::is_date_cell(line, self.order);
            // "Last class" on one line and its day on the next; or on the one before, in a list
            // of dates and events, which ends with an event.
            let list = lines[heading..].iter().enumerate();
            let list = list
                .take_while(|(at, line)| !line.trim().is_empty() && is_date(line) == (at % 2 == 1));
            let dates_first = list.count() % 2 == 1;
            let before = heading.checked_sub(1).and_then(|at| lines.get(at));
            let before = before.filter(|line| dates_first && is_date(line));
            if count == 1
                && let Some(day) = before.or(lines.get(at + 1).filter(is_date))
                && dates_in(line, self.order).is_empty()
            {
                let both = format!("{line}: {}", day.trim());
                self.read_classes(&both, &dates_in(&both, self.order), facts);
            }
            match before {
                Some(day) => self.read_list_of_days_off(&[lines[heading], day], facts),
                None => self.read_list_of_days_off(&lines[heading..], facts),
            }
            at += count;
        }
        // A schedule of class days: one of its rows stands for a class.
        for row in &schedule {
            let same_day = |other: &&DatedClass| other.on.weekday() == row.on.weekday();
            if schedule.iter().filter(same_day).count() >= SCHEDULE_ROWS {
                facts.dated_classes.push(row.clone());
            }
        }
        days
    }

    /// A row of the schedule with a date and without a week's number. (Beside a schedule with a
    /// column for its weeks, a table without one lists something else: "Week 8: Peer review".)
    fn loose_row(&self, row: &str, columns: Option<&[String]>) -> Option<Unplaced> {
        if self.heads_weeks && !columns.is_some_and(heads_schedule) {
            return None;
        }
        self.unplaced(row, columns, |order| {
            wording::is_dated_without_number(row, columns, order)
        })
    }

    /// The date and the words of a row, where it has a date and `is_one` of those looked for. What
    /// has the name of a German weekday and isn't read as a day may still be one.
    fn unplaced(
        &self,
        row: &str,
        columns: Option<&[String]>,
        is_one: impl Fn(Option<NumericOrder>) -> bool,
    ) -> Option<Unplaced> {
        let with_german_days = Some(NumericOrder::with_german_days(self.order));
        let orders = [self.order, with_german_days].into_iter();
        orders.filter(|order| is_one(*order)).find_map(|order| {
            let dates = wording::week_dates(row, columns, order).dates;
            Some(Unplaced {
                date: dates.into_iter().next()?,
                unsure: order != self.order,
                words: RowWords::of(row, columns, order),
                evidence: self.quote(row),
            })
        })
    }

    /// The day of a line that opens with a date, the line, and its other words, which may stand
    /// on the next line.
    fn dated_row(&self, line: &str, next: &str) -> Option<(NaiveDate, String, String)> {
        let dates = dates_in(line, self.order);
        let date = dates.first()?;
        if !wording::opens_with_date(line, self.order) {
            return None;
        }
        let words = &line[date.range.end..];
        let alone = !words.chars().any(char::is_alphanumeric);
        let row = match alone && dates_in(next, self.order).is_empty() {
            true => format!("{line}: {}", next.trim()),
            false => line.to_string(),
        };
        let words = row.get(date.range.end..)?.to_string();
        Some((self.day_of_class(date)?, row, words))
    }

    /// The day a class is on, or the first of its week.
    fn day_of_class(&self, date: &DateMention) -> Option<NaiveDate> {
        let span = self.span(date)?;
        (days_between(span.start, span.end) < 7).then_some(span.start)
    }

    /// The words, when a term or a full date in them is of another year than the course.
    fn another_year(&self, text: &str) -> Option<DateEvidence> {
        let days = |on: NaiveDate| days_between(self.first_class, on);
        let is_other = |on: NaiveDate| !(-BEFORE_COURSE_DAYS..=A_YEAR_DAYS).contains(&days(on));
        let full = |on: PartialDate| NaiveDate::from_ymd_opt(on.year?, on.month, on.day);
        let mut dates = dates_in(text, self.order).into_iter();
        let mut terms = scan::stated_terms(text).filter_map(stated_term_start);
        (dates.any(|date| full(date.start).is_some_and(is_other)) || terms.any(is_other))
            .then(|| self.quote(text))
    }

    /// "No class:" with its dates on the next lines, or "No class: October 13; October 27".
    fn read_list_of_days_off(&self, list: &[&str], facts: &mut Facts) {
        let Some((heading, rest)) = list.split_first() else {
            return;
        };
        let names = wording::names_days_off(heading).is_some_and(|named| named.own);
        let dates = dates_in(heading, self.order);
        let words = dates
            .first()
            .map_or(*heading, |date| &heading[..date.range.start]);
        let words = words.trim();
        if !names || words.is_empty() {
            return;
        }
        let opens = dates.is_empty() && words.ends_with([':', '：']);
        for item in rest {
            let is_item = wording::is_date_cell(&wording::without_asides(item), self.order)
                || opens && wording::opens_with_date(item, self.order);
            if !is_item {
                break;
            }
            // (One that names its own days off is read by itself.)
            if wording::names_days_off(item).is_some() {
                continue;
            }
            let both = format!("{words} {}", item.trim());
            self.read_days_off(&both, &dates_in(&both, self.order), None, None, facts);
        }
    }

    /// One row of a schedule; the day it gives.
    fn read_row(
        &self,
        row: &str,
        columns: Option<&[String]>,
        title: Option<&str>,
        facts: &mut Facts,
    ) -> Option<NaiveDate> {
        let week = wording::row_number(row, columns);
        let dates = dates_in(row, self.order);
        let found = wording::week_dates(row, columns, self.order);
        let own = found.dates.first();
        if let Some((week, date)) = week.zip(own) {
            let on_its_own = (found.own, found.own);
            let of_work = columns.is_some_and(wording::lists_work);
            let mark = self.mark(week, date, on_its_own, row);
            facts
                .marks
                .extend(mark.map(|mark| WeekMark { of_work, ..mark }));
        }
        let may_have_one = || {
            let order = Some(NumericOrder::with_german_days(self.order));
            let found = || wording::week_dates(row, columns, order);
            columns.is_some_and(wording::heads_dates) && !found().dates.is_empty()
        };
        if wording::has_unread_date(row, &dates) || dates.is_empty() && may_have_one() {
            facts.unread.push(self.quote(row));
        }
        let day = own.filter(|_| found.own).and_then(|own| self.span(own));
        let class_day = day.filter(|day| {
            let sunday = day.start.weekday() == Weekday::Sun;
            let week = own.is_some_and(|own| forms::is_a_weeks(row, own, columns, title));
            day.start == day.end && !sunday && !week
        });
        let outside = |date: &&DateMention| !found.own || own != Some(*date);
        for statement in wording::row_statements(row, columns) {
            let in_statement = |date: &&DateMention| statement.contains(&date.range.start);
            let others = dates.iter().filter(outside).filter(in_statement);
            if others.count() > 0 {
                let words = &row[statement];
                let dates = dates_in(words, self.order);
                self.read_classes(words, &dates, facts);
                self.read_dated_classes(words, &dates, facts);
            } else if let Some(day) = class_day
                && let Some(last) = forms::names_class(&row[statement])
            {
                facts.classes.push(StatedClass {
                    last,
                    on: day.start,
                    part: false,
                    clear: true,
                    of_row: true,
                    unit: false,
                    terms: None,
                    evidence: self.quote(row),
                });
            }
        }
        let before = facts.days_off.len();
        self.read_days_off(row, &dates, Some(&found), week, facts);
        if wording::calls_off_a_part(row, columns, self.order) {
            let of_row = facts.days_off[before..].iter_mut();
            of_row.for_each(|off| off.simple = false);
        }
        day.map(|day| day.start)
    }

    fn read_sentence(&self, sentence: &str, facts: &mut Facts) {
        let dates = dates_in(sentence, self.order);
        self.read_classes(sentence, &dates, facts);
        if forms::has_unread_class_day(sentence, &dates) {
            facts.unread.push(self.quote(sentence));
        }
        let weeks = wording::week_tokens(sentence, &dates);
        for date in &dates {
            if let Some(week) = wording::week_beside(sentence, date) {
                let beside = !wording::is_due(sentence, date);
                let class = beside || forms::holds_class(sentence);
                let mark = self.mark(week, date, (beside, class), sentence);
                facts.marks.extend(mark);
            } else if let ([(week, _)], 1) = (&weeks[..], dates.len()) {
                let mark = self.mark(*week, date, (false, false), sentence);
                facts.marks.extend(mark);
            }
        }
        self.read_dated_classes(sentence, &dates, facts);
        let week = match &weeks[..] {
            [(week, _)] => Some(*week),
            _ => None,
        };
        self.read_days_off(sentence, &dates, None, week, facts);
    }

    /// "Midterm test: October 28, in class".
    fn read_dated_classes(&self, text: &str, dates: &[DateMention], facts: &mut Facts) {
        let said = dates
            .iter()
            .filter_map(|date| forms::class_date(text, date));
        let classes = said.filter_map(|date| {
            Some(DatedClass {
                on: self.day_of_class(&date)?,
                evidence: self.quote(text),
            })
        });
        facts.dated_classes.extend(classes);
    }

    fn read_classes(&self, text: &str, dates: &[DateMention], facts: &mut Facts) {
        for said in forms::class_days(text, dates) {
            if let Placement::Date(on) = place_after(said.on, self.first_class) {
                facts.classes.push(StatedClass {
                    last: said.last,
                    on,
                    part: said.part,
                    clear: said.clear,
                    of_row: false,
                    unit: said.unit,
                    terms: said.terms,
                    evidence: self.quote(text),
                });
            }
        }
    }

    /// `row`: the dates of the schedule row that the text is.
    fn read_days_off(
        &self,
        text: &str,
        dates: &[DateMention],
        row: Option<&wording::WeekDates>,
        week: Option<u32>,
        facts: &mut Facts,
    ) {
        let own = row.map(|row| if row.own { &row.dates[..] } else { &[] });
        let days =
            |dates: &[DateMention]| dates.iter().filter_map(|date| self.span(date)).collect();
        let Some(said) = forms::days_off(text, dates, own) else {
            return;
        };
        let whole_week = said.named.whole_week;
        // ("The test is on November 3, after reading week" says of no day that it is off.)
        let dates = if said.named.own { &said.dates[..] } else { &[] };
        let mut spans: Vec<DateSpan> = dates
            .iter()
            .filter_map(|date| {
                let span = self.span(date)?;
                // "No class the week of October 12".
                let week = span.start == span.end && wording::is_week_of(text, date);
                Some(if week {
                    week_around(span.start, 4)
                } else {
                    span
                })
            })
            .collect();
        // "No class on Monday", of the row's week.
        let own: Vec<DateSpan> = own.map(days).unwrap_or_default();
        let monday = own.first().map(|own| rows_monday(*own));
        let one_day = |day: NaiveDate| DateSpan {
            start: day,
            end: day,
        };
        let weekdays = said.weekdays.iter().filter_map(|day| {
            let days = day.num_days_from_monday().into();
            Some(one_day(add_days(monday?, days)))
        });
        spans.extend(weekdays);
        // Without days of their own, they are the row's: its day of class, or some of its week.
        let of_row = said.named.own && spans.is_empty();
        let in_week = |day: &DateSpan| matches!(day.start.weekday(), Weekday::Mon | Weekday::Sun);
        let within = match own[..] {
            [day] if of_row && !whole_week && day.start == day.end && !in_week(&day) => {
                spans.push(day);
                None
            }
            [first, ..] if of_row => {
                let last = own.last().unwrap_or(&first);
                Some(DateSpan {
                    start: monday_of(first.start),
                    end: week_around(last.end, 6).end,
                })
            }
            _ => None,
        };
        facts.days_off.push(DaysOff {
            simple: said.simple && (said.weekdays.is_empty() || monday.is_some()),
            week: week.filter(|_| of_row && own.is_empty()),
            within,
            spans,
            whole_week,
            evidence: self.quote(text),
        });
    }

    fn span(&self, date: &DateMention) -> Option<DateSpan> {
        let Placement::Date(start) = place_after(date.start, self.first_class) else {
            return None;
        };
        let end = match date.end.map(|end| place_end(end, start)) {
            Some(Placement::Date(end)) => end,
            _ => start,
        };
        Some(DateSpan { start, end })
    }

    fn mark(
        &self,
        week: u32,
        date: &DateMention,
        (beside, class): (bool, bool),
        text: &str,
    ) -> Option<WeekMark> {
        let span = self.span(date)?;
        let monday = monday_of(span.start);
        let next = add_days(monday, 7);
        let mondays = match span.start.weekday() {
            // "Sat Sept 19 – Fri Sept 25" is the week after the Saturday.
            Weekday::Sat if span.end > add_days(span.start, 1) => vec![next],
            Weekday::Sun if span.end > span.start => vec![next],
            Weekday::Sun => vec![next, monday],
            // From Tuesday to Monday.
            Weekday::Tue | Weekday::Wed | Weekday::Thu | Weekday::Fri if span.end >= next => {
                Vec::new()
            }
            _ => vec![monday],
        };
        Some(WeekMark {
            week,
            on: span.start,
            mondays,
            beside,
            class,
            of_work: false,
            evidence: self.quote(text),
        })
    }

    fn quote(&self, text: &str) -> DateEvidence {
        let text = text.trim_start_matches(|c: char| !c.is_alphanumeric());
        let quote: String = text.trim_end().chars().take(MAX_PLACE_CHARS).collect();
        evidence(self.source, Some(self.part), &quote, false)
    }
}

/// A day, and the words it comes from.
pub(super) type Quoted<'a> = (NaiveDate, &'a [DateEvidence]);

/// The proposed calendar, as far as it must be shown.
pub(super) struct Claimed<'a> {
    pub table: &'a Table<'a>,
    pub numbering: &'a Numbering,
    /// Each half's first and last class, with their quotes.
    pub classes: Vec<[Option<Quoted<'a>>; 2]>,
    /// The breaks with their quotes: without one it is the school's, shown as its own.
    pub breaks: Vec<(DateSpan, &'a [DateEvidence])>,
    /// Its one half is only a part of a full-year course.
    pub half_missing: bool,
    pub exam_period: Option<(DateSpan, &'a [DateEvidence])>,
    pub final_exam: Option<Quoted<'a>>,
    /// Every row of a schedule: the reader's, and those PageLamp finds itself.
    pub rows: Vec<&'a ValidWeek>,
    /// The ends that they leave open (`lists::beside`).
    pub unclear: Unclear,
    pub facts: &'a Facts,
}

impl Claimed<'_> {
    /// What isn't shown, in the order it is listed.
    pub(super) fn not_shown(&self) -> Vec<NotShown> {
        let mut out = Vec::new();
        for half in 0..self.classes.len() {
            out.extend(self.first_class(half));
            out.extend(self.last_class(half));
        }
        if self.half_missing {
            out.push(NotShown::new(NotShownCode::LastClass, 1));
        }
        if let Some((date, evidence)) = self.final_exam
            && (!says(evidence, |text| forms::names_final_exam(text, Some(date)))
                || evidence
                    .iter()
                    .any(|e| self.facts.no_final_exam.contains(&e.material_id)))
        {
            let what = NotShown::new(NotShownCode::FinalExam, 0);
            out.push(what.on(date).with(evidence.to_vec()));
        }
        if let Some((exams, evidence)) = self.exam_period
            && says(evidence, |text| {
                forms::is_unclear_exam_period(text, exams.start)
            })
        {
            let what = NotShown::new(NotShownCode::FinalExam, 0);
            out.push(what.during(exams).with(evidence.to_vec()));
        }
        out.extend(self.numbers());
        out.extend(self.places());
        out
    }

    /// The rows that give their own date.
    fn dated(&self) -> impl Iterator<Item = (NaiveDate, NaiveDate, &ValidWeek)> {
        let own = self
            .rows
            .iter()
            .filter(|row| row.own_date && !row.evidence.derived);
        own.filter_map(|row| Some((row.starts_on?, row.monday?, *row)))
    }

    /// Whether the words call `date` the first class (or the last) of this half, and no other
    /// day near it: `Some(false)` when they may call another one so.
    fn states(&self, half: usize, last: bool, date: NaiveDate) -> Option<bool> {
        // "Last class before the winter break" isn't the course's.
        let outer = half == if last { self.classes.len() - 1 } else { 0 };
        let said = || self.facts.classes.iter().filter(|said| said.last == last);
        let near = |on: NaiveDate| days_between(on, date).abs() < SAME_HALF_DAYS;
        if said().any(|said| !said.part && said.on != date && near(said.on)) {
            return Some(false);
        }
        let states = |said: &StatedClass| {
            let of_the_rows = |terms| self.rows_agree(half, last, date, terms);
            said.clear
                && said.on == date
                && !(outer && said.part)
                && said.terms.is_none_or(of_the_rows)
        };
        said().any(states).then_some(true)
    }

    /// Whether words that may give the term's dates fit the dated rows of the half: the class
    /// meets on that day of the week, and a course that "runs to" a day still has rows in its
    /// week. A first row in a later week fits by its number.
    fn rows_agree(&self, half: usize, last: bool, date: NaiveDate, terms: TermWords) -> bool {
        let in_half = |(_, monday, _): &(NaiveDate, NaiveDate, &ValidWeek)| {
            self.table.half_of(*monday) == Some(half)
        };
        let rows = self.dated().filter(in_half);
        let rows: Vec<_> = rows.filter(|(_, _, row)| has_class(row)).collect();
        let outer = match last {
            true => rows.iter().max_by_key(|(on, ..)| *on),
            false => rows.iter().min_by_key(|(on, ..)| *on),
        };
        let Some((_, monday, outer)) = outer else {
            return true;
        };
        // (Rows that stand for their weeks, and weekdays that the text gives: `is_class_day`.)
        let mut days = rows.iter().filter(|(_, _, row)| !row.week_of).peekable();
        let is_class_day = days.peek().is_none()
            || !self.facts.weekdays.is_empty()
            || days.any(|(on, ..)| on.weekday() == date.weekday());
        let goes_on = |row: &&ValidWeek| {
            !row.own_date && !row.beside && row.run == outer.run && row.week > outer.week
        };
        let fits = || match last {
            true => self.rows.iter().any(goes_on),
            false => self.number(*monday) == Some(outer.week),
        };
        // "13 | Dec 2 | Final paper due" is that very day.
        let on_that_day = |(on, _, row): (NaiveDate, NaiveDate, &ValidWeek)| {
            last && on == date && row.work == Work::Only
        };
        let runs_to = || *monday == monday_of(date) || fits() || self.dated().any(on_that_day);
        is_class_day && (terms == TermWords::EveryCourse || runs_to())
    }

    /// Whether the class meets on that day of the week, as far as the text says when it does.
    fn is_class_day(&self, date: NaiveDate) -> bool {
        let weekdays = &self.facts.weekdays;
        weekdays.is_empty() || weekdays.contains(&date.weekday())
    }

    fn first_class(&self, half: usize) -> Option<NotShown> {
        let (date, evidence) = self.classes[half][0]?;
        let shown = self.states(half, false, date);
        let shown = shown.unwrap_or_else(|| self.is_first_row(half, date));
        // A class in the schedule before it: the words are about something else.
        let earlier = |on: NaiveDate| on < date && days_between(on, date) <= SAME_START_DAYS;
        let shown = shown && !self.class_rows().any(earlier);
        (!shown || !self.is_class_day(date)).then(|| {
            let what = NotShown::new(NotShownCode::FirstClass, half);
            what.on(date).with(evidence.to_vec())
        })
    }

    /// The days of class that the schedules' rows give.
    fn class_rows(&self) -> impl Iterator<Item = NaiveDate> {
        let rows = self.dated();
        rows.filter(|(_, _, row)| !row.week_of && has_class(row))
            .map(|(on, ..)| on)
    }

    /// Whether every schedule of class days starts on `date`.
    fn is_first_row(&self, half: usize, date: NaiveDate) -> bool {
        let first_week = self.numbering.first[half];
        let opens = |(on, monday, row): &(NaiveDate, NaiveDate, &ValidWeek)| {
            let goes_on =
                half > 0 && row.week == first_week && self.table.half_of(*monday) == Some(half);
            (row.week <= 1 || goes_on) && days_between(*on, date).abs() <= SAME_START_DAYS
        };
        // A row before it that names only work may be a class too.
        let weekdays = &self.facts.weekdays;
        let perhaps = self.facts.perhaps_weekdays();
        let may_be_earlier = self
            .dated()
            .filter(opens)
            .any(|(on, _, row)| on < date && is_on_day_of_class(row, &self.rows, &perhaps, date));
        if may_be_earlier || self.unclear.first.get(half) == Some(&true) {
            return false;
        }
        let mut firsts: HashMap<&str, (NaiveDate, bool)> = HashMap::new();
        let is_first = |(_, _, row): &(NaiveDate, NaiveDate, &ValidWeek)| {
            !row.week_of && (has_class(row) || opens_schedule(row, &self.rows))
        };
        for (on, _, row) in self.dated().filter(opens).filter(is_first) {
            // (The surest of a day's rows comes first.)
            let is_sure = !may_be_beside(row, on, &self.rows, weekdays);
            let first = firsts.entry(&row.evidence.material_id);
            let first = first.or_insert((on, !is_sure));
            *first = (on, !is_sure).min(*first);
        }
        !firsts.is_empty() && firsts.values().all(|first| *first == (date, false))
    }

    fn last_class(&self, half: usize) -> Option<NotShown> {
        let what = NotShown::new(NotShownCode::LastClass, half);
        let Some((date, evidence)) = self.classes[half][1] else {
            return Some(what);
        };
        let ends_course = half + 1 == self.classes.len();
        let shown = self.states(half, true, date).unwrap_or_else(|| {
            let exams = self.exam_period;
            let exams = exams.filter(|_| ends_course && !self.unclear.last);
            let last = |exams| last_before_exams(&self.rows, self.facts, exams);
            exams.is_some_and(|exams| last(exams) == Some(date))
        });
        (!shown || !self.is_class_day(date)).then(|| what.on(date).with(evidence.to_vec()))
    }

    /// The Mondays whose number the materials give as the calendar counts it.
    fn shown_weeks(&self) -> Vec<NaiveDate> {
        let rows = self.dated().map(|(_, monday, row)| (monday, row.week));
        let marks = self.facts.marks.iter();
        let marks = marks.filter_map(|mark| Some((mark.proves()?, mark.week)));
        rows.chain(marks)
            .filter(|(monday, week)| self.number(*monday) == Some(*week))
            .map(|(monday, _)| monday)
            .collect()
    }

    fn number(&self, monday: NaiveDate) -> Option<u32> {
        self.table.number(self.numbering, monday)
    }

    /// Whether a number is shown near the start of a half, and near its end.
    fn shown_ends(&self, half: usize, shown: &[NaiveDate]) -> (bool, bool) {
        let weeks: Vec<NaiveDate> = self.table.mondays(half).collect();
        let near = |weeks: &[NaiveDate]| weeks.iter().any(|week| shown.contains(week));
        let end = match self.classes[half][1] {
            Some(_) => weeks.len(),
            // Not known: the last week the materials number.
            None => weeks
                .iter()
                .rposition(|week| shown.contains(week))
                .map_or(0, |at| at + 1),
        };
        (
            near(&weeks[..weeks.len().min(START_WEEKS)]),
            near(&weeks[end.saturating_sub(END_WEEKS)..end]),
        )
    }

    fn numbers(&self) -> Vec<NotShown> {
        let shown = self.shown_weeks();
        let is_shown = |monday: NaiveDate| shown.contains(&monday);
        // The week beside a break may be the one that only the school takes off: then nothing
        // shows which of the two has a number.
        let is_break = |monday: NaiveDate| {
            let mut named = self.breaks.iter().filter(|(_, words)| !words.is_empty());
            named.any(|(span, _)| makes_break_week(span, monday))
        };
        let mut out = Vec::new();
        for half in 0..self.classes.len() {
            let weeks: Vec<NaiveDate> = self.table.mondays(half).collect();
            let (starts, ends) = self.shown_ends(half, &shown);
            let (mut taken, mut schools) = (false, false);
            let unsettled = self.unsettled_school_weeks(&weeks, &shown);
            for (span, evidence) in &self.breaks {
                let own: Vec<usize> = (0..weeks.len())
                    .filter(|at| makes_break_week(span, weeks[*at]))
                    .collect();
                let (Some(from), Some(to)) = (own.first(), own.last()) else {
                    continue;
                };
                // Nothing in the materials is about the school's week: that the numbers start and
                // end right shows how they go past it, but not which of two they go past.
                if evidence.is_empty() {
                    schools = true;
                    if unsettled.contains(span) {
                        let what = NotShown::new(NotShownCode::WeekAfterBreak, half).during(*span);
                        out.push(what.week(weeks.get(to + 1).and_then(|week| self.number(*week))));
                    }
                    continue;
                }
                taken = true;
                let before = weeks[..*from].iter().rfind(|week| !is_break(**week));
                let after = weeks[*to + 1..].iter().find(|week| !is_break(**week));
                let beside = [before, after]
                    .into_iter()
                    .flatten()
                    .all(|week| is_shown(*week));
                // A number of the break's own week counts for both sides.
                let long = days_between(span.start, span.end) >= LONG_BREAK_DAYS;
                let inside = !long && own.iter().any(|at| is_shown(weeks[*at]));
                let in_words = evidence.iter().any(|evidence| !evidence.derived);
                if !in_words && !(beside && !self.is_numbered(span)) && !self.is_row_off(span) {
                    let what = NotShown::new(NotShownCode::BreakNotStated, half).during(*span);
                    out.push(what.with(evidence.to_vec()));
                }
                if !beside && !inside {
                    let what = NotShown::new(NotShownCode::WeekAfterBreak, half).during(*span);
                    let week = after.and_then(|week| self.number(*week));
                    out.push(what.week(week).with(evidence.to_vec()));
                }
            }
            if half == 1 && !starts || half == 0 && self.classes.len() > 1 && !ends {
                let what = NotShown::new(NotShownCode::SecondHalfNumber, 1);
                let date = self.classes[1][0].map(|(date, _)| date);
                out.push(NotShown { date, ..what }.week(Some(self.numbering.first[1])));
            } else if (!taken || schools) && !(starts && ends) {
                out.push(NotShown::new(NotShownCode::WeekNumbers, half));
            }
        }
        out.dedup();
        out
    }

    /// The weeks of a half that only the school takes off, where the numbers around them don't say
    /// that it is this one that is left out, or isn't: another such week, or the week of a day off
    /// that the outline names, counts differently, and no number is shown between the two.
    fn unsettled_school_weeks(&self, half: &[NaiveDate], shown: &[NaiveDate]) -> Vec<DateSpan> {
        let is_off = |week: NaiveDate| {
            let mut breaks = self.breaks.iter();
            breaks.any(|(span, _)| makes_break_week(span, week))
        };
        let schools = self.breaks.iter().filter(|(span, words)| {
            words.is_empty() && half.iter().any(|week| makes_break_week(span, *week))
        });
        let schools = schools.map(|(span, _)| (*span, self.is_numbered(span)));
        // A week of the outline's own days off counts, unless it is what the outline leaves out.
        // (One in a week off is in the same place.)
        let own = half.iter().copied();
        let own = own.filter(|week| !shown.contains(week) && !is_off(*week));
        let own = own.filter_map(|week| Some((self.days_off_in(week)?, true)));
        // In the order of their dates, each with whether its week counts.
        let mut places: Vec<(DateSpan, bool)> = schools.chain(own).collect();
        places.sort_by_key(|(span, _)| span.start);
        let is_open = |pair: &&[(DateSpan, bool)]| {
            let ((first, counts), (second, other)) = (pair[0], pair[1]);
            let between = |week: &NaiveDate| first.end < *week && *week < monday_of(second.start);
            counts != other && !shown.iter().any(between)
        };
        let open = places.windows(2).filter(is_open).flatten();
        open.map(|(span, _)| *span).collect()
    }

    /// The outline's own days off in a week that isn't off as a whole, when no class may be left
    /// in it. One date may stand for its week ("Nov 2: Recess"), unless its words name the day.
    fn days_off_in(&self, week: NaiveDate) -> Option<DateSpan> {
        let stated = self.breaks.iter().filter(|(_, words)| !words.is_empty());
        let stated = stated.map(|(span, words)| {
            let is_day = span.start < span.end || says(words, forms::names_its_day);
            (*span, is_day)
        });
        let rows = self.facts.off.iter();
        let rows = rows.map(|on| {
            (
                DateSpan {
                    start: *on,
                    end: *on,
                },
                false,
            )
        });
        let in_week = |(span, is_day): (DateSpan, bool)| {
            let start = span.start.max(week);
            let end = span.end.min(add_days(week, 6));
            (start <= end).then_some((DateSpan { start, end }, is_day))
        };
        let off: Vec<(DateSpan, bool)> = stated.chain(rows).filter_map(in_week).collect();
        let is_off = |day: Weekday| {
            let on = add_days(week, i64::from(day.num_days_from_monday()));
            off.iter().any(|(span, _)| span.contains(on))
        };
        let mut weekdays = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
        ]
        .into_iter();
        let takes_all = match self.facts.weekdays.is_empty() {
            true => weekdays.any(is_off),
            false => self.facts.weekdays.iter().copied().all(is_off),
        };
        let start = off.iter().map(|(span, _)| span.start).min()?;
        let end = off.iter().map(|(span, _)| span.end).max()?;
        (takes_all || off.iter().any(|(_, is_day)| !is_day)).then_some(DateSpan { start, end })
    }

    fn is_numbered(&self, span: &DateSpan) -> bool {
        let breaks = self.table.breaks.iter().zip(&self.numbering.numbered);
        let mut own = breaks.filter(|(own, _)| own.span == *span);
        own.any(|(_, numbered)| *numbered)
    }

    /// Whether a row of the schedule gives the break its week.
    fn is_row_off(&self, span: &DateSpan) -> bool {
        self.dated().any(|(_, monday, row)| {
            row.week_off == Some(true) && row.week_of && makes_break_week(span, monday)
        })
    }

    /// Places in the text that the calendar doesn't explain.
    fn places(&self) -> Vec<NotShown> {
        let mut out = Vec::new();
        let mut list = |code, places: Vec<(Option<NaiveDate>, Option<u32>, &DateEvidence)>| {
            let mut quotes: Vec<&DateEvidence> = Vec::new();
            for (date, week, evidence) in places {
                if quotes.len() < MAX_PLACES && !quotes.contains(&evidence) {
                    quotes.push(evidence);
                    let what = NotShown::new(code, 0).week(week);
                    out.push(NotShown { date, ..what }.with(vec![evidence.clone()]));
                }
            }
        };
        let off = self
            .facts
            .days_off
            .iter()
            .filter(|place| !self.explains(place));
        let off = off.map(|place| &place.evidence);
        // A row that the reader calls a break, whatever its words are.
        let rows = self.rows.iter().filter(|row| !self.has_break_of(row));
        let off = off.chain(rows.map(|row| &row.evidence));
        list(
            NotShownCode::DaysOff,
            off.map(|evidence| (None, None, evidence)).collect(),
        );
        // The app shows a Sunday in the week before it: the number of a course that meets on
        // Sundays isn't the one the schedule gives its day.
        let classes: Vec<NaiveDate> = self
            .classes
            .iter()
            .flatten()
            .flatten()
            .map(|c| c.0)
            .collect();
        let week = |on: NaiveDate, monday| match classes.contains(&on) {
            true => monday_of(on),
            false => monday,
        };
        let rows = self.dated().map(|(on, monday, row)| {
            let mut mondays = vec![week(on, monday)];
            // ("Sunday, December 6 (week 13)": a deadline at the end of that week.)
            mondays.extend(row.beside.then(|| monday_of(on)));
            (on, mondays, row.week, &row.evidence)
        });
        let marks = self.facts.marks.iter();
        let marks = marks.map(|mark| (mark.on, mark.mondays.clone(), mark.week, &mark.evidence));
        let misfits = rows.chain(marks).filter(|(_, mondays, week, _)| {
            !mondays
                .iter()
                .any(|monday| self.number(*monday) == Some(*week))
        });
        let misfits = misfits.map(|(on, _, week, evidence)| (Some(on), Some(week), evidence));
        let late = self.rows_after_the_end();
        let late = late.map(|row| (None, Some(row.week), &row.evidence));
        list(NotShownCode::WeekDoesNotFit, misfits.chain(late).collect());
        let classes = self.facts.classes.iter();
        let classes = classes.filter(|said| said.clear && self.is_of_another_half(said));
        list(
            NotShownCode::DatesDontFit,
            classes
                .map(|said| (Some(said.on), None, &said.evidence))
                .collect(),
        );
        list(
            NotShownCode::AnotherYear,
            self.facts
                .other_years
                .iter()
                .map(|evidence| (None, None, evidence))
                .collect(),
        );
        list(
            NotShownCode::UnreadDate,
            self.facts
                .unread
                .iter()
                .map(|evidence| (None, None, evidence))
                .collect(),
        );
        out
    }

    /// Rows of classes without a date whose number comes after the last class: "Week 14" of a
    /// course that ends in week 13.
    fn rows_after_the_end(&self) -> impl Iterator<Item = &ValidWeek> {
        let restarts = self.rows.iter().any(|row| row.run > 0);
        let last = move |run: u32| {
            let half = match restarts {
                true => usize::try_from(run).ok()?,
                false => self.classes.len() - 1,
            };
            let (date, _) = self.classes.get(half).copied()?[1]?;
            self.number(monday_of(date))
        };
        let undated = self.rows.iter().copied().filter(|row| {
            row.starts_on.is_none()
                && row.kind == WeekKind::Teaching
                && row.week_off != Some(true)
                && !row.beside
        });
        undated.filter(move |row| last(row.run).is_some_and(|last| row.week > last))
    }

    /// Whether a day called the first or the last class belongs to a half that the calendar
    /// doesn't have. (One near its own first or last class: `states`. Classes also start again
    /// after a break, but not after the last one.)
    fn is_of_another_half(&self, said: &StatedClass) -> bool {
        let days = || {
            self.classes
                .iter()
                .flatten()
                .flatten()
                .map(|(date, _)| *date)
        };
        let kind = usize::from(said.last);
        let mut same = self.classes.iter().filter_map(|half| half[kind]);
        let near = |date: NaiveDate| days_between(date, said.on).abs() < SAME_HALF_DAYS;
        let after = days().min().map_or(0, |first| days_between(first, said.on));
        let after_a_break = said.part && days().max().is_some_and(|last| said.on < last);
        !after_a_break
            && (1..=A_YEAR_DAYS).contains(&after.abs())
            && !days().any(|date| date == said.on)
            && !same.any(|(date, _)| near(date))
    }

    /// Whether the calendar has the break that a row is one for, in its week or on its day.
    fn has_break_of(&self, row: &ValidWeek) -> bool {
        let Some((on, monday)) = row.starts_on.zip(row.monday) else {
            return true;
        };
        let covered = |day: NaiveDate| self.breaks.iter().any(|(span, _)| span.contains(day));
        row.kind != WeekKind::Break
            || covered(on)
            || row.week_of && (0..5).any(|day| covered(add_days(monday, day)))
            || self.knows(&DateSpan { start: on, end: on }, &covered)
    }

    /// Whether the calendar has the days off that a place names.
    fn explains(&self, place: &DaysOff) -> bool {
        let covered = |day: NaiveDate| self.breaks.iter().any(|(span, _)| span.contains(day));
        let is_break = |monday: NaiveDate| {
            let mut breaks = self.breaks.iter();
            breaks.any(|(span, _)| makes_break_week(span, monday))
        };
        if !place.simple {
            return false;
        }
        if let Some(within) = place.within {
            let mut days = (0..=days_between(within.start, within.end).clamp(0, 400))
                .map(|day| add_days(within.start, day));
            return match place.whole_week {
                true => days.any(|day| day.weekday() == Weekday::Mon && is_break(day)),
                false => days.any(covered),
            };
        }
        if let Some(week) = place.week {
            let halves = 0..self.classes.len();
            let mut weeks = halves.flat_map(|half| self.table.mondays(half));
            return weeks.any(|monday| {
                let has_day = (0..5).any(|day| covered(add_days(monday, day)));
                self.number(monday) == Some(week)
                    && if place.whole_week {
                        is_break(monday)
                    } else {
                        has_day
                    }
            });
        }
        if !place.spans.is_empty() {
            return place.spans.iter().all(|span| self.knows(span, &covered));
        }
        if place.whole_week {
            let halves = 0..self.classes.len();
            return halves
                .into_iter()
                .any(|half| self.table.mondays(half).any(is_break));
        }
        // Nothing says when: a week off that the calendar doesn't have would show in the numbers
        // to the end. (Where other numbers are missing, that is what is listed.)
        if !self.numbers().is_empty() {
            return true;
        }
        let shown = self.shown_weeks();
        (0..self.classes.len()).all(|half| self.shown_ends(half, &shown).1)
    }

    /// Whether days that a place with days off gives are the calendar's: off, or just outside
    /// the classes.
    fn knows(&self, span: &DateSpan, covered: &dyn Fn(NaiveDate) -> bool) -> bool {
        let first = self
            .classes
            .iter()
            .find_map(|half| half[0])
            .map(|(date, _)| date);
        let last = self
            .classes
            .last()
            .and_then(|half| half[1])
            .map(|(date, _)| date);
        // A day further away is one that was read wrongly.
        let exams_end = self.exam_period.map(|(exams, _)| exams.end);
        let end = last.map(|last| exams_end.map_or(last, |end| end.max(last)));
        let near = |from, to| days_between(from, to) <= NEAR_COURSE_DAYS;
        let mut days = (0..=days_between(span.start, span.end).clamp(0, 400))
            .map(|day| add_days(span.start, day))
            .filter(|day| !matches!(day.weekday(), Weekday::Sat | Weekday::Sun));
        days.all(|day| {
            covered(day)
                || first.is_some_and(|first| near(day, first) && day < first)
                || last.is_some_and(|last| day > last) && end.is_some_and(|end| near(end, day))
                || self.between_halves(day)
        })
    }

    fn between_halves(&self, day: NaiveDate) -> bool {
        self.classes.windows(2).any(|halves| {
            let (last, next) = (halves[0][1], halves[1][0]);
            last.is_some_and(|(last, _)| day > last) && next.is_some_and(|(next, _)| day < next)
        })
    }
}

/// The week a day is in, from its Monday on.
fn week_around(day: NaiveDate, days: i64) -> DateSpan {
    let start = monday_of(day);
    DateSpan {
        start,
        end: add_days(start, days),
    }
}

/// Whether a row's date is a class, and no day off: one that only names a day ("Martin Luther
/// King Jr. Day") may be any holiday.
pub(super) fn has_class(row: &ValidWeek) -> bool {
    static A_DAY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?-u:\b)day[\s.!)|*_]*$").expect("valid proof regex"));
    let quote = &row.evidence.words();
    let named = || wording::names_days_off(quote).is_some_and(|named| named.own);
    row.kind == WeekKind::Teaching
        && !row.called_off.unwrap_or_else(named)
        && !A_DAY.is_match(quote)
        && row.work != Work::Only
        && !row.beside
}

/// Whether the class meets on the weekday of `on`, by the text or by the schedule's rows around
/// `near`: one that is surely a class, or several that may be one.
fn meets_on(on: NaiveDate, rows: &[&ValidWeek], weekdays: &[Weekday], near: NaiveDate) -> bool {
    let is_near = |day: NaiveDate| days_between(day, near).abs() < SAME_HALF_DAYS;
    let same = || {
        let days = rows.iter().filter(|row| {
            let day = row.starts_on.filter(|_| row.own_date && !row.week_of);
            day.is_some_and(|day| day.weekday() == on.weekday() && is_near(day)) && has_class(row)
        });
        days.map(|row| (row.starts_on, row.work))
    };
    weekdays.contains(&on.weekday())
        || same().any(|(_, work)| work == Work::No)
        || same().collect::<HashSet<_>>().len() >= SCHEDULE_ROWS
}

/// Whether a row on `on` may be something beside the classes, on a day without one: "Week 13 (Dec
/// 4): Case study 2 due", or a row on a day of the week that no other row is on, which is a
/// numbered thing or says that something is due ("Week 13 (Dec 4): Quiz 1", "Wrap-up; Essay 3 due"
/// in a course on Wednesdays).
fn may_be_beside(
    row: &ValidWeek,
    on: NaiveDate,
    rows: &[&ValidWeek],
    weekdays: &[Weekday],
) -> bool {
    static A_CLASS: LazyLock<Regex> = LazyLock::new(|| {
        let names = r"(?i)(?-u:\b)(?:class(?:es)?|lectures?|seminar|session|meeting|cours|s[ée]ance|sitzung|vorlesung)(?-u:\b)|[课課]";
        Regex::new(names).expect("valid proof regex")
    });
    if row.work == Work::Perhaps {
        return !meets_on(on, rows, weekdays, on);
    }
    // ("Lecture 26: Harbours" is numbered too.)
    let words = row.evidence.words();
    if A_CLASS.is_match(&words) || !lists::names_item(row) && !forms::says_due(&words) {
        return false;
    }
    let is_near = |day: NaiveDate| days_between(day, on).abs() < SAME_HALF_DAYS;
    let others = rows
        .iter()
        .filter(|other| other.own_date && !other.week_of && has_class(other));
    let others = others.filter_map(|other| other.starts_on);
    let others: HashSet<NaiveDate> = others.filter(|day| *day != on && is_near(*day)).collect();
    !others.iter().any(|day| day.weekday() == on.weekday()) && !weekdays.contains(&on.weekday())
}

/// Whether a row that names only work may be a class all the same: it is on a day of the week on
/// which the class meets.
fn is_on_day_of_class(
    row: &ValidWeek,
    rows: &[&ValidWeek],
    weekdays: &[Weekday],
    near: NaiveDate,
) -> bool {
    let on = row.starts_on.filter(|_| row.own_date && !row.beside);
    let on = on.filter(|_| row.work == Work::Only);
    on.is_some_and(|on| meets_on(on, rows, weekdays, near))
}

/// Whether a row that names only work opens a schedule whose other rows are in the same form and
/// on its day of the week: "Week 1 (Sep 8): Homework 1 posted", "Week 2 (Sep 15): Maps". With
/// another row in the first weeks it isn't clear which one does.
fn opens_schedule(row: &ValidWeek, rows: &[&ValidWeek]) -> bool {
    let form = |row: &ValidWeek| {
        let words = row.evidence.words();
        let start = words.find(char::is_alphanumeric).unwrap_or(0);
        let letter = words[start..].starts_with(char::is_alphabetic);
        (letter, words[..start].trim().to_string())
    };
    let table = |row: &ValidWeek| (row.run, row.evidence.material_id.clone());
    let own = |other: &&&ValidWeek| table(other) == table(row) && other.own_date && !other.beside;
    let mut others = rows.iter().filter(own);
    let weekday = |row: &ValidWeek| row.starts_on.map(|on| on.weekday());
    row.work == Work::Only
        && !row.beside
        && others
            .clone()
            .all(|other| other.week > 1 || other.starts_on == row.starts_on)
        && others.any(|other| {
            has_class(other) && weekday(other) == weekday(row) && form(other) == form(row)
        })
}

/// Whether two rows of the schedule stand in the same week of one table. Of one with a line for
/// each cell only where its classes are on one day of the week and the text names none: then a
/// second day may be missing in the other weeks.
fn are_together(a: &ValidWeek, b: &ValidWeek, rows: &[&ValidWeek], weekdays: &[Weekday]) -> bool {
    let is_cells = |row: &ValidWeek| row.place.as_ref().is_some_and(RowPlace::is_cells);
    let has_lines = |row: &ValidWeek| row.place.as_ref().is_some_and(RowPlace::has_cell_a_line);
    let one_day = || {
        let classes = rows.iter().filter(|row| row.own_date && has_class(row));
        let days: HashSet<Weekday> = classes
            .filter_map(|row| Some(row.starts_on?.weekday()))
            .collect();
        days.len() == 1 && weekdays.is_empty()
    };
    a.monday == b.monday
        && a.evidence.material_id == b.evidence.material_id
        && is_cells(a)
        && is_cells(b)
        && (!has_lines(a) || one_day())
}

/// Whether words that a date comes from are so.
fn says(evidence: &[DateEvidence], is_so: impl Fn(&str) -> bool) -> bool {
    evidence.iter().any(|evidence| is_so(&evidence.words()))
}

/// The last day of a schedule of class days that runs to the final exams.
pub(super) fn last_before_exams(
    rows: &[&ValidWeek],
    facts: &Facts,
    (exams, words): (DateSpan, &[DateEvidence]),
) -> Option<NaiveDate> {
    let weekdays = &facts.weekdays;
    let perhaps = facts.perhaps_weekdays();
    let is_exam = |row: &ValidWeek| forms::holds_final_exam(&row.evidence.words(), row.starts_on);
    let days = rows
        .iter()
        .filter(|row| row.own_date && has_class(row) && !is_exam(row));
    let days = days.filter_map(|row| Some((row.starts_on?, row.week_of, *row)));
    let (last, stands_for_week, row) = days.max_by_key(|(day, week_of, _)| (*day, *week_of))?;
    let gap = days_between(last, exams.start);
    // Of rows without a week's number the student is asked, with their days (`loose`): also when the
    // last one may be a lab.
    let loose = Loose::of(rows, facts);
    // A later row that names only work may be a class too.
    let may_go_on = rows.iter().any(|work| {
        let on = work
            .starts_on
            .filter(|on| work.own_date && work.work == Work::Only && !loose.has(*on));
        on.is_some_and(|on| last < on && on < exams.start)
            && !work.beside
            && (is_on_day_of_class(work, rows, &perhaps, last)
                || are_together(work, row, rows, weekdays))
    });
    let may_be_else =
        !loose.is_doubtful(last) && (stands_for_week || may_be_beside(row, last, rows, weekdays));
    // "Lectures: Wednesdays and Fridays", and a schedule that gives only the Wednesdays.
    let has_another_day = perhaps.iter().any(|day| {
        let on = add_days(monday_of(last), day.num_days_from_monday().into());
        let classes = rows.iter().filter(|row| row.own_date && has_class(row));
        let written = classes.filter_map(|row| row.starts_on.filter(|on| on.weekday() == *day));
        last < on && on < exams.start && written.collect::<HashSet<_>>().len() < SCHEDULE_ROWS
    });
    (says(words, forms::names_final_exams)
        && !may_go_on
        && !has_another_day
        && !may_be_else
        && !row.two_days
        && (1..=TO_EXAMS_DAYS).contains(&gap))
    .then_some(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::extraction::{ClaimKind, ExtractedClaim};
    use crate::calendar::reading::tests::{FALL, claim, day, inputs, open, read, scanned};
    use NotShownCode::*;

    const DATES: &str = "DEM101 Demos, Fall 2026\n\
        The first class is on September 8. The last class is on December 8.\n\
        Reading week: October 26-30.\n";
    const BREAK_ROW: &str = "– | Oct 27 | Reading week";

    /// Rows of the Tuesdays from September 8 to December 8, the reading week without a number.
    fn rows() -> Vec<String> {
        let mut rows = Vec::new();
        for week in 0..14 {
            let on = add_days(day("2026-09-08"), 7 * week).format("%b %-d");
            match week {
                0..7 => rows.push(format!("Week {} ({on}): topic", week + 1)),
                7 => rows.push(BREAK_ROW.into()),
                _ => rows.push(format!("Week {week} ({on}): topic")),
            }
        }
        rows
    }

    /// The rows of these weeks (the break row is the one in the middle).
    fn weeks(shown: &[usize]) -> String {
        let rows = rows();
        let row = |at: &usize| format!("{}\n", rows[*at - 1]);
        shown.iter().map(row).collect()
    }

    fn left(text: &str) -> Vec<NotShownCode> {
        open(&scanned(text))
    }

    #[test]
    fn dated_rows_on_both_sides_show_the_numbers() {
        let all: Vec<usize> = (1..=14).collect();
        // Row 8 is the reading week; week 8 is row 9.
        for (shown, expected) in [
            (&all[..], vec![]),
            (&[7, 9], vec![]),
            (&[7], vec![WeekAfterBreak]),
            (&[9], vec![WeekAfterBreak]),
            // Not right beside the break: something else may lie between.
            (&[1, 6, 10, 14], vec![WeekAfterBreak]),
        ] {
            let text = format!("{DATES}\n{}", weeks(shown));
            assert_eq!(left(&text), expected, "{shown:?}");
        }
        // "Week 7" somewhere else in a sentence isn't the number of its date, and a number that
        // doesn't fit shows nothing.
        let visit = "In Week 7 we visit the museum on October 20.";
        let text = format!("{DATES}{visit}\n\n{}", weeks(&[9]));
        assert_eq!(left(&text), [WeekAfterBreak]);
        let jump = format!("{DATES}\n{}Week 12 (Nov 3): topic\n", weeks(&[7]));
        assert_eq!(left(&jump), [WeekAfterBreak, WeekDoesNotFit]);
        // The number of a deadline shows nothing.
        let due = format!("{DATES}The essay is due in Week 8 (November 3).\n\n");
        assert_eq!(left(&format!("{due}{}", weeks(&[7]))), [WeekAfterBreak]);
        // The break's own number is worth both sides, but not those of a month.
        let numbered = DATES.replace("Reading week:", "Reading week (Week 8):");
        assert_eq!(left(&numbered), []);
        let winter = |days: &str, week: &str| {
            let dates = "The first class is on October 13. The last class is on February 9.";
            let rows: String = (1..=10)
                .map(|week| {
                    let on = add_days(day("2026-10-06"), 7 * week).format("%b %-d");
                    format!("Week {week} ({on}): topic\n")
                })
                .collect();
            let own = format!("{week} ({days}): Winter break\n");
            let break_row = if week.is_empty() { "" } else { &own };
            left(&format!(
                "DEM101 Demos, Fall 2026\n{dates}\nWinter break: {days}.\n\n{rows}{break_row}"
            ))
        };
        assert_eq!(winter("December 21 - January 1", "Week 11"), []);
        assert_eq!(
            winter("December 21 - January 15", "Week 11"),
            [WeekAfterBreak]
        );
        // Two breaks, each with its own weeks around it.
        let two = format!("{DATES}No classes November 16-20.\n\n{}", weeks(&[7, 9]));
        let proposal = scanned(&two);
        let what: Vec<_> = proposal
            .not_shown
            .iter()
            .map(|w| (w.code, w.date, w.week))
            .collect();
        assert_eq!(what, [(WeekAfterBreak, Some(day("2026-11-16")), Some(10))]);
    }

    #[test]
    fn without_a_break_the_start_and_the_end_show_the_numbers() {
        let dates = DATES.replace("Reading week: October 26-30.\n", "");
        let table = |shown: &[usize]| {
            let rows = (1..=14).filter(|week| shown.contains(week)).map(|week| {
                let on = add_days(day("2026-09-01"), 7 * week as i64).format("%b %-d");
                format!("Week {week} ({on}): topic\n")
            });
            format!("{dates}\n{}", rows.collect::<String>())
        };
        for (shown, expected) in [
            (&[1, 14][..], vec![]),
            (&[2, 12], vec![]),
            (&[3, 14], vec![WeekNumbers]),
            (&[1, 11], vec![WeekNumbers]),
        ] {
            assert_eq!(left(&table(shown)), expected, "{shown:?}");
        }
        assert_eq!(left(&dates), [WeekNumbers]);
    }

    #[test]
    fn the_second_halfs_number_is_shown_on_both_sides() {
        let year = |fall: &str, winter: &str| {
            format!(
                "DEM102 Demos, Fall 2026 and Winter 2027\n\
                 The first class is on September 8. The last fall class is on December 8.\n\
                 Winter classes begin on January 12. The last class is on April 6.\n\
                 Week 1 (September 8): topic\n{fall}{winter}Week 27 (April 6): topic\n"
            )
        };
        let (fall, winter) = (
            "Week 14 (December 8): topic\n",
            "Week 15 (January 12): topic\n",
        );
        assert_eq!(left(&year(fall, winter)), []);
        assert_eq!(left(&year("", winter)), [SecondHalfNumber]);
        assert_eq!(left(&year(fall, "")), [SecondHalfNumber]);
        let proposal = scanned(&year(fall, ""));
        let what = &proposal.not_shown[0];
        assert_eq!(
            (what.segment, what.date, what.week),
            (1, Some(day("2027-01-12")), Some(15))
        );
        // A reader that took only one half of the year.
        let dated = year(fall, winter).replace("September 8.", "September 8, 2026.");
        let dated = dated.replace("January 12.", "January 12, 2027.");
        let (first, last) = (ClaimKind::FirstClass, ClaimKind::LastClass);
        for (missing, start, start_words, end, end_words) in [
            (
                "2027-01-12",
                "2026-09-08",
                "The first class is on September 8, 2026.",
                "2026-12-08",
                "The last fall class is on December 8.",
            ),
            (
                "2026-09-08",
                "2027-01-12",
                "Winter classes begin on January 12, 2027.",
                "2027-04-06",
                "The last class is on April 6.",
            ),
        ] {
            let claims = vec![
                claim(first, start, None, start_words),
                claim(last, end, None, end_words),
            ];
            let proposal = read(&dated, claims, Vec::new());
            let said = proposal.not_shown.iter().filter(|w| w.code == DatesDontFit);
            let said: Vec<_> = said.filter_map(|w| w.date).collect();
            assert!(said.contains(&day(missing)), "{start}: {said:?}");
        }
        // Days off between the halves are outside the classes.
        let holidays = "The lecture of December 22 will not be held.\n\nWeek 1 (";
        let holidays = year(fall, winter).replacen("Week 1 (", holidays, 1);
        assert_eq!(left(&holidays), []);
    }

    #[test]
    fn the_first_class_is_stated_or_the_first_rows_own_day() {
        let table = weeks(&(1..=14).collect::<Vec<_>>());
        let stated = "The first class is on September 8. ";
        let text = |from: &str, to: &str| {
            let dates = DATES.replace(stated, "");
            format!("{dates}\n{}", table.replacen(from, to, 1))
        };
        assert_eq!(left(&text("", "")), [], "the row's own date");
        assert!(!left(&text("Week 1 (Sep 8)", "Week 0 (Sep 8)")).contains(&FirstClass));
        for first in [
            "Week 1 (week of Sep 8): topic",
            "Week 1 (Sep 8): no class, Labour Day",
            "Week 1: film on Sep 8",
        ] {
            let codes = left(&text("Week 1 (Sep 8): topic", first));
            assert!(codes.contains(&FirstClass), "{first}: {codes:?}");
        }
        // The schedule's first rows are missing.
        let later = format!("{}\n{}", DATES.replace(stated, ""), weeks(&[7, 9, 14]));
        assert!(inputs(&[("outline", &later)], FALL).scan(None).is_none());
        // Words that call another day so.
        let two = format!("{DATES}Our first class is on September 10.\n\n{table}");
        assert!(left(&two).contains(&FirstClass));
        // After a break they start again; after the last class, a half is missing here.
        let resumes = |on: &str| left(&format!("{DATES}Classes resume on {on}.\n\n{table}"));
        assert_eq!(resumes("November 3"), []);
        assert_eq!(resumes("December 2"), []);
        assert_eq!(resumes("January 12"), [DatesDontFit]);
        // A reader that takes a week without a class for the first one.
        let line = "Week 1 (Sep 8): no class";
        let closed = text("Week 1 (Sep 8): topic", line);
        let dates = [
            (ClaimKind::FirstClass, "2026-09-08", None, "Week 1 (Sep 8)"),
            (
                ClaimKind::LastClass,
                "2026-12-08",
                None,
                "The last class is on December 8.",
            ),
        ];
        let claims = dates.map(|(kind, on, end, quote)| claim(kind, on, end, quote));
        let codes = open(&read(&closed, claims.to_vec(), Vec::new()));
        assert!(codes.contains(&FirstClass), "{codes:?}");
    }

    #[test]
    fn the_last_class_is_stated_or_the_schedule_runs_to_the_exams() {
        let table = weeks(&(1..=14).collect::<Vec<_>>());
        let dates = DATES.replace(" The last class is on December 8.", "");
        let exams = |days: &str| format!("{dates}Final exam period: {days}.\n\n{table}");
        assert_eq!(left(&format!("{DATES}\n{table}")), []);
        assert_eq!(left(&format!("{dates}\n{table}")), [LastClass]);
        assert_eq!(left(&exams("December 10 to 21")), []);
        assert_eq!(left(&exams("January 11 to 22")), [LastClass]);
        // The last row is no class, and the one before it too early.
        let closed = exams("December 22 to 23").replace("(Dec 8): topic", "(Dec 8): no class");
        assert_eq!(left(&closed), [LastClass]);
        // Exams by another name, and rows that stand for their weeks.
        let some = exams("December 10 to 21").replace("Final exam period", "Exams");
        assert_eq!(left(&some), [LastClass]);
        let words = "Exams: December 10 to 21.";
        let first = "The first class is on September 8.";
        let claims = vec![
            claim(ClaimKind::FirstClass, "2026-09-08", None, first),
            claim(
                ClaimKind::ExamPeriod,
                "2026-12-10",
                Some("2026-12-21"),
                words,
            ),
        ];
        assert!(open(&read(&some, claims, Vec::new())).contains(&LastClass));
        let of_week = exams("December 10 to 21").replace("(Dec 8)", "(week of Dec 7)");
        assert_eq!(left(&of_week), [LastClass]);
        // Of a part of the course, or in words that don't settle it.
        let before = "Last class before the winter break: December 8.";
        let words = DATES.replace("The last class is on December 8.", before);
        assert!(left(&format!("{words}\n{table}")).contains(&LastClass));
        let was = "The last class was on December 8.";
        let words = DATES.replace("The last class is on December 8.", was);
        let claims = vec![
            claim(
                ClaimKind::FirstClass,
                "2026-09-08",
                None,
                "The first class is on September 8.",
            ),
            claim(ClaimKind::LastClass, "2026-12-08", None, was),
        ];
        let proposal = read(&format!("{words}\n{table}"), claims, Vec::new());
        assert!(open(&proposal).contains(&LastClass));
        // Words that call another day so, also on the line above it.
        for words in [
            "The last lecture is on December 1.",
            "Last class\nDecember 1",
        ] {
            let two = format!("{DATES}{words}\n\n{table}");
            assert!(left(&two).contains(&LastClass), "{words}");
        }
    }

    /// Rule of its own: whatever the words and the rows say, the class meets on that weekday.
    #[test]
    fn the_first_and_the_last_class_are_on_a_day_the_class_meets() {
        let table = weeks(&(1..=14).collect::<Vec<_>>());
        let left = |words: &str| left(&format!("{DATES}{words}\n\n{table}"));
        assert_eq!(left("Lectures: Tuesdays, 1-3 pm"), []);
        assert_eq!(left("Lectures: Tuesdays and Thursdays"), []);
        let other = left("Lectures: Thursdays, 1-3 pm");
        assert_eq!(other, [FirstClass, LastClass]);
        // A course on Sundays: the app shows its days with the week before.
        let sundays = |week: i64| {
            let on = add_days(day("2026-09-06"), 7 * week).format("%b %-d");
            format!("Week {week} ({on}): topic\n")
        };
        let words = "DEM101 Demos, Fall 2026\nThe first class is on September 13.";
        let rows: String = (1..=13).map(sundays).collect();
        let proposal = scanned(&format!(
            "{words} The last class is on December 6.\n\n{rows}"
        ));
        assert_eq!(open(&proposal), [WeekDoesNotFit, WeekDoesNotFit]);
        assert_eq!(proposal.conflicts, [], "no question with one date twice");
    }

    #[test]
    fn the_line_above_the_rows_says_whose_they_are() {
        let table = weeks(&(1..=14).collect::<Vec<_>>());
        let dates = DATES.replace("The first class is on September 8. ", "");
        let under = |title: &str| left(&format!("{dates}\n{title}\n{table}"));
        assert_eq!(under("Schedule"), []);
        assert_eq!(under("Lab schedule"), [FirstClass]);
        // A sentence about the labs is no title.
        let long = "In the labs everyone looks at what the readings of the week before say";
        assert_eq!(under(long), []);
        // Also of the last row, and of one that is called the last class.
        let dates = DATES.replace(" The last class is on December 8.", "");
        let called = table.replace("(Dec 8): topic", "(Dec 8): last class");
        let under = |title: &str| left(&format!("{dates}\n{title}\n{called}"));
        assert_eq!(under("Schedule"), []);
        assert_eq!(under("Lab schedule"), [LastClass]);
        assert_eq!(under(long), []);
        let exams = format!("{dates}Final exam period: December 10 to 21.\n\nLab schedule\n");
        assert_eq!(left(&format!("{exams}{table}")), [LastClass]);
    }

    #[test]
    fn a_final_exam_is_stated_as_one() {
        let table = weeks(&(1..=14).collect::<Vec<_>>());
        let left = |words: &str| left(&format!("{DATES}{words}\n\n{table}"));
        assert_eq!(left("Final exam: December 15"), []);
        let home = "Take-home final exam: due December 15";
        assert_eq!(left(home), [FinalExam]);
        let home = "Examen final maison : à remettre le 15 décembre";
        assert_eq!(left(home), [FinalExam]);
        let final_exam = |words: &str| {
            let text = format!("{DATES}{words}\n\n{table}");
            let found = scanned(&text);
            (found.calendar.final_exam_on, open(&found))
        };
        let on = Some(day("2026-12-15"));
        // The outline says both: the student compares.
        let both = "Final exam: December 15\nThere is no final exam.";
        assert_eq!(final_exam(both), (on, vec![FinalExam]));
        // Words about some students, or about a class before the exam, say nothing of that.
        for other in [
            "No final exam will be given early.",
            "There is no final exam review session.",
            "Auditors write no final exam.",
        ] {
            let text = format!("Final exam: December 15\n{other}");
            assert_eq!(final_exam(&text), (on, vec![]), "{other}");
        }
        // The date of the sentence that says so goes with it.
        let slot = "There is no final exam; the final exam slot on December 14 stays free.";
        assert_eq!(final_exam(slot), (None, vec![]));
        // So does one that isn't plainly an exam's.
        let paper = "Take-home final exam: due December 15\nThere is no final exam.";
        assert_eq!(final_exam(paper), (None, vec![]));
    }

    /// Lists of important dates with the day on the line before its event, and after it.
    #[test]
    fn a_day_in_a_list_is_its_own_events() {
        let table = weeks(&(1..=14).collect::<Vec<_>>());
        let events = [
            (ClaimKind::FirstClass, "September 8", "First class"),
            (ClaimKind::Break, "October 26-30", "Reading week"),
            (ClaimKind::LastClass, "December 8", "Last class"),
        ];
        let left = |dates_first: bool| {
            let line = |(_, on, what): &(ClaimKind, &str, &str)| match dates_first {
                true => format!("{on}\n{what}\n"),
                false => format!("{what}\n{on}\n"),
            };
            let on = ["2026-09-08", "2026-10-26", "2026-12-08"];
            let claims = events.iter().zip(on).map(|(event, on)| {
                let end = (event.0 == ClaimKind::Break).then_some("2026-10-30");
                claim(event.0, on, end, line(event).trim())
            });
            let list: String = events.iter().map(line).collect();
            let text = format!("DEM101 Demos, Fall 2026\nImportant dates\n{list}\n{table}");
            let proposal = read(&text, claims.collect(), Vec::new());
            assert_eq!(proposal.conflicts, []);
            open(&proposal)
        };
        assert_eq!(left(true), []);
        assert_eq!(left(false), []);
    }

    /// An outline in German with a few English labels, as the scan can read it: it passes, and
    /// each of these sentences about days off or the last class stops it.
    #[test]
    fn german_sentences_about_days_off_are_noticed() {
        let mut table = String::from("Week | Datum | Thema\n");
        let mut number = 0;
        for week in 0..14 {
            let monday = add_days(day("2026-09-07"), 7 * week);
            if week != 7 {
                number += 1;
                let (from, to) = (monday.format("%d.%m."), add_days(monday, 4));
                let to = to.format("%d.%m.%Y");
                table += &format!("{number} | {from}–{to} | Karten und Übung zum Thema\n");
            }
        }
        let text = |line: &str| {
            format!(
                "DEM101 Seminarplan, Fall 2026\nDas ist der Plan für die Vorlesung und die Übung.\n\
                 First session: 08.09.2026\nLast session: 08.12.2026\n\
                 Reading week: 26.10.2026–30.10.2026\n{line}\n\n{table}"
            )
        };
        let left = |line: &str| left(&text(line));
        // What is left for a reader that found the reading week and no other day off.
        let missed = |line: &str| {
            let inputs = inputs(&[("outline", &text(line))], FALL);
            let mut answer = crate::calendar::scan::scan(&inputs.sources);
            let known = |claim: &ExtractedClaim| claim.quote.contains("Reading week");
            answer
                .claims
                .retain(|claim| claim.kind != ClaimKind::Break || known(claim));
            open(&inputs.propose(&answer, &inputs.sources, None).unwrap())
        };
        for line in [
            "",
            "Am 17.11. sind noch 25 Plätze frei.",
            "Die Mittagspause ist von 12 bis 13 Uhr.",
            "Die Klausur findet am 17.11.2026 statt.",
            "Erste Sitzung: 08.09.2026. Letzte Sitzung: 08.12.2026.",
            // What the marks are made of.
            "Auf die Klausur entfallen 60 Prozent der Note, auf die Hausarbeit 40 Prozent.",
            "60 % der Note entfallen auf die Klausur, 40 % auf die Hausarbeit.",
            "Auf die Klausur entfällt die Hälfte der Note.",
            "Auf jede Aufgabe entfallen 5 Punkte.",
            "Auf die Klausur entfallen 60 %.",
        ] {
            assert_eq!(left(line), [], "{line}");
        }
        for line in [
            "Die Sitzungen am 10.11. und 17.11. entfallen.",
            "Die Sitzungen am 10.11. und 17.11. fallen aus.",
            "Die Sitzungen fallen am 10.11. und 17.11. leider aus.",
            "Am 17.11.2026 findet die Sitzung nicht statt.",
            "Am 10. und 17. November finden keine Sitzungen statt.",
            "Am 17. November findet kein Kolloquium statt.",
            "Am 17.11.2026 kein Unterricht.",
            "Am 17.11.2026 ist kein Seminar.",
            "Unterrichtsfrei: 17.11.2026",
            "Keine Vorlesungen am 17.11.2026.",
            "Keine Lehrveranstaltung am 17.11.2026.",
            "Keine Lehrveranstaltungen am 17.11.2026.",
            "Lesewoche 16.11.–20.11.2026",
            "Vorlesungspause 16.11.–20.11.2026",
            "Semesterpause 16.11.–20.11.2026",
            "Weihnachtspause ab 17.11.2026",
            "Die Sitzungen am 10.11. entfallen (10 Prozent der Note gehen auf die Hausarbeit).",
            "Die Sitzung 10.11. entfällt, auf die Hausarbeit gibt es 10 Punkte.",
            "Eine Sitzung entfällt, die Hausarbeit zählt 40 Prozent.",
            "Eine Sitzung entfällt. Auf die Klausur kommen 60 Prozent der Note.",
            "Auf die Klausur entfallen 60 Prozent der Note. Eine Sitzung entfällt.",
            "Auf Wunsch der Gruppe entfällt eine Sitzung.",
            "Die Sitzung am 10. November entfällt, auf die Hausarbeit gibt es 10 Punkte.",
        ] {
            assert_eq!(missed(line), [DaysOff], "{line}");
        }
        // The scan reads these itself.
        for line in [
            "Am 17.11.2026 kein Unterricht.",
            "Keine Vorlesungen am 17.11.2026.",
            "Keine Lehrveranstaltung am 17.11.2026.",
            "Keine Lehrveranstaltungen am 17.11.2026.",
        ] {
            let proposal = scanned(&text(line));
            let breaks = proposal.calendar.breaks.iter().map(|off| off.span.start);
            let days: Vec<_> = breaks.collect();
            assert_eq!(days, [day("2026-10-26"), day("2026-11-17")], "{line}");
            assert_eq!(open(&proposal), [], "{line}");
        }
        // Each sentence for itself, also where a text is looked at whole.
        let marks = "Auf die Klausur entfallen 60 Prozent der Note.";
        assert!(wording::names_days_off(marks).is_none());
        let both = format!("{marks} Eine Sitzung entfällt.");
        assert!(wording::names_days_off(&both).is_some());
        // A room, hours or a section beside another last session hide no contradiction.
        for line in [
            "Letzte Sitzung: Raum 2.12, 01.12.2026",
            "Letzte Sitzung im Hörsaal 1.01, 1. Dezember 2026",
            "Letzte Sitzung (Kap. 8.1, 01.12.2026)",
            "Letzte Sitzung, Karten: 01.12.2026 – 8.1.2 Ausblick",
        ] {
            assert_eq!(left(line), [LastClass], "{line}");
        }
        for line in [
            "Letzte Sitzung: 1.12.",
            "Erste Vorlesung: 15.9.",
            "Vorlesungsende 1.12.",
        ] {
            assert_eq!(left(line), [UnreadDate], "{line}");
        }
    }

    #[test]
    fn every_place_that_names_days_off_is_explained() {
        let table = weeks(&(1..=14).collect::<Vec<_>>());
        let left = |words: &str| left(&format!("{DATES}{words}\n\n{table}"));
        for words in [
            "We don't meet on October 28.",
            "The midterm is in the week after reading week.",
            "The midterm is on November 3, in the week after reading week.",
            "We visit the gallery on November 3, after reading week.",
            "There are no classes in reading week; they resume on November 2.",
            "No class on September 7 (Labour Day).",
            "The term break is from December 9 to January 8.",
            "The test is closed book. We take a ten-minute break at 7:30.",
            "The last class before the winter break is on December 8.",
            "There are no tutorials in the first week.",
            "The week numbers are the university's, also in the break.",
            "October 26-30\nno class\nNovember 2-6\ncells",
        ] {
            assert_eq!(left(words), [], "{words}");
        }
        for words in [
            "The lecture of November 10 will not be held.",
            "The seminar of November 10 is called off.",
            "On November 10 there isn't a lecture.",
            "Le cours du 10 novembre est annulé.",
            "Am 10. November entfällt die Sitzung.",
            "11月10日不上课。",
            "Mid-term recess is in Week 11.",
            "No class on 10.11.2026.",
            // A time in words only.
            "There is no class on the last Tuesday of October.",
            "The quiz is on October 20, with no class that week.",
            "There is no class in Thanksgiving week.",
            "Am 13. Oktober fällt die Vorlesung aus.",
            "国庆节期间不上课。",
            "We skip October 13.",
            "Consolidation week: October 12-16.",
            // Days the calendar has, in a statement that says more.
            "There is nothing to hand in during reading week.",
            "The break is short, and classes resume on November 3.",
            "No class on September 7, the day before we start.",
            "The term break starts on December 9.",
            "There is no class on October 27 or on the Tuesday after it.",
            "No class on October 27, next class is November 3.",
            "October 27 is not a holiday.",
            "Reading week (October 26-30) is cancelled.",
            "Reading week, October 26-30, is cancelled.",
            "There is no class in reading week, except on October 27.",
            "No class on October 27, instead we meet on October 29.",
        ] {
            assert_eq!(left(words), [DaysOff], "{words}");
        }
        // In a row: its own day, or the one the words give.
        let row = |line: &str| {
            let table = table.replace("Week 6 (Oct 13): topic", line);
            super::tests::left(&format!("{DATES}\n{table}"))
        };
        assert_eq!(
            row("Week 6 (Oct 12-16): topic (no class on October 12)"),
            []
        );
        assert_eq!(row("Week 6 (Oct 12-16): no class on October 12"), []);
        assert_eq!(row("Week 6 (Oct 13): topic; the lab is closed"), [DaysOff]);
        assert_eq!(
            row("Week 6 (Oct 12-16): no class, but the lab on Thursday is open"),
            [DaysOff]
        );
        // Of a part of the course beside its classes.
        assert_eq!(row("Week 6 (Oct 13): topic; no seminar"), [DaysOff]);
        assert_eq!(row("Week 6 (Oct 13): No seminar (conference)"), []);
        let off = |heading: &str| {
            let row = |week: i64| {
                let day = add_days(day("2026-09-08"), 7 * (week - 1));
                let last = if week == 6 { "No meeting" } else { "-" };
                format!("{week}\t{}\tTopic {week}\t{last}\n", day.format("%b %-d"))
            };
            let rows: String = (1..=13).map(row).collect();
            let text = format!("{DATES}\nWeek\tDate\tTopic\t{heading}\n{rows}");
            super::tests::left(&text)
        };
        assert_eq!(off("Tutorial"), [DaysOff]);
        assert_eq!(off("Notes"), []);
        // Also where a reader gives the day.
        let first = "The first class is on September 8.";
        let part = "Week 6 (Oct 13): topic; no seminar";
        let text = format!("{DATES}\n{}", table.replace("Week 6 (Oct 13): topic", part));
        let given = vec![
            claim(ClaimKind::FirstClass, "2026-09-08", None, first),
            claim(ClaimKind::Break, "2026-10-13", None, part),
        ];
        assert!(open(&super::tests::read(&text, given, Vec::new())).contains(&DaysOff));
        // A list under its heading. (The scan has the first one.)
        assert_eq!(left("No class:\nOctober 13\nOctober 15"), [DaysOff]);
        assert_eq!(left("Holidays:\n- November 10 (conference)"), [DaysOff]);
        // (The scan has the first one.)
        assert_eq!(left("No class: November 3; November 24."), [DaysOff]);
        let words = "No class: November 3; November 24 (conference).";
        assert_eq!(left(words), [DaysOff]);
        assert_eq!(left("No class November 3; quiz on November 24."), []);
        let words = "Holidays: November 3 (Election Day); November 11 (Remembrance Day)";
        assert_eq!(left(words), [DaysOff, DaysOff]);
        // No date and no week: it would show in the numbers to the end.
        let away = "There are no classes on holidays.";
        assert_eq!(left(away), []);
        let until = |week: usize| weeks(&(1..=week).collect::<Vec<_>>());
        assert_eq!(super::tests::left(&format!("{DATES}\n{}", until(10))), []);
        let text = format!("{DATES}{away}\n\n{}", until(10));
        assert_eq!(super::tests::left(&text), [DaysOff]);
        // Outside the classes, and too far away for a day of this course.
        for (on, expected) in [
            ("January 4", vec![]),
            ("March 15", vec![DaysOff]),
            ("July 12", vec![DaysOff]),
            ("September 1", vec![]),
            ("August 12, 2026", vec![]),
            ("July 13, 2026", vec![DaysOff]),
        ] {
            let words = format!("We don't meet on {on}.");
            assert_eq!(left(&words), expected, "{words}");
        }
        // A week off in a row, and a calendar that has only its day.
        let words = "No class on October 20.\n";
        let without = DATES.replace("Reading week: October 26-30.\n", words);
        let on = |week: i64| add_days(day("2026-09-01"), 7 * week).format("%b %-d");
        let rows = (1..=14).map(|week| format!("Week {week} ({}): topic\n", on(week)));
        let rows = rows.collect::<String>();
        let rows = rows.replace("(Oct 20): topic", "(Oct 20): Reading week");
        let codes = super::tests::left(&format!("{without}\n{rows}"));
        assert_eq!(codes, [DaysOff]);
        // With the place's own words.
        let proposal = scanned(&format!("{DATES}Mid-term recess is in Week 11.\n\n{table}"));
        let quote = proposal.not_shown[0].evidence[0].quote.as_deref();
        assert_eq!(quote, Some("Mid-term recess is in Week 11."));
        // A break that is longer than the calendar takes.
        let long = left("No classes November 2 to December 7.");
        assert!(long.contains(&DaysOff), "{long:?}");
    }

    #[test]
    fn every_number_beside_a_date_fits_and_every_rows_date_is_read() {
        let table = weeks(&(1..=14).collect::<Vec<_>>());
        let left = |words: &str| left(&format!("{DATES}{words}\n\n{table}"));
        for words in [
            "Essay 1 is due in Week 4 (September 29).",
            "The test is on October 20, in Week 7.",
            "Weeks 3 to 5 are about rivers.",
            "Week 3 starts on Sunday, September 20.",
            "The quiz is on Sunday, September 20 (Week 2).",
        ] {
            assert_eq!(left(words), [], "{words}");
        }
        for words in [
            "Essay 1 is due in Week 5 (September 29).",
            "The test is on October 20, in Week 8.",
            "October 20 (Wk. 8): test.",
            "October 20 (W8): test.",
            "Week No. 8 starts on October 19.",
            "We meet at the lake on October 20 (week eight).",
        ] {
            assert_eq!(left(words), [WeekDoesNotFit], "{words}");
        }
        let table = table.replace("Week 4 (Sep 29): topic", "Week 4 (Sept 31): topic");
        assert_eq!(
            super::tests::left(&format!("{DATES}\n{table}")),
            [UnreadDate]
        );
    }

    #[test]
    fn the_year_is_in_the_words() {
        let table = weeks(&(1..=14).collect::<Vec<_>>());
        let of = |heading: &str, first: &str| {
            let dates = DATES.replace("DEM101 Demos, Fall 2026\n", heading);
            left(&format!(
                "{}\n{table}",
                dates.replace("September 8.", first)
            ))
        };
        assert_eq!(of("DEM101 Demos\n", "September 8."), [Year]);
        assert_eq!(of("DEM101 Demos, 2026-27\n", "September 8."), [Year]);
        assert_eq!(of("DEM101 Demos, Fall 2026\n", "September 8."), []);
        assert_eq!(of("DEM101 Demos\n", "September 8, 2026."), []);
        assert_eq!(of("DEM101 Demos\n", "Tuesday, September 8."), []);
        // Another material's year is its own.
        let outline = format!("{DATES}\n{table}");
        let news = "The reading week is October 26 to 30.\n";
        let both = [("outline", &*outline), ("news", news)];
        let proposal = inputs(&both, FALL).scan(None).unwrap();
        assert_eq!(open(&proposal), [Year]);
        assert_eq!(proposal.not_shown[0].evidence[0].material_id, "news");
        let both = [("outline", &*outline), ("topics", "Week 1 Basics\n")];
        assert_eq!(open(&inputs(&both, FALL).scan(None).unwrap()), []);
    }
}
