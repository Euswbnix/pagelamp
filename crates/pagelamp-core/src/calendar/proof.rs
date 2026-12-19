//! What a course's materials show of a proposed calendar, and what they leave open (docs/design/
//! v0.3-course-calendar.md §7.6). Pure.
//!
//! A proposal passes ("accept all that pass") only when the materials prove it:
//! - the first class is stated as such, or is the own date of the schedule's Week 0 or 1 where
//!   the schedule gives days of class;
//! - dated rows show the week numbers on both sides of every break that takes a week and of the
//!   change between two halves; without a break, near the start and near the end;
//! - the last class is stated, or the schedule runs to the exam period;
//! - every place that names days off is covered by the calendar's breaks, every week number
//!   beside a date fits the count, and every row's date can be read;
//! - the year is in the words: a term, a full date, or a weekday that fits.
//!
//! What is missing is listed (`NotShown`) for the student to compare with the outline. It is no
//! question: a question has two readings to choose from (`CalendarConflict`).
//!
//! `facts` reads the materials' text itself, whoever read the outline: a reader may have passed
//! over a row or a sentence. Its lists of words are wide, since a place they find by mistake
//! costs only the "passes".

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate, Weekday};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::numbering::{Numbering, Table};
use super::validate::{DateEvidence, SourceMaterial, ValidDate, ValidWeek, evidence, rows_monday};
use super::wording::{self, OffDay};
use crate::calendar::extraction::{ClaimKind, WeekKind};
use crate::dates::parse::{
    DateMention, NumericOrder, Placement, find_dates, normalise, numeric_order, place_after,
    place_end,
};
use crate::dates::{add_days, days_between, monday_of};
use crate::term::DateSpan;
use crate::term::phase::makes_break_week;

/// Weeks at the start and at the end of a half that no row needs to show.
const START_WEEKS: usize = 2;
const END_WEEKS: usize = 3;
/// A schedule runs to the exam period when its last row is at most this long before it.
const TO_EXAMS_DAYS: i64 = 14;
/// Two first classes (or two last ones) nearer than this are of one half.
const SAME_HALF_DAYS: i64 = 84;
/// Later than this is another year's course.
const A_YEAR_DAYS: i64 = 365;
/// A day off this near to the first or the last class may be outside the course.
const NEAR_COURSE_DAYS: i64 = 45;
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
    /// No dated rows with week numbers at the start and the end.
    WeekNumbers,
    /// Which number the week after a break (`date` to `end`) has; `week` is the one counted.
    WeekAfterBreak,
    /// Which number the second half starts with; `week` is the one counted.
    SecondHalfNumber,
    /// A break (`date` to `end`) that no words call one.
    BreakNotStated,
    /// Words that name days off which the calendar doesn't have.
    DaysOff,
    /// A week number beside a date (`week`, `date`) that the count doesn't give.
    WeekDoesNotFit,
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

/// A week number beside a date.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeekMark {
    pub week: u32,
    pub on: NaiveDate,
    /// The Mondays of the weeks the date may stand for: a Sunday may open or close one.
    pub mondays: Vec<NaiveDate>,
    /// The number is right beside the date, or in its row; else only in the same statement.
    pub beside: bool,
    pub evidence: DateEvidence,
}

/// A place that names days off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaysOff {
    /// The days it gives, if any.
    pub spans: Vec<DateSpan>,
    /// Without days of its own, the days of its row: some of them are off.
    pub within: Option<DateSpan>,
    /// The number of the week it is about, without days.
    pub week: Option<u32>,
    /// It names a break that takes a whole week.
    pub whole_week: bool,
    /// Its day is where the days off begin or end, and the rest isn't stated.
    pub one_end: bool,
    /// It has a date that can't be read.
    pub unread: bool,
    pub evidence: DateEvidence,
}

/// A day the text calls the first or the last class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatedClass {
    pub last: bool,
    pub on: NaiveDate,
    /// The classes go on then: after a break, or in a second half.
    pub again: bool,
    pub evidence: DateEvidence,
}

/// What the text says by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub classes: Vec<StatedClass>,
    pub marks: Vec<WeekMark>,
    pub days_off: Vec<DaysOff>,
    /// Rows whose dates can't be read.
    pub unread: Vec<DateEvidence>,
    /// The weeks are counted from 1 again in the second half.
    pub restarts: bool,
}

/// Read `sources`, with their dates near `first_class`.
pub(super) fn facts(sources: &HashMap<String, SourceMaterial>, first_class: NaiveDate) -> Facts {
    let mut facts = Facts::default();
    let mut sources: Vec<&SourceMaterial> = sources.values().collect();
    sources.sort_by(|a, b| a.material_id.cmp(&b.material_id));
    for source in sources {
        let parts: Vec<String> = source
            .parts
            .iter()
            .map(|part| normalise(&part.text))
            .collect();
        let order = numeric_order(&parts.join("\n"));
        for (index, text) in parts.iter().enumerate() {
            facts.restarts |= wording::says_restarts(text);
            let place = Place {
                source,
                part: index,
                order,
                first_class,
            };
            place.read(text, &mut facts);
        }
    }
    facts
}

/// Where a statement is, and how its dates are read.
struct Place<'a> {
    source: &'a SourceMaterial,
    part: usize,
    order: Option<NumericOrder>,
    first_class: NaiveDate,
}

impl Place<'_> {
    fn read(&self, text: &str, facts: &mut Facts) {
        let lines: Vec<&str> = text.lines().collect();
        let mut headings: Option<Vec<String>> = None;
        let mut at = 0;
        while at < lines.len() {
            let line = lines[at].trim();
            if let Some(found) = wording::headings(line) {
                headings = Some(found);
                at += 1;
                continue;
            }
            let columns = headings.as_deref();
            if let Some(week) = wording::row_number(line, columns) {
                self.read_row(line, week, columns, facts);
                at += 1;
                continue;
            }
            let count = wording::wrapped(&lines[at..], |line| {
                wording::row_number(line, columns).is_some()
            });
            let text: Vec<&str> = lines[at..at + count].iter().map(|l| l.trim()).collect();
            let text = text.join(" ");
            let sentences = wording::sentences(&text);
            for (index, sentence) in sentences.iter().enumerate() {
                self.read_sentence(sentence, facts);
                let goes_on = |sentence: &&&str| sentence.ends_with([';', '；']);
                let rest = &sentences[index..];
                let listed = rest.iter().take_while(goes_on).count() + 1;
                self.read_list_of_days_off(&rest[..listed.min(rest.len())], facts);
            }
            // "Last class" on one line and its day on the next.
            if count == 1
                && let Some(next) = lines.get(at + 1)
                && wording::is_date_cell(next, self.order)
                && find_dates(line, self.order).is_empty()
            {
                let both = format!("{line}: {}", next.trim());
                self.read_classes(&both, &find_dates(&both, self.order), facts);
            }
            // (In a list of dates and events, the next date is the next event's.)
            let heading = at + count - 1;
            let follows_date = heading > 0 && wording::is_date_cell(lines[heading - 1], self.order);
            if !follows_date {
                self.read_list_of_days_off(&lines[heading..], facts);
            }
            at += count;
        }
    }

    /// "No class:" with its dates on the next lines, or "No class: October 13; October 27".
    fn read_list_of_days_off(&self, list: &[&str], facts: &mut Facts) {
        let Some((heading, rest)) = list.split_first() else {
            return;
        };
        let names = wording::names_days_off(heading).is_some_and(|named| named.own);
        let dates = find_dates(heading, self.order);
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
            self.read_days_off(&both, &find_dates(&both, self.order), None, None, facts);
        }
    }

    fn read_row(&self, row: &str, week: u32, columns: Option<&[String]>, facts: &mut Facts) {
        let dates = find_dates(row, self.order);
        let found = wording::week_dates(row, columns, self.order);
        for date in found.dates.iter().take(1) {
            facts.marks.extend(self.mark(week, date, found.own, row));
        }
        if wording::has_unread_date(row, &dates) {
            facts.unread.push(self.quote(row));
        }
        self.read_classes(row, &dates, facts);
        self.read_days_off(row, &dates, Some(&found), Some(week), facts);
    }

    fn read_sentence(&self, sentence: &str, facts: &mut Facts) {
        let dates = find_dates(sentence, self.order);
        self.read_classes(sentence, &dates, facts);
        let weeks = wording::week_tokens(sentence, &dates);
        for date in &dates {
            if let Some(week) = wording::week_beside(sentence, date) {
                facts.marks.extend(self.mark(week, date, true, sentence));
            } else if let ([(week, _)], 1) = (&weeks[..], dates.len()) {
                facts.marks.extend(self.mark(*week, date, false, sentence));
            }
        }
        let week = match &weeks[..] {
            [(week, _)] => Some(*week),
            _ => None,
        };
        self.read_days_off(sentence, &dates, None, week, facts);
    }

    fn read_classes(&self, text: &str, dates: &[DateMention], facts: &mut Facts) {
        for said in wording::class_statements(text, dates) {
            if let Placement::Date(on) = place_after(said.on, self.first_class) {
                facts.classes.push(StatedClass {
                    last: said.last,
                    on,
                    again: said.again,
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
        let Some(named) = wording::names_days_off(text) else {
            return;
        };
        // "Oct 12–16 | Loops (no class on Monday, Oct 12)": the row's days aren't those off.
        let row = row.filter(|row| row.own);
        let is_own = |date: &DateMention| row.is_some_and(|row| row.dates.contains(date));
        let own = row.and_then(|row| row.dates.first());
        let rows = |date: &DateMention| !named.whole_week && is_own(date);
        let mut spans: Vec<DateSpan> = dates
            .iter()
            .filter(|date| named.own && !rows(date) && wording::may_be_days_off(text, date))
            .filter_map(|date| {
                let span = self.span(date)?;
                let whole = wording::is_break_weeks_date(text, date, dates)
                    && !wording::says_begins(text, date);
                Some(if whole && span.start == span.end {
                    week_around(span.start, 4)
                } else {
                    span
                })
            })
            .collect();
        // "No class on Monday", of the row's week.
        if let Some((row, span)) = row.zip(own.and_then(|own| self.span(own))) {
            let days = wording::days_off_in(text, row, self.order);
            let sure = days.iter().any(|off| off.beside);
            let days = days.iter().filter(|off| off.beside || !sure);
            let days = days.filter_map(|off| match off.day {
                OffDay::Weekday(_) => off.day.placed(rows_monday(span)),
                OffDay::Date(_) => None,
            });
            spans.extend(days.map(|(start, _)| DateSpan { start, end: start }));
        }
        let within = own.filter(|_| named.own && spans.is_empty());
        let week = week.filter(|_| named.own && spans.is_empty() && own.is_none());
        // "No classes until October 28": where the days off begin or end, and not both.
        let mut ends = dates.iter().filter(|date| wording::is_one_end(text, date));
        let one_end = named.own
            && !wording::is_named_week(text)
            && (ends.next().is_some() && ends.next().is_none())
            && !dates.iter().any(|date| wording::is_return(text, date));
        // "No class the Tuesday before Thanksgiving": a day, and not which.
        let in_words = named.own
            && !named.whole_week
            && (spans.is_empty() && within.is_none() && week.is_none())
            && wording::says_when(text, dates);
        facts.days_off.push(DaysOff {
            within: within.and_then(|date| self.span(date)).map(|span| {
                match span.start == span.end {
                    true => week_around(span.start, 6),
                    false => span,
                }
            }),
            week,
            spans,
            whole_week: named.whole_week,
            one_end,
            unread: in_words
                || wording::has_unread_date(text, dates)
                || wording::has_unread_numbers(text, dates),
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

    fn mark(&self, week: u32, date: &DateMention, beside: bool, text: &str) -> Option<WeekMark> {
        let span = self.span(date)?;
        let monday = monday_of(span.start);
        let mondays = match span.start.weekday() {
            // "Sat Sept 19 – Fri Sept 25" is the week after the Saturday.
            Weekday::Sat if span.end > add_days(span.start, 1) => vec![add_days(monday, 7)],
            Weekday::Sun if span.end > span.start => vec![add_days(monday, 7)],
            Weekday::Sun => vec![add_days(monday, 7), monday],
            _ => vec![monday],
        };
        Some(WeekMark {
            week,
            on: span.start,
            mondays,
            beside,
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
type Quoted<'a> = (NaiveDate, &'a [DateEvidence]);

/// The proposed calendar, as far as it must be shown.
pub(super) struct Claimed<'a> {
    pub table: &'a Table<'a>,
    pub numbering: &'a Numbering,
    /// Each half's first and last class, with their quotes.
    pub classes: Vec<[Option<Quoted<'a>>; 2]>,
    pub breaks: Vec<(DateSpan, &'a [DateEvidence])>,
    pub exam_period: Option<DateSpan>,
    pub final_exam: Option<NaiveDate>,
    /// Every row of a schedule: the reader's, and those PageLamp finds itself.
    pub rows: Vec<&'a ValidWeek>,
    /// What the materials state in plain words (`scan::plain_statements`).
    pub stated: &'a [ValidDate],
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

    /// Whether the words call `date` the first class (or the last): `Some(false)` when they
    /// call another day near it so.
    fn states(&self, last: bool, date: NaiveDate) -> Option<bool> {
        let kind = match last {
            true => ClaimKind::LastClass,
            false => ClaimKind::FirstClass,
        };
        let stated = self.stated.iter().filter(|s| s.kind == kind && !s.week_of);
        let facts = self.facts.classes.iter().filter(|s| s.last == last);
        let on_date = stated.map(|s| s.date).chain(facts.clone().map(|s| s.on));
        let near = |on: NaiveDate| days_between(on, date).abs() < SAME_HALF_DAYS;
        let others = facts.filter(|s| !s.again && s.on != date && near(s.on));
        match (on_date.into_iter().any(|on| on == date), others.count()) {
            (_, 1..) => Some(false),
            (true, 0) => Some(true),
            (false, 0) => None,
        }
    }

    fn first_class(&self, half: usize) -> Option<NotShown> {
        let (date, evidence) = self.classes[half][0]?;
        let stated = self.states(false, date);
        if stated == Some(true) {
            return None;
        }
        let first_week = self.numbering.first[half];
        let is_first = |monday: NaiveDate, row: &ValidWeek| match half {
            0 => row.run == 0 && row.week <= 1,
            _ => {
                row.run > 0 && row.week <= 1
                    || row.week == first_week && self.table.half_of(monday) == Some(half)
            }
        };
        let firsts = || {
            self.dated()
                .filter(|(_, monday, row)| is_first(*monday, row))
        };
        let shown = firsts().any(|(on, _, row)| on == date && !row.week_of && has_class(row));
        // The tutorials' own schedule may begin on another day, or the lectures'.
        let one = firsts().all(|(on, _, row)| {
            let mut same = firsts().filter(|(_, _, other)| same_material(other, row));
            on == date || same.any(|(on, ..)| on == date)
        });
        (stated == Some(false) || !(shown && one)).then(|| {
            let what = NotShown::new(NotShownCode::FirstClass, half);
            what.on(date).with(evidence.to_vec())
        })
    }

    fn last_class(&self, half: usize) -> Option<NotShown> {
        let what = NotShown::new(NotShownCode::LastClass, half);
        match self.classes[half][1] {
            Some((date, evidence)) => {
                let shown = self
                    .states(true, date)
                    .unwrap_or_else(|| self.to_exams(half) == Some(date));
                (!shown).then(|| what.on(date).with(evidence.to_vec()))
            }
            None => self.to_exams(half).is_none().then_some(what),
        }
    }

    /// The last day of the schedule, where it runs to the exam period.
    fn to_exams(&self, half: usize) -> Option<NaiveDate> {
        let exams = self
            .exam_period
            .filter(|_| half + 1 == self.classes.len())?;
        let days = self
            .dated()
            .filter(|(on, _, row)| *on < exams.start && has_class(row))
            .map(|(on, ..)| on);
        days.max()
            .filter(|last| days_between(*last, exams.start) <= TO_EXAMS_DAYS)
    }

    /// The Mondays whose number the materials give as the calendar counts it.
    fn shown_weeks(&self) -> Vec<NaiveDate> {
        let rows = self.dated().map(|(_, monday, row)| (monday, row.week));
        let marks = self.facts.marks.iter().filter(|mark| mark.beside);
        let marks = marks.flat_map(|mark| mark.mondays.iter().map(|monday| (*monday, mark.week)));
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
        let is_break = |monday: NaiveDate| {
            let mut breaks = self.breaks.iter();
            breaks.any(|(span, _)| makes_break_week(span, monday))
        };
        let mut out = Vec::new();
        for half in 0..self.classes.len() {
            let weeks: Vec<NaiveDate> = self.table.mondays(half).collect();
            let (starts, ends) = self.shown_ends(half, &shown);
            let mut taken = false;
            for (span, evidence) in &self.breaks {
                let own: Vec<usize> = (0..weeks.len())
                    .filter(|at| makes_break_week(span, weeks[*at]))
                    .collect();
                let (Some(from), Some(to)) = (own.first(), own.last()) else {
                    continue;
                };
                taken = true;
                let before = weeks[..*from].iter().rfind(|week| !is_break(**week));
                let after = weeks[*to + 1..].iter().find(|week| !is_break(**week));
                let beside = [before, after]
                    .into_iter()
                    .flatten()
                    .all(|week| is_shown(*week));
                // A number of the break's own week counts for both sides.
                if !beside && !own.iter().any(|at| is_shown(weeks[*at])) {
                    let what = NotShown::new(NotShownCode::WeekAfterBreak, half).during(*span);
                    let week = after.and_then(|week| self.number(*week));
                    out.push(what.week(week).with(evidence.to_vec()));
                }
            }
            if half == 1 && !starts || half == 0 && self.classes.len() > 1 && !ends {
                let what = NotShown::new(NotShownCode::SecondHalfNumber, 1);
                let date = self.classes[1][0].map(|(date, _)| date);
                out.push(NotShown { date, ..what }.week(Some(self.numbering.first[1])));
            } else if !taken && !(starts && ends) {
                out.push(NotShown::new(NotShownCode::WeekNumbers, half));
            }
        }
        out.dedup();
        out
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
        list(
            NotShownCode::DaysOff,
            off.map(|place| (None, None, &place.evidence)).collect(),
        );
        let rows = self
            .dated()
            .map(|(on, monday, row)| (on, vec![monday], row.week, &row.evidence));
        let marks = self.facts.marks.iter();
        let marks = marks.map(|mark| (mark.on, mark.mondays.clone(), mark.week, &mark.evidence));
        let misfits = rows.chain(marks).filter(|(_, mondays, week, _)| {
            !mondays
                .iter()
                .any(|monday| self.number(*monday) == Some(*week))
        });
        list(
            NotShownCode::WeekDoesNotFit,
            misfits
                .map(|(on, _, week, evidence)| (Some(on), Some(week), evidence))
                .collect(),
        );
        let classes = self.facts.classes.iter();
        let classes = classes.filter(|said| self.is_of_another_half(said));
        list(
            NotShownCode::DatesDontFit,
            classes
                .map(|said| (Some(said.on), None, &said.evidence))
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
        let after_a_break = said.again && days().max().is_some_and(|last| said.on < last);
        !after_a_break
            && (1..=A_YEAR_DAYS).contains(&after.abs())
            && !days().any(|date| date == said.on)
            && !same.any(|(date, _)| near(date))
    }

    /// Whether the calendar has the days off that a place names.
    fn explains(&self, place: &DaysOff) -> bool {
        let covered = |day: NaiveDate| self.breaks.iter().any(|(span, _)| span.contains(day));
        let is_break = |monday: NaiveDate| {
            let mut breaks = self.breaks.iter();
            breaks.any(|(span, _)| makes_break_week(span, monday))
        };
        if place.unread {
            return false;
        }
        if let Some(within) = place.within {
            let days = days_between(within.start, within.end).clamp(0, 400);
            return (0..=days).any(|day| covered(add_days(within.start, day)));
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
            let covered = |day| !place.one_end && covered(day);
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

    /// Whether days that a place with days off gives are the calendar's: off, outside the
    /// classes, or another of its dates ("no class after the last lecture, December 1").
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
        let known = self
            .classes
            .iter()
            .flatten()
            .flatten()
            .any(|(date, _)| *date == span.start)
            || self
                .exam_period
                .is_some_and(|exams| exams.contains(span.start))
            || self.final_exam == Some(span.start);
        // A day further away is one that was read wrongly.
        let exams_end = self.exam_period.map(|exams| exams.end);
        let end = last.map(|last| exams_end.map_or(last, |end| end.max(last)));
        let near = |from, to| days_between(from, to) <= NEAR_COURSE_DAYS;
        let days = (0..=days_between(span.start, span.end).clamp(0, 400))
            .map(|day| add_days(span.start, day));
        known
            || days
                .filter(|day| !matches!(day.weekday(), Weekday::Sat | Weekday::Sun))
                .all(|day| {
                    covered(day)
                        || first.is_some_and(|first| near(day, first) && day < first)
                        || last.is_some_and(|last| day > last)
                            && end.is_some_and(|end| near(end, day))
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

/// Whether a row's date is a class, and no day off.
fn has_class(row: &ValidWeek) -> bool {
    let quote = row.evidence.quote.as_deref().unwrap_or_default();
    let named = || wording::names_days_off(quote).is_some_and(|named| named.own);
    row.kind == WeekKind::Teaching && !row.called_off.unwrap_or_else(named)
}

fn same_material(a: &ValidWeek, b: &ValidWeek) -> bool {
    a.evidence.material_id == b.evidence.material_id
}

#[cfg(test)]
mod tests {
    use super::*;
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
        // The break's own number is worth both sides.
        let numbered = DATES.replace("Reading week:", "Reading week (Week 8):");
        assert_eq!(left(&numbered), []);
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
        // Words that call another day so, also on the line above it.
        for words in [
            "The last lecture is on December 1.",
            "Last class\nDecember 1",
        ] {
            let two = format!("{DATES}{words}\n\n{table}");
            assert!(left(&two).contains(&LastClass), "{words}");
        }
    }

    #[test]
    fn every_place_that_names_days_off_is_explained() {
        let table = weeks(&(1..=14).collect::<Vec<_>>());
        let left = |words: &str| left(&format!("{DATES}{words}\n\n{table}"));
        for words in [
            "There is nothing to hand in during reading week.",
            "We don't meet on October 28.",
            "The midterm is in the week after reading week.",
            "The midterm is on November 3, in the week after reading week.",
            "We visit the gallery on November 3, after reading week.",
            "The break is short, and classes resume on November 3.",
            "There are no classes in reading week; they resume on November 2.",
            "No class on September 7, the day before we start.",
            "The term break starts on December 9.",
            "The test is closed book. We take a ten-minute break.",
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
        // A list under its heading.
        assert_eq!(
            left("No class:\nOctober 13\nOctober 15"),
            [DaysOff, DaysOff]
        );
        assert_eq!(left("Holidays:\n- November 10 (conference)"), [DaysOff]);
        // (The scan has the first one.)
        assert_eq!(left("No class: November 3; November 24."), [DaysOff]);
        let words = "No class: November 3; November 24 (conference).";
        assert_eq!(left(words), [DaysOff]);
        assert_eq!(left("No class November 3; quiz on November 24."), []);
        let words = "Holidays: November 3 (Election Day); November 11 (Remembrance Day)";
        assert_eq!(left(words), [DaysOff, DaysOff]);
        // No date and no week: it would show in the numbers to the end.
        let away = "Classes are cancelled for the conference.";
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
        ] {
            let words = format!("The lecture of {on} will not be held.");
            assert_eq!(left(&words), expected, "{words}");
        }
        // With the place's own words.
        let proposal = scanned(&format!("{DATES}Mid-term recess is in Week 11.\n\n{table}"));
        let quote = proposal.not_shown[0].evidence[0].quote.as_deref();
        assert_eq!(quote, Some("Mid-term recess is in Week 11."));
        // A break that is longer than the calendar takes.
        let long = left("No classes November 9 to December 7.");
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
