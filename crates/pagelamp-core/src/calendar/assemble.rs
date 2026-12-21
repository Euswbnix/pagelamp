//! From validated claims to a proposed course calendar (docs/design/v0.3-course-calendar.md
//! §7.5 V7–V9, §7.6). Pure.
//!
//! - V9: one field given different dates by different materials keeps them all as
//!   alternatives; the later-published material's date is the default. The student chooses, so
//!   the proposal isn't passing.
//! - Assembly: first-class dates more than 3 weeks apart make the two segments of a
//!   full-year course when the second one has a last class or rows of its own, else a table
//!   that runs over both halves does; last days of classes go to the segment they follow; what
//!   the materials state in plain words and the reader passed over is added; all the numbered
//!   dates together decide each segment's first week number and each break's `numbered`
//!   (`numbering`).
//! - V7: a claim inconsistent by itself (an over-long break or exam period) is dropped. Where
//!   the materials give two readings (a last class and a class after it, a break and a class
//!   in it, two reading weeks) the conflict keeps both for the student to choose from.
//! - Whatever else doesn't fit, or isn't shown by the materials (`proof`), is listed in
//!   `not_shown`. A proposal passes only with no conflict and nothing on that list.
//! - V8: cross-checks with deterministic evidence: the week-1 fit from the professor's
//!   materials (≥ 3 weeks, 7+ days away), plausible LMS course dates (outside −7/+21 days),
//!   the earliest class event (more than ±3 days), and the week numbers of posted materials
//!   (under 50% agreement, ≥ 3 samples). They are shown, never dropped; once accepted the
//!   calendar is at most Medium (`disagrees_with_notes`).

use std::collections::{BTreeMap, BTreeSet};
use std::{iter, mem};

use chrono::{Datelike, NaiveDate, Weekday};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::extraction::{ClaimKind, WeekKind};
use super::forms::{self, Work};
use super::lists::Unclear;
use super::loose::{self, Loose};
use super::numbering::{Numbering, Row, Said, Stated, Table};
use super::proof::{
    Claimed, DatedClass, Facts, NotShown, NotShownCode, TO_EXAMS_DAYS, WeekMark, has_class,
    last_before_exams,
};
use super::schedule::OffWhenRead;
use super::validate::{
    DateEvidence, DropCount, DropReason, MAX_TOPIC_CHARS, ValidDate, ValidWeek, Validated,
};
use super::wording;
use super::{CalendarWeek, CourseCalendar, within_classes};
use crate::dates::{add_days, days_between, monday_of, week_one_monday};
use crate::model::{Confidence, Timestamp};
use crate::term::evidence::EvidenceParam;
use crate::term::fit::{Observation, week_one_in_term};
use crate::term::phase::{makes_break_week, phase_on, teaching_week_on};
use crate::term::{
    BreakKind, CalendarBreak, CoursePhase, DateSpan, TeachingSegment, TermResolution,
};

/// First-class dates further apart than this start a second segment.
pub(super) const SEGMENT_GAP_DAYS: i64 = 21;
/// A course that meets once a week has its first class at most this long after the first day of
/// classes (a week, and one more where that is a holiday).
const MAX_DAYS_TO_OWN_CLASS: i64 = 13;
/// Dated rows this far apart leave a winter break between two halves.
const HALVES_APART_DAYS: i64 = 28;
/// V7 limits.
const MIN_SEGMENT_WEEKS: i64 = 4;
const MAX_SEGMENT_WEEKS: i64 = 20;
const MAX_COURSE_WEEKS: i64 = 36;
const MAX_LONG_BREAKS: usize = 4;
/// Weekdays off from which a break keeps a week from being one of classes.
pub(super) const LONG_BREAK_WEEKDAYS: i64 = 3;
/// Two reading weeks closer than this are one, read twice.
const SAME_BREAK_DAYS: i64 = 56;
/// Rows of two tables with one number and dates this near are about the same week.
const SAME_HALF_DAYS: i64 = 84;
/// Two first classes nearer than this aren't two halves' by themselves.
const FIRST_CLASSES_APART_DAYS: i64 = 84;
/// A week worked out from one date this near to a stated break is about the same one.
const NEAR_BREAK_DAYS: i64 = 21;
/// Where the exams come after a long vacation, up to two months lie between.
pub(super) const EXAMS_FROM_LAST_CLASS: std::ops::RangeInclusive<i64> = -3..=60;
pub(super) const MAX_EXAM_DAYS: i64 = 28;
/// V8 limits.
const FIT_DISAGREE_DAYS: i64 = 7;
const MIN_FIT_WEEKS: usize = 3;
const LMS_BEFORE_DAYS: i64 = 7;
const LMS_AFTER_DAYS: i64 = 21;
/// So many days a class event may come before the first class.
const CLASS_EVENT_BEFORE_DAYS: i64 = 3;
/// And so many after it: a weekly class first meets within the week.
const CLASS_EVENT_AFTER_DAYS: i64 = 6;
/// How far back every sync reads class events at least (Canvas's own calendar with a token: 8
/// days before the UTC date; a calendar feed: 30). What came before is gone from the database.
const CLASS_EVENTS_KEPT_DAYS: i64 = 7;
const MIN_NOTE_SAMPLES: usize = 3;

/// What a proposed date is.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum DateKind {
    FirstClass,
    LastClass,
    /// A break (a span; "break" is a keyword in Swift).
    BreakSpan,
    ExamPeriod,
    FinalExam,
    /// The start of a numbered week from a schedule table.
    WeekStart,
}

/// Another reading of the same field (V9), or an option in a conflict. Flat: no nesting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AlternativeDate {
    pub date: NaiveDate,
    pub end: Option<NaiveDate>,
    /// Material text (rule 8); empty for dates from PageLamp's own evidence.
    pub label: String,
    pub evidence: Vec<DateEvidence>,
    /// Of a break in a question: whether the schedule gives its week a number.
    #[serde(default)]
    pub numbered: Option<bool>,
    /// Of a first class the student can choose: the number of its week, as the schedule counts
    /// it.
    #[serde(default)]
    pub first_week_number: Option<u32>,
}

/// One date of a proposal, with its quotes and the other readings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProposedDate {
    pub kind: DateKind,
    /// 0, or 1 for the second half of a full-year course.
    pub segment: u32,
    pub date: NaiveDate,
    pub end: Option<NaiveDate>,
    pub label: String,
    pub evidence: Vec<DateEvidence>,
    pub alternatives: Vec<AlternativeDate>,
    /// For `week_start`. Of a `first_class`: the number of its week, as the schedule counts it.
    pub week: Option<u32>,
    /// For `break_span`.
    pub break_kind: Option<BreakKind>,
    pub numbered: Option<bool>,
    /// For `break_span`: a reading week of the school's calendar that no material dates. It has
    /// no quote.
    #[serde(default)]
    pub from_institution: bool,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ConflictCode {
    /// A weekday or the stated term fits another year (V5): never recommended.
    SyllabusFromAnotherYear,
    /// Two or more claims contradict each other (V7).
    Inconsistent,
    /// The professor's week-numbered materials disagree (V8).
    DisagreesWithNotes,
    DisagreesWithLmsDates,
    DisagreesWithClassEvent,
    DiffersFromInstitutionCalendar,
}

/// "A choice between two": the options the student picks from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CalendarConflict {
    pub code: ConflictCode,
    pub kind: DateKind,
    pub segment: u32,
    pub options: Vec<AlternativeDate>,
}

impl CalendarConflict {
    /// Whether its options say the days. Where a schedule has a class in a break, the question
    /// about it has that break as its only option and quotes the class, which speaks against it.
    /// (What gives the break stands with its date.)
    pub fn is_choice(&self) -> bool {
        self.kind != DateKind::BreakSpan || self.options.len() > 1
    }
}

/// What accepting would change (UIs translate the code; params follow the evidence-param
/// conventions, plus `from_phase` / `to_phase` holding `CoursePhase` values).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangeCode {
    /// No calendar in force yet.
    NewCalendar,
    /// `from`, `to`.
    FirstClassMoved,
    /// `from?`, `to`.
    LastClassMoved,
    /// `kind`, `start`, `end`.
    BreakAdded,
    /// `kind`, `start`, `end`.
    BreakRemoved,
    /// `from?`, `to`.
    ExamsEndMoved,
    /// `start`, `end`.
    ExamsRemoved,
    /// `from`, `to`.
    FinalExamMoved,
    /// `from`.
    FinalExamRemoved,
    /// `to`.
    FinalExamAdded,
    /// `from?`, `to?` (weeks).
    WeekTodayChanges,
    /// `from_phase`, `to_phase`.
    PhaseChanges,
}

impl ChangeCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeCode::NewCalendar => "new_calendar",
            ChangeCode::FirstClassMoved => "first_class_moved",
            ChangeCode::LastClassMoved => "last_class_moved",
            ChangeCode::BreakAdded => "break_added",
            ChangeCode::BreakRemoved => "break_removed",
            ChangeCode::ExamsEndMoved => "exams_end_moved",
            ChangeCode::ExamsRemoved => "exams_removed",
            ChangeCode::FinalExamMoved => "final_exam_moved",
            ChangeCode::FinalExamRemoved => "final_exam_removed",
            ChangeCode::FinalExamAdded => "final_exam_added",
            ChangeCode::WeekTodayChanges => "week_today_changes",
            ChangeCode::PhaseChanges => "phase_changes",
        }
    }
}

/// One line of "what accepting would change": a code and its params (like `EvidenceItem`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CalendarChange {
    pub code: ChangeCode,
    pub params: Vec<EvidenceParam>,
}

impl CalendarChange {
    fn new(code: ChangeCode) -> Self {
        CalendarChange {
            code,
            params: Vec::new(),
        }
    }

    fn with(mut self, key: &str, value: impl ToString) -> Self {
        self.params.push(EvidenceParam {
            key: key.to_string(),
            value: value.to_string(),
        });
        self
    }

    fn opt(self, key: &str, value: Option<impl ToString>) -> Self {
        match value {
            Some(value) => self.with(key, value),
            None => self,
        }
    }
}

/// PageLamp's own evidence to cross-check against (V8).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CrossChecks {
    /// The week-1 Monday fitted from the professor's materials, and from how many weeks.
    pub fit: Option<(NaiveDate, usize)>,
    /// The LMS course's start, when plausible.
    pub lms_course_start: Option<NaiveDate>,
    /// The earliest class event linked to the course that the last sync read: the first one of
    /// the term only near its start (`class_event_disagrees`).
    pub first_class_event: Option<NaiveDate>,
    /// Week-numbered material observations: (posting day, week).
    pub observations: Vec<(NaiveDate, u32)>,
    /// The reading weeks of the school's calendar (§6.4 anchor 5), when it has the course's
    /// session.
    pub school_reading_weeks: Vec<DateSpan>,
    /// Its first day of classes.
    pub school_first_class: Option<NaiveDate>,
    /// First and last classes and breaks the materials state in plain words, as PageLamp's own
    /// scan reads them (`scan::plain_statements`): what another reader must not have passed
    /// over.
    pub stated: Vec<ValidDate>,
    /// The schedule rows the scan reads in the same materials: their numbers must fit too.
    pub rows: Vec<ValidWeek>,
    /// What else their text shows: numbered weeks, days off, dates that can't be read.
    pub facts: Facts,
    /// The ends that the rows leave open: two lists may be the schedule, or something outside it
    /// may have the class (`lists::beside`).
    pub unclear: Unclear,
    /// Breaks and exams of the calendar in force whose words aren't read now
    /// (`ReadingInputs::kept`).
    pub kept: Vec<KeptDate>,
    /// What the materials with those words leave open.
    pub open_in_kept: Vec<NotShown>,
    /// The announcements that are read, and when they were posted.
    pub posted: BTreeMap<String, Timestamp>,
    /// Those that aren't read and say that there is no final exam (`ReadingInputs::no_exam_kept`).
    pub no_exam_kept: Vec<(DateEvidence, Timestamp)>,
    /// Those that the student turned down (`ReadingInputs::leave_out_refused`).
    pub no_exam_refused: BTreeSet<String>,
}

impl CrossChecks {
    /// Which of these days the newest announcement gives, if only announcements give the others: it
    /// is the proposal's own, next to the ones to choose from. (A week worked out from one date is
    /// none next to one that is written out.)
    fn newest(&self, options: &[AlternativeDate]) -> Option<usize> {
        let times = |day: &AlternativeDate| -> Vec<Option<Timestamp>> {
            let words = day.evidence.iter();
            let times = words.map(|words| self.posted.get(&words.material_id).copied());
            times.collect()
        };
        let times: Vec<_> = options.iter().map(times).collect();
        let last = |times: &Vec<Option<Timestamp>>| times.iter().flatten().max().copied();
        let latest = times.iter().filter_map(last).max()?;
        let mut newest = (0..options.len()).filter(|at| last(&times[*at]) == Some(latest));
        let (newest, None) = (newest.next()?, newest.next()) else {
            return None;
        };
        let mut others = times.iter().enumerate().filter(|(at, _)| *at != newest);
        let is_posted =
            |times: &[Option<Timestamp>]| !times.is_empty() && times.iter().all(Option::is_some);
        let is_written = |day: &AlternativeDate| !Field::from_kept(day).worked_out();
        let is_one = others.all(|(_, times)| is_posted(times))
            && (is_written(&options[newest]) || !options.iter().any(is_written));
        is_one.then_some(newest)
    }

    /// Puts the `newest` first. Whether there is such a one.
    fn newest_first(&self, options: &mut [AlternativeDate]) -> bool {
        let Some(newest) = self.newest(options) else {
            return false;
        };
        options[..=newest].rotate_right(1);
        true
    }
}

/// A break or an exam of the calendar in force, with its words, which aren't read now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptDate {
    pub kind: DateKind,
    pub date: AlternativeDate,
    /// The announcements that are read and were posted after its words: what one of them says
    /// takes its place. Next to a document or an older one it is one of two days to choose from.
    pub newer: Vec<String>,
}

impl KeptDate {
    fn is_older_than(&self, material_id: &String) -> bool {
        self.newer.contains(material_id)
    }
}

/// What the assembler needs besides the validated claims.
#[derive(Clone, Debug)]
pub struct AssembleInput<'a> {
    pub validated: &'a Validated,
    pub checks: CrossChecks,
    /// The calendar in force, if any (for `changes`).
    pub current: Option<&'a CourseCalendar>,
    /// Today's week and phase as the course shows them now.
    pub current_week: Option<u32>,
    pub current_phase: CoursePhase,
    pub today: NaiveDate,
    pub full_year: bool,
}

/// A proposal ready to store and show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assembled {
    pub calendar: CourseCalendar,
    pub dates: Vec<ProposedDate>,
    pub conflicts: Vec<CalendarConflict>,
    pub dropped: Vec<DropCount>,
    /// Many claims dropped, the week table dropped, or the stated term from another year.
    pub low_quality: bool,
    /// The school's reading weeks were known: the proposal has them, or the materials say
    /// otherwise.
    pub school_weeks_known: bool,
    /// What the materials leave open: the student compares the dates with them.
    pub not_shown: Vec<NotShown>,
    /// The materials show every part of it (nothing in `not_shown`), and there is no conflict
    /// and no other reading to choose between: "accept all that pass" may take it.
    pub passing: bool,
    /// V8 found disagreement: once accepted, the calendar is at most Medium.
    pub disagrees_with_notes: bool,
    pub resulting_week_today: Option<u32>,
    pub resulting_phase: CoursePhase,
    pub changes: Vec<CalendarChange>,
    /// See `CalendarChecks::off_when_read`.
    pub off_when_read: Vec<OffWhenRead>,
    /// The announcements that say there is no final exam, where the course had a day for one: they
    /// are newer than what gives it, so the calendar has none.
    pub no_final_exam: Vec<DateEvidence>,
    /// The days of the schedule's rows that have a class.
    pub class_days: Vec<NaiveDate>,
    /// What the calendar's numbers of the weeks come from.
    pub(super) said: Said,
}

/// The run as a whole failed (V10): the reader's output is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadOutput;

/// A row of the week table and the date it starts on.
type DatedRow<'a> = (NaiveDate, &'a ValidWeek);

/// Group candidate dates of one field (V9): the default and the other readings.
#[derive(Clone, Debug)]
struct Field {
    date: NaiveDate,
    end: Option<NaiveDate>,
    label: String,
    evidence: Vec<DateEvidence>,
    alternatives: Vec<AlternativeDate>,
    /// For a break: the words it comes from name one.
    named: bool,
    /// For a break worked out from one day in it: that day.
    day: Option<NaiveDate>,
    /// A reading week of the school's calendar that no material dates.
    from_institution: bool,
}

impl Field {
    /// A reading week only the school's calendar gives: shown as its own, without a quote.
    fn from_school(span: DateSpan) -> Field {
        Field {
            date: span.start,
            end: Some(span.end),
            label: String::new(),
            evidence: Vec::new(),
            alternatives: Vec::new(),
            named: true,
            day: None,
            from_institution: true,
        }
    }

    /// A date of the calendar in force, with its words.
    fn from_kept(kept: &AlternativeDate) -> Field {
        Field {
            date: kept.date,
            end: kept.end,
            label: kept.label.clone(),
            evidence: kept.evidence.clone(),
            alternatives: Vec::new(),
            named: true,
            day: None,
            from_institution: false,
        }
    }

    /// Its readings with the proposal's own day first, and whether it has one: the only day, of two
    /// announcements the newer one's, and else the one `in_force`.
    fn with_own_day(
        self,
        checks: &CrossChecks,
        in_force: Option<NaiveDate>,
    ) -> (Field, Option<NaiveDate>) {
        let mut options = self.options();
        let mut has_one = options.len() == 1 || checks.newest_first(&mut options);
        let is_in_force = |option: &AlternativeDate| Some(option.date) == in_force;
        if let Some(at) = options.iter().position(is_in_force).filter(|_| !has_one) {
            options[..=at].rotate_right(1);
            has_one = true;
        }
        let field = Field::from_options(options).unwrap_or(self);
        let own = has_one.then_some(field.date);
        (field, own)
    }

    /// Its readings with the one at `to` first.
    fn with_first(self, to: usize) -> Field {
        let mut options = self.options();
        options[..=to].rotate_right(1);
        match Field::from_options(options).filter(|_| to > 0) {
            Some(first) => Field {
                named: self.named,
                from_institution: self.from_institution,
                ..first
            },
            None => self,
        }
    }

    /// The first of these, with the others to choose from.
    fn from_options(mut options: Vec<AlternativeDate>) -> Option<Field> {
        let others = options.split_off(1.min(options.len()));
        Some(Field {
            alternatives: others,
            ..Field::from_kept(options.first()?)
        })
    }

    /// The date in force next to the ones that are read: it is the default, as the student has it.
    fn beside(mut self, read: Vec<AlternativeDate>) -> Field {
        for other in read {
            match self.has_days_of(&other) {
                // (It is read too, in other words.)
                true => self.evidence.extend(other.evidence),
                false => self.alternatives.push(other),
            }
        }
        self
    }

    /// A break in force next to the ones that are read about it, and the options where it is a
    /// question by itself: one of them is another week.
    fn beside_breaks(
        mut self,
        read: Vec<Field>,
        checks: &CrossChecks,
    ) -> (Field, Option<Vec<AlternativeDate>>) {
        let span = self.span();
        // (One of its days is no other break, nor is a week worked out from one of them.)
        let is_part = |read: &Field| {
            let says_less = read.is_day() || read.worked_out();
            !self.is_day() && says_less && read.overlaps(span)
        };
        let (parts, others): (Vec<Field>, Vec<Field>) = read.into_iter().partition(is_part);
        let words = parts.into_iter().flat_map(|part| part.evidence);
        self.evidence.extend(words);
        let is_apart = others.iter().any(|other| !other.overlaps(span));
        let own = self.beside(others.iter().flat_map(Field::options).collect());
        let mut options = own.options();
        checks.newest_first(&mut options);
        let mut own = Field::from_options(options.clone()).unwrap_or(own);
        let options = is_apart.then(|| {
            own.alternatives.clear();
            options
        });
        (own, options)
    }

    /// Whether this break has the day off as one of its own days. (A week worked out from a day
    /// doesn't say so.)
    fn takes_in(&self, day: &Field) -> bool {
        day.is_day() && self.overlaps(day.span()) && !self.worked_out()
    }

    fn is_day(&self) -> bool {
        self.date == self.span().end
    }

    fn is_week(&self) -> bool {
        weekdays(self.span()) >= LONG_BREAK_WEEKDAYS
    }

    fn has_days_of(&self, option: &AlternativeDate) -> bool {
        (self.date, self.end) == (option.date, option.end)
    }

    fn overlaps(&self, span: DateSpan) -> bool {
        self.date <= span.end && span.start <= self.span().end
    }

    fn break_kind(&self) -> BreakKind {
        match self.from_institution {
            true => BreakKind::ReadingWeek,
            false => break_kind(&self.label, self.span().start, self.span().end),
        }
    }

    /// Whether its words call it the term's week off, or it is the school's. (A reader's label
    /// may be another part of its words: "No classes October 19–23 (reading week)".)
    fn is_reading_week(&self) -> bool {
        let quotes = || {
            let mut quotes = self.evidence.iter().map(DateEvidence::words);
            weekdays(self.span()) >= LONG_BREAK_WEEKDAYS
                && quotes.any(|quote| wording::break_week(&quote).is_some())
        };
        self.break_kind() == BreakKind::ReadingWeek
            || wording::break_week(&self.label).is_some()
            || quotes()
    }

    /// A date only a row of the week table gives.
    fn from_row((date, row): DatedRow<'_>) -> Field {
        Field {
            date,
            end: None,
            label: String::new(),
            evidence: vec![row.evidence.clone()],
            alternatives: Vec::new(),
            named: true,
            day: None,
            from_institution: false,
        }
    }

    /// A break: a day in it, or the week one of its dates stands for, is no other reading of
    /// the days that are written out.
    fn from_breaks(group: Vec<&ValidDate>) -> Option<Field> {
        let written_out: Vec<DateSpan> = group
            .iter()
            .filter(|b| !b.evidence.derived && b.span().start < b.span().end)
            .map(|b| b.span())
            .collect();
        let (parts, whole): (Vec<&ValidDate>, Vec<&ValidDate>) = group.into_iter().partition(|b| {
            let (own, day) = (b.span(), b.end.is_none_or(|end| end == b.date));
            let within = |span: &DateSpan| {
                let overlaps = own.start <= span.end && span.start <= own.end;
                overlaps && (day || b.evidence.derived)
            };
            (day || b.evidence.derived) && written_out.iter().any(within)
        });
        let mut field = Field::from_dates(whole)?;
        field
            .evidence
            .extend(parts.iter().map(|b| b.evidence.clone()));
        field.named |= parts.iter().any(|b| b.named);
        Some(field)
    }

    /// Worked out from one date: no words write out its days.
    fn worked_out(&self) -> bool {
        self.evidence.iter().all(|evidence| evidence.derived)
    }

    fn span(&self) -> DateSpan {
        DateSpan {
            start: self.date,
            end: self.end.unwrap_or(self.date),
        }
    }

    /// The date with its quotes, for `proof`.
    fn shown(&self) -> (NaiveDate, &[DateEvidence]) {
        (self.date, &self.evidence)
    }

    /// The date and its other readings.
    fn readings(&self) -> impl Iterator<Item = NaiveDate> + '_ {
        iter::once(self.date).chain(self.alternatives.iter().map(|a| a.date))
    }

    fn from_dates(mut dates: Vec<&ValidDate>) -> Option<Field> {
        // The later-published material's reading is the default.
        dates.sort_by_key(|d| std::cmp::Reverse(d.published_at));
        let first = *dates.first()?;
        let mut field = Field {
            date: first.date,
            end: first.end,
            label: first.label.clone(),
            evidence: vec![first.evidence.clone()],
            alternatives: Vec::new(),
            named: dates.iter().any(|d| d.named),
            day: first.day,
            from_institution: false,
        };
        for other in &dates[1..] {
            if (other.date, other.end) == (field.date, field.end) {
                field.evidence.push(other.evidence.clone());
            } else if let Some(alt) = field
                .alternatives
                .iter_mut()
                .find(|a| (a.date, a.end) == (other.date, other.end))
            {
                alt.evidence.push(other.evidence.clone());
            } else {
                field.alternatives.push(AlternativeDate {
                    date: other.date,
                    end: other.end,
                    label: other.label.clone(),
                    evidence: vec![other.evidence.clone()],
                    numbered: None,
                    first_week_number: None,
                });
            }
        }
        Some(field)
    }

    /// The date and its other readings, to choose from.
    fn options(&self) -> Vec<AlternativeDate> {
        iter::once(self.as_option())
            .chain(self.alternatives.iter().cloned())
            .collect()
    }

    fn as_option(&self) -> AlternativeDate {
        AlternativeDate {
            date: self.date,
            end: self.end,
            label: self.label.clone(),
            evidence: self.evidence.clone(),
            numbered: None,
            first_week_number: None,
        }
    }

    fn proposed(&self, kind: DateKind, segment: u32) -> ProposedDate {
        ProposedDate {
            kind,
            segment,
            date: self.date,
            end: self.end,
            label: self.label.clone(),
            evidence: self.evidence.clone(),
            alternatives: self.alternatives.clone(),
            week: None,
            break_kind: None,
            numbered: None,
            from_institution: self.from_institution,
        }
    }
}

/// Assemble a proposal from `input.validated` (§7.6), or `BadOutput` (V10).
pub fn assemble(input: &AssembleInput<'_>) -> Result<Assembled, BadOutput> {
    let validated = input.validated;
    if validated.bad_output {
        return Err(BadOutput);
    }
    let mut dropped: BTreeMap<DropReason, u32> = validated
        .dropped
        .iter()
        .map(|d| (d.reason, d.count))
        .collect();
    let mut conflicts: Vec<CalendarConflict> = Vec::new();
    let mut not_shown: Vec<NotShown> = Vec::new();
    let mut dates_out: Vec<ProposedDate> = Vec::new();
    let of_kind = |kind: ClaimKind| -> Vec<&ValidDate> {
        validated.dates.iter().filter(|d| d.kind == kind).collect()
    };

    let stated_of = |kind: ClaimKind| -> Vec<&ValidDate> {
        let stated = input.checks.stated.iter();
        stated.filter(|d| d.kind == kind).collect()
    };

    // V5.
    for finding in &validated.another_year {
        let what = NotShown::new(NotShownCode::AnotherYear, 0);
        not_shown.push(what.with(vec![finding.evidence.clone()]));
    }
    if validated.stated_term_another_year {
        not_shown.push(NotShown::new(NotShownCode::AnotherYear, 0));
    }
    // A material of another year that the dates come from.
    let claims = validated.dates.iter().map(|date| &date.evidence);
    let used = claims.chain(validated.weeks.iter().map(|row| &row.evidence));
    for id in &validated.elsewhere {
        if let Some(evidence) = used.clone().find(|used| used.material_id == *id) {
            let what = NotShown::new(NotShownCode::AnotherYear, 0);
            not_shown.push(what.with(vec![evidence.clone()]));
        }
    }
    for evidence in &validated.without_year {
        let what = NotShown::new(NotShownCode::Year, 0);
        not_shown.push(what.with(vec![evidence.clone()]));
    }

    // Segments: first classes, clustered (dates within 3 weeks are one field, V9).
    let (of_every_course, mut firsts): (Vec<_>, Vec<_>) = of_kind(ClaimKind::FirstClass)
        .into_iter()
        .partition(|first| is_before_the_first_row(first, &validated.weeks));
    let by_row = firsts.is_empty();
    if by_row {
        firsts = stated_in_first_week(&stated_of(ClaimKind::FirstClass), &validated.weeks);
    }
    firsts.sort_by_key(|d| d.date);
    let mut first_fields: Vec<Field> = Vec::new();
    let mut cluster: Vec<&ValidDate> = Vec::new();
    for date in firsts {
        if let Some(last) = cluster.last()
            && days_between(last.date, date.date) > SEGMENT_GAP_DAYS
        {
            first_fields.extend(Field::from_dates(std::mem::take(&mut cluster)));
        }
        cluster.push(date);
    }
    first_fields.extend(Field::from_dates(cluster));
    // The other half's first class says nothing about this one's.
    let row = first_of_rows(&validated.weeks).filter(|_| !by_row && !of_every_course.is_empty());
    if let Some((row, _)) = row {
        let is_near = |own: &Field| days_between(own.date, row.date).abs() <= SEGMENT_GAP_DAYS;
        if !first_fields.iter().any(is_near) {
            first_fields.push(row);
            first_fields.sort_by_key(|field| field.date);
        }
    }
    // No words for it: the first dated week 0/1 row (V10 guarantees one).
    if first_fields.is_empty() {
        let (field, others) = first_of_rows(&validated.weeks).ok_or(BadOutput)?;
        // Materials that put their Week 1 in different weeks.
        if !others.is_empty() {
            let options = [vec![field.as_option()], others].concat();
            conflicts.push(conflict(DateKind::FirstClass, 0, options));
        }
        first_fields.push(field);
    }
    // A full-year table whose second half no claim starts: the rows show both halves.
    let halves = match first_fields.as_slice() {
        [only] => halves_of_table(only.date, validated),
        _ => None,
    };
    if let Some((_, second)) = halves {
        first_fields.push(Field::from_row(second));
    }
    if first_fields.len() > 2 {
        for extra in first_fields.split_off(2) {
            let options = vec![first_fields[1].as_option(), extra.as_option()];
            conflicts.push(conflict(DateKind::FirstClass, 1, options));
        }
    }

    // Last classes go to the segment they follow: the reader's, else what the materials state.
    let lasts = of_kind(ClaimKind::LastClass);
    let stated_lasts = stated_of(ClaimKind::LastClass);
    let last_fields_of = |firsts: &[Field]| -> Vec<Option<Field>> {
        let fields = (0..firsts.len()).map(|half| {
            let own = |dates: &[&ValidDate]| -> Option<Field> {
                let in_half = dates.iter().filter(|d| segment_in(firsts, d.date) == half);
                Field::from_dates(in_half.copied().collect())
            };
            own(&lasts).or_else(|| own(&stated_lasts))
        });
        fields.collect()
    };
    let mut last_fields = last_fields_of(&first_fields);
    // A second first class soon after the first is another reading of it, unless the first half
    // ends before it and something else is in the second one.
    if halves.is_none() && first_fields.len() > 1 {
        let in_second = |row: &ValidWeek| {
            let starts = row.starts_on;
            starts.is_some_and(|on| segment_in(&first_fields, on) == 1)
        };
        let shown = last_fields[0].is_some()
            && (last_fields[1].is_some() || validated.weeks.iter().any(in_second));
        let apart = days_between(first_fields[0].date, first_fields[1].date);
        if !shown && apart < FIRST_CLASSES_APART_DAYS {
            let mut options: Vec<_> = first_fields.iter().map(Field::as_option).collect();
            // A third one is another reading of it too: one question.
            conflicts.retain(|question| {
                let third = (question.kind, question.segment) == (DateKind::FirstClass, 1);
                for option in question.options.iter().filter(|_| third) {
                    if options.iter().all(|own| own.date != option.date) {
                        options.push(option.clone());
                    }
                }
                !third
            });
            conflicts.push(conflict(DateKind::FirstClass, 0, options));
            first_fields.truncate(1);
            last_fields = last_fields_of(&first_fields);
        }
    }
    let segment_of = |date: NaiveDate| segment_in(&first_fields, date);
    if let Some((first, _)) = halves {
        last_fields[0].get_or_insert_with(|| Field::from_row(first));
    }

    // What is in force stays in the proposal while only its words aren't read, unless a newer
    // announcement gives another day, or says that there is no final exam.
    let kept_of = |kind: DateKind| {
        input
            .checks
            .kept
            .iter()
            .filter(move |kept| kept.kind == kind)
    };
    let still_kept = |claims: ClaimKind, kind: DateKind| {
        let mut read = of_kind(claims).into_iter();
        // (One that says the day in force again takes nothing from it.)
        let is_another = |read: &ValidDate, kept: &KeptDate| {
            let days = (kept.date.date, kept.date.end);
            kept.is_older_than(&read.evidence.material_id) && (read.date, read.end) != days
        };
        let kept = kept_of(kind).next();
        kept.filter(|kept| !read.any(|read| is_another(read, kept)))
    };
    let with_kept = |claims: ClaimKind, kept: Option<&AlternativeDate>| match (
        Field::from_dates(of_kind(claims)),
        kept,
    ) {
        (Some(read), Some(kept)) => {
            let mut options = Field::from_kept(kept).beside(read.options()).options();
            input.checks.newest_first(&mut options);
            Field::from_options(options)
        }
        (read, kept) => read.or_else(|| kept.map(Field::from_kept)),
    };
    let kept_exams = still_kept(ClaimKind::ExamPeriod, DateKind::ExamPeriod);
    let exam_field = with_kept(ClaimKind::ExamPeriod, kept_exams.map(|kept| &kept.date));
    // "There is no final exam in this course": so it is, if nothing gave a day for it later. (What
    // has no time counts as older.)
    let is_last_word = |(none, posted): &(&DateEvidence, Timestamp)| {
        let is_older = |read: &&ValidDate| read.published_at.is_none_or(|read| read < *posted);
        of_kind(ClaimKind::FinalExam).iter().all(is_older)
            && kept_of(DateKind::FinalExam).all(|kept| kept.is_older_than(&none.material_id))
    };
    let final_in_force = input.current.and_then(|current| current.final_exam_on);
    let kept_final = still_kept(ClaimKind::FinalExam, DateKind::FinalExam).map(|kept| &kept.date);
    let final_field = with_kept(ClaimKind::FinalExam, kept_final);
    let had_one = final_field.is_some() || final_in_force.is_some();
    let no_final_exam = input.checks.facts.no_final_exam.iter().filter_map(|none| {
        let posted = input.checks.posted.get(&none.material_id);
        posted.map(|posted| (none, *posted))
    });
    let kept = input.checks.no_exam_kept.iter();
    // (What the student has answered doesn't take the exam away on a card about another date.)
    let is_refused = |none: &DateEvidence| {
        let refused = &input.checks.no_exam_refused;
        final_field.is_some() && final_in_force.is_some() && refused.contains(&none.material_id)
    };
    let no_final_exam: Vec<DateEvidence> = no_final_exam
        .chain(kept.map(|(none, posted)| (none, *posted)))
        .filter(|(none, _)| had_one && !is_refused(none))
        .filter(is_last_word)
        .map(|(none, _)| none.clone())
        .collect();
    let final_field = final_field
        .filter(|_| no_final_exam.is_empty())
        .map(|field| field.with_own_day(&input.checks, final_in_force));
    // (The student chooses one of two days, whichever is the proposal's.)
    let (final_field, final_exam_on) = final_field.unzip();
    let all_rows: Vec<&ValidWeek> = validated.weeks.iter().chain(&input.checks.rows).collect();
    let loose = Loose::of(&all_rows, &input.checks.facts);
    let exams_from = exam_field.as_ref().or(final_field.as_ref());
    let exams_from = exams_from.map(|exams| exams.date);
    let unclear = input.checks.unclear.or(loose.leaves_open(exams_from));
    // No words for the last class: the last row of a schedule that runs to the exams.
    if let Some(last @ None) = last_fields.last_mut()
        && let Some(exams) = &exam_field
        && !unclear.last
        && let Some(on) = last_before_exams(
            &all_rows,
            &input.checks.facts,
            (exams.span(), &exams.evidence),
        )
    {
        let mut rows = all_rows.iter().filter(|row| !row.beside);
        let row = rows.find(|row| row.starts_on == Some(on));
        *last = row.map(|row| Field::from_row((on, row)));
    }

    // Breaks: overlapping spans are one field (V9: identical ones merge, different ones are
    // alternatives, the later-published default); over-long ones are dropped (V7, by itself).
    let (mut weeks, table_ok) = check_weeks(&weeks_of_schedule(&validated.weeks));
    let mut break_claims = of_kind(ClaimKind::Break);
    // A break row states one where no claim does (not from a table that was dropped).
    break_claims.extend(validated.row_breaks.iter().filter(|_| table_ok));
    break_claims.sort_by_key(|d| d.date);
    let mut break_groups: Vec<(NaiveDate, NaiveDate, Vec<&ValidDate>)> = Vec::new();
    for claim in break_claims {
        let span = (claim.date, claim.end.unwrap_or(claim.date));
        // "Week 1 | Sep 7 | Labour Day": a day off before the first class is none of the course.
        let days_off = weekdays(claim.span()) < LONG_BREAK_WEEKDAYS;
        if (by_row || days_off) && span.1 < first_fields[0].date {
            continue;
        }
        if is_too_long(claim) {
            *dropped.entry(DropReason::Inconsistent).or_default() += 1;
            continue;
        }
        match break_groups
            .iter_mut()
            .find(|(start, end, _)| span.0 <= *end && *start <= span.1)
        {
            Some((start, end, group)) => {
                *start = (*start).min(span.0);
                *end = (*end).max(span.1);
                group.push(claim);
            }
            None => break_groups.push((span.0, span.1, vec![claim])),
        }
    }
    let mut break_fields: Vec<Field> = break_groups
        .into_iter()
        .filter_map(|(_, _, group)| Field::from_breaks(group))
        .collect();
    for field in &mut break_fields {
        let span = field.span();
        let confirms =
            |row: &&ValidDate| table_ok && row.date <= span.end && span.start <= row.span().end;
        for row in validated.confirming_rows.iter().filter(confirms) {
            field.evidence.push(row.evidence.clone());
            field.named |= row.named;
        }
    }
    let first_day = first_fields[0].date;
    // (Not known while the last half has none.)
    let last_day = last_fields.last().and_then(Option::as_ref).map(|f| f.date);
    let is_inside =
        |span: DateSpan| span.start >= first_day && last_day.is_none_or(|last| span.end <= last);

    // Those in force whose words aren't read stay, unless the week moved, each with what is read
    // about it. (Two of them are two: the student has both.)
    let not_read = kept_of(DateKind::BreakSpan).map(|kept| (kept, Field::from_kept(&kept.date)));
    let not_read: Vec<(&KeptDate, Field)> = not_read.collect();
    let is_about = |read: &Field, own: &Field| {
        segment_of(read.date) == segment_of(own.date)
            && (read.overlaps(own.span()) || same_break(read, own))
    };
    let is_a_break_in_force = |day: &AlternativeDate| {
        let mut breaks = input.current.iter().flat_map(|now| &now.breaks);
        breaks.any(|off| off.span == Field::from_kept(day).span())
    };
    let is_in_force = |read: &Field| read.options().iter().any(is_a_break_in_force);
    let stays = |words: &KeptDate, own: &Field| {
        let read = of_kind(ClaimKind::Break).into_iter();
        let mut newer = read
            .chain(stated_of(ClaimKind::Break))
            .filter(|read| words.is_older_than(&read.evidence.material_id))
            .filter_map(|read| Field::from_dates(vec![read]));
        let is_moved = newer.any(|read| {
            let has_all_of_it = read.date <= own.date && own.span().end <= read.span().end;
            // (Next to two weeks in force it doesn't say which one it moves, and a "Reading week"
            // can come beside a "Fall break" or a week without a name.)
            let is_one = || {
                let in_force = break_fields.iter().filter(|field| is_in_force(field));
                let all = not_read.iter().map(|(_, own)| own).chain(in_force);
                all.filter(|own| own.is_week() && is_about(&read, own))
                    .count()
                    == 1
            };
            let moves = same_break(&read, own) && has_the_same_name(&read, own) && is_one();
            is_about(&read, own)
                && read.span() != own.span()
                // (A week worked out from one date of it says less than the one in force.)
                && !(read.overlaps(own.span()) && read.worked_out())
                && (has_all_of_it || moves)
        });
        // (Days off can come after the last class, a reading week can't.)
        let is_inside = match &exam_field {
            Some(exams) if !own.is_week() => {
                own.date >= first_day && own.span().end <= exams.span().end
            }
            _ => is_inside(own.span()),
        };
        is_inside && !is_moved && !break_fields.iter().any(|read| read.takes_in(own))
    };
    let mut in_force: Vec<(Field, Vec<Field>)> = not_read
        .iter()
        .filter(|(words, own)| stays(words, own))
        .map(|(_, own)| (own.clone(), Vec::new()))
        .collect();
    // What is read goes to the nearest one that it is about, or that another one like it went to.
    // (Not if one in force that is read is nearer, or it is that one.)
    while let Some((at, to)) = break_fields.iter().enumerate().find_map(|(at, read)| {
        let apart = |own: &Field| is_about(read, own).then(|| days_apart(read, own));
        let is_read = break_fields.iter().filter(|field| is_in_force(field));
        let nearest = in_force
            .iter()
            .enumerate()
            .filter_map(|(to, (own, others))| {
                let apart = iter::once(own).chain(others).filter_map(apart).min();
                apart.map(|apart| (apart, to))
            });
        let (nearest, to) = nearest.min()?;
        let is_nearest = is_read.filter_map(apart).all(|other| nearest <= other);
        is_nearest.then_some((at, to))
    }) {
        in_force[to].1.push(break_fields.remove(at));
    }

    // One break read twice: the days a claim writes out stay, and the student chooses.
    let rank = |field: &Field| {
        let row = |b: &ValidDate| field.evidence.contains(&b.evidence);
        (field.worked_out(), validated.row_breaks.iter().any(row))
    };
    let mut read_twice: Vec<Vec<Field>> = Vec::new();
    for field in break_fields {
        let same = read_twice.iter_mut().find(|fields| {
            let other = &fields[0];
            segment_of(other.date) == segment_of(field.date) && same_break(other, &field)
        });
        match same {
            Some(fields) if rank(&field) < rank(&fields[0]) => fields.insert(0, field),
            Some(fields) => fields.push(field),
            None => read_twice.push(vec![field]),
        }
    }
    let mut kept: Vec<Field> = Vec::new();
    for mut fields in read_twice {
        // Of those that are written out, the newest announcement's is the proposal's own, else the
        // one in force.
        let best = rank(&fields[0]);
        fields.sort_by_key(|field| rank(field) != best);
        let equal = fields.iter().filter(|field| rank(field) == best);
        let equal = equal.enumerate().flat_map(|(at, field)| {
            let options = field.options().into_iter().enumerate();
            options.map(move |(to, option)| ((at, to), option))
        });
        let (places, equal): (Vec<(usize, usize)>, Vec<AlternativeDate>) = equal.unzip();
        let own = input.checks.newest(&equal);
        let own = own.or_else(|| equal.iter().position(is_a_break_in_force));
        let (at, to) = own.map_or((0, 0), |own| places[own]);
        let mut own = fields.remove(at);
        if !fields.is_empty() {
            own = own.with_first(to);
            let others = mem::take(&mut own.alternatives).into_iter();
            let others = others.chain(fields.iter().flat_map(Field::options));
            let options = iter::once(own.as_option()).chain(others).collect();
            let half = segment_of(own.date);
            conflicts.push(conflict(DateKind::BreakSpan, half, options));
        }
        kept.push(own);
    }
    for (own, read) in in_force {
        let half = segment_of(own.date);
        let (own, options) = own.beside_breaks(read, &input.checks);
        conflicts.extend(options.map(|options| conflict(DateKind::BreakSpan, half, options)));
        kept.push(own);
    }
    // Breaks the materials state in plain words that the reader passed over: added, unless it
    // read the same break on other days.
    for stated in stated_of(ClaimKind::Break) {
        let Some(field) = Field::from_dates(vec![stated]) else {
            continue;
        };
        let span = field.span();
        let weeks = (0..=days_between(span.start, span.end).clamp(0, super::MAX_BREAK_DAYS) / 7
            + 1)
            .map(|week| add_days(monday_of(span.start), 7 * week))
            .filter(|monday| makes_break_week(&span, *monday));
        let passed_over = weeks.into_iter().any(|monday| {
            !kept
                .iter()
                .any(|field| makes_break_week(&field.span(), monday))
        });
        let read = kept.iter().flat_map(|field| &field.alternatives);
        let read = read
            .chain(conflicts.iter().flat_map(|c| &c.options))
            .any(|option| (option.date, option.end) == (stated.date, stated.end));
        if !passed_over || read || !is_inside(span) || is_too_long(stated) {
            continue;
        }
        let half = segment_of(field.date);
        let same = kept.iter().find(|own| {
            segment_of(own.date) == half && (own.overlaps(span) || same_break(own, &field))
        });
        match same {
            Some(own) => {
                let options = vec![own.as_option(), field.as_option()];
                conflicts.push(conflict(DateKind::BreakSpan, half, options));
            }
            None => kept.push(field),
        }
    }
    kept.sort_by_key(|field| field.date);
    let mut break_fields = kept;
    let school = school_weeks(
        &input.checks.school_reading_weeks,
        (&first_fields, &last_fields, &break_fields),
        exam_field.as_ref(),
        (&all_rows, &input.checks.facts),
    );
    for (_, class) in &school.with_class {
        let half = segment_of(class.on);
        let what = NotShown::new(NotShownCode::ClassInReadingWeek, half).on(class.on);
        not_shown.push(what.with(vec![class.evidence.clone()]));
    }

    // V7, by itself: an over-long exam period is dropped.
    let exam_field = exam_field.filter(|exam| {
        let long = exam
            .end
            .is_some_and(|end| days_between(exam.date, end) + 1 > MAX_EXAM_DAYS);
        if long {
            *dropped.entry(DropReason::Inconsistent).or_default() += 1;
        }
        !long
    });

    // The week table: one restart allowed (segment 2), one row a calendar week.
    if !table_ok {
        *dropped.entry(DropReason::TableDropped).or_default() +=
            u32::try_from(validated.weeks.len()).unwrap_or(u32::MAX);
    }

    // The weeks whose number the text gives right beside a date, whoever read it.
    let marks: Vec<Row> = marked_weeks(&input.checks);
    // One day of a "break" stands for its week where the numbers around it leave a week out;
    // elsewhere the day stays, and the student chooses.
    let mut starts: Vec<NaiveDate> = break_fields.iter().map(|b| monday_of(b.date)).collect();
    for week in &school.added {
        if !starts.contains(&monday_of(week.start)) {
            starts.push(monday_of(week.start));
        }
    }
    let leaves_out = |break_week: NaiveDate| {
        let half = segment_of(break_week);
        let rows = || {
            let rows = weeks.iter().map(row_of).chain(marks.iter().copied());
            rows.filter_map(|row| Some((row.stated?.monday, i64::from(row.number))))
                .filter(|(monday, _)| segment_of(*monday) == half)
        };
        let before = rows().filter(|(monday, _)| *monday < break_week).max();
        let after = rows().filter(|(monday, _)| *monday > break_week).min();
        before
            .zip(after)
            .is_some_and(|((from, first), (to, next))| {
                let others = starts.iter().filter(|on| from < **on && **on < to).count() as i64 - 1;
                days_between(from, to) / 7 - (next - first) > others
            })
    };
    for field in &mut break_fields {
        let (half, span) = (segment_of(field.date), field.span());
        let is_week = leaves_out(monday_of(span.start));
        if let Some(day) = field.day.filter(|_| field.worked_out() && !is_week) {
            let week = field.as_option();
            (field.date, field.end) = (day, None);
            field.evidence.iter_mut().for_each(|e| e.derived = false);
            let options = vec![field.as_option(), week];
            conflicts.push(conflict(DateKind::BreakSpan, half, options));
        }
    }

    break_fields.extend(school.added.iter().copied().map(Field::from_school));
    break_fields.sort_by_key(|field| field.date);

    // Breaks, and segments with their first week numbers, as the table numbers them.
    let mut breaks: Vec<CalendarBreak> = break_fields
        .iter()
        .map(|field| CalendarBreak {
            kind: field.break_kind(),
            span: field.span(),
            numbered: false,
            label: field.label.clone(),
        })
        .collect();
    let of_the_school = break_fields.iter().filter(|field| field.from_institution);
    let schools: Vec<DateSpan> = of_the_school.map(Field::span).collect();
    let mut segments: Vec<TeachingSegment> = first_fields
        .iter()
        .zip(&last_fields)
        .map(|(first, last)| TeachingSegment {
            first_class: first.date,
            last_class: last.as_ref().map(|f| f.date),
            first_week_number: 1,
        })
        .collect();
    let rows_of = |weeks: &[ValidWeek]| -> Vec<Row> {
        let mut rows: Vec<Row> = weeks.iter().map(row_of).collect();
        for mark in &marks {
            let key = |row: &Row| (row.number, row.stated.map(|stated| stated.monday));
            if !rows.iter().any(|row| key(row) == key(mark)) {
                rows.push(*mark);
            }
        }
        rows
    };
    // Dates that only occur in the rows' words are the weeks' where all of them fit the count.
    let in_words =
        |row: &ValidWeek| row.starts_on.is_some() && !row.own_date && !row.evidence.derived;
    let mut rows = rows_of(&weeks);
    if weeks.iter().any(in_words) {
        let table = Table {
            halves: &segments,
            breaks: &breaks,
            schools: &schools,
            rows: &rows,
            noted: &validated.noted_breaks,
            restarts: input.checks.facts.restarts,
        };
        if !table.solve().fits {
            for row in weeks.iter_mut().filter(|row| in_words(row)) {
                (row.starts_on, row.monday) = (None, None);
            }
            rows = rows_of(&weeks);
        }
    }
    let table = Table {
        halves: &segments,
        breaks: &breaks,
        schools: &schools,
        rows: &rows,
        noted: &validated.noted_breaks,
        restarts: input.checks.facts.restarts,
    };
    let numbering = table.numbers();
    for field in &break_fields {
        if !field.named {
            let what = NotShown::new(NotShownCode::BreakNotStated, segment_of(field.date));
            not_shown.push(what.during(field.span()).with(field.evidence.clone()));
        }
    }
    ask_about_rows(
        &table,
        |monday| table.number(&numbering, monday),
        &all_rows,
        (&first_fields, &last_fields, &break_fields),
        &mut conflicts,
    );
    ask_about_loose_rows(
        &loose,
        &input.checks.facts,
        (&first_fields, &last_fields, exams_from),
        &mut conflicts,
    );
    // A first or last class the materials state in plain words, on another day than the
    // reader's. And the day for every course, where the schedule's first row goes before it.
    let stated = input.checks.stated.iter();
    for stated in stated.chain(of_every_course.iter().copied()) {
        let half = segment_of(stated.date);
        let (kind, own) = match stated.kind {
            ClaimKind::FirstClass => (DateKind::FirstClass, Some(&first_fields[half])),
            ClaimKind::LastClass => (DateKind::LastClass, last_fields[half].as_ref()),
            _ => continue,
        };
        let read = first_fields
            .iter()
            .chain(last_fields.iter().flatten())
            .any(|field| field.readings().any(|date| date == stated.date));
        let asked = conflicts.iter().any(|question| {
            let mut options = question.options.iter();
            question.kind == kind && options.any(|option| option.date == stated.date)
        });
        if let Some(own) = own.filter(|_| !read && !asked)
            && let Some(other) = Field::from_dates(vec![stated])
        {
            let options = vec![own.as_option(), other.as_option()];
            conflicts.push(conflict(kind, half, options));
        }
    }
    let claimed = Claimed {
        table: &table,
        numbering: &numbering,
        classes: first_fields
            .iter()
            .zip(&last_fields)
            .map(|(first, last)| {
                let last = last.as_ref();
                [Some(first.shown()), last.map(Field::shown)]
            })
            .collect(),
        breaks: break_fields
            .iter()
            .map(|field| (field.span(), field.evidence.as_slice()))
            .collect(),
        half_missing: input.full_year && first_fields.len() < 2,
        exam_period: exam_field
            .as_ref()
            .map(|field| (field.span(), field.evidence.as_slice())),
        final_exam: final_field.as_ref().map(Field::shown),
        rows: all_rows,
        unclear,
        facts: &input.checks.facts,
    };
    not_shown.extend(claimed.not_shown());
    // An exam weeks before the last class is another one, or another day about it. (One that is
    // listed for its year is in none of these weeks.)
    let exam = final_field.as_ref();
    let last = last_fields.last().and_then(Option::as_ref);
    if let Some((exam, last)) = exam.zip(last)
        && days_between(exam.date, last.date) > TO_EXAMS_DAYS
        && !not_shown.iter().any(|what| {
            let of_year = [NotShownCode::Year, NotShownCode::AnotherYear];
            of_year.contains(&what.code) && what.is_about(&exam.evidence)
        })
    {
        let what = NotShown::new(NotShownCode::FinalExam, 0);
        not_shown.push(what.on(exam.date).with(exam.evidence.clone()));
    }
    let places = [NotShownCode::DaysOff, NotShownCode::WeekDoesNotFit];
    if !numbering.fits && !not_shown.iter().any(|what| places.contains(&what.code)) {
        not_shown.push(NotShown::new(NotShownCode::WeekNumbers, 0));
    }
    for (calendar_break, numbered) in breaks.iter_mut().zip(&numbering.numbered) {
        calendar_break.numbered = *numbered;
    }
    for (segment, number) in segments.iter_mut().zip(&numbering.first) {
        segment.first_week_number = *number;
    }
    // A date worked out for a row that the calendar numbers otherwise is left out.
    let counted = resolution_of_parts(&segments, &breaks);
    for row in &mut weeks {
        if row.evidence.derived
            && let Some(monday) = row.monday
            && teaching_week_on(&counted, monday) != Some(row.week)
        {
            row.starts_on = None;
            row.monday = None;
        }
    }

    // V7 between claims: dates that can't be one course's.
    let mut dont_fit = |half: usize, fields: &[&Field]| {
        let mut what = NotShown::new(NotShownCode::DatesDontFit, half);
        if let Some(last) = fields.last() {
            what = what.during(last.span());
        }
        let evidence = fields.iter().flat_map(|field| field.evidence.clone());
        not_shown.push(what.with(evidence.collect()));
    };
    for (index, (first, last)) in first_fields.iter().zip(&last_fields).enumerate() {
        let Some(last) = last else { continue };
        let weeks_long = (days_between(first.date, last.date) + 1 + 6) / 7;
        if last.date <= first.date || !(MIN_SEGMENT_WEEKS..=MAX_SEGMENT_WEEKS).contains(&weeks_long)
        {
            dont_fit(index, &[first, last]);
        }
    }
    let course_last = last_fields.iter().rev().flatten().next();
    if let Some(last) = course_last
        && (days_between(first_fields[0].date, last.date) + 1 + 6) / 7 > MAX_COURSE_WEEKS
    {
        dont_fit(segments.len() - 1, &[&first_fields[0], last]);
    }
    if let (Some(exam), Some(last)) = (&exam_field, course_last) {
        let start_after_last = days_between(last.date, exam.date);
        if !EXAMS_FROM_LAST_CLASS.contains(&start_after_last) || exam.span().end < last.date {
            dont_fit(last_fields.len() - 1, &[last, exam]);
        }
    }
    if let (Some(final_exam), Some(exam)) = (&final_field, &exam_field)
        && !exam.span().contains(final_exam.date)
    {
        dont_fit(0, &[exam, final_exam]);
    }
    let course_span = DateSpan {
        start: segments[0].first_class,
        end: exam_field
            .as_ref()
            .and_then(|e| e.end)
            .or(course_last.map(|l| l.date))
            .unwrap_or(NaiveDate::MAX),
    };
    let mut long_breaks: Vec<&Field> = Vec::new();
    for (field, calendar_break) in break_fields.iter().zip(&breaks) {
        let span = field.span();
        // The classes go on after a reading week: not after the last one.
        let last = course_last.filter(|_| calendar_break.kind == BreakKind::ReadingWeek);
        if !(course_span.contains(span.start) && course_span.contains(span.end)) {
            dont_fit(0, &[field]);
        } else if let Some(last) = last.filter(|last| last.date < span.start) {
            dont_fit(0, &[last, field]);
        }
        if weekdays(span) >= LONG_BREAK_WEEKDAYS {
            long_breaks.push(field);
        }
        let classes = first_fields.iter().chain(last_fields.iter().flatten());
        for class in classes.filter(|class| span.contains(class.date)) {
            dont_fit(0, &[class, field]);
        }
    }
    if long_breaks.len() > MAX_LONG_BREAKS {
        dont_fit(0, &long_breaks);
    }

    let calendar = CourseCalendar {
        segments,
        breaks,
        exam_period: exam_field.as_ref().map(|e| DateSpan {
            start: e.date,
            end: e.end.unwrap_or(e.date),
        }),
        final_exam_on: final_exam_on.flatten(),
        weeks: weeks
            .iter()
            .filter_map(|w| {
                Some(CalendarWeek {
                    number: w.week,
                    starts_on: w.starts_on?,
                    topic: w.topic.clone(),
                })
            })
            .collect(),
    };

    // V8 cross-checks.
    let term = resolution_of(&calendar);
    let week_one = term.week_one_monday.unwrap_or(input.today);
    let mut disagrees = false;
    let first_option = || vec![first_fields[0].as_option()];
    let observations: Vec<Observation> = input
        .checks
        .observations
        .iter()
        .map(|&(day, week)| Observation {
            day,
            week,
            early: 0,
        })
        .collect();
    // Week 1 is the school's own: a post of a Thursday or Friday that names the next week is next
    // week's material. (Not for a start at Week 0: the professor may count from 1.)
    let first = &calendar.segments[0];
    let certain = first.first_week_number == 1
        && input
            .checks
            .school_first_class
            .is_some_and(|school| week_one_monday(school) == week_one_monday(first.first_class));
    if let Some((fit_monday, fit_weeks)) = input.checks.fit
        && fit_weeks >= MIN_FIT_WEEKS
        // The fit knows no breaks: after a reading week it is a week late, so the calendar's
        // own breaks count first.
        && let Some(fit_monday) = week_one_in_term(fit_monday, &observations, &term, None, certain)
        && days_between(week_one, fit_monday).abs() >= FIT_DISAGREE_DAYS
    {
        disagrees = true;
        conflicts.push(CalendarConflict {
            code: ConflictCode::DisagreesWithNotes,
            kind: DateKind::FirstClass,
            segment: 0,
            options: [first_option(), vec![own_option(fit_monday)]].concat(),
        });
    }
    if let Some(start) = input.checks.lms_course_start {
        let offset = days_between(start, calendar.segments[0].first_class);
        if !(-LMS_BEFORE_DAYS..=LMS_AFTER_DAYS).contains(&offset) {
            conflicts.push(CalendarConflict {
                code: ConflictCode::DisagreesWithLmsDates,
                kind: DateKind::FirstClass,
                segment: 0,
                options: [first_option(), vec![own_option(start)]].concat(),
            });
        }
    }
    if let Some(event) = input.checks.first_class_event
        && class_event_disagrees(event, calendar.segments[0].first_class, input.today)
    {
        conflicts.push(CalendarConflict {
            code: ConflictCode::DisagreesWithClassEvent,
            kind: DateKind::FirstClass,
            segment: 0,
            options: [first_option(), vec![own_option(event)]].concat(),
        });
    }
    let samples: Vec<bool> = observations
        .iter()
        .filter_map(|o| {
            let expected = teaching_week_on(&term, o.day)?;
            Some(o.week == expected || o.week == expected + 1)
        })
        .collect();
    if samples.len() >= MIN_NOTE_SAMPLES
        && samples.iter().filter(|agrees| **agrees).count() * 2 < samples.len()
        && !conflicts
            .iter()
            .any(|c| c.code == ConflictCode::DisagreesWithNotes)
    {
        disagrees = true;
        not_shown.push(NotShown::new(NotShownCode::NotesDisagree, 0));
    }

    // A reading week the school's calendar puts elsewhere: shown beside the one proposed.
    for (own, week) in school.elsewhere {
        disagrees = true;
        let schools = Field::from_school(week).as_option();
        conflicts.push(CalendarConflict {
            code: ConflictCode::DiffersFromInstitutionCalendar,
            kind: DateKind::BreakSpan,
            segment: u32::try_from(segment_of(week.start)).unwrap_or(0),
            options: vec![own, schools],
        });
    }

    // What each answer makes of the week numbers: the table is counted again with it.
    let count = |halves: &[TeachingSegment], breaks: &[CalendarBreak]| {
        Table {
            halves,
            breaks,
            schools: &schools,
            rows: &rows,
            noted: &validated.noted_breaks,
            restarts: input.checks.facts.restarts,
        }
        .numbers()
    };
    for question in &mut conflicts {
        let half = question.segment as usize;
        count_options(question.kind, half, &mut question.options, &calendar, count);
    }
    for (half, field) in first_fields.iter_mut().enumerate() {
        let others = &mut field.alternatives;
        count_options(DateKind::FirstClass, half, others, &calendar, count);
    }

    // The proposal's dates, as the student reviews them.
    for (index, field) in first_fields.iter().enumerate() {
        let mut date = field.proposed(DateKind::FirstClass, u32::try_from(index).unwrap_or(0));
        let half = calendar.segments.get(index);
        date.week = half.map(|half| half.first_week_number);
        dates_out.push(date);
    }
    for (index, field) in last_fields.iter().enumerate() {
        if let Some(field) = field {
            dates_out.push(field.proposed(DateKind::LastClass, u32::try_from(index).unwrap_or(0)));
        }
    }
    for (field, calendar_break) in break_fields.iter().zip(&calendar.breaks) {
        let mut date = field.proposed(DateKind::BreakSpan, 0);
        date.break_kind = Some(calendar_break.kind);
        date.numbered = Some(calendar_break.numbered);
        dates_out.push(date);
    }
    if let Some(exam) = &exam_field {
        dates_out.push(exam.proposed(DateKind::ExamPeriod, 0));
    }
    if let Some(final_exam) = &final_field {
        dates_out.push(final_exam.proposed(DateKind::FinalExam, 0));
    }
    for row in &weeks {
        let Some(starts_on) = row.starts_on else {
            continue;
        };
        dates_out.push(ProposedDate {
            kind: DateKind::WeekStart,
            segment: 0,
            date: starts_on,
            end: None,
            label: String::new(),
            evidence: vec![row.evidence.clone()],
            alternatives: Vec::new(),
            week: Some(row.week),
            break_kind: None,
            numbered: None,
            from_institution: false,
        });
    }

    let rows_with_class = validated.weeks.iter().chain(&input.checks.rows);
    let rows_with_class = rows_with_class.filter(|row| row.own_date && has_class(row));
    let class_days = rows_with_class.filter_map(|row| row.starts_on).collect();

    // Today, if accepted.
    let ProposalOutcome {
        resulting_week_today,
        resulting_phase,
        changes,
    } = outcome_of(
        &calendar,
        &CurrentCalendar {
            calendar: input.current,
            week: input.current_week,
            phase: input.current_phase,
        },
        input.today,
        input.full_year,
    );

    let dropped: Vec<DropCount> = dropped
        .into_iter()
        .map(|(reason, count)| DropCount { reason, count })
        .collect();
    let lost: u32 = dropped.iter().map(|d| d.count).sum();
    let total = u32::try_from(validated.dates.len()).unwrap_or(u32::MAX) + lost;
    let low_quality = validated.table_dropped
        || !table_ok
        || validated.stated_term_another_year
        || (total > 0 && lost * 3 > total);
    // A doubt that a material raises stays as long as it gives one of the dates.
    let gives_one = |words: &DateEvidence| {
        let mut own = dates_out.iter().flat_map(|date| &date.evidence);
        own.any(|own| own.material_id == words.material_id)
    };
    let open = input.checks.open_in_kept.iter();
    not_shown.extend(
        open.filter(|what| what.evidence.iter().any(gives_one))
            .cloned(),
    );
    not_shown.sort_by_key(|what| (what.code, what.segment));
    not_shown.dedup();
    conflicts.sort_by_key(|c| (c.code, c.kind, c.segment));
    conflicts.dedup_by(|a, b| {
        a.code == b.code && a.kind == b.kind && a.segment == b.segment && a.options == b.options
    });
    Ok(Assembled {
        // Materials that disagree are the student's to choose between (V9), like a conflict.
        passing: conflicts.is_empty()
            && not_shown.is_empty()
            && !low_quality
            && dates_out.iter().all(|d| d.alternatives.is_empty())
            // (Where nothing is in force, the outline may give a day that this leaves out.)
            && (no_final_exam.is_empty() || input.current.is_some()),
        calendar,
        dates: dates_out,
        conflicts,
        dropped,
        low_quality,
        school_weeks_known: !input.checks.school_reading_weeks.is_empty(),
        off_when_read: Vec::new(),
        no_final_exam,
        not_shown,
        disagrees_with_notes: disagrees,
        resulting_week_today,
        resulting_phase,
        changes,
        class_days,
        said: Said {
            rows,
            noted: validated.noted_breaks.clone(),
            restarts: input.checks.facts.restarts,
        },
    })
}

/// The earliest day of the schedules.
fn first_day<'a>(rows: impl Iterator<Item = &'a ValidWeek>) -> Option<NaiveDate> {
    let stated = rows.filter(|row| !row.evidence.derived);
    stated.filter_map(|row| row.starts_on).min()
}

/// Whether a row is of the course's first half: also one of a second table that starts in the
/// same weeks as the first one (the lectures after the labs), from the `start` of both.
fn is_of_first_half(row: &ValidWeek, start: Option<NaiveDate>) -> bool {
    let near = |(on, start)| days_between(start, on) <= SEGMENT_GAP_DAYS;
    row.run == 0 || row.week <= 1 && row.starts_on.zip(start).is_some_and(near)
}

/// The first class by the schedules' Week 0 or 1: the earliest of its days in the materials,
/// and the other weeks they give (the newest material's is taken). A row that is only about a
/// day off isn't it, the next one is.
fn first_of_rows(weeks: &[ValidWeek]) -> Option<(Field, Vec<AlternativeDate>)> {
    let weeks: Vec<&ValidWeek> = weeks.iter().filter(|row| !row.beside).collect();
    let start = first_day(weeks.iter().copied());
    // A list of deadlines gives no first class, and beside a schedule's rows none of its own.
    let taught = |row: &&ValidWeek| row.work != Work::Only;
    let of = |row: &ValidWeek, first: bool| {
        let others = weeks.iter().copied().filter(taught);
        let mut same = others.filter(|other| {
            other.evidence.material_id == row.evidence.material_id && other.starts_on.is_some()
        });
        same.any(|other| !first || other.week <= 1)
    };
    let dated = || {
        let rows = weeks.iter().copied();
        let rows = rows.filter(|row| is_of_first_half(row, start));
        let rows = rows.filter(|row| taught(row) || of(row, false) && !of(row, true));
        rows.filter_map(|row| Some((row.starts_on?, row)))
    };
    // The row's own date comes before one in its words, and that before one worked out.
    let rank = |row: &ValidWeek| (row.evidence.derived, !row.own_date);
    let mut firsts: BTreeMap<&str, DatedRow<'_>> = BTreeMap::new();
    let best = dated()
        .filter(|(_, row)| row.week <= 1)
        .map(|(_, row)| rank(row))
        .min()?;
    for (date, row) in dated().filter(|(_, row)| row.week <= 1 && rank(row) == best) {
        let first = firsts
            .entry(&row.evidence.material_id)
            .or_insert((date, row));
        if date < first.0 {
            *first = (date, row);
        }
    }
    let newest = firsts
        .values()
        .min_by_key(|(date, row)| (std::cmp::Reverse(row.published_at), *date))?;
    let monday = newest.1.monday;
    let (same, others): (Vec<DatedRow<'_>>, Vec<DatedRow<'_>>) =
        firsts.values().partition(|(_, row)| row.monday == monday);
    let mut first = *same.iter().min_by_key(|(date, _)| *date)?;
    if is_day_off(first.1) {
        let material = &first.1.evidence.material_id;
        let after = dated().filter(|(date, row)| {
            row.evidence.material_id == *material && *date > first.0 && !is_day_off(row)
        });
        first = after.min_by_key(|(date, _)| *date).unwrap_or(first);
    }
    let others = others
        .into_iter()
        .map(|row| Field::from_row(row).as_option());
    Some((Field::from_row(first), others.collect()))
}

/// Whether a row's date is a day off ("Labour Day, no class").
fn is_day_off(row: &ValidWeek) -> bool {
    row.called_off
        .unwrap_or_else(|| wording::names_break(&row.evidence.words()) == Some(true))
}

/// The first classes the materials state in plain words, for a reader that gave none: where the
/// schedule's first row is in the same week, or there is none. (Else the student is asked about the
/// two days.)
fn stated_in_first_week<'a>(stated: &[&'a ValidDate], weeks: &[ValidWeek]) -> Vec<&'a ValidDate> {
    let Some(earliest) = stated.iter().map(|first| first.date).min() else {
        return Vec::new();
    };
    let same_week = first_of_rows(weeks)
        .is_none_or(|(row, _)| week_one_monday(row.date) == week_one_monday(earliest));
    stated.iter().copied().filter(|_| same_week).collect()
}

/// "First day of classes: September 3" is the day for every course: where the schedule's own first
/// row comes soon after it, the row is the course's. (The student is asked about the two days.)
fn is_before_the_first_row(first: &ValidDate, weeks: &[ValidWeek]) -> bool {
    let soon =
        |row: &Field| (1..=MAX_DAYS_TO_OWN_CLASS).contains(&days_between(first.date, row.date));
    forms::is_for_every_course(&first.evidence.words())
        && first_of_rows(weeks).is_some_and(|(row, _)| soon(&row))
}

/// The weeks that the text numbers right beside a date, and the scan's rows, for `numbering`.
/// A weekend opens one week or closes another: left out.
fn marked_weeks(checks: &CrossChecks) -> Vec<Row> {
    let marks = checks.facts.marks.iter().filter_map(|mark| {
        let [monday] = mark.mondays[..] else {
            return None;
        };
        mark.beside.then_some((mark.week, mark.on, monday))
    });
    // ("Sunday, December 6 (week 13)" in a list of deadlines.)
    let is_weekend = |row: &ValidWeek| {
        let day = row.starts_on.map(|day| day.weekday());
        matches!(day, Some(Weekday::Sat | Weekday::Sun))
    };
    let rows = checks.rows.iter();
    let rows = rows.filter(|row| row.own_date && !(row.beside && is_weekend(row)));
    let rows = rows.filter_map(|row| {
        let stated = row_of(row).stated?;
        Some((row.week, stated.on, stated.monday))
    });
    marks
        .chain(rows)
        .map(|(number, on, monday)| Row {
            number,
            restarted: false,
            stated: Some(Stated { on, monday }),
            week_off: None,
        })
        .collect()
}

/// Whether a break is longer than the dates form takes (V7).
fn is_too_long(found: &ValidDate) -> bool {
    let span = found.span();
    days_between(span.start, span.end) + 1 > super::MAX_BREAK_DAYS
}

/// The half a date is in: the last one whose first class isn't after it.
fn segment_in(firsts: &[Field], date: NaiveDate) -> usize {
    firsts.iter().rposition(|f| f.date <= date).unwrap_or(0)
}

/// The last row of the first half and the first of the second, when a table goes on for a full
/// year and no claim starts the second half: its dated rows leave a gap of weeks (the winter
/// break) with a half on each side, and the numbers go on or start again.
fn halves_of_table(
    first: NaiveDate,
    validated: &Validated,
) -> Option<(DatedRow<'_>, DatedRow<'_>)> {
    let mut rows: Vec<DatedRow<'_>> = validated
        .weeks
        .iter()
        .filter(|row| !row.evidence.derived && !row.beside)
        .filter_map(|row| Some((row.starts_on?, row)))
        .filter(|(date, _)| *date >= first)
        .collect();
    rows.sort_by_key(|(date, row)| (*date, row.week));
    let (end, _) = *rows.last()?;
    if days_between(first, end) < 7 * MAX_SEGMENT_WEEKS {
        return None;
    }
    let mut gaps = rows
        .windows(2)
        .filter(|pair| days_between(pair[0].0, pair[1].0) >= HALVES_APART_DAYS);
    let (Some(gap), None) = (gaps.next(), gaps.next()) else {
        return None;
    };
    let (last, next) = (gap[0], gap[1]);
    let goes_on = next.1.week == last.1.week + 1 || next.1.week <= 1;
    let half = |from, to| days_between(from, to) >= 7 * (MIN_SEGMENT_WEEKS - 1);
    (goes_on && half(first, last.0) && half(next.0, end)).then_some((last, next))
}

/// The numbers of a row, for `numbering`.
fn row_of(row: &ValidWeek) -> Row {
    Row {
        number: row.week,
        restarted: row.run > 0,
        stated: row
            .starts_on
            .zip(row.monday)
            .filter(|_| !row.evidence.derived)
            .map(|(on, monday)| Stated { on, monday }),
        week_off: row.week_off,
    }
}

/// Where a row of the schedule, the reader's or one PageLamp finds itself, gives another
/// reading than the calendar: a class during a break (one question a break, with every row that
/// speaks for classes), a first row in another week than the first class, a class after the
/// last one. A number that doesn't fit by itself is `proof`'s.
fn ask_about_rows(
    table: &Table<'_>,
    number: impl Fn(NaiveDate) -> Option<u32>,
    rows: &[&ValidWeek],
    (firsts, lasts, breaks): (&[Field], &[Option<Field>], &[Field]),
    conflicts: &mut Vec<CalendarConflict>,
) {
    let mut dated: Vec<(Stated, &ValidWeek)> = rows
        .iter()
        .filter_map(|row| Some((row_of(row).stated?, *row)))
        .collect();
    dated.sort_by_key(|(stated, _)| stated.on);
    // Only the schedule's own rows say when the classes are.
    dated.retain(|(_, row)| !row.beside);
    let half_of = |monday: NaiveDate| table.half_of(monday).unwrap_or(0);
    let option = |on: NaiveDate, row: &ValidWeek| Field::from_row((on, row)).as_option();
    for field in breaks {
        if weekdays(field.span()) < LONG_BREAK_WEEKDAYS {
            continue;
        }
        let mut doubted = field.as_option();
        let quotes = doubted.evidence.len();
        for (stated, row) in &dated {
            if row.week_off == Some(false)
                && field.span().contains(stated.on)
                && !doubted.evidence.contains(&row.evidence)
            {
                doubted.evidence.push(row.evidence.clone());
            }
        }
        if doubted.evidence.len() > quotes {
            let half = half_of(monday_of(field.date));
            conflicts.push(conflict(DateKind::BreakSpan, half, vec![doubted]));
        }
    }
    let start = dated.first().map(|(stated, _)| stated.on);
    let first = dated
        .iter()
        .find(|(_, row)| row.week <= 1 && is_of_first_half(row, start));
    if let Some((stated, row)) = first
        && stated.on != firsts[0].date
        && (number(stated.monday) != Some(row.week)
            || stated.monday < week_one_monday(firsts[0].date)
                && row.week_off == Some(false)
                && !is_day_off(row))
    {
        let options = vec![firsts[0].as_option(), option(stated.on, row)];
        conflicts.push(conflict(DateKind::FirstClass, 0, options));
    }
    for (half, last) in lasts.iter().enumerate() {
        let Some(last) = last else { continue };
        let next_half = firsts.get(half + 1).map(|next| monday_of(next.date));
        let is_exam =
            |row: &ValidWeek| super::forms::holds_final_exam(&row.evidence.words(), row.starts_on);
        let later = dated.iter().rfind(|(stated, row)| {
            row.kind == WeekKind::Teaching
                && row.work != Work::Only
                && !is_exam(row)
                && stated.on > last.date
                && next_half.is_none_or(|next| stated.monday < next)
        });
        if let Some((stated, row)) = later {
            let options = vec![last.as_option(), option(stated.on, row)];
            conflicts.push(conflict(DateKind::LastClass, half, options));
        }
    }
}

/// A dated row of the schedule without a week's number may have the first or the last class, or
/// be something else: the days to choose from, where no words say which it is.
fn ask_about_loose_rows(
    loose: &Loose<'_>,
    facts: &Facts,
    (firsts, lasts, exams): (&[Field], &[Option<Field>], Option<NaiveDate>),
    conflicts: &mut Vec<CalendarConflict>,
) {
    let mut ask = |kind: DateKind, half: usize, own: &Field, days: Vec<loose::Day<'_>>| {
        let is_stated = facts.stated_class(kind == DateKind::LastClass) == Some(own.date);
        if days.is_empty() || is_stated {
            return;
        }
        let mut options: BTreeMap<NaiveDate, AlternativeDate> = BTreeMap::new();
        for (date, evidence) in days.into_iter().filter(|(date, _)| *date != own.date) {
            let option = AlternativeDate {
                date,
                end: None,
                label: String::new(),
                evidence: vec![evidence.clone()],
                numbered: None,
                first_week_number: None,
            };
            options.entry(date).or_insert(option);
        }
        // One question for each end.
        let same = |asked: &&mut CalendarConflict| {
            asked.kind == kind && usize::try_from(asked.segment) == Ok(half)
        };
        match conflicts.iter_mut().find(same) {
            Some(asked) => {
                options.retain(|date, _| !asked.options.iter().any(|there| there.date == *date));
                asked.options.extend(options.into_values());
            }
            None => {
                let options = std::iter::once(own.as_option()).chain(options.into_values());
                conflicts.push(conflict(kind, half, options.collect()));
            }
        }
    };
    for (half, first) in firsts.iter().enumerate() {
        let days = loose.instead_of_first(first.date);
        ask(DateKind::FirstClass, half, first, days);
    }
    if let Some(Some(last)) = lasts.last() {
        let days = loose.instead_of_last(last.date, exams);
        ask(DateKind::LastClass, lasts.len() - 1, last, days);
    }
}

/// Gives each option of a question what the schedule counts with it in the calendar: whether a
/// break's week takes a number, or the number of a first class's week.
fn count_options(
    kind: DateKind,
    half: usize,
    options: &mut [AlternativeDate],
    calendar: &CourseCalendar,
    count: impl Fn(&[TeachingSegment], &[CalendarBreak]) -> Numbering,
) {
    let span = |option: &AlternativeDate| DateSpan {
        start: option.date,
        end: option.end.unwrap_or(option.date),
    };
    match kind {
        DateKind::FirstClass => {
            for option in options {
                let mut halves = calendar.segments.clone();
                let Some(asked) = halves.get_mut(half) else {
                    continue;
                };
                asked.first_class = option.date;
                let first = count(&halves, &calendar.breaks).first;
                option.first_week_number = first.get(half).copied();
            }
        }
        DateKind::BreakSpan => {
            let asked: Vec<DateSpan> = options.iter().map(span).collect();
            let mut breaks = calendar.breaks.clone();
            breaks.retain(|own| !asked.contains(&own.span));
            for (option, span) in options.iter_mut().zip(asked) {
                let chosen = CalendarBreak {
                    kind: BreakKind::ReadingWeek,
                    span,
                    numbered: false,
                    label: String::new(),
                };
                let with = [&breaks[..], &[chosen]].concat();
                option.numbered = count(&calendar.segments, &with).numbered.last().copied();
            }
        }
        _ => {}
    }
}

fn conflict(kind: DateKind, segment: usize, options: Vec<AlternativeDate>) -> CalendarConflict {
    CalendarConflict {
        code: ConflictCode::Inconsistent,
        kind,
        segment: u32::try_from(segment).unwrap_or(0),
        options,
    }
}

/// The reading weeks of the school's calendar that the proposal doesn't have.
#[derive(Debug, Default)]
struct SchoolWeeks {
    /// No words name it and no class is in it: it becomes the proposal's, as the school's.
    added: Vec<DateSpan>,
    /// The materials put the half's reading week elsewhere: that one, and the school's.
    elsewhere: Vec<(AlternativeDate, DateSpan)>,
    /// The materials have a class in it, and no number of that week shows how it counts.
    with_class: Vec<(DateSpan, DatedClass)>,
}

/// What the school's reading weeks are to a proposal, each by itself: only those inside a half
/// count, between its first and its last class (or the exams). A break of the proposal in the same
/// week is the same one; a day off in it isn't. It is taken only when the materials say nothing
/// about it and nothing against it: in doubt it stays out, and the place is listed.
fn school_weeks(
    weeks: &[DateSpan],
    (firsts, lasts, breaks): (&[Field], &[Option<Field>], &[Field]),
    exams: Option<&Field>,
    (rows, facts): (&[&ValidWeek], &Facts),
) -> SchoolWeeks {
    let overlaps = |a: &DateSpan, b: &DateSpan| a.start <= b.end && b.start <= a.end;
    let is_same = |own: &Field, week: &DateSpan| {
        let of_a_week = own.is_reading_week() || weekdays(own.span()) >= LONG_BREAK_WEEKDAYS;
        of_a_week && overlaps(&own.span(), week)
    };
    let mut found = SchoolWeeks::default();
    for week in weeks {
        let half = segment_in(firsts, week.start);
        let end = lasts[half].as_ref().or(exams).map(|field| field.date);
        let inside = within_classes(firsts[half].date, end, week);
        if !inside || breaks.iter().any(|own| is_same(own, week)) {
            continue;
        }
        let own = breaks
            .iter()
            .filter(|own| own.is_reading_week() && segment_in(firsts, own.date) == half)
            .filter(|own| !weeks.iter().any(|week| is_same(own, week)))
            .min_by_key(|own| days_between(own.date, week.start).abs());
        let has_class = || {
            let teaching =
                |row: &&&ValidWeek| row.kind == WeekKind::Teaching && row.week_off != Some(true);
            let mut stated = rows
                .iter()
                .filter(teaching)
                .filter_map(|row| row_of(row).stated);
            // The text may number a week that no reader gave as a row.
            let named_off = |mark: &WeekMark| {
                wording::names_days_off(&mark.evidence.words()).is_some_and(|named| named.own)
            };
            let mut numbered = facts.marks.iter().filter(|mark| !named_off(mark));
            stated.any(|row| week.contains(row.on) || makes_break_week(week, row.monday))
                || numbered.any(|mark| {
                    mark.has_class()
                        .is_some_and(|on| makes_break_week(week, on))
                })
        };
        // A class without a week number.
        let dated = || {
            let is_in = |on: NaiveDate| week.contains(on) || makes_break_week(week, monday_of(on));
            facts.dated_classes.iter().find(|class| is_in(class.on))
        };
        if let Some(own) = own {
            found.elsewhere.push((own.as_option(), *week));
        } else if !has_class() && !lists_class_in(week, half, rows, (firsts, lasts, breaks)) {
            match dated() {
                Some(class) => found.with_class.push((*week, class.clone())),
                None => found.added.push(*week),
            }
        }
    }
    found
}

/// Whether the table has a class in `week`, by the numbers of its rows alone: from the first to
/// the last class each calendar week has one ("Week 1" to "Week 13" in 13 weeks), or each that the
/// outline's own breaks leave. Without a last class, or with a number missing, it doesn't say so.
/// Rows that go on counting in the second half are counted through both.
fn lists_class_in(
    week: &DateSpan,
    half: usize,
    rows: &[&ValidWeek],
    (firsts, lasts, breaks): (&[Field], &[Option<Field>], &[Field]),
) -> bool {
    let rows: Vec<&ValidWeek> = rows.iter().copied().filter(|row| !row.beside).collect();
    let restarts = rows.iter().any(|row| row.run > 0);
    let (halves, run) = match restarts {
        true => (half..half + 1, half as u32),
        false => (0..firsts.len(), 0),
    };
    let mut mondays = Vec::new();
    let mut after = None;
    for half in halves {
        let Some(last) = &lasts[half] else {
            return false;
        };
        let start = week_one_monday(firsts[half].date);
        let weeks = days_between(start, monday_of(last.date)) / 7;
        mondays.extend((0..=weeks).map(|week| add_days(start, 7 * week)));
        after = mondays.last().copied();
    }
    // "Dec 9 (week 13): Final paper due" in a week after the last class is no week of classes.
    let is_after = |row: &ValidWeek| {
        let is_exam = || super::forms::holds_final_exam(&row.evidence.words(), row.starts_on);
        row.own_date && row.monday > after && (row.work != Work::No || is_exam())
    };
    let mut numbers: BTreeMap<u32, bool> = BTreeMap::new();
    for row in rows.iter().filter(|row| row.run == run && !is_after(row)) {
        *numbers.entry(row.week).or_default() |=
            row.kind == WeekKind::Teaching && row.week_off != Some(true);
    }
    let Some(first) = numbers.keys().next().copied().filter(|first| *first <= 1) else {
        return false;
    };
    // The outline's own weeks off have a row too, or no number: one that has both is counted.
    let has_row = |monday: &NaiveDate| {
        let mut of_run = rows.iter().filter(|row| row.run == run);
        of_run.any(|row| row.monday == Some(*monday))
    };
    let is_own = |monday: &NaiveDate| {
        if has_row(monday) {
            return false;
        }
        let mut own = breaks.iter().map(Field::span);
        own.any(|span| makes_break_week(&span, *monday))
    };
    let others: Vec<NaiveDate> = mondays.iter().copied().filter(|m| !is_own(m)).collect();
    let is_whole = |weeks: &Vec<NaiveDate>| {
        let mut of_weeks = first..first + weeks.len() as u32;
        of_weeks.all(|number| numbers.contains_key(&number))
    };
    let Some(weeks) = [mondays, others].into_iter().find(is_whole) else {
        return false;
    };
    let in_week = (first..)
        .zip(&weeks)
        .find(|(_, monday)| makes_break_week(week, **monday));
    in_week.is_some_and(|(number, _)| numbers[&number])
}

/// How many days lie between two breaks: none, if they overlap.
fn days_apart(a: &Field, b: &Field) -> i64 {
    let (one, other) = (a.span(), b.span());
    days_between(one.end.min(other.end), one.start.max(other.start)).max(0)
}

/// Whether two breaks of one half that don't overlap are one read twice: two weeks off by the
/// same name ("Reading week"), or a week worked out from one date beside one written out.
fn same_break(a: &Field, b: &Field) -> bool {
    let (one, other) = (a.span(), b.span());
    if weekdays(one).min(weekdays(other)) < LONG_BREAK_WEEKDAYS {
        return false;
    }
    let apart = days_between(one.end.min(other.end), one.start.max(other.start));
    let name = |field: &Field| field.label.trim().to_lowercase();
    let same_name = name(a) == name(b) || a.is_reading_week() && b.is_reading_week();
    if lists_both(a, b) {
        return false;
    }
    same_name && apart <= SAME_BREAK_DAYS
        || (a.worked_out() || b.worked_out()) && apart <= NEAR_BREAK_DAYS
}

/// Whether both breaks have a name, and the same one ("Reading week").
fn has_the_same_name(a: &Field, b: &Field) -> bool {
    let name = |field: &Field| {
        let quotes = field.evidence.iter().map(DateEvidence::words);
        let mut words = iter::once(field.label.clone()).chain(quotes);
        words.find_map(|words| wording::break_week(&words).map(str::to_lowercase))
    };
    name(a).is_some_and(|one| name(b) == Some(one))
}

/// Whether the material lists both breaks in one go ("Reading weeks: October 12–16 and November
/// 16–20").
fn lists_both(a: &Field, b: &Field) -> bool {
    let day = |field: &Field| (field.date.month(), field.date.day());
    let quotes = a.evidence.iter().chain(&b.evidence);
    quotes
        .filter_map(|evidence| evidence.quote.as_deref())
        .any(|quote| wording::lists_both(quote, day(a), day(b)))
}

/// The rows, without those of a list beside the schedule whose week the schedule doesn't have.
fn weeks_of_schedule(rows: &[ValidWeek]) -> Vec<ValidWeek> {
    let has = |row: &ValidWeek| {
        let mut own = rows
            .iter()
            .filter(|own| !own.beside && own.week == row.week);
        own.any(|own| own.monday.is_none() || own.monday == row.monday)
    };
    let of = rows.iter().filter(|row| !row.beside || has(row));
    of.cloned().collect()
}

/// The table's rows in date order, or none when the dated rows of one material break V7 (week
/// numbers increase with one restart allowed for a full-year course; one row a calendar week).
/// Rows that repeat a week (two lectures a week) are one, from the first of them. Tables of
/// several materials are put together week by week, from the one published last; a row that
/// puts a number or a calendar week elsewhere is left to `check_rows`. Rows without a date
/// follow, by week.
fn check_weeks(rows: &[ValidWeek]) -> (Vec<ValidWeek>, bool) {
    let mut materials: Vec<(Option<crate::model::Timestamp>, &str)> = rows
        .iter()
        .map(|row| (row.published_at, row.evidence.material_id.as_str()))
        .collect();
    materials.sort_by_key(|(published, id)| (std::cmp::Reverse(*published), *id));
    materials.dedup();
    let mut weeks: Vec<(NaiveDate, ValidWeek)> = Vec::new();
    let mut undated: Vec<ValidWeek> = Vec::new();
    for (_, material) in materials {
        let own = |row: &&ValidWeek| row.evidence.material_id == material;
        let Some(table) = dated_weeks(rows.iter().filter(own)) else {
            return (Vec::new(), false);
        };
        let earlier = weeks.len();
        for (monday, row) in table {
            let same_number = |other: &ValidWeek| other.week == row.week;
            if let Some((_, kept)) = weeks.iter_mut().find(|(other, _)| *other == monday) {
                if same_number(kept) {
                    kept.topic = join_topics(kept.topic.take(), row.topic.as_deref());
                }
            } else if !weeks[..earlier].iter().any(|(on, other)| {
                same_number(other) && days_between(*on, monday).abs() <= SAME_HALF_DAYS
            }) {
                weeks.push((monday, row));
            }
        }
        undated.extend(
            rows.iter()
                .filter(own)
                .filter(|r| r.starts_on.is_none())
                .cloned(),
        );
    }
    weeks.sort_by_key(|(monday, _)| *monday);
    undated.sort_by_key(|row| (row.run, row.week));
    let dated = weeks.into_iter().map(|(_, row)| row);
    (dated.chain(undated).collect(), true)
}

/// The dated rows of one material, one a calendar week, with their Mondays.
fn dated_weeks<'a>(
    rows: impl Iterator<Item = &'a ValidWeek>,
) -> Option<Vec<(NaiveDate, ValidWeek)>> {
    let mut sorted: Vec<(NaiveDate, NaiveDate, &ValidWeek)> = rows
        .filter_map(|row| Some((row.starts_on?, row.monday?, row)))
        .collect();
    sorted.sort_by_key(|(date, _, row)| (*date, row.week, row.evidence.derived));
    let mut dated: Vec<(NaiveDate, ValidWeek)> = Vec::new();
    for (date, monday, row) in sorted {
        if let Some((first_monday, kept)) = dated.last_mut()
            && kept.week == row.week
            && (*first_monday == monday
                || kept
                    .starts_on
                    .is_some_and(|first| days_between(first, date) < 7))
        {
            kept.topic = join_topics(kept.topic.take(), row.topic.as_deref());
            continue;
        }
        dated.push((monday, row.clone()));
    }
    let pairs = || dated.windows(2);
    let in_order = pairs().all(|pair| pair[0].0 < pair[1].0);
    let restarts = pairs()
        .filter(|pair| pair[1].1.week <= pair[0].1.week)
        .count();
    (in_order && restarts <= 1).then_some(dated)
}

/// The topics of a week's lectures, as one.
fn join_topics(first: Option<String>, second: Option<&str>) -> Option<String> {
    let Some(first) = first else {
        return second.map(str::to_string);
    };
    match second {
        Some(second)
            if !second.is_empty()
                && !first.contains(second)
                && first.chars().count() + second.chars().count() + 2 <= MAX_TOPIC_CHARS =>
        {
            Some(format!("{first}; {second}"))
        }
        _ => Some(first),
    }
}

/// What kind of break a label names (material text in any of the supported languages).
fn break_kind(label: &str, start: NaiveDate, end: NaiveDate) -> BreakKind {
    let label = label.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| label.contains(w));
    if has(&["winter break", "holiday break", "寒假"]) {
        BreakKind::WinterBreak
    } else if has(&[
        "reading week",
        "study break",
        "fall break",
        "reading break",
        "spring break",
        "阅读周",
        "閱讀週",
    ]) {
        BreakKind::ReadingWeek
    } else if weekdays(DateSpan { start, end }) <= 2 {
        BreakKind::Holiday
    } else {
        BreakKind::Other
    }
}

pub(super) fn weekdays(span: DateSpan) -> i64 {
    let days = days_between(span.start, span.end) + 1;
    (0..days.clamp(0, 400))
        .map(|i| add_days(span.start, i))
        .filter(|d| !matches!(d.weekday(), Weekday::Sat | Weekday::Sun))
        .count() as i64
}

/// An option from PageLamp's own evidence (no quote).
fn own_option(date: NaiveDate) -> AlternativeDate {
    AlternativeDate {
        date,
        end: None,
        label: String::new(),
        evidence: Vec::new(),
        numbered: None,
        first_week_number: None,
    }
}

/// The weeks that halves and breaks give.
fn resolution_of_parts(segments: &[TeachingSegment], breaks: &[CalendarBreak]) -> TermResolution {
    TermResolution {
        teaching: segments.to_vec(),
        breaks: breaks.to_vec(),
        ..TermResolution::default()
    }
}

/// The resolution a calendar gives (for phases and weeks).
pub fn resolution_of(calendar: &CourseCalendar) -> TermResolution {
    TermResolution {
        // Week 1, where the calendar numbers its first week otherwise ("Week 0").
        week_one_monday: calendar
            .segments
            .first()
            .map(|s| crate::term::same_session::week_one_of(s.first_class, s.first_week_number)),
        teaching: calendar.segments.clone(),
        breaks: calendar.breaks.clone(),
        exams_end: calendar.exam_period.map(|p| p.end),
        anchor: crate::term::TermAnchorSource::StudentConfirmed,
        anchor_confidence: Confidence::High,
        ..TermResolution::default()
    }
}

/// The calendar in force and what the course shows today under it.
#[derive(Clone, Copy, Debug)]
pub struct CurrentCalendar<'a> {
    pub calendar: Option<&'a CourseCalendar>,
    pub week: Option<u32>,
    pub phase: CoursePhase,
}

/// What accepting a proposal would mean today.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposalOutcome {
    pub resulting_week_today: Option<u32>,
    pub resulting_phase: CoursePhase,
    pub changes: Vec<CalendarChange>,
}

/// V8: whether the earliest class event disagrees with the proposed first class. One before it
/// always does. One after it only while the sync still holds the first classes: later in the term
/// the earliest event is simply last week's, and that the first ones are missing says nothing.
fn class_event_disagrees(event: NaiveDate, first_class: NaiveDate, today: NaiveDate) -> bool {
    let after = days_between(first_class, event);
    let holds_the_start = days_between(first_class, today) <= CLASS_EVENTS_KEPT_DAYS;
    after < -CLASS_EVENT_BEFORE_DAYS || (after > CLASS_EVENT_AFTER_DAYS && holds_the_start)
}

/// §7.6: today's week and phase under `calendar`, and what changes compared with `current`.
/// Recomputed whenever a proposal is shown, so it follows a calendar accepted meanwhile.
pub fn outcome_of(
    calendar: &CourseCalendar,
    current: &CurrentCalendar<'_>,
    today: NaiveDate,
    full_year: bool,
) -> ProposalOutcome {
    let state = phase_on(
        &resolution_of(calendar),
        Confidence::High,
        today,
        full_year,
        false,
        None,
    );
    ProposalOutcome {
        resulting_week_today: state.week,
        resulting_phase: state.phase,
        changes: changes(current, calendar, state.week, state.phase),
    }
}

fn changes(
    input: &CurrentCalendar<'_>,
    calendar: &CourseCalendar,
    week: Option<u32>,
    phase: CoursePhase,
) -> Vec<CalendarChange> {
    let mut out = Vec::new();
    match input.calendar {
        None => out.push(CalendarChange::new(ChangeCode::NewCalendar)),
        Some(current) => {
            let first = |c: &CourseCalendar| c.segments.first().map(|s| s.first_class);
            let last = |c: &CourseCalendar| c.segments.last().and_then(|s| s.last_class);
            if first(current) != first(calendar)
                && let Some(to) = first(calendar)
            {
                out.push(
                    CalendarChange::new(ChangeCode::FirstClassMoved)
                        .opt("from", first(current))
                        .with("to", to),
                );
            }
            if last(current) != last(calendar)
                && let Some(to) = last(calendar)
            {
                out.push(
                    CalendarChange::new(ChangeCode::LastClassMoved)
                        .opt("from", last(current))
                        .with("to", to),
                );
            }
            let exams = |c: &CourseCalendar| c.exam_period.map(|p| p.end);
            if exams(current) != exams(calendar)
                && let Some(to) = exams(calendar)
            {
                out.push(
                    CalendarChange::new(ChangeCode::ExamsEndMoved)
                        .opt("from", exams(current))
                        .with("to", to),
                );
            }
            if let (Some(exams), None) = (current.exam_period, calendar.exam_period) {
                out.push(
                    CalendarChange::new(ChangeCode::ExamsRemoved)
                        .with("start", exams.start)
                        .with("end", exams.end),
                );
            }
            match (current.final_exam_on, calendar.final_exam_on) {
                (Some(from), Some(to)) if from != to => out.push(
                    CalendarChange::new(ChangeCode::FinalExamMoved)
                        .with("from", from)
                        .with("to", to),
                ),
                (Some(from), None) => {
                    out.push(CalendarChange::new(ChangeCode::FinalExamRemoved).with("from", from))
                }
                (None, Some(to)) => {
                    out.push(CalendarChange::new(ChangeCode::FinalExamAdded).with("to", to))
                }
                _ => {}
            }
            for added in calendar
                .breaks
                .iter()
                .filter(|b| !current.breaks.iter().any(|c| c.span == b.span))
            {
                out.push(
                    CalendarChange::new(ChangeCode::BreakAdded)
                        .with("kind", added.kind.as_str())
                        .with("start", added.span.start)
                        .with("end", added.span.end),
                );
            }
            for removed in current
                .breaks
                .iter()
                .filter(|b| !calendar.breaks.iter().any(|c| c.span == b.span))
            {
                out.push(
                    CalendarChange::new(ChangeCode::BreakRemoved)
                        .with("kind", removed.kind.as_str())
                        .with("start", removed.span.start)
                        .with("end", removed.span.end),
                );
            }
        }
    }
    if week != input.week {
        out.push(
            CalendarChange::new(ChangeCode::WeekTodayChanges)
                .opt("from", input.week)
                .opt("to", week),
        );
    }
    if phase != input.phase {
        out.push(
            CalendarChange::new(ChangeCode::PhaseChanges)
                .with("from_phase", input.phase.as_str())
                .with("to_phase", phase.as_str()),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::iter;

    use super::*;
    use crate::calendar::extraction::WeekKind;
    use crate::model::Timestamp;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn at(y: i32, m: u32, d: u32) -> Option<Timestamp> {
        Some(date(y, m, d).and_hms_opt(12, 0, 0).unwrap().and_utc())
    }

    fn evidence(material: &str) -> DateEvidence {
        DateEvidence {
            material_id: material.into(),
            title: material.into(),
            locator: None,
            quote: Some("what the material says about the break".into()),
            url: None,
            derived: false,
        }
    }

    fn claim(kind: ClaimKind, start: NaiveDate, end: Option<NaiveDate>, label: &str) -> ValidDate {
        ValidDate {
            kind,
            date: start,
            end,
            label: label.into(),
            evidence: evidence("outline"),
            published_at: at(2026, 8, 20),
            week_of: false,
            named: true,
            day: None,
        }
    }

    /// CAL-20's fall course as claims.
    fn fall() -> Vec<ValidDate> {
        vec![
            claim(
                ClaimKind::FirstClass,
                date(2026, 9, 8),
                None,
                "Classes begin",
            ),
            claim(
                ClaimKind::Break,
                date(2026, 10, 26),
                Some(date(2026, 10, 30)),
                "Reading week",
            ),
            claim(
                ClaimKind::LastClass,
                date(2026, 12, 8),
                None,
                "Last day of classes",
            ),
            claim(
                ClaimKind::ExamPeriod,
                date(2026, 12, 10),
                Some(date(2026, 12, 22)),
                "Final exam period",
            ),
        ]
    }

    /// The same course without its reading week, for tables that don't tell its number.
    fn no_break() -> Vec<ValidDate> {
        let mut dates = fall();
        dates.remove(1);
        dates
    }

    fn validated(dates: Vec<ValidDate>, weeks: Vec<ValidWeek>) -> Validated {
        Validated {
            dates,
            weeks,
            ..Validated::default()
        }
    }

    /// The reader's answer, with a text that states the same first and last classes.
    fn input(validated: &Validated, today: NaiveDate) -> AssembleInput<'_> {
        let is_class =
            |d: &&ValidDate| matches!(d.kind, ClaimKind::FirstClass | ClaimKind::LastClass);
        let stated = || validated.dates.iter().filter(is_class);
        let classes = stated().map(|said| crate::calendar::proof::StatedClass {
            last: said.kind == ClaimKind::LastClass,
            on: said.date,
            part: false,
            clear: true,
            of_row: false,
            unit: false,
            terms: None,
            evidence: said.evidence.clone(),
        });
        AssembleInput {
            validated,
            checks: CrossChecks {
                stated: stated().cloned().collect(),
                facts: Facts {
                    classes: classes.collect(),
                    ..Facts::default()
                },
                ..CrossChecks::default()
            },
            current: None,
            current_week: None,
            current_phase: CoursePhase::Unknown,
            today,
            full_year: false,
        }
    }

    /// What isn't shown, without the words.
    fn open(a: &Assembled) -> Vec<(NotShownCode, u32)> {
        a.not_shown.iter().map(|w| (w.code, w.segment)).collect()
    }

    #[test]
    fn a_fall_outline_becomes_a_passing_calendar() {
        let v = validated(fall(), Vec::new());
        let mut i = input(&v, date(2026, 10, 28));
        let a = assemble(&i).unwrap();
        assert!(!a.passing && a.conflicts.is_empty());
        assert_eq!(open(&a), [(NotShownCode::WeekAfterBreak, 0)]);
        assert_eq!(a.not_shown[0].week, Some(8));
        // Rows on both sides of the reading week show its number, whoever found them.
        i.checks.rows = vec![
            row(7, date(2026, 10, 20), WeekKind::Teaching),
            row(8, date(2026, 11, 3), WeekKind::Teaching),
        ];
        let a = assemble(&i).unwrap();
        assert!(a.passing, "{:?} {:?}", a.conflicts, a.not_shown);
        assert_eq!(
            a.calendar.segments,
            [TeachingSegment {
                first_class: date(2026, 9, 8),
                last_class: Some(date(2026, 12, 8)),
                first_week_number: 1,
            }]
        );
        assert_eq!(a.calendar.breaks.len(), 1);
        assert_eq!(a.calendar.breaks[0].kind, BreakKind::ReadingWeek);
        assert!(!a.calendar.breaks[0].numbered);
        assert_eq!(
            a.calendar.exam_period,
            Some(DateSpan {
                start: date(2026, 12, 10),
                end: date(2026, 12, 22)
            })
        );
        // Today (10-28) would be the reading week.
        assert_eq!(a.resulting_phase, CoursePhase::Break);
        assert_eq!(a.resulting_week_today, None);
        let codes: Vec<&str> = a.changes.iter().map(|c| c.code.as_str()).collect();
        assert_eq!(codes, ["new_calendar", "phase_changes"]);
        let kinds: Vec<DateKind> = a.dates.iter().map(|d| d.kind).collect();
        assert_eq!(
            kinds,
            [
                DateKind::FirstClass,
                DateKind::LastClass,
                DateKind::BreakSpan,
                DateKind::ExamPeriod
            ]
        );
        assert_eq!(a.dates[2].break_kind, Some(BreakKind::ReadingWeek));
        assert_eq!(a.dates[2].numbered, Some(false));
        let week = assemble(&input(&v, date(2026, 11, 2))).unwrap();
        assert_eq!(week.resulting_week_today, Some(8));
    }

    /// CAL-38: "Last day of classes: Oct 15" against "Final exam period: Dec 10–22".
    #[test]
    fn dates_that_dont_fit_each_other_are_not_shown() {
        let mut dates = fall();
        dates[2].date = date(2026, 10, 15);
        let v = validated(dates, Vec::new());
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert!(!a.passing && a.conflicts.is_empty());
        let misfits = |a: &Assembled| -> Vec<(Option<NaiveDate>, usize)> {
            let misfits = a.not_shown.iter();
            misfits
                .filter(|what| what.code == NotShownCode::DatesDontFit)
                .map(|what| (what.date, what.evidence.len()))
                .collect()
        };
        // The quotes of both: classes go on after the reading week.
        assert_eq!(misfits(&a), [(Some(date(2026, 10, 26)), 2)]);
        let mut dates = fall();
        dates[2].date = date(2026, 10, 9);
        dates.remove(1);
        let v = validated(dates, Vec::new());
        let far = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert_eq!(misfits(&far), [(Some(date(2026, 12, 10)), 2)]);
        // The exams may come after a long vacation.
        let mut dates = fall();
        dates[3].date = date(2027, 1, 11);
        dates[3].end = Some(date(2027, 1, 22));
        let v = validated(dates, Vec::new());
        let vacation = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert_eq!(misfits(&vacation), []);
        // A reading week long before the first class: a half of the year is missing.
        let winter = year()
            .split_off(3)
            .into_iter()
            .chain([year().swap_remove(1)]);
        let v = validated(winter.collect(), Vec::new());
        let half = assemble(&input(&v, date(2027, 1, 20))).unwrap();
        assert_eq!(misfits(&half), [(Some(date(2026, 10, 26)), 1)]);
        // Both dates are still in the proposal for the student to compare.
        assert!(a.dates.iter().any(|d| d.date == date(2026, 10, 15)));
        assert!(a.dates.iter().any(|d| d.date == date(2026, 12, 10)));
        // So is an injected "Final exam: October 1" outside the exam period.
        let mut dates = fall();
        dates.push(claim(
            ClaimKind::FinalExam,
            date(2026, 10, 1),
            None,
            "Final exam",
        ));
        let v = validated(dates, Vec::new());
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert_eq!(misfits(&a), [(Some(date(2026, 10, 1)), 2)]);
        assert!(!a.passing);
    }

    /// A date in force whose words aren't read, and the announcements posted after them.
    fn in_force(kind: DateKind, on: NaiveDate, end: Option<NaiveDate>, newer: &[&str]) -> KeptDate {
        KeptDate {
            kind,
            date: AlternativeDate {
                date: on,
                end,
                label: "In force".into(),
                evidence: vec![evidence("unread")],
                numbered: None,
                first_week_number: None,
            },
            newer: newer.iter().map(|id| id.to_string()).collect(),
        }
    }

    /// The final exam in force comes first, and every day that is read can be chosen next to it.
    /// One that is read anyway is there once, with the words of both.
    #[test]
    fn a_final_exam_in_force_stands_next_to_those_that_are_read() {
        let day = |on| date(2026, 12, on);
        let days = |read: &[u32], kept: Option<u32>| {
            let exams = read.iter().map(|on| ValidDate {
                evidence: evidence(&format!("note {on}")),
                ..claim(ClaimKind::FinalExam, day(*on), None, "Final exam")
            });
            let v = validated(fall().into_iter().chain(exams).collect(), Vec::new());
            let mut i = input(&v, date(2026, 9, 10));
            // (A newer announcement says the same day again: it takes nothing from it.)
            let kept = kept.map(|on| {
                let newer = format!("note {on}");
                in_force(DateKind::FinalExam, day(on), None, &[&newer])
            });
            i.checks.kept = kept.into_iter().collect();
            let a = assemble(&i).unwrap();
            let exam = a.dates.iter().find(|d| d.kind == DateKind::FinalExam);
            let exam = exam.unwrap();
            let others = exam.alternatives.iter().map(|other| other.date.day());
            let words: Vec<_> = exam.evidence.iter().map(|e| &*e.material_id).collect();
            let days: Vec<_> = iter::once(exam.date.day()).chain(others).collect();
            (days, words.join(" "))
        };
        for (read, kept, then, words) in [
            (&[16, 17][..], None, &[16, 17][..], "note 16"),
            (&[16, 17], Some(15), &[15, 16, 17], "unread"),
            (&[], Some(15), &[15], "unread"),
            (&[15], Some(15), &[15], "unread note 15"),
            (&[16, 17], Some(17), &[17, 16], "unread note 17"),
        ] {
            let said = (then.to_vec(), words.to_string());
            assert_eq!(days(read, kept), said, "{read:?} {kept:?}");
        }
    }

    /// Breaks in force, next to what is read: every break of the calendar with the days that can be
    /// chosen beside it, first the calendar's own.
    fn breaks_beside(dates: Vec<ValidDate>, kept: &[KeptDate]) -> Vec<Vec<(u32, u32, u32)>> {
        breaks_beside_both(dates, kept, None)
    }

    /// The same, with another week in force that is read.
    fn breaks_beside_both(
        dates: Vec<ValidDate>,
        kept: &[KeptDate],
        read: Option<DateSpan>,
    ) -> Vec<Vec<(u32, u32, u32)>> {
        let v = validated(dates, Vec::new());
        let mut i = input(&v, date(2026, 9, 10));
        i.checks.kept = kept.to_vec();
        let mut now = assemble(&input(&v, date(2026, 9, 10))).unwrap().calendar;
        let own = kept.iter().map(|kept| Field::from_kept(&kept.date).span());
        let own = own.chain(read).map(|span| crate::calendar::CalendarBreak {
            span,
            kind: BreakKind::ReadingWeek,
            label: "Reading week".into(),
            numbered: false,
        });
        now.breaks = own.collect();
        i.current = Some(&now);
        let a = assemble(&i).unwrap();
        let days = |start: NaiveDate, end: Option<NaiveDate>| {
            (start.month(), start.day(), end.unwrap_or(start).day())
        };
        // Every question has a break of the calendar as its default, and no break has two.
        let of_breaks = a.conflicts.iter().filter(|c| c.kind == DateKind::BreakSpan);
        let mut asked: Vec<_> = of_breaks
            .map(|c| (c.options[0].date, c.options[0].end))
            .collect();
        assert!(a.conflicts.iter().all(|c| c.options.len() > 1));
        let all = asked.len();
        asked.sort();
        asked.dedup();
        assert_eq!(asked.len(), all, "{:?}", a.conflicts);
        for (start, end) in &asked {
            let mut breaks = a.calendar.breaks.iter();
            let is_it = |off: &crate::calendar::CalendarBreak| {
                (off.span.start, off.span.end) == (*start, end.unwrap_or(*start))
            };
            assert!(breaks.any(is_it), "{start} {:?}", a.conflicts);
        }
        let breaks = a.calendar.breaks.iter().map(|off| {
            let own = days(off.span.start, Some(off.span.end));
            let is_it = |d: &&ProposedDate| d.kind == DateKind::BreakSpan;
            let shown = a.dates.iter().filter(is_it);
            let shown = shown.filter(|d| days(d.date, d.end) == own);
            let beside = shown.flat_map(|d| d.alternatives.iter().map(|o| days(o.date, o.end)));
            let choices = a.conflicts.iter().filter(|c| c.kind == DateKind::BreakSpan);
            let choices = choices.map(|c| c.options.iter().map(|o| days(o.date, o.end)));
            let choices = choices.map(Iterator::collect::<Vec<_>>);
            let choices = choices.filter(|options| options[0] == own);
            let others = choices.flat_map(|options| options[1..].to_vec());
            iter::once(own).chain(beside).chain(others).collect()
        });
        breaks.collect()
    }

    /// `fall`, with these breaks in place of its own.
    fn fall_with(breaks: &[(&str, u32, u32, u32)]) -> Vec<ValidDate> {
        let mut dates = fall();
        dates.retain(|said| said.kind != ClaimKind::Break);
        let breaks = breaks.iter().map(|(source, month, from, to)| {
            let end = (from != to).then(|| date(2026, *month, *to));
            let label = if end.is_some() {
                "Reading week"
            } else {
                "No class"
            };
            ValidDate {
                evidence: evidence(source),
                ..claim(ClaimKind::Break, date(2026, *month, *from), end, label)
            }
        });
        dates.extend(breaks);
        dates
    }

    fn break_in_force(month: u32, from: u32, to: u32, newer: &[&str]) -> KeptDate {
        let end = (from != to).then(|| date(2026, month, to));
        let mut kept = in_force(DateKind::BreakSpan, date(2026, month, from), end, newer);
        if end.is_some() {
            kept.date.label = "Reading week".into();
        }
        kept
    }

    /// A break in force is the default next to other days for it in a text that isn't newer, also
    /// where two materials disagree and one of them has it.
    #[test]
    fn a_break_in_force_is_the_default_next_to_others() {
        let week = [break_in_force(10, 26, 30, &[])];
        let (own, other) = ((10, 26, 30), (10, 19, 23));
        for (read, then) in [
            (&[][..], vec![own]),
            // The same days, a part of them, and days that overlap.
            (&[("a", 10, 26, 30)], vec![own]),
            (&[("a", 10, 28, 28)], vec![own]),
            (&[("a", 10, 26, 26), ("a", 10, 28, 28)], vec![own]),
            (&[("a", 10, 26, 28)], vec![own, (10, 26, 28)]),
            (
                &[("a", 10, 26, 28), ("b", 10, 28, 30)],
                vec![own, (10, 26, 28), (10, 28, 30)],
            ),
            (
                &[("a", 10, 26, 28), ("b", 10, 26, 30)],
                vec![own, (10, 26, 28)],
            ),
            // Another week.
            (&[("a", 10, 19, 23)], vec![own, other]),
            (&[("a", 10, 19, 23), ("b", 10, 26, 30)], vec![own, other]),
            (
                &[("a", 10, 19, 23), ("b", 11, 2, 6)],
                vec![own, other, (11, 2, 6)],
            ),
            (
                &[("a", 10, 19, 23), ("b", 11, 2, 6), ("c", 10, 26, 30)],
                vec![own, other, (11, 2, 6)],
            ),
            // Both at once, and another week with two readings.
            (
                &[("a", 10, 26, 27), ("b", 11, 2, 6)],
                vec![own, (10, 26, 27), (11, 2, 6)],
            ),
            (
                &[("a", 11, 2, 5), ("b", 11, 2, 6)],
                vec![own, (11, 2, 5), (11, 2, 6)],
            ),
        ] {
            assert_eq!(breaks_beside(fall_with(read), &week), [then], "{read:?}");
        }
    }

    /// It has its own words, those of its days that are read, and those of the same week. (A day
    /// off that is read is there in those words only.)
    #[test]
    fn a_break_in_force_is_shown_with_its_words() {
        let (week, day) = ((10, 26, 30), (10, 26, 26));
        // Days that overlap stand with the date, another week is a question by itself.
        for (read, (month, from, to), words, questions) in [
            (&[("a", 10, 28, 28)][..], week, "unread a", 0),
            (&[("a", 10, 26, 28)], week, "unread", 0),
            (&[("a", 10, 26, 30)], week, "unread a", 0),
            (&[("a", 10, 26, 30), ("b", 10, 19, 23)], week, "unread a", 1),
            (&[("a", 10, 19, 23), ("b", 10, 26, 30)], week, "unread b", 1),
            (&[("a", 10, 26, 26)], day, "a", 0),
        ] {
            // (A newer announcement that only reminds of the week takes none of its words.)
            let reminds = read == [("a", month, from, to)];
            for newer in [&[][..], &["a"]].into_iter().take(1 + usize::from(reminds)) {
                let v = validated(fall_with(read), Vec::new());
                let mut i = input(&v, date(2026, 9, 10));
                i.checks.kept = vec![break_in_force(month, from, to, newer)];
                let a = assemble(&i).unwrap();
                let mut dates = a.dates.iter();
                let week = dates.find(|d| d.date == date(2026, 10, 26)).unwrap();
                let said: Vec<_> = week.evidence.iter().map(|e| &*e.material_id).collect();
                assert_eq!(said.join(" "), words, "{read:?} {newer:?}");
                assert_eq!(a.conflicts.len(), questions, "{read:?} {newer:?}");
            }
        }
    }

    /// The materials disagree about the week, and one gives only a day that the week in force is
    /// worked out from: that one is no third week to choose.
    #[test]
    fn a_week_worked_out_is_the_one_in_force_in_a_question() {
        for other in [(10, 12, 16), (11, 9, 13)] {
            let (month, from, to) = other;
            let mut dates = fall_with(&[("a", 10, 26, 30), ("b", month, from, to)]);
            for said in dates.iter_mut().filter(|d| d.date == date(2026, 10, 26)) {
                said.evidence.derived = true;
            }
            let (start, end) = (date(2026, 10, 24), date(2026, 11, 1));
            let mut weekends = in_force(DateKind::BreakSpan, start, Some(end), &[]);
            weekends.date.label = "Reading week".into();
            let then = [[(10, 24, 1), other]];
            assert_eq!(breaks_beside(dates, &[weekends]), then);
        }
        // Two of them in two weeks off: nothing is left to ask.
        let mut dates = fall_with(&[("a", 10, 26, 30), ("b", 11, 2, 6)]);
        for said in dates.iter_mut().filter(|d| d.kind == ClaimKind::Break) {
            said.evidence.derived = true;
        }
        let (start, end) = (date(2026, 10, 26), date(2026, 11, 6));
        let weeks = in_force(DateKind::BreakSpan, start, Some(end), &[]);
        assert_eq!(breaks_beside(dates, &[weeks]), [[(10, 26, 6)]]);
        // Also while it has the same days: the one in force was written out.
        let mut dates = fall_with(&[("a", 10, 26, 30)]);
        let mut read = dates.iter_mut();
        let read = read.find(|said| said.kind == ClaimKind::Break);
        read.unwrap().evidence.derived = true;
        let v = validated(dates, Vec::new());
        let mut i = input(&v, date(2026, 9, 10));
        i.checks.kept = vec![break_in_force(10, 26, 30, &["a"])];
        let a = assemble(&i).unwrap();
        let mut dates = a.dates.iter();
        let week = dates.find(|d| d.kind == DateKind::BreakSpan).unwrap();
        let said: Vec<_> = week.evidence.iter().map(|e| &*e.material_id).collect();
        assert_eq!(said, ["unread", "a"]);
    }

    /// A day off in force stays, unless a longer break that is read has it.
    #[test]
    fn a_day_off_in_force_stays_next_to_others() {
        let day = |from, to| [break_in_force(10, from, to, &[])];
        let (monday, week) = ((10, 12, 12), (10, 26, 30));
        for (read, kept, then) in [
            (
                &[("a", 10, 26, 30)][..],
                day(12, 12),
                vec![vec![monday], vec![week]],
            ),
            (&[("a", 10, 26, 30)], day(28, 28), vec![vec![week]]),
            (&[("a", 10, 12, 12)], day(12, 12), vec![vec![monday]]),
            (&[("a", 10, 12, 13)], day(12, 12), vec![vec![(10, 12, 13)]]),
            (&[("a", 10, 12, 12)], day(12, 13), vec![vec![(10, 12, 13)]]),
            (
                &[("a", 10, 13, 14)],
                day(12, 13),
                vec![vec![(10, 12, 13), (10, 13, 14)]],
            ),
            (
                &[("a", 10, 19, 19)],
                day(12, 12),
                vec![vec![monday], vec![(10, 19, 19)]],
            ),
        ] {
            assert_eq!(
                breaks_beside(fall_with(read), &kept),
                then,
                "{read:?} {kept:?}"
            );
        }
        // Two weeks off are two, whatever their names.
        let weeks = [
            break_in_force(10, 12, 16, &[]),
            break_in_force(11, 9, 13, &[]),
        ];
        let both = [[(10, 12, 16)], [(11, 9, 13)]];
        assert_eq!(breaks_beside(fall_with(&[]), &weeks), both);
        // Not one that is before the first class or after the exams now, nor a week off after the
        // last class. (A day off can be between the two.)
        for (month, from, to, stays) in [
            (9, 7, 7, false),
            (12, 9, 9, true),
            (12, 24, 24, false),
            (12, 14, 18, false),
        ] {
            let kept = [break_in_force(month, from, to, &[])];
            let breaks = breaks_beside(fall_with(&[]), &kept);
            assert_eq!(breaks.len(), usize::from(stays), "{month} {from}");
        }
    }

    /// A newer announcement takes the place of a break in force if it has all of its days, or is
    /// another week by the same name. Which of two weeks it moves it doesn't say, nor whether it
    /// comes beside a break with another name: those are questions.
    #[test]
    fn a_newer_break_takes_the_place_of_one() {
        let of = |month, from, to| break_in_force(month, from, to, &["note"]);
        let named = |label: &str| {
            let mut own = of(10, 12, 16);
            own.date.label = label.into();
            own
        };
        // Its words can name it where its label doesn't.
        let mut by_its_words = named("No classes");
        let words = "No classes October 12-16 (reading week).";
        by_its_words.date.evidence[0].quote = Some(words.into());
        let (early, week) = (of(9, 21, 25), of(10, 26, 30));
        let two = [early.clone(), of(11, 23, 27)];
        for (read, in_force, then) in [
            ((11, 2, 6), vec![week.clone()], vec![vec![(11, 2, 6)]]),
            ((10, 26, 30), vec![of(10, 26, 27)], vec![vec![(10, 26, 30)]]),
            ((10, 26, 28), vec![week.clone()], vec![vec![(10, 26, 28)]]),
            (
                (10, 27, 28),
                vec![of(10, 26, 27)],
                vec![vec![(10, 26, 27), (10, 27, 28)]],
            ),
            (
                (10, 26, 30),
                two.to_vec(),
                vec![vec![(9, 21, 25)], vec![(11, 23, 27), (10, 26, 30)]],
            ),
            (
                (11, 9, 13),
                vec![named("Fall break")],
                vec![vec![(10, 12, 16), (11, 9, 13)]],
            ),
            ((11, 9, 13), vec![by_its_words], vec![vec![(11, 9, 13)]]),
        ] {
            let read = [("note", read.0, read.1, read.2)];
            let breaks = breaks_beside(fall_with(&read), &in_force);
            assert_eq!(breaks, then, "{read:?} {in_force:?}");
        }
        // One document that is read has the week in force too: which of the two is right is a
        // question, and that week is its default.
        let read = [("a", 10, 26, 30), ("note", 10, 12, 16)];
        let breaks = breaks_beside(fall_with(&read), std::slice::from_ref(&week));
        assert_eq!(breaks, [[(10, 26, 30), (10, 12, 16)]]);
        // One that says the week in force again, next to an outline with another one.
        let read = [("a", 10, 12, 16), ("note", 10, 26, 30)];
        let breaks = breaks_beside(fall_with(&read), std::slice::from_ref(&week));
        assert_eq!(breaks, [[(10, 26, 30), (10, 12, 16)]]);
        // Worked out from one date, it moves the week to another one, and not inside its days.
        // Without a name it can be another week.
        let mut unnamed = week.clone();
        unnamed.date.label = "No classes".into();
        for (read, week, then) in [
            ((11, 2, 6), &week, vec![(11, 2, 6)]),
            ((10, 24, 31), &week, vec![(10, 26, 30)]),
            ((11, 2, 6), &unnamed, vec![(10, 26, 30), (11, 2, 6)]),
        ] {
            let mut dates = fall_with(&[("note", read.0, read.1, read.2)]);
            for said in dates.iter_mut().filter(|d| d.kind == ClaimKind::Break) {
                said.evidence.derived = true;
            }
            let breaks = breaks_beside(dates, std::slice::from_ref(week));
            assert_eq!(breaks, [then], "{read:?}");
        }
        // Two weeks with the same label, which is no name.
        let mut dates = fall_with(&[("note", 11, 2, 6)]);
        for said in dates.iter_mut().filter(|d| d.kind == ClaimKind::Break) {
            said.label = "No classes".into();
        }
        let breaks = breaks_beside(dates, &[unnamed]);
        assert_eq!(breaks, [[(10, 26, 30), (11, 2, 6)]]);
    }

    /// The newest of three says the day again that another one gave, and isn't read: the older ones
    /// that are don't put their day in its place.
    #[test]
    fn a_day_in_force_isnt_the_older_one_that_says_it_too() {
        let posted = [("first", 1), ("second", 2)];
        let posted = posted.map(|(id, day)| (id.to_string(), at(2026, 9, day).unwrap()));
        let said = |kind, id: &str, days: (NaiveDate, Option<NaiveDate>)| {
            let mut said = claim(kind, days.0, days.1, "Reading week");
            said.evidence = evidence(id);
            said
        };
        let day = |on| (date(2026, 12, on), None);
        let week = |on| (date(2026, 10, on), Some(date(2026, 10, on + 4)));
        for (claims, kind, own, other) in [
            (ClaimKind::FinalExam, DateKind::FinalExam, day(16), day(18)),
            (ClaimKind::Break, DateKind::BreakSpan, week(19), week(26)),
        ] {
            let mut dates = no_break();
            dates.push(said(claims, "first", own));
            dates.push(said(claims, "second", other));
            let v = validated(dates, Vec::new());
            let mut i = input(&v, date(2026, 9, 28));
            i.checks.posted = posted.clone().into();
            let mut kept = in_force(kind, own.0, own.1, &[]);
            kept.date.label = "Reading week".into();
            i.checks.kept = vec![kept];
            let a = assemble(&i).unwrap();
            let shown = a.dates.iter().find(|d| d.kind == kind).unwrap();
            assert_eq!((shown.date, shown.end), own);
        }
    }

    /// All that is read about one reading week is one question, the proposal's own week first: the
    /// newest announcement's. Also a week that only an older reading of it has stays there.
    #[test]
    fn three_weeks_are_one_question() {
        let ids = ["first", "second", "third"];
        let posted = ids.into_iter().zip([1, 2, 3]);
        let posted: BTreeMap<String, Timestamp> = posted
            .map(|(id, day)| (id.to_string(), at(2026, 9, day).unwrap()))
            .collect();
        for (read, own, others) in [
            (
                [("first", 12, 16), ("second", 19, 23), ("third", 26, 30)],
                26,
                [(12, 16), (19, 23)],
            ),
            (
                [("first", 12, 16), ("third", 19, 23), ("second", 26, 30)],
                19,
                [(12, 16), (26, 30)],
            ),
            // (Two of them are about one week: all days are there to choose from.)
            (
                [("first", 12, 16), ("second", 12, 15), ("third", 26, 30)],
                26,
                [(12, 15), (12, 16)],
            ),
            // (Not the newest one's if the outline gives a week too: it has no time.)
            (
                [("outline", 12, 16), ("first", 12, 15), ("third", 26, 30)],
                12,
                [(12, 15), (26, 30)],
            ),
            // (Nor one that is worked out, which comes last.)
            (
                [("second", 5, 9), ("first", 12, 16), ("third", 19, 23)],
                19,
                [(12, 16), (5, 9)],
            ),
            (
                [("first", 12, 16), ("second", 19, 23), ("third", 5, 9)],
                19,
                [(12, 16), (5, 9)],
            ),
        ] {
            let read = read.map(|(id, from, to)| (id, 10, from, to));
            let mut dates = fall_with(&read);
            for said in &mut dates {
                let posted = posted.get(&said.evidence.material_id);
                said.published_at = posted.copied();
                said.evidence.derived = said.date == date(2026, 10, 5);
            }
            let v = validated(dates, Vec::new());
            let mut now = assemble(&input(&v, date(2026, 9, 28))).unwrap().calendar;
            now.breaks[0].span = DateSpan {
                start: date(2026, 10, 12),
                end: date(2026, 10, 16),
            };
            let mut i = input(&v, date(2026, 9, 28));
            i.checks.posted = posted.clone();
            i.current = Some(&now);
            let a = assemble(&i).unwrap();
            let starts = a.calendar.breaks.iter().map(|off| off.span.start.day());
            assert_eq!(starts.collect::<Vec<_>>(), [own], "{read:?}");
            let [question] = &a.conflicts[..] else {
                panic!("{:#?}", a.conflicts);
            };
            let options = question.options.iter();
            let options = options.map(|o| (o.date.day(), o.end.unwrap().day()));
            let all: Vec<_> = iter::once((own, own + 4)).chain(others).collect();
            assert_eq!(options.collect::<Vec<_>>(), all, "{read:?}");
        }
    }

    /// The outline has a day off in the week that the newer announcement gives: it says nothing
    /// about which week that is.
    #[test]
    fn a_day_off_in_the_newer_week_is_no_reason_against_it() {
        let posted = [("first", 1), ("second", 2)];
        let posted = posted.map(|(id, day)| (id.to_string(), at(2026, 9, day).unwrap()));
        let read = [
            ("first", 10, 19, 23),
            ("second", 10, 26, 30),
            ("outline", 10, 28, 28),
        ];
        let v = validated(fall_with(&read), Vec::new());
        let mut i = input(&v, date(2026, 9, 28));
        i.checks.posted = posted.into();
        let a = assemble(&i).unwrap();
        assert_eq!(a.calendar.breaks[0].span.start, date(2026, 10, 26));
        assert_eq!(a.conflicts.len(), 1);
    }

    /// "Fall break: October 12" of the newer announcement stands for its week. That isn't the
    /// proposal's own next to one that is written out, whichever of the two is in force.
    #[test]
    fn a_week_worked_out_is_the_proposals_only_next_to_another_one() {
        let (early, late) = ((10, 19, 23), (10, 26, 30));
        let ids = ["first", "second"];
        let posted = ids.into_iter().zip([1, 2]);
        let posted: BTreeMap<String, Timestamp> = posted
            .map(|(id, day)| (id.to_string(), at(2026, 9, day).unwrap()))
            .collect();
        for (worked_out, in_force, is_read, own) in [
            ([false, true], None, true, 0),
            ([false, true], Some(0), true, 0),
            ([false, true], Some(1), true, 0),
            ([false, true], Some(0), false, 0),
            ([true, false], Some(0), true, 1),
            ([true, true], None, true, 1),
            ([true, true], Some(0), true, 1),
        ] {
            for days in [[early, late], [late, early]] {
                let read = [0, 1].map(|n| (ids[n], days[n].0, days[n].1, days[n].2));
                let mut dates = fall_with(&read);
                let of_breaks = dates.iter_mut().filter(|d| d.kind == ClaimKind::Break);
                for (said, worked_out) in of_breaks.zip(worked_out) {
                    said.evidence.derived = worked_out;
                }
                let v = validated(dates, Vec::new());
                let span = |n: usize| DateSpan {
                    start: date(2026, 10, days[n].1),
                    end: date(2026, 10, days[n].2),
                };
                let mut now = assemble(&input(&v, date(2026, 9, 28))).unwrap().calendar;
                let of_force = |n: usize| crate::calendar::CalendarBreak {
                    span: span(n),
                    kind: BreakKind::ReadingWeek,
                    label: "Reading week".into(),
                    numbered: false,
                };
                now.breaks = in_force.map(of_force).into_iter().collect();
                let mut i = input(&v, date(2026, 9, 28));
                i.checks.posted = posted.clone();
                // (Its own announcement isn't read, and another one says the week again.)
                let kept = in_force.filter(|_| !is_read);
                let kept = kept.map(|n| break_in_force(10, days[n].1, days[n].2, &[]));
                i.checks.kept = kept.into_iter().collect();
                i.current = Some(&now);
                let a = assemble(&i).unwrap();
                let case = format!("{worked_out:?} {in_force:?} {is_read} {days:?}");
                let breaks = a.calendar.breaks.iter().map(|off| off.span);
                assert_eq!(breaks.collect::<Vec<_>>(), [span(own)], "{case}");
                let question = &a.conflicts[0];
                let options = question.options.iter().map(|option| option.date);
                let options: Vec<NaiveDate> = options.collect();
                assert_eq!(options, [span(own).start, span(1 - own).start], "{case}");
            }
        }
    }

    /// Two weeks by one name are in force, and one of them is read: it is no other week for the one
    /// that isn't, and a newer announcement doesn't say which of the two it moves.
    #[test]
    fn a_week_in_force_that_is_read_is_another_one() {
        let week = [break_in_force(11, 9, 13, &["note"])];
        let span = DateSpan {
            start: date(2026, 10, 12),
            end: date(2026, 10, 16),
        };
        let (first, second) = ((10, 12, 16), (11, 9, 13));
        for (read, then) in [
            (&[("a", 10, 12, 16)][..], vec![vec![first], vec![second]]),
            (&[("note", 10, 12, 16)], vec![vec![first], vec![second]]),
            (
                &[("a", 10, 12, 16), ("note", 10, 19, 23)],
                vec![vec![first, (10, 19, 23)], vec![second]],
            ),
            (
                &[("a", 10, 12, 16), ("note", 11, 2, 6)],
                vec![vec![first], vec![second, (11, 2, 6)]],
            ),
        ] {
            let breaks = breaks_beside_both(fall_with(read), &week, Some(span));
            assert_eq!(breaks, then, "{read:?}");
        }
        // A day off in force isn't a second week, also as a part of the new one.
        let day = break_in_force(10, 12, 12, &["note"]);
        let read = fall_with(&[("note", 10, 12, 16)]);
        assert_eq!(breaks_beside(read, &[week[0].clone(), day]), [[first]]);
        let start = date(2026, 10, 12);
        let day = DateSpan { start, end: start };
        for (from, to) in [(12, 16), (19, 23)] {
            let read = [("a", 10, 12, 12), ("note", 10, from, to)];
            let breaks = breaks_beside_both(fall_with(&read), &week, Some(day));
            let has_week = breaks.contains(&vec![(10, from, to)]);
            assert!(has_week && !breaks.concat().contains(&second), "{breaks:?}");
        }
    }

    /// `fall`, with the week that each of these days off in October stands for.
    fn weeks_of(days: &[(&str, u32)]) -> Vec<ValidDate> {
        let monday = |on: u32| on - date(2026, 10, on).weekday().num_days_from_monday();
        let breaks: Vec<_> = days
            .iter()
            .map(|(source, on)| (*source, 10, monday(*on), monday(*on) + 4))
            .collect();
        let mut dates = fall_with(&breaks);
        let of_breaks = dates.iter_mut().filter(|d| d.kind == ClaimKind::Break);
        for (said, (_, on)) in of_breaks.zip(days) {
            said.evidence.derived = true;
            said.day = Some(date(2026, 10, *on));
        }
        dates
    }

    /// "Fall break: October 12" stands for its week, and says nothing about a day off in it that is
    /// in force, unless it is that day.
    #[test]
    fn a_day_off_in_force_stays_beside_a_week_of_another_day() {
        let (day, week) = ((10, 14, 14), (10, 12, 16));
        let kept = [break_in_force(10, 14, 14, &["note"])];
        for (on, other) in [(12, week), (14, week)] {
            let breaks = breaks_beside(weeks_of(&[("note", on)]), &kept);
            assert_eq!(breaks, [[day, other]], "{on}");
        }
    }

    /// Three documents say three weeks, two of them by one day: it is one question, about the week
    /// in force.
    #[test]
    fn all_that_is_read_about_a_week_in_force_is_one_question() {
        let mut dates = weeks_of(&[("a", 12), ("b", 19)]);
        let read = fall_with(&[("c", 10, 26, 30)]);
        dates.extend(read.into_iter().filter(|d| d.kind == ClaimKind::Break));
        let breaks = breaks_beside(dates, &[break_in_force(11, 2, 6, &[])]);
        let all = [(11, 2, 6), (10, 12, 16), (10, 19, 23), (10, 26, 30)];
        assert_eq!(breaks, [all]);
        // Also the one that only another one is about: without a name, and too far from the week.
        let mut dates = weeks_of(&[("a", 12)]);
        let week = dates.iter_mut().find(|d| d.kind == ClaimKind::Break);
        week.unwrap().label = "No class".into();
        let read = fall_with(&[("c", 10, 26, 30)]);
        dates.extend(read.into_iter().filter(|d| d.kind == ClaimKind::Break));
        let breaks = breaks_beside(dates, &[break_in_force(11, 9, 13, &[])]);
        assert_eq!(breaks, [[(11, 9, 13), (10, 26, 30), (10, 12, 16)]]);
    }

    /// The week that a newer announcement gives the other half of the year moves no break. While
    /// the last class of that half isn't known, its breaks in force stay too. A day off that only
    /// a text has is told (`days_off`).
    #[test]
    fn breaks_in_force_stay_in_both_halves() {
        let (november, january) = (date(2026, 11, 23), date(2027, 1, 18));
        let week = |on| {
            let mut kept = in_force(DateKind::BreakSpan, on, Some(add_days(on, 4)), &["note"]);
            kept.date.label = "Reading week".into();
            kept
        };
        let mut year = fall_with(&[]);
        year.retain(|said| said.kind != ClaimKind::ExamPeriod);
        year.push(claim(
            ClaimKind::FirstClass,
            date(2027, 1, 4),
            None,
            "Winter",
        ));
        let last = claim(ClaimKind::LastClass, date(2027, 4, 9), None, "Winter");
        let mut newer = claim(
            ClaimKind::Break,
            january,
            week(january).date.end,
            "Reading week",
        );
        newer.evidence = evidence("note");
        let full = [year.clone(), vec![last, newer]].concat();
        let (fall_week, winter_week) = ((11, 23, 27), (1, 18, 22));
        assert_eq!(
            breaks_beside(full, &[week(november)]),
            [[fall_week], [winter_week]]
        );
        assert_eq!(
            breaks_beside(year, &[week(november), week(january)]),
            [[fall_week], [winter_week]]
        );
        let v = validated(fall(), Vec::new());
        let mut i = input(&v, date(2026, 9, 10));
        let thanksgiving = claim(ClaimKind::Break, date(2026, 10, 12), None, "Thanksgiving");
        i.checks.stated.push(thanksgiving);
        assert_eq!(assemble(&i).unwrap().calendar.breaks.len(), 1);
    }

    /// Only a newer announcement says that the final exam in force is off: the outline said so
    /// when the note came that gave it. Its words are told with the proposal.
    #[test]
    fn only_a_newer_announcement_ends_a_final_exam_in_force() {
        let v = validated(fall(), Vec::new());
        let mut i = input(&v, date(2026, 9, 10));
        let exam = date(2026, 12, 15);
        i.checks.posted = [("note".to_string(), at(2026, 9, 9).unwrap())].into();
        for (says_so, newer, stays) in [
            (None, &["note"][..], true),
            (Some("outline"), &["note"], true),
            (Some("note"), &["note"], false),
            (Some("note"), &[], true),
        ] {
            i.checks.kept = vec![in_force(DateKind::FinalExam, exam, None, newer)];
            i.checks.facts.no_final_exam = says_so.into_iter().map(evidence).collect();
            let found = assemble(&i).unwrap();
            let day = found.calendar.final_exam_on;
            assert_eq!(day, stays.then_some(exam), "{says_so:?} {newer:?}");
            assert_eq!(found.no_final_exam.is_empty(), stays);
        }
    }

    /// "There is no final exam": so it is if every day that is read was given before, or nobody
    /// knows when, and it is told where a day is read or in force. Without dates in force, where
    /// nothing shows that the exam went, a person looks at it.
    #[test]
    fn the_last_word_about_the_final_exam_counts() {
        let day = date(2026, 12, 15);
        let said = |published_at| {
            let mut said = claim(ClaimKind::FinalExam, day, None, "Final exam");
            said.published_at = published_at;
            said
        };
        for (read, has_calendar, in_force, ends) in [
            (Some(at(2026, 9, 8)), true, true, true),
            (Some(None), true, true, true),
            (Some(at(2026, 9, 9)), true, true, false),
            (Some(at(2026, 9, 10)), true, true, false),
            (None, true, true, true),
            (Some(at(2026, 9, 8)), true, false, true),
            (Some(at(2026, 9, 8)), false, false, true),
            (None, true, false, false),
            (None, false, false, false),
        ] {
            let mut dates = no_break();
            dates.extend(read.map(said));
            let rows = [(1, date(2026, 9, 8)), (13, date(2026, 12, 1))];
            let rows = rows.map(|(week, on)| row(week, on, WeekKind::Teaching));
            let v = validated(dates, rows.into());
            let mut now = assemble(&input(&v, date(2026, 9, 10))).unwrap().calendar;
            now.final_exam_on = in_force.then_some(day);
            let mut i = input(&v, date(2026, 9, 10));
            i.checks.posted = [("note".to_string(), at(2026, 9, 9).unwrap())].into();
            i.checks.facts.no_final_exam = vec![evidence("note")];
            i.current = has_calendar.then_some(&now);
            let found = assemble(&i).unwrap();
            let case = format!("{read:?} {has_calendar} {in_force}");
            assert_eq!(!found.no_final_exam.is_empty(), ends, "{case}");
            let left = read.filter(|_| !ends).map(|_| day);
            assert_eq!(found.calendar.final_exam_on, left, "{case}");
            assert!(!ends || found.passing == has_calendar, "{case}");
        }
    }

    /// The two days of a final exam are both there to choose from. The proposal's own is the one
    /// that the newer of two announcements gives; else the one in force, if any.
    #[test]
    fn the_newer_announcement_gives_the_final_exam_its_own_day() {
        let exam = |(id, day): &(&str, u32)| {
            let day = date(2026, 12, *day);
            let mut said = claim(ClaimKind::FinalExam, day, None, "Final exam");
            said.evidence = evidence(id);
            said
        };
        let posted = [
            ("first", at(2026, 9, 1)),
            ("second", at(2026, 9, 2)),
            ("as old", at(2026, 9, 2)),
        ];
        let posted = posted.map(|(id, at)| (id.to_string(), at.unwrap()));
        for (read, in_force, own) in [
            (&[("outline", 14)][..], None, Some(14)),
            (&[("outline", 14)], Some(16), Some(14)),
            (&[("first", 14), ("second", 16)], None, Some(16)),
            (&[("second", 14), ("first", 16)], Some(16), Some(14)),
            (&[("first", 14), ("second", 14), ("second", 16)], None, None),
            (&[("as old", 14), ("second", 16)], None, None),
            (&[("as old", 14), ("second", 16)], Some(16), Some(16)),
            (&[("outline", 14), ("second", 16)], None, None),
            (
                &[("outline", 14), ("first", 14), ("second", 16)],
                None,
                None,
            ),
            (
                &[("outline", 16), ("first", 14), ("second", 16)],
                None,
                Some(16),
            ),
            (&[("outline", 14), ("second", 16)], Some(14), Some(14)),
            (&[("outline", 14), ("second", 16)], Some(16), Some(16)),
            (&[("outline", 14), ("second", 16)], Some(18), None),
        ] {
            let mut dates = fall();
            dates.extend(read.iter().map(exam));
            let v = validated(dates, Vec::new());
            let mut current = assemble(&input(&v, date(2026, 9, 28))).unwrap().calendar;
            current.final_exam_on = in_force.map(|day| date(2026, 12, day));
            let mut i = input(&v, date(2026, 9, 28));
            i.checks.posted = posted.clone().into();
            i.current = Some(&current);
            let a = assemble(&i).unwrap();
            let case = format!("{read:?} {in_force:?}");
            let own = own.map(|day| date(2026, 12, day));
            assert_eq!(a.calendar.final_exam_on, own, "{case}");
            let shown = a.dates.iter().find(|d| d.kind == DateKind::FinalExam);
            let shown = shown.unwrap();
            assert!(own.is_none_or(|own| shown.date == own), "{case}");
            let others = shown.alternatives.iter().map(|other| other.date);
            let all: BTreeSet<NaiveDate> = others.chain([shown.date]).collect();
            let given = read.iter().map(|(_, day)| date(2026, 12, *day));
            assert_eq!(all, given.collect(), "{case}");
            assert!(all.len() == 1 || !a.passing, "{case}");
        }
    }

    /// A day that nothing says is the student's own: no announcement's day comes before it.
    #[test]
    fn a_day_without_words_is_no_announcements() {
        let on = |day, words: &[&str]| AlternativeDate {
            date: date(2026, 12, day),
            end: None,
            label: String::new(),
            evidence: words.iter().map(|id| evidence(id)).collect(),
            numbered: None,
            first_week_number: None,
        };
        let posted = ("note".to_string(), at(2026, 9, 2).unwrap());
        let checks = CrossChecks {
            posted: [posted].into(),
            ..CrossChecks::default()
        };
        let (own, read) = (on(14, &[]), on(16, &["note"]));
        assert_eq!(checks.newest(&[own.clone(), read.clone()]), None);
        assert_eq!(checks.newest(&[own]), None);
        assert_eq!(checks.newest(&[read]), Some(0));
        assert_eq!(checks.newest(&[]), None);
    }

    /// A week worked out from one of its days doesn't come before one that is written out, however
    /// new it is.
    #[test]
    fn a_week_worked_out_is_not_the_newest() {
        let week = |from, id: &str, derived| AlternativeDate {
            date: date(2026, 10, from),
            end: Some(date(2026, 10, from + 4)),
            evidence: vec![DateEvidence {
                derived,
                ..evidence(id)
            }],
            ..own_option(date(2026, 10, from))
        };
        let posted = [("first", 1), ("second", 2)];
        let posted = posted.map(|(id, day)| (id.to_string(), at(2026, 9, day).unwrap()));
        let checks = CrossChecks {
            posted: posted.into(),
            ..CrossChecks::default()
        };
        for (older, newer, first) in [
            (false, false, Some(1)),
            (false, true, None),
            (true, false, Some(1)),
            (true, true, Some(1)),
        ] {
            let options = [week(19, "first", older), week(26, "second", newer)];
            assert_eq!(checks.newest(&options), first, "{older} {newer}");
        }
    }

    /// Two announcements give the reading week, or the exams, on other days: the newer one's are
    /// the proposal's, whichever come first in the year and whichever are in force.
    #[test]
    fn the_newer_announcement_gives_the_proposals_days() {
        let (early, late) = ((10, 19, 23), (10, 26, 30));
        let week = |id: &str, (month, from, to): (u32, u32, u32)| {
            let (from, to) = (date(2026, month, from), date(2026, month, to));
            let mut said = claim(ClaimKind::Break, from, Some(to), "Reading week");
            said.evidence = evidence(id);
            said
        };
        let posted = [("first", 1), ("second", 2)].map(|(id, day)| (id, at(2026, 9, day)));
        let posted: BTreeMap<String, Timestamp> =
            posted.map(|(id, at)| (id.to_string(), at.unwrap())).into();
        // Who says the early week, who the late one, and which is the proposal's.
        for (one, other, own) in [
            ("first", "second", late),
            ("second", "first", early),
            ("outline", "second", early),
            ("second", "second", early),
        ] {
            for kept in [None, Some(one), Some(other)] {
                let case = format!("{one} {other} {kept:?}");
                let mut dates = fall();
                dates.retain(|said| said.kind != ClaimKind::Break);
                let weeks = [week(one, early), week(other, late)];
                let mut i_kept = Vec::new();
                for (id, said) in [one, other].into_iter().zip(weeks) {
                    if kept != Some(id) || one == other {
                        dates.push(said);
                        continue;
                    }
                    // (Nothing says that the one in force is the older one, so it stays.)
                    let mut own = in_force(DateKind::BreakSpan, said.date, said.end, &[]);
                    own.date.label = "Reading week".into();
                    own.date.evidence = vec![evidence(id)];
                    i_kept.push(own);
                }
                let v = validated(dates, Vec::new());
                let mut i = input(&v, date(2026, 9, 28));
                i.checks.posted = posted.clone();
                // (Next to the outline the one in force is the proposal's.)
                let own = match i_kept.first() {
                    Some(kept) if one == "outline" => kept.date.date,
                    _ => date(2026, own.0, own.1),
                };
                i.checks.kept = i_kept;
                let a = assemble(&i).unwrap();
                let starts = a.calendar.breaks.iter().map(|off| off.span.start);
                assert_eq!(starts.collect::<Vec<_>>(), [own], "{case}");
                let question = a.conflicts.iter().find(|c| c.kind == DateKind::BreakSpan);
                let days = question.unwrap().options.iter().map(|option| option.date);
                let days: Vec<NaiveDate> = days.collect();
                assert_eq!((days.len(), days[0]), (2, own), "{case}");
            }
        }
        let exams = |id: &str, from: u32| {
            let (from, to) = (date(2026, 12, from), date(2026, 12, 22));
            let mut said = claim(ClaimKind::ExamPeriod, from, Some(to), "Exams");
            said.evidence = evidence(id);
            said
        };
        for (read, kept, own) in [("second", "first", 9), ("first", "second", 10)] {
            let mut dates = fall();
            dates.retain(|said| said.kind != ClaimKind::ExamPeriod);
            dates.push(exams(read, 9));
            let v = validated(dates, Vec::new());
            let mut i = input(&v, date(2026, 9, 28));
            i.checks.posted = posted.clone();
            let days = exams(kept, 10);
            let mut in_force = in_force(DateKind::ExamPeriod, days.date, days.end, &[]);
            in_force.date.evidence = vec![evidence(kept)];
            i.checks.kept = vec![in_force];
            let calendar = assemble(&i).unwrap().calendar;
            let start = calendar.exam_period.unwrap().start;
            assert_eq!(start, date(2026, 12, own), "{read}");
        }
    }

    /// The outline and another material give the final exam another day: neither is kept as the
    /// day of the exam. The proposal shows both.
    #[test]
    fn a_final_exam_the_materials_disagree_about_has_no_day() {
        let exam = |day, material: &str| {
            let mut said = claim(
                ClaimKind::FinalExam,
                date(2026, 12, day),
                None,
                "Final exam",
            );
            said.evidence = evidence(material);
            said
        };
        for (other, kept) in [(16, None), (15, Some(date(2026, 12, 15)))] {
            let mut dates = fall();
            dates.extend([exam(15, "outline"), exam(other, "announcement")]);
            let v = validated(dates, Vec::new());
            let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
            assert_eq!(a.calendar.final_exam_on, kept);
            let shown = a.dates.iter().find(|d| d.kind == DateKind::FinalExam);
            let others = shown.unwrap().alternatives.len();
            assert_eq!(others, usize::from(kept.is_none()));
            assert!(!a.passing || kept.is_some());
        }
    }

    /// V9: the syllabus and a later schedule page disagree about the reading week.
    #[test]
    fn different_materials_give_alternatives_with_the_later_one_first() {
        let mut dates = fall();
        let mut schedule = claim(
            ClaimKind::Break,
            date(2026, 10, 27),
            Some(date(2026, 10, 31)),
            "Reading week",
        );
        schedule.evidence = evidence("schedule");
        schedule.published_at = at(2026, 9, 10);
        dates.push(schedule);
        // The same date from a second material only adds evidence.
        let mut copy = fall()[0].clone();
        copy.evidence = evidence("announcement");
        dates.push(copy);
        let v = validated(dates, Vec::new());
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        let reading = a
            .dates
            .iter()
            .find(|d| d.kind == DateKind::BreakSpan)
            .unwrap();
        assert_eq!(
            reading.date,
            date(2026, 10, 27),
            "the later-published schedule wins"
        );
        assert_eq!(reading.alternatives.len(), 1);
        assert_eq!(reading.alternatives[0].date, date(2026, 10, 26));
        let first = a
            .dates
            .iter()
            .find(|d| d.kind == DateKind::FirstClass)
            .unwrap();
        assert_eq!(first.evidence.len(), 2);
        assert!(first.alternatives.is_empty());
        // The student chooses: "accept all that pass" doesn't take the default for them.
        assert!(a.conflicts.is_empty() && !a.low_quality);
        assert!(!a.passing);
    }

    fn row(week: u32, starts: NaiveDate, kind: WeekKind) -> ValidWeek {
        ValidWeek {
            week,
            run: 0,
            starts_on: Some(starts),
            monday: Some(monday_of(starts)),
            kind,
            own_date: true,
            week_of: false,
            work: Work::No,
            beside: false,
            two_days: false,
            place: None,
            week_off: Some(kind == WeekKind::Break),
            called_off: None,
            topic: None,
            evidence: DateEvidence {
                quote: Some(format!("Week {week}: {kind:?}")),
                ..evidence("schedule")
            },
            published_at: at(2026, 8, 20),
        }
    }

    /// CAL-22 (the assembly part): two first classes make a full-year course; the table
    /// restarts or continues the numbering.
    #[test]
    fn two_first_classes_make_a_full_year_course() {
        let dates = vec![
            claim(
                ClaimKind::FirstClass,
                date(2026, 9, 8),
                None,
                "Fall classes begin",
            ),
            claim(
                ClaimKind::LastClass,
                date(2026, 12, 8),
                None,
                "Fall classes end",
            ),
            claim(
                ClaimKind::FirstClass,
                date(2027, 1, 11),
                None,
                "Winter classes begin",
            ),
            claim(
                ClaimKind::LastClass,
                date(2027, 4, 9),
                None,
                "Winter classes end",
            ),
        ];
        // No table: the numbering continues (the first half has 14 weeks).
        let v = validated(dates.clone(), Vec::new());
        let a = assemble(&input(&v, date(2027, 1, 20))).unwrap();
        assert_eq!(a.calendar.segments.len(), 2);
        assert_eq!(a.calendar.segments[1].first_week_number, 15);
        assert_eq!(a.calendar.segments[0].last_class, Some(date(2026, 12, 8)));
        assert_eq!(a.calendar.segments[1].last_class, Some(date(2027, 4, 9)));
        assert_eq!(a.resulting_week_today, Some(16));
        assert!(a.conflicts.is_empty(), "{:?}", a.conflicts);
        assert_eq!(open(&a), [(NotShownCode::SecondHalfNumber, 1)]);
        // A table that restarts at week 1 in January.
        let weeks = vec![
            row(1, date(2026, 9, 8), WeekKind::Teaching),
            row(2, date(2026, 9, 15), WeekKind::Teaching),
            row(1, date(2027, 1, 11), WeekKind::Teaching),
            row(2, date(2027, 1, 18), WeekKind::Teaching),
        ];
        let v = validated(dates, weeks);
        let a = assemble(&input(&v, date(2027, 1, 20))).unwrap();
        assert_eq!(a.calendar.segments[1].first_week_number, 1);
        assert_eq!(a.resulting_week_today, Some(2));
        assert_eq!(a.calendar.weeks.len(), 4);
    }

    fn year() -> Vec<ValidDate> {
        vec![
            claim(ClaimKind::FirstClass, date(2026, 9, 8), None, "Fall"),
            claim(
                ClaimKind::Break,
                date(2026, 10, 26),
                Some(date(2026, 10, 30)),
                "Reading week",
            ),
            claim(ClaimKind::LastClass, date(2026, 12, 8), None, "Fall ends"),
            claim(ClaimKind::FirstClass, date(2027, 1, 11), None, "Winter"),
            claim(ClaimKind::LastClass, date(2027, 4, 9), None, "Winter ends"),
        ]
    }

    /// The winter half goes on from the fall's last week as the fall counts it: its reading
    /// week only where the table numbers it.
    #[test]
    fn the_second_half_goes_on_from_the_first_halfs_own_count() {
        let v = validated(year(), Vec::new());
        let a = assemble(&input(&v, date(2027, 1, 20))).unwrap();
        // 14 calendar weeks, 13 of classes.
        assert_eq!(a.calendar.segments[1].first_week_number, 14);
        assert_eq!(a.resulting_week_today, Some(15));
        // Numbered in the fall's table (the winter has no rows).
        let weeks = vec![
            row(7, date(2026, 10, 20), WeekKind::Teaching),
            row(8, date(2026, 10, 27), WeekKind::Break),
        ];
        let v = validated(year(), weeks);
        let a = assemble(&input(&v, date(2027, 1, 20))).unwrap();
        assert!(a.calendar.breaks[0].numbered);
        assert_eq!(a.calendar.segments[1].first_week_number, 15);
        // A second table that starts again, without dates of its own.
        let undated = |week| ValidWeek {
            run: 1,
            starts_on: None,
            monday: None,
            ..row(week, date(2027, 1, 11), WeekKind::Teaching)
        };
        let weeks = vec![
            row(1, date(2026, 9, 8), WeekKind::Teaching),
            undated(1),
            undated(2),
        ];
        let v = validated(year(), weeks);
        let a = assemble(&input(&v, date(2027, 1, 20))).unwrap();
        assert_eq!(a.calendar.segments[1].first_week_number, 1);
        assert_eq!(a.resulting_week_today, Some(2));
    }

    /// `count` weekly rows from week `first`, the first on `start`.
    fn weekly(first: u32, start: NaiveDate, count: u32) -> Vec<ValidWeek> {
        (0..count)
            .map(|i| {
                let on = add_days(start, 7 * i64::from(i));
                row(first + i, on, WeekKind::Teaching)
            })
            .collect()
    }

    /// The reader gave the year's first and last class only, and the whole table.
    #[test]
    fn a_full_year_table_gives_the_halves_no_claim_names() {
        let ends = || {
            vec![
                claim(ClaimKind::FirstClass, date(2026, 9, 8), None, "First"),
                claim(ClaimKind::LastClass, date(2027, 4, 6), None, "Last"),
            ]
        };
        for (january, name) in [(13, "goes on"), (1, "starts again")] {
            let mut weeks = weekly(1, date(2026, 9, 8), 12);
            weeks.extend(weekly(january, date(2027, 1, 12), 12));
            let v = validated(ends(), weeks);
            let a = assemble(&input(&v, date(2027, 1, 20))).unwrap();
            assert_eq!(
                a.calendar.segments,
                [
                    TeachingSegment {
                        first_class: date(2026, 9, 8),
                        last_class: Some(date(2026, 11, 24)),
                        first_week_number: 1,
                    },
                    TeachingSegment {
                        first_class: date(2027, 1, 12),
                        last_class: Some(date(2027, 4, 6)),
                        first_week_number: january,
                    },
                ],
                "{name}"
            );
            // The rows show the second half's first class; nothing states the first half's last.
            assert!(a.conflicts.is_empty(), "{name}: {:?}", a.conflicts);
            assert_eq!(open(&a), [(NotShownCode::LastClass, 0)], "{name}");
        }
        // Not two halves: numbers that jump, or a short course with a gap.
        let mut weeks = weekly(1, date(2026, 9, 8), 12);
        weeks.extend(weekly(18, date(2027, 1, 12), 12));
        let v = validated(ends(), weeks);
        let a = assemble(&input(&v, date(2027, 1, 20))).unwrap();
        assert_eq!(a.calendar.segments.len(), 1);
        assert!(!a.passing, "the segment is too long");
        let mut weeks = weekly(1, date(2026, 9, 8), 4);
        weeks.extend(weekly(5, date(2026, 11, 10), 5));
        let v = validated(fall(), weeks);
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert_eq!(a.calendar.segments.len(), 1);
    }

    #[test]
    fn repeated_rows_of_a_week_are_one_week() {
        let lecture = |week, on, topic: &str| ValidWeek {
            topic: Some(topic.into()),
            ..row(week, on, WeekKind::Teaching)
        };
        let weeks = vec![
            lecture(1, date(2026, 9, 8), "Basics"),
            lecture(1, date(2026, 9, 10), "More basics"),
            lecture(2, date(2026, 9, 15), "Sampling"),
            lecture(2, date(2026, 9, 17), "Sampling"),
            lecture(3, date(2026, 9, 22), "Methods"),
        ];
        let v = validated(no_break(), weeks);
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        let shown: Vec<(u32, NaiveDate, Option<&str>)> = a
            .calendar
            .weeks
            .iter()
            .map(|w| (w.number, w.starts_on, w.topic.as_deref()))
            .collect();
        assert_eq!(
            shown,
            [
                (1, date(2026, 9, 8), Some("Basics; More basics")),
                (2, date(2026, 9, 15), Some("Sampling")),
                (3, date(2026, 9, 22), Some("Methods")),
            ]
        );
        assert!(a.conflicts.is_empty(), "{:?}", a.conflicts);
        assert!(a.dropped.is_empty() && !a.low_quality, "{:?}", a.dropped);
        // A first class on Thursday and the next one on Tuesday are five days apart, in two
        // weeks.
        let weeks = vec![
            row(1, date(2026, 9, 10), WeekKind::Teaching),
            row(2, date(2026, 9, 15), WeekKind::Teaching),
        ];
        let mut dates = fall();
        dates[0].date = date(2026, 9, 10);
        let v = validated(dates, weeks);
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert_eq!(a.calendar.weeks.len(), 2);
        // Two numbers in one calendar week: the table contradicts itself.
        let weeks = vec![
            row(1, date(2026, 9, 8), WeekKind::Teaching),
            row(2, date(2026, 9, 10), WeekKind::Teaching),
        ];
        let v = validated(fall(), weeks);
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert!(a.calendar.weeks.is_empty() && !a.passing);
    }

    #[test]
    fn the_first_week_is_counted_back_from_the_table() {
        let numbers = |dates: Vec<ValidDate>, weeks: Vec<ValidWeek>| {
            let v = validated(dates, weeks);
            let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
            let numbered = a.calendar.breaks.first().is_some_and(|b| b.numbered);
            let first = a.calendar.segments[0].first_week_number;
            let misfits = [NotShownCode::WeekDoesNotFit, NotShownCode::FirstClass];
            let fits = !open(&a).iter().any(|(code, _)| misfits.contains(code));
            (first, numbered, a.conflicts.is_empty() && fits)
        };
        // The week of the first class has no row, and Week 1 is the week after. No row names a
        // Week 0: a due date in the row of Week 1 gives the same.
        let weeks = || weekly(1, date(2026, 9, 15), 3);
        assert_eq!(numbers(no_break(), weeks()), (1, false, false));
        let with_zero = || {
            let zero = ValidWeek {
                starts_on: None,
                monday: None,
                ..row(0, date(2026, 9, 8), WeekKind::Teaching)
            };
            weeks().into_iter().chain([zero]).collect()
        };
        assert_eq!(numbers(no_break(), with_zero()), (0, false, true));
        let weeks = weekly(2, date(2026, 9, 15), 3);
        assert_eq!(numbers(no_break(), weeks), (1, false, true));
        // "First class September 8", "Week 3 (Sept 15)": it was Week 2 (two weeks' rows).
        let weeks = weekly(3, date(2026, 9, 15), 3);
        assert_eq!(numbers(no_break(), weeks), (2, false, true));
        let weeks = weekly(3, date(2026, 9, 15), 1);
        assert_eq!(numbers(no_break(), weeks), (1, false, false), "one row");
        // After the reading week: the number tells whether the table counts it.
        let weeks = weekly(8, date(2026, 11, 3), 3);
        assert_eq!(numbers(fall(), weeks), (1, false, true));
        let weeks = weekly(9, date(2026, 11, 3), 3);
        assert_eq!(numbers(fall(), weeks), (1, true, true));
        // A number that neither count gives.
        let weeks = weekly(7, date(2026, 11, 3), 3);
        assert_eq!(numbers(fall(), weeks), (1, false, false));
        // Week 1 weeks after the first class: one of the two is wrong.
        let weeks = weekly(1, date(2026, 9, 22), 3);
        assert_eq!(numbers(no_break(), weeks), (1, false, false));
    }

    #[test]
    fn classes_outside_the_first_and_last_class_are_conflicts() {
        let options = |weeks: Vec<ValidWeek>| -> Vec<(DateKind, Vec<NaiveDate>)> {
            let v = validated(no_break(), weeks);
            let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
            assert!(!a.passing);
            a.conflicts
                .iter()
                .map(|c| {
                    assert_eq!(c.code, ConflictCode::Inconsistent);
                    (c.kind, c.options.iter().map(|o| o.date).collect())
                })
                .collect()
        };
        // A class the week before the first one.
        assert_eq!(
            options(weekly(1, date(2026, 9, 1), 3)),
            [(
                DateKind::FirstClass,
                vec![date(2026, 9, 8), date(2026, 9, 1)]
            )]
        );
        // Classes after the last one (Tuesday, December 8): the latest is the other option.
        assert_eq!(
            options(weekly(13, date(2026, 12, 1), 4)),
            [(
                DateKind::LastClass,
                vec![date(2026, 12, 8), date(2026, 12, 22)]
            )]
        );
        // The last class's own week, exam rows and breaks are no contradiction.
        let mut weeks = weekly(13, date(2026, 12, 1), 2);
        weeks.push(row(15, date(2026, 12, 15), WeekKind::Exam));
        assert_eq!(options(weeks), []);
    }

    /// What the materials state in plain words and the reader passed over.
    #[test]
    fn a_stated_class_the_reader_passed_over_is_a_conflict() {
        let stated = |kind, on| claim(kind, on, None, "Classes begin");
        let conflicts = |dates: Vec<ValidDate>, statement: ValidDate| {
            let v = validated(dates, Vec::new());
            let mut i = input(&v, date(2026, 9, 28));
            i.checks.stated = vec![statement];
            let a = assemble(&i).unwrap();
            assert!(!a.passing);
            let conflicts = a.conflicts.iter();
            conflicts
                .map(|c| (c.kind, c.options.iter().map(|o| o.date).collect()))
                .collect::<Vec<(DateKind, Vec<NaiveDate>)>>()
        };
        // The same date, or one the proposal already shows as another reading.
        assert_eq!(
            conflicts(fall(), stated(ClaimKind::FirstClass, date(2026, 9, 8))),
            []
        );
        let mut two = fall();
        two.push(stated(ClaimKind::FirstClass, date(2026, 9, 10)));
        assert_eq!(
            conflicts(two, stated(ClaimKind::FirstClass, date(2026, 9, 10))),
            []
        );
        // Another date: the reader may have followed words planted in the outline.
        assert_eq!(
            conflicts(fall(), stated(ClaimKind::FirstClass, date(2026, 9, 21))),
            [(
                DateKind::FirstClass,
                vec![date(2026, 9, 8), date(2026, 9, 21)]
            )]
        );
        assert_eq!(
            conflicts(fall(), stated(ClaimKind::LastClass, date(2026, 11, 13))),
            [(
                DateKind::LastClass,
                vec![date(2026, 12, 8), date(2026, 11, 13)]
            )]
        );
    }

    #[test]
    fn a_break_row_gives_a_break_without_a_claim() {
        let mut dates = fall();
        let reading = dates.remove(1);
        let mut weeks = weekly(1, date(2026, 9, 8), 3);
        weeks.extend(weekly(8, date(2026, 11, 3), 2));
        let mut v = validated(dates, weeks);
        v.row_breaks = vec![reading];
        let a = assemble(&input(&v, date(2026, 10, 28))).unwrap();
        assert_eq!(a.calendar.breaks.len(), 1);
        assert_eq!(a.calendar.breaks[0].kind, BreakKind::ReadingWeek);
        assert!(!a.calendar.breaks[0].numbered);
        assert_eq!(a.resulting_phase, CoursePhase::Break);
        assert!(a.conflicts.is_empty(), "{:?}", a.conflicts);
        assert_eq!(open(&a), [(NotShownCode::WeekAfterBreak, 0)]);
        // Not from a table that contradicts itself.
        v.weeks[1].starts_on = Some(date(2026, 9, 10));
        v.weeks[1].monday = Some(date(2026, 9, 7));
        let a = assemble(&input(&v, date(2026, 10, 28))).unwrap();
        assert!(a.calendar.weeks.is_empty() && a.calendar.breaks.is_empty());
    }

    #[test]
    fn the_table_decides_week_zero_and_numbered_breaks() {
        let weeks = vec![
            row(0, date(2026, 9, 8), WeekKind::Teaching),
            row(1, date(2026, 9, 15), WeekKind::Teaching),
            row(7, date(2026, 10, 26), WeekKind::Break),
            row(8, date(2026, 11, 2), WeekKind::Teaching),
        ];
        let v = validated(fall(), weeks);
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert_eq!(a.calendar.segments[0].first_week_number, 0);
        assert!(a.calendar.breaks[0].numbered);
        assert_eq!(a.resulting_week_today, Some(3));
        assert!(
            a.dates
                .iter()
                .any(|d| d.kind == DateKind::WeekStart && d.week == Some(7))
        );
        // Two restarts: the table goes.
        let bad = vec![
            row(1, date(2026, 9, 8), WeekKind::Teaching),
            row(1, date(2026, 9, 15), WeekKind::Teaching),
            row(1, date(2026, 9, 22), WeekKind::Teaching),
        ];
        let v = validated(fall(), bad);
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert!(a.calendar.weeks.is_empty());
        assert!(a.low_quality && !a.passing);
    }

    /// A table from "Week 0" puts week 1 a week after the first class: notes that number week
    /// 1 from that week agree with it (no conflict).
    #[test]
    fn notes_that_number_week_one_agree_with_a_week_zero_table() {
        let weeks = vec![
            row(0, date(2026, 9, 8), WeekKind::Teaching),
            row(1, date(2026, 9, 15), WeekKind::Teaching),
        ];
        let v = validated(fall(), weeks);
        let mut i = input(&v, date(2026, 9, 28));
        i.checks = CrossChecks {
            fit: Some((date(2026, 9, 14), 3)),
            ..CrossChecks::default()
        };
        let a = assemble(&i).unwrap();
        assert_eq!(a.calendar.segments[0].first_week_number, 0);
        assert!(!a.disagrees_with_notes, "{:?}", a.conflicts);
    }

    #[test]
    fn a_break_that_is_too_long_by_itself_is_dropped() {
        let mut dates = fall();
        dates.push(claim(
            ClaimKind::Break,
            date(2026, 11, 2),
            Some(date(2026, 12, 7)),
            "Project weeks",
        ));
        let mut v = validated(dates, Vec::new());
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert_eq!(a.calendar.breaks.len(), 1);
        assert!(
            a.dropped
                .iter()
                .any(|d| d.reason == DropReason::Inconsistent && d.count == 1)
        );
        // Five weeks are not too long.
        v.dates.last_mut().unwrap().end = Some(date(2026, 12, 6));
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert_eq!(a.calendar.breaks.len(), 2);
    }

    /// V8: PageLamp's own evidence disagrees.
    /// V8: a reading week the school's calendar puts elsewhere is a conflict with both options
    /// (the school's without a label), and the calendar is at most Medium once accepted; the
    /// same week agrees.
    #[test]
    fn a_reading_week_the_school_puts_elsewhere_is_a_conflict() {
        let v = validated(fall(), Vec::new());
        let span = |start, end| DateSpan {
            start: date(2026, 10, start),
            end: date(2026, 10, end),
        };
        let mut i = input(&v, date(2026, 10, 5));
        i.checks.school_reading_weeks = vec![span(26, 30)];
        let a = assemble(&i).unwrap();
        assert!(
            !a.conflicts
                .iter()
                .any(|c| c.code == ConflictCode::DiffersFromInstitutionCalendar)
        );
        i.checks.school_reading_weeks = vec![span(19, 23)];
        let a = assemble(&i).unwrap();
        let conflict = a
            .conflicts
            .iter()
            .find(|c| c.code == ConflictCode::DiffersFromInstitutionCalendar)
            .expect("a conflict");
        assert_eq!(conflict.kind, DateKind::BreakSpan);
        let options: Vec<(NaiveDate, Option<NaiveDate>)> =
            conflict.options.iter().map(|o| (o.date, o.end)).collect();
        assert_eq!(
            options,
            [
                (date(2026, 10, 26), Some(date(2026, 10, 30))),
                (date(2026, 10, 19), Some(date(2026, 10, 23)))
            ]
        );
        assert!(
            conflict.options[1].label.is_empty(),
            "no label from the school"
        );
        assert!(a.disagrees_with_notes && !a.passing);
    }

    /// The school's reading weeks of a proposal: what the calendar has of them, and the numbers.
    fn schools(a: &Assembled) -> Vec<(NaiveDate, Option<bool>)> {
        let dates = a.dates.iter().filter(|date| date.from_institution);
        dates
            .inspect(|date| {
                assert_eq!(date.kind, DateKind::BreakSpan);
                assert_eq!(date.break_kind, Some(BreakKind::ReadingWeek));
                assert!(date.evidence.is_empty() && date.label.is_empty());
            })
            .map(|date| (date.date, date.numbered))
            .collect()
    }

    fn with_school(v: &Validated, weeks: &[DateSpan]) -> Assembled {
        let mut i = input(v, date(2026, 10, 5));
        i.checks.school_reading_weeks = weeks.to_vec();
        assemble(&i).unwrap()
    }

    fn week_off(y: i32, m: u32, start: u32) -> DateSpan {
        let start = date(y, m, start);
        DateSpan {
            start,
            end: add_days(start, 4),
        }
    }

    /// An outline that names no reading week: the school's is the proposal's too, marked as the
    /// school's, and the weeks after it are counted past it.
    #[test]
    fn a_reading_week_no_words_name_is_the_schools() {
        let school = [week_off(2026, 10, 26)];
        let a = with_school(&validated(no_break(), Vec::new()), &school);
        assert_eq!(schools(&a), [(date(2026, 10, 26), Some(false))]);
        assert!(a.conflicts.is_empty() && !a.disagrees_with_notes);
        assert!(a.school_weeks_known);
        assert!(!with_school(&validated(no_break(), Vec::new()), &[]).school_weeks_known);
        // Only what was missing without it is.
        assert_eq!(open(&a), [(NotShownCode::WeekNumbers, 0)]);
        let term = resolution_of(&a.calendar);
        assert_eq!(teaching_week_on(&term, date(2026, 10, 28)), None);
        assert_eq!(teaching_week_on(&term, date(2026, 11, 2)), Some(8));

        // The numbers near the start and the end show whether its week has one.
        for (last, numbered) in [(12, false), (13, true)] {
            let rows = vec![
                row(1, date(2026, 9, 8), WeekKind::Teaching),
                row(last, date(2026, 12, 1), WeekKind::Teaching),
            ];
            let a = with_school(&validated(no_break(), rows), &school);
            assert_eq!(schools(&a), [(date(2026, 10, 26), Some(numbered))]);
            assert!(a.passing, "{last} {:?} {:?}", a.conflicts, a.not_shown);
        }
        // A number at one end only leaves it open.
        let start = vec![row(1, date(2026, 9, 8), WeekKind::Teaching)];
        assert!(!with_school(&validated(no_break(), start), &school).passing);
    }

    /// Also beside a break of the outline's own: its numbers say nothing about the weeks after
    /// the school's.
    #[test]
    fn the_schools_week_beside_another_break_needs_the_numbers_at_both_ends() {
        let school = [week_off(2026, 11, 9)];
        let around = |last: Option<(u32, NaiveDate)>| {
            let mut rows = vec![
                row(1, date(2026, 9, 8), WeekKind::Teaching),
                row(5, date(2026, 10, 6), WeekKind::Teaching),
                row(6, date(2026, 10, 20), WeekKind::Teaching),
            ];
            rows.extend(last.map(|(week, on)| row(week, on, WeekKind::Teaching)));
            let mut dates = no_break();
            let off = (date(2026, 10, 12), Some(date(2026, 10, 16)));
            dates.push(claim(ClaimKind::Break, off.0, off.1, "No classes"));
            with_school(&validated(dates, rows), &school)
        };
        let a = around(None);
        assert_eq!(schools(&a), [(date(2026, 11, 9), Some(false))]);
        assert_eq!(open(&a), [(NotShownCode::WeekNumbers, 0)]);
        assert!(around(Some((11, date(2026, 12, 1)))).passing);
    }

    #[test]
    fn the_schools_week_gives_way_to_what_the_outline_has_in_it() {
        let school = [week_off(2026, 10, 26)];
        let with = |label: &str, start, end, rows: Vec<ValidWeek>| {
            let mut dates = no_break();
            let days = (date(2026, 10, start), Some(date(2026, 10, end)));
            dates.push(claim(ClaimKind::Break, days.0, days.1, label));
            with_school(&validated(dates, rows), &school)
        };
        // The same week by another name, or a part of it called the reading week.
        for (label, start, end) in [
            ("No classes", 26, 30),
            ("Fall recess", 22, 27),
            ("Reading week", 29, 30),
        ] {
            let a = with(label, start, end, Vec::new());
            assert_eq!(schools(&a), [], "{label}");
            assert!(a.conflicts.is_empty(), "{label} {:?}", a.conflicts);
            assert_eq!(a.calendar.breaks.len(), 1);
        }
        // A day off in it isn't the week, and a week off elsewhere isn't it either.
        assert_eq!(schools(&with("Holiday", 28, 28, Vec::new())).len(), 1);
        assert_eq!(schools(&with("No classes", 5, 9, Vec::new())).len(), 1);

        // A class in it: the course has none. (Not one whose date is worked out, nor a row that
        // is off.)
        let class = row(8, date(2026, 10, 27), WeekKind::Teaching);
        let a = with_school(&validated(no_break(), vec![class.clone()]), &school);
        assert!(schools(&a).is_empty() && a.conflicts.is_empty());
        assert!(a.calendar.breaks.is_empty());
        // Also a row dated on the Monday of a week that the school takes off from Tuesday on, and a
        // class on one of two days off; a row of the table that is no class isn't one.
        let days = |start, end| DateSpan {
            start: date(2026, 10, start),
            end: date(2026, 10, end),
        };
        for (span, on, kind, count) in [
            (days(27, 30), 26, WeekKind::Teaching, 0),
            (days(29, 30), 29, WeekKind::Teaching, 0),
            (days(26, 30), 26, WeekKind::Exam, 1),
        ] {
            let rows = vec![row(8, date(2026, 10, on), kind)];
            let a = with_school(&validated(no_break(), rows), &[span]);
            assert_eq!(schools(&a).len(), count, "{span:?} {kind:?}");
        }
        let mut derived = class.clone();
        derived.evidence.derived = true;
        let off = ValidWeek {
            week_off: Some(true),
            ..class.clone()
        };
        for row in [derived, off] {
            let a = with_school(&validated(no_break(), vec![row]), &school);
            assert_eq!(schools(&a).len(), 1);
        }
        // Whoever found the row.
        let v = validated(no_break(), Vec::new());
        let mut i = input(&v, date(2026, 10, 5));
        i.checks.school_reading_weeks = school.to_vec();
        i.checks.rows = vec![class];
        assert!(schools(&assemble(&i).unwrap()).is_empty());
        // Or whether only the text numbers that week; not where it calls it off, and not by a
        // number that stands for something else.
        i.checks.rows = Vec::new();
        for (words, beside, count) in [
            ("Week 8 (October 26): Stones", true, 0),
            ("Week 8 (October 26): reading week", true, 1),
            ("Week 8 (October 26): no class", true, 1),
            ("The essay of week 8 is due on October 26", false, 1),
        ] {
            i.checks.facts.marks = vec![WeekMark {
                week: 8,
                on: date(2026, 10, 26),
                mondays: vec![date(2026, 10, 26)],
                beside,
                class: beside,
                of_work: false,
                evidence: DateEvidence {
                    quote: Some(words.into()),
                    ..evidence("outline")
                },
            }];
            assert_eq!(schools(&assemble(&i).unwrap()).len(), count, "{words}");
        }
    }

    /// Only a week between the first and the last class of a half.
    #[test]
    fn the_schools_week_counts_inside_the_classes_only() {
        let v = validated(year(), Vec::new());
        for (week, count) in [
            (week_off(2026, 8, 31), 0),
            (week_off(2026, 9, 7), 0),
            (week_off(2026, 12, 7), 0),
            (week_off(2026, 12, 14), 0),
            (week_off(2027, 1, 11), 0),
            (week_off(2027, 2, 15), 1),
            (week_off(2027, 4, 5), 0),
            (week_off(2027, 4, 12), 0),
        ] {
            let a = with_school(&v, &[week]);
            assert_eq!(schools(&a).len(), count, "{week:?}");
        }
        // The first and the last class are no days off, whatever else the week is.
        let span = |start, end| DateSpan { start, end };
        for week in [
            span(date(2026, 9, 8), date(2026, 9, 11)),
            span(date(2026, 12, 2), date(2026, 12, 8)),
        ] {
            assert_eq!(schools(&with_school(&v, &[week])), [], "{week:?}");
        }
        // Without a last class, the exams end the classes.
        let mut dates = no_break();
        dates.retain(|claim| claim.kind != ClaimKind::LastClass);
        let v = validated(dates, Vec::new());
        assert_eq!(
            schools(&with_school(&v, &[week_off(2026, 10, 26)])).len(),
            1
        );
        assert_eq!(schools(&with_school(&v, &[week_off(2026, 12, 7)])), []);
    }

    /// One day called a "break", beside numbers that leave a week out: it is the school's week
    /// they go past.
    #[test]
    fn numbers_that_go_past_the_schools_week_make_no_week_of_another_day() {
        let rows = vec![
            row(7, date(2026, 10, 20), WeekKind::Teaching),
            row(10, date(2026, 11, 17), WeekKind::Teaching),
        ];
        let day = ValidDate {
            day: Some(date(2026, 11, 11)),
            evidence: DateEvidence {
                derived: true,
                ..evidence("outline")
            },
            ..claim(
                ClaimKind::Break,
                date(2026, 11, 9),
                Some(date(2026, 11, 13)),
                "Break",
            )
        };
        let dates = [no_break(), vec![day]].concat();
        let a = with_school(&validated(dates, rows), &[week_off(2026, 10, 26)]);
        let spans: Vec<DateSpan> = a.calendar.breaks.iter().map(|b| b.span).collect();
        let only = date(2026, 11, 11);
        assert_eq!(
            spans,
            [
                week_off(2026, 10, 26),
                DateSpan {
                    start: only,
                    end: only
                }
            ]
        );
    }

    /// Each school week by itself: one half's reading week says nothing about the other's.
    #[test]
    fn a_full_year_course_keeps_the_other_halfs_reading_week() {
        let school = week_off(2027, 2, 15);
        let fall = week_off(2026, 10, 26);
        // The winter half names none: the school's, with the number that its week has in the
        // schedule.
        let through = [(18, 8), (20, 22)];
        let past = [(18, 8), (19, 22)];
        for (numbers, numbered) in [(&[][..], false), (&through, true), (&past, false)] {
            let rows = numbers.iter().map(|(week, on)| ValidWeek {
                run: 1,
                ..row(*week, date(2027, 2, *on), WeekKind::Teaching)
            });
            let a = with_school(&validated(year(), rows.collect()), &[fall, school]);
            assert_eq!(schools(&a), [(date(2027, 2, 15), Some(numbered))]);
            assert!(a.conflicts.is_empty(), "{:?}", a.conflicts);
            assert_eq!(a.calendar.breaks.len(), 2);
        }
        // Elsewhere than the school's of that half: a choice between the two.
        let mut both = year();
        let winter = week_off(2027, 2, 22);
        both.push(claim(
            ClaimKind::Break,
            winter.start,
            Some(winter.end),
            "Winter reading week",
        ));
        let a = with_school(&validated(both, Vec::new()), &[fall, school]);
        let code = ConflictCode::DiffersFromInstitutionCalendar;
        let mut asked = a.conflicts.iter().filter(|c| c.code == code);
        let (question, None) = (asked.next().unwrap(), asked.next()) else {
            panic!("{:?}", a.conflicts);
        };
        assert_eq!(question.segment, 1);
        let options = question.options.iter().map(|o| (o.date, o.numbered));
        assert_eq!(
            options.collect::<Vec<_>>(),
            [
                (date(2027, 2, 22), Some(false)),
                (date(2027, 2, 15), Some(false)),
            ]
        );
        // The outline's own has its words.
        assert_eq!(question.options[0].evidence.len(), 1);
        assert!(question.options[1].evidence.is_empty());
        assert_eq!(schools(&a), []);

        // Its words say so, whatever a reader calls it; two days beside it aren't the week.
        for (words, last, is_asked) in [
            ("No classes February 22–26 (reading week)", 26, true),
            (
                "No classes February 22–23 (reading week is next)",
                23,
                false,
            ),
        ] {
            let mut both = year();
            let mut own = claim(
                ClaimKind::Break,
                winter.start,
                Some(date(2027, 2, last)),
                "No classes",
            );
            own.evidence.quote = Some(words.into());
            both.push(own);
            let a = with_school(&validated(both, Vec::new()), &[fall, school]);
            let asked = a.conflicts.iter().any(|c| c.code == code);
            assert_eq!(asked, is_asked, "{words} {:?}", a.conflicts);
            assert_eq!(schools(&a).len(), usize::from(!is_asked), "{words}");
        }

        // A school with two in one half: the outline names one of them.
        let a = with_school(
            &validated(year(), Vec::new()),
            &[fall, week_off(2026, 11, 16)],
        );
        assert_eq!(schools(&a), [(date(2026, 11, 16), Some(false))]);
        assert!(a.conflicts.is_empty(), "{:?}", a.conflicts);
    }

    /// The winter half goes on from the fall's own weeks, as the dates form counts them: past
    /// the reading week of the outline or the school's.
    #[test]
    fn the_second_half_goes_on_past_the_schools_reading_week() {
        let fall = week_off(2026, 10, 26);
        let mut without = year();
        without.retain(|claim| claim.kind != ClaimKind::Break);
        for dates in [year(), without] {
            let a = with_school(&validated(dates, Vec::new()), &[fall]);
            assert_eq!(a.calendar.breaks.len(), 1);
            assert_eq!(a.calendar.segments[1].first_week_number, 14);
            let halves = &a.calendar.segments;
            let form = crate::calendar::calendar_from_dates(&crate::calendar::DatesDraft {
                first_class: halves[0].first_class,
                first_week_number: 1,
                last_class: halves[0].last_class,
                exams_end: None,
                final_exam_on: None,
                breaks: a.calendar.breaks.clone(),
                second_segment: Some(crate::calendar::SecondSegment {
                    first_class: halves[1].first_class,
                    last_class: halves[1].last_class,
                    restart_numbering: false,
                    first_week_number: None,
                }),
            });
            assert_eq!(form.unwrap().segments, a.calendar.segments);
        }
    }

    /// A professor who posts next week's slides on Thursdays agrees with an outline whose week 1
    /// is the school's own. Elsewhere the same posts may mean a week 1 a week earlier.
    #[test]
    fn posts_for_the_next_week_agree_with_the_schools_first_week() {
        let fitted = |first_week: u32, school: Option<NaiveDate>| {
            let rows = match first_week {
                0 => vec![row(0, date(2026, 9, 8), WeekKind::Teaching)],
                _ => Vec::new(),
            };
            let v = validated(fall(), rows);
            let mut i = input(&v, date(2026, 9, 24));
            // Each Thursday, the number of the week after it.
            i.checks.observations = vec![
                (date(2026, 9, 10), first_week + 1),
                (date(2026, 9, 17), first_week + 2),
                (date(2026, 9, 24), first_week + 3),
            ];
            let fit = add_days(date(2026, 9, 7), -7 * i64::from(first_week));
            i.checks.fit = Some((fit, 3));
            i.checks.school_first_class = school;
            let a = assemble(&i).unwrap();
            assert_eq!(a.calendar.segments[0].first_week_number, first_week);
            let codes = a.conflicts.iter().map(|c| c.code);
            let asked = codes.filter(|code| *code == ConflictCode::DisagreesWithNotes);
            (asked.count(), a.disagrees_with_notes)
        };
        assert_eq!(fitted(1, Some(date(2026, 9, 8))), (0, false));
        // The same week, whatever day classes start at the school.
        assert_eq!(fitted(1, Some(date(2026, 9, 10))), (0, false));
        assert_eq!(fitted(1, None), (1, true));
        assert_eq!(fitted(1, Some(date(2026, 9, 14))), (1, true));
        // From Week 0, the professor may count from 1, and these are the numbers of their own weeks.
        assert_eq!(fitted(0, Some(date(2026, 9, 8))), (1, true));
    }

    /// A class in a week off: one of the two is read wrong.
    #[test]
    fn a_first_class_on_a_day_off_doesnt_fit() {
        let off = |start, end| {
            let mut dates = no_break();
            let days = (date(2026, 9, start), Some(date(2026, 9, end)));
            dates.push(claim(ClaimKind::Break, days.0, days.1, "No class"));
            let v = validated(dates, Vec::new());
            open(&assemble(&input(&v, date(2026, 9, 28))).unwrap())
        };
        let misfit = (NotShownCode::DatesDontFit, 0);
        assert!(off(8, 11).contains(&misfit));
        // Also when it is that day only.
        assert!(off(8, 8).contains(&misfit));
        assert!(!off(9, 10).contains(&misfit));
        assert!(!off(14, 18).contains(&misfit));
    }

    #[test]
    fn cross_checks_become_conflicts_that_are_shown() {
        let v = validated(fall(), Vec::new());
        let mut i = input(&v, date(2026, 10, 5));
        i.checks = CrossChecks {
            fit: Some((date(2026, 9, 14), 3)),
            // 29 days before the first class: outside −7/+21.
            lms_course_start: Some(date(2026, 8, 10)),
            first_class_event: Some(date(2026, 9, 4)),
            observations: Vec::new(),
            school_reading_weeks: Vec::new(),
            stated: Vec::new(),
            ..CrossChecks::default()
        };
        let a = assemble(&i).unwrap();
        let codes: Vec<ConflictCode> = a.conflicts.iter().map(|c| c.code).collect();
        assert_eq!(
            codes,
            [
                ConflictCode::DisagreesWithNotes,
                ConflictCode::DisagreesWithLmsDates,
                ConflictCode::DisagreesWithClassEvent
            ]
        );
        assert!(a.disagrees_with_notes);
        assert!(!a.passing);
        assert_eq!(
            a.calendar.segments[0].first_class,
            date(2026, 9, 8),
            "never dropped"
        );
        // Materials a week ahead agree; most materials two weeks off disagree.
        let mut i = input(&v, date(2026, 10, 5));
        i.checks.observations = vec![
            (date(2026, 9, 21), 3),
            (date(2026, 9, 28), 5),
            (date(2026, 10, 5), 5),
        ];
        let disagree = (NotShownCode::NotesDisagree, 0);
        assert!(!open(&assemble(&i).unwrap()).contains(&disagree));
        i.checks.observations = vec![
            (date(2026, 9, 21), 6),
            (date(2026, 9, 28), 7),
            (date(2026, 10, 5), 5),
        ];
        let a = assemble(&i).unwrap();
        assert!(a.disagrees_with_notes && !a.passing);
        assert!(open(&a).contains(&disagree));
    }

    /// A sync reads class events only so far back. Later in the term the earliest one it has is
    /// no first class, and it isn't offered as one.
    #[test]
    fn class_events_disagree_only_while_they_can_show_the_first_class() {
        let v = validated(fall(), Vec::new());
        let options = |event: NaiveDate, today: NaiveDate| {
            let mut i = input(&v, today);
            i.checks.first_class_event = Some(event);
            let a = assemble(&i).unwrap();
            let class = ConflictCode::DisagreesWithClassEvent;
            let conflict = a.conflicts.into_iter().find(|c| c.code == class);
            conflict.map(|c| c.options.iter().map(|o| o.date).collect::<Vec<_>>())
        };
        let first = date(2026, 9, 8);
        // At the start of the term: a weekly class first meets within the week.
        let start = date(2026, 9, 15);
        assert_eq!(options(date(2026, 9, 14), start), None);
        let later = date(2026, 9, 15);
        assert_eq!(options(later, start), Some(vec![first, later]));
        assert_eq!(options(later, date(2026, 8, 20)), Some(vec![first, later]));
        // A day more, and the sync may have left the first classes out.
        assert_eq!(options(later, date(2026, 9, 16)), None);
        assert_eq!(options(date(2026, 10, 14), date(2026, 10, 20)), None);
        // One before the first class disagrees whenever it is seen.
        for today in [date(2026, 8, 20), start, date(2026, 11, 2)] {
            assert_eq!(options(date(2026, 9, 5), today), None);
            let before = date(2026, 9, 4);
            assert_eq!(options(before, today), Some(vec![first, before]));
        }
    }

    #[test]
    fn materials_numbered_past_the_reading_week_agree_with_the_calendar() {
        // Weeks 8 to 10 after an unnumbered reading week: the plain fit is a week late.
        let v = validated(fall(), Vec::new());
        let mut i = input(&v, date(2026, 11, 18));
        i.checks.fit = Some((date(2026, 9, 14), 3));
        i.checks.observations = vec![
            (date(2026, 11, 3), 8),
            (date(2026, 11, 10), 9),
            (date(2026, 11, 17), 10),
        ];
        let a = assemble(&i).unwrap();
        assert!(a.conflicts.is_empty(), "{:?}", a.conflicts);
        assert!(!a.disagrees_with_notes);
        // (Posts prove nothing: the outline doesn't say which week follows the break.)
        assert_eq!(open(&a), [(NotShownCode::WeekAfterBreak, 0)]);
        // Two weeks behind is a conflict, offering week 1 as the calendar counts it.
        i.checks.fit = Some((date(2026, 9, 28), 3));
        i.checks.observations = vec![
            (date(2026, 11, 3), 6),
            (date(2026, 11, 10), 7),
            (date(2026, 11, 17), 8),
        ];
        let a = assemble(&i).unwrap();
        assert_eq!(a.conflicts[0].code, ConflictCode::DisagreesWithNotes);
        assert_eq!(a.conflicts[0].options[1].date, date(2026, 9, 21));
    }

    #[test]
    fn another_year_and_bad_output() {
        let mut v = validated(fall(), Vec::new());
        v.stated_term_another_year = true;
        let a = assemble(&input(&v, date(2026, 9, 28))).unwrap();
        assert!(open(&a).contains(&(NotShownCode::AnotherYear, 0)));
        assert!(!a.passing);
        v.bad_output = true;
        assert_eq!(assemble(&input(&v, date(2026, 9, 28))), Err(BadOutput));
    }

    #[test]
    fn changes_against_the_calendar_in_force() {
        let current = assemble(&input(&validated(fall(), Vec::new()), date(2026, 9, 28)))
            .unwrap()
            .calendar;
        let mut dates = fall();
        dates[2].date = date(2026, 12, 4);
        dates.push(claim(
            ClaimKind::Break,
            date(2026, 10, 12),
            Some(date(2026, 10, 12)),
            "Thanksgiving",
        ));
        let v = validated(dates, Vec::new());
        let mut i = input(&v, date(2026, 9, 28));
        i.current = Some(&current);
        i.current_week = Some(4);
        i.current_phase = CoursePhase::Teaching;
        let a = assemble(&i).unwrap();
        let codes: Vec<&str> = a.changes.iter().map(|c| c.code.as_str()).collect();
        assert_eq!(codes, ["last_class_moved", "break_added"]);
        let holiday = a
            .calendar
            .breaks
            .iter()
            .find(|b| b.span.start == date(2026, 10, 12))
            .unwrap();
        assert_eq!(holiday.kind, BreakKind::Holiday);
    }

    /// A final exam that comes, moves or goes, and an exam period that goes, have a line of their
    /// own.
    #[test]
    fn changes_name_an_exam_that_comes_moves_or_goes() {
        let exams = DateSpan {
            start: date(2026, 12, 10),
            end: date(2026, 12, 22),
        };
        let changes_of = |now: (Option<DateSpan>, Option<NaiveDate>), then: (_, _)| {
            let with = |(exam_period, final_exam_on)| {
                let v = validated(fall(), Vec::new());
                let mut calendar = assemble(&input(&v, date(2026, 9, 28))).unwrap().calendar;
                (calendar.exam_period, calendar.final_exam_on) = (exam_period, final_exam_on);
                calendar
            };
            let phase = CoursePhase::Teaching;
            let current = CurrentCalendar {
                calendar: Some(&with(now)),
                week: Some(4),
                phase,
            };
            let changes = changes(&current, &with(then), Some(4), phase);
            let line = |change: &CalendarChange| {
                let params = change
                    .params
                    .iter()
                    .map(|p| format!(" {}={}", p.key, p.value));
                change.code.as_str().to_owned() + &params.collect::<String>()
            };
            changes.iter().map(line).collect::<Vec<_>>()
        };
        let [day, other] = [15, 17].map(|day| Some(date(2026, 12, day)));
        for (now, then, lines) in [
            ((None, day), (None, day), &[][..]),
            (
                (None, None),
                (None, day),
                &["final_exam_added to=2026-12-15"],
            ),
            (
                (None, day),
                (None, other),
                &["final_exam_moved from=2026-12-15 to=2026-12-17"],
            ),
            (
                (None, day),
                (None, None),
                &["final_exam_removed from=2026-12-15"],
            ),
            ((Some(exams), None), (Some(exams), None), &[]),
            (
                (Some(exams), day),
                (None, day),
                &["exams_removed start=2026-12-10 end=2026-12-22"],
            ),
        ] {
            assert_eq!(changes_of(now, then), lines, "{now:?} {then:?}");
        }
    }
}
