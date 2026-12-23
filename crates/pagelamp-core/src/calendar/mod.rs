//! Course calendars: the dates a student accepted (or typed) for a course, as one validated
//! structure (docs/design/v0.3-course-calendar.md §3.3, §7). Pure functions only.
//!
//! alpha.2 (B6) brings the rest: the dates form, the validator and the resolver using an
//! accepted calendar as its first anchor. This module starts with the types and
//! `legacy_calendar`, which the schema-v4 migration calls for PageLamp 0.1 term overrides.

pub mod answered;
pub mod app_proposal;
pub mod assemble;
pub mod candidates;
#[cfg(test)]
mod close_texts;
mod exam_days;
#[cfg(test)]
mod exam_texts;
pub mod extraction;
mod forms;
#[cfg(test)]
mod list_texts;
mod lists;
mod loose;
#[cfg(test)]
mod no_wrong_pass;
mod numbering;
pub mod proof;
pub mod proposal;
pub mod reading;
pub mod scan;
pub mod schedule;
#[cfg(test)]
mod side_texts;
#[cfg(test)]
mod table_texts;
pub mod text;
pub mod validate;
mod wording;

use chrono::{Datelike, NaiveDate, Weekday};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::dates::{add_days, days_between, monday_of};
use crate::term::institution::InstitutionTerm;
use crate::term::phase::{makes_break_week, teaching_week_on};
use crate::term::{
    AiLabel, CalendarBreak, CalendarOrigin, DateSpan, MAX_YEAR_TERM_DAYS, MIN_TERM_DAYS,
    TeachingSegment, TermResolution,
};

/// An accepted or proposed course calendar (built by core, stored as `calendar_json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CourseCalendar {
    /// One for a one-term course, two for a full-year course.
    pub segments: Vec<TeachingSegment>,
    pub breaks: Vec<CalendarBreak>,
    pub exam_period: Option<DateSpan>,
    /// A fixed label only, never requirements (rule 4).
    pub final_exam_on: Option<NaiveDate>,
    /// Optional per-week rows from a schedule table.
    pub weeks: Vec<CalendarWeek>,
}

impl CourseCalendar {
    /// Whether a first day of classes carries this calendar's weeks to another course, which
    /// counts week 1 from it, every week, with no breaks: not with two parts, a first week
    /// other than week 1, or a break that skips a week (`phase::skips_a_week`; a shorter one
    /// changes no week). Such a calendar lends its dates to the courses of its session
    /// (`same_session::donor`); any other takes part in their agreement on week 1 but lends
    /// nothing. (A copy has no such limit: it gives the whole calendar, `Store::copy_calendar`.)
    pub fn lendable(&self) -> bool {
        self.segments.len() <= 1
            && self
                .segments
                .first()
                .is_none_or(|s| s.first_week_number == 1)
            && self
                .breaks
                .iter()
                .all(|b| b.numbered || !crate::term::phase::skips_a_week(b))
    }

    /// Whether a proposal with `self`'s dates would change nothing about `in_force`: the same
    /// classes, week numbers, breaks and end of exams. Two readers name a break differently, a day
    /// off takes no week, whether or not a schedule has a row for it, and the dates form knows
    /// neither the first day of exams (the day after the last class stands for it) nor a schedule's
    /// topics: none of these makes other dates. Nor does a final exam that only one of them has.
    pub fn same_dates(&self, in_force: &CourseCalendar) -> bool {
        let breaks = |calendar: &CourseCalendar| -> Vec<(DateSpan, bool)> {
            let mut days: Vec<_> = calendar
                .breaks
                .iter()
                .map(|b| (b.span, b.numbered && crate::term::phase::skips_a_week(b)))
                .collect();
            days.sort_by_key(|(span, _)| (span.start, span.end));
            days
        };
        let last_class = in_force.segments.last().and_then(|s| s.last_class);
        let same_exams = match (self.exam_period, in_force.exam_period) {
            (None, None) => true,
            (Some(own), Some(other)) => {
                let typed = last_class.is_some_and(|last| other.start == add_days(last, 1));
                own.end == other.end && (own.start == other.start || typed)
            }
            _ => false,
        };
        let same_final = match (self.final_exam_on, in_force.final_exam_on) {
            (Some(own), Some(other)) => own == other,
            _ => true,
        };
        self.segments == in_force.segments
            && breaks(self) == breaks(in_force)
            && same_exams
            && same_final
    }
}

/// One row of a schedule table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CalendarWeek {
    pub number: u32,
    pub starts_on: NaiveDate,
    /// Plain text from the course material (rule 8: material text), at most 120 characters.
    pub topic: Option<String>,
}

/// The calendar in force for a course (its accepted `course_calendars` row), as the resolver
/// reads it: the student-confirmed anchor of highest priority (design §6.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarInForce {
    pub calendar: CourseCalendar,
    pub origin: CalendarOrigin,
    /// Set when the dates came from an AI (origin `ai` or `ai_app`).
    pub ai_label: Option<AiLabel>,
    /// The proposal's V8 cross-checks disagreed (stored with it): the calendar counts weeks at
    /// Medium, not High (design §7.5 V8). Of a copy: the calendar it was copied from was in
    /// doubt.
    pub disagrees_with_notes: bool,
    /// It was accepted as proposed, and its materials don't show all of it
    /// (`CalendarProposal::not_shown`).
    pub not_shown: bool,
    /// A quoted material changed and a quote is gone (§7.8): still in force, at Medium.
    pub stale: bool,
    /// A copy of another course's calendar (`Store::copy_calendar`), not saved here since.
    pub copied: bool,
    /// Read from the materials, and then saved or changed by the student: the breaks it has or
    /// doesn't have are theirs.
    pub saved: bool,
    /// The school's reading weeks were known when it was proposed (`CalendarChecks`).
    pub school_weeks_known: bool,
}

impl CalendarInForce {
    /// PageLamp doubts its dates (a V8 disagreement found when they were proposed, something
    /// the materials didn't show, or a quote that is gone since): it counts weeks at Medium, and
    /// so does a copy made meanwhile, until the student saves the dates in that course. What the
    /// timeline finds while it compares recent materials with the dates is no doubt here.
    pub fn in_doubt(&self) -> bool {
        self.disagrees_with_notes || self.not_shown || self.stale
    }

    /// Whether a reading week may be missing: a reader found no break at all, the student took
    /// the dates as they were, and the school's calendar has a reading week inside the course
    /// that no row of the week table lies in. Not when the reader knew the school's weeks: then
    /// it took them, or the materials have classes then.
    pub(crate) fn may_miss_a_break(&self, school: Option<&InstitutionTerm>) -> bool {
        let read = matches!(
            self.origin,
            CalendarOrigin::Scan | CalendarOrigin::Ai | CalendarOrigin::AiApp
        );
        let settled = self.saved || self.school_weeks_known;
        if !read || settled || !self.calendar.breaks.is_empty() {
            return false;
        }
        let exams = self.calendar.exam_period.map(|exams| exams.start);
        let has_class = |week: &DateSpan| {
            let mut rows = self.calendar.weeks.iter();
            rows.any(|row| makes_break_week(week, monday_of(row.starts_on)))
        };
        let mut weeks = school.into_iter().flat_map(InstitutionTerm::reading_weeks);
        weeks.any(|week| {
            let mut halves = self.calendar.segments.iter().rev();
            let half = halves.find(|half| half.first_class <= week.start);
            let inside = |half: &TeachingSegment| {
                within_classes(half.first_class, half.last_class.or(exams), &week)
            };
            half.is_some_and(inside) && !has_class(&week)
        })
    }
}

/// Whether a week off lies between a half's first class and its end (its last class, or the
/// exams).
pub(crate) fn within_classes(
    first_class: NaiveDate,
    end: Option<NaiveDate>,
    week: &DateSpan,
) -> bool {
    first_class < week.start && end.is_none_or(|end| week.end < end)
}

/// The course dates form, as core validates it (the facade's `CourseDatesInput`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatesDraft {
    pub first_class: NaiveDate,
    /// The number of the week `first_class` falls in: 1, or 0 for a schedule that starts with
    /// "Week 0" (at most `MAX_FIRST_WEEK`: a schedule can number its first week otherwise).
    pub first_week_number: u32,
    pub last_class: Option<NaiveDate>,
    pub exams_end: Option<NaiveDate>,
    /// The day of the final exam, if the course has one.
    pub final_exam_on: Option<NaiveDate>,
    pub breaks: Vec<CalendarBreak>,
    pub second_segment: Option<SecondSegment>,
}

/// The second half of a full-year course.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondSegment {
    pub first_class: NaiveDate,
    pub last_class: Option<NaiveDate>,
    /// True: its first week is week 1; false: the numbering continues after the first half.
    pub restart_numbering: bool,
    /// The number of its first week, whatever `restart_numbering` says: a schedule can restart
    /// at "Week 0", or count on from another week than the first half's last one.
    pub first_week_number: Option<u32>,
}

/// What is wrong with a dates draft (codes for UIs; `message()` for people).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DatesProblem {
    /// The last day of classes is before the first.
    LastClassBeforeFirst,
    /// The end of exams is before the last day of classes.
    ExamsEndBeforeLastClass,
    /// An end of exams needs a last day of classes.
    ExamsEndWithoutLastClass,
    /// The exams end more than 12 weeks after the last class.
    ExamsTooLong,
    /// The final exam is before the first class, or more than 12 weeks after the last one.
    FinalExamOutsideCourse,
    /// The course (both halves) is longer than 36 weeks.
    CourseTooLong,
    /// The second half starts before the first half ends (or the first has no end).
    SecondSegmentOverlaps,
    SecondSegmentLastClassBeforeFirst,
    /// A break ends before it starts.
    BreakReversed,
    /// A break lies outside the teaching dates.
    BreakOutsideCourse,
    /// A break is longer than 35 days.
    BreakTooLong,
    /// More than 4 breaks of 3 or more weekdays.
    TooManyBreaks,
    /// Two breaks share a day: their weeks would be counted out twice.
    BreaksOverlap,
    /// The first week has a number past the longest course (36 weeks), or the second half's
    /// first week one more than 36 past that.
    FirstWeekTooHigh,
}

impl DatesProblem {
    pub fn message(self) -> &'static str {
        match self {
            DatesProblem::LastClassBeforeFirst => "the last day of classes is before the first",
            DatesProblem::ExamsEndBeforeLastClass => {
                "the end of exams is before the last day of classes"
            }
            DatesProblem::ExamsEndWithoutLastClass => {
                "set the last day of classes before the end of exams"
            }
            DatesProblem::ExamsTooLong => "exams end more than 12 weeks after the last class",
            DatesProblem::FinalExamOutsideCourse => {
                "the final exam is before the first class or long after the last one"
            }
            DatesProblem::CourseTooLong => "the course is longer than 36 weeks",
            DatesProblem::SecondSegmentOverlaps => {
                "the second half must start after the first half's last day of classes"
            }
            DatesProblem::SecondSegmentLastClassBeforeFirst => {
                "the second half's last day of classes is before its first"
            }
            DatesProblem::BreakReversed => "a break ends before it starts",
            DatesProblem::BreakOutsideCourse => "a break lies outside the course's dates",
            DatesProblem::BreakTooLong => "a break is longer than 5 weeks",
            DatesProblem::TooManyBreaks => "more than 4 breaks of 3 or more weekdays",
            DatesProblem::BreaksOverlap => "two breaks share the same days: make them one",
            DatesProblem::FirstWeekTooHigh => {
                "a first week's number is higher than a course can have"
            }
        }
    }
}

/// The highest number a course's first week can have: the weeks of the longest course.
const MAX_FIRST_WEEK: u32 = 36;
/// The end of exams comes at most so long after the last class (12 weeks): where the latest and
/// longest exam period of a proposal ends.
const MAX_EXAM_DAYS: i64 = *assemble::EXAMS_FROM_LAST_CLASS.end() + assemble::MAX_EXAM_DAYS - 1;
/// Longest break (5 weeks), in the dates form and in a proposal.
const MAX_BREAK_DAYS: i64 = 35;
/// At most this many breaks of 3 or more weekdays (shorter holidays don't count).
const MAX_BREAKS: usize = 4;

/// The calendar a student's dates form describes (design §7.10), or every problem with it.
/// The student's own dates are trusted within these sanity checks; labels are cleaned
/// (control characters removed, 80 characters at most). A second half continues the week
/// numbering after the first half unless it restarts at 1 or names its first week's number.
pub fn calendar_from_dates(draft: &DatesDraft) -> Result<CourseCalendar, Vec<DatesProblem>> {
    from_dates(draft, None)
}

/// `calendar_from_dates` for a proposal accepted with the student's choices: a last class that
/// the proposal doesn't have either may stay open, since none of the questions was about it.
pub fn calendar_from_choices(
    draft: &DatesDraft,
    proposed: &CourseCalendar,
) -> Result<CourseCalendar, Vec<DatesProblem>> {
    from_dates(draft, Some(proposed))
}

fn from_dates(
    draft: &DatesDraft,
    proposed: Option<&CourseCalendar>,
) -> Result<CourseCalendar, Vec<DatesProblem>> {
    // The last class of the proposal's half is open as well.
    let open = |half: usize| {
        proposed
            .and_then(|calendar| calendar.segments.get(half))
            .is_some_and(|segment| segment.last_class.is_none())
    };
    let mut problems = Vec::new();
    let first = TeachingSegment {
        first_class: draft.first_class,
        last_class: draft.last_class,
        first_week_number: draft.first_week_number,
    };
    let second_number = draft
        .second_segment
        .as_ref()
        .and_then(|second| second.first_week_number);
    // The second half's can be as high as a first half of the longest course leaves it, so a
    // calendar whose numbering continues keeps its number when its dates are saved again.
    if draft.first_week_number > MAX_FIRST_WEEK
        || second_number.is_some_and(|n| n > draft.first_week_number + MAX_FIRST_WEEK)
    {
        problems.push(DatesProblem::FirstWeekTooHigh);
    }
    if draft
        .last_class
        .is_some_and(|last| last < draft.first_class)
    {
        problems.push(DatesProblem::LastClassBeforeFirst);
    }
    let mut segments = vec![first.clone()];
    if let Some(second) = &draft.second_segment {
        let overlaps = match first.last_class {
            Some(last) => second.first_class <= last,
            None => !open(0) || second.first_class <= first.first_class,
        };
        if overlaps {
            problems.push(DatesProblem::SecondSegmentOverlaps);
        }
        if second
            .last_class
            .is_some_and(|last| last < second.first_class)
        {
            problems.push(DatesProblem::SecondSegmentLastClassBeforeFirst);
        }
        segments.push(TeachingSegment {
            first_class: second.first_class,
            last_class: second.last_class,
            first_week_number: second.first_week_number.unwrap_or(1),
        });
    }
    let course_last = segments.last().and_then(|s| s.last_class);
    if let Some(last) = course_last
        && days_between(draft.first_class, last) + 1 > MAX_YEAR_TERM_DAYS
    {
        problems.push(DatesProblem::CourseTooLong);
    }
    let exam_period = match (draft.exams_end, course_last) {
        (None, _) => None,
        (Some(end), None) if open(segments.len() - 1) => proposed
            .and_then(|calendar| calendar.exam_period)
            .map(|exams| DateSpan {
                start: exams.start.min(end),
                end,
            }),
        (Some(_), None) => {
            problems.push(DatesProblem::ExamsEndWithoutLastClass);
            None
        }
        (Some(end), Some(last)) => {
            if end < last {
                problems.push(DatesProblem::ExamsEndBeforeLastClass);
            } else if days_between(last, end) > MAX_EXAM_DAYS {
                problems.push(DatesProblem::ExamsTooLong);
            }
            // An end nobody changed keeps the proposal's first day of exams.
            let exams = proposed.and_then(|calendar| calendar.exam_period);
            let kept = exams.filter(|exams| exams.end == end && exams.start > last);
            Some(kept.unwrap_or(DateSpan {
                start: add_days(last, 1).min(end),
                end,
            }))
        }
    };
    // (It can be on a day of class, and after the exam period that the form has.)
    if let Some(exam) = draft.final_exam_on
        && (exam < draft.first_class
            || course_last.is_some_and(|last| days_between(last, exam) > MAX_EXAM_DAYS))
    {
        problems.push(DatesProblem::FinalExamOutsideCourse);
    }
    let course_span_end = draft.exams_end.or(course_last);
    let mut long_breaks = 0;
    let mut breaks = Vec::new();
    for b in &draft.breaks {
        if b.span.end < b.span.start {
            problems.push(DatesProblem::BreakReversed);
            continue;
        }
        let inside = b.span.start >= draft.first_class
            && course_span_end.is_none_or(|end| b.span.end <= end);
        if !inside {
            problems.push(DatesProblem::BreakOutsideCourse);
        }
        if days_between(b.span.start, b.span.end) + 1 > MAX_BREAK_DAYS {
            problems.push(DatesProblem::BreakTooLong);
        }
        if weekdays_in(b.span) >= 3 {
            long_breaks += 1;
        }
        breaks.push(CalendarBreak {
            kind: b.kind,
            span: b.span,
            numbered: b.numbered,
            label: crate::term::evidence::plain_text(&b.label),
        });
    }
    if long_breaks > MAX_BREAKS {
        problems.push(DatesProblem::TooManyBreaks);
    }
    breaks.sort_by_key(|b| b.span.start);
    let clash = breaks.iter().enumerate().any(|(i, one)| {
        breaks[i + 1..]
            .iter()
            .any(|other| take_the_same_week(one.span, other.span))
    });
    if clash {
        problems.push(DatesProblem::BreaksOverlap);
    }
    problems.dedup();
    if !problems.is_empty() {
        return Err(problems);
    }
    // A second half that continues the numbering starts after the first half's last week.
    if let Some(second) = &draft.second_segment
        && !second.restart_numbering
        && second.first_week_number.is_none()
    {
        segments[1].first_week_number = match (proposed, segments[0].last_class) {
            // Nothing to count from: as proposed.
            (Some(proposed), None) if proposed.segments.len() > 1 => {
                proposed.segments[1].first_week_number
            }
            _ => number_after(&segments[0], &breaks),
        };
    }
    Ok(CourseCalendar {
        segments,
        breaks,
        exam_period,
        final_exam_on: draft.final_exam_on,
        weeks: Vec::new(),
    })
}

/// Whether two breaks both decide about one week (one may say that it has a number, the other
/// that it hasn't), or are the same days. A holiday in a reading week (Family Day) isn't: a day
/// or two take no week out of the count. (The dates form asks before sending: `dates_form`.)
pub fn take_the_same_week(one: DateSpan, other: DateSpan) -> bool {
    let (from, to) = (one.start.max(other.start), one.end.min(other.end));
    let mut shared = (0..)
        .map(|week| add_days(monday_of(from), 7 * week))
        .take_while(|monday| *monday <= to);
    one == other
        || shared.any(|monday| makes_break_week(&one, monday) && makes_break_week(&other, monday))
}

/// The number a second half's first week gets when the numbers go on from `first_half`. Only
/// breaks inside the first half count (the gap between the halves is the break between them, not
/// part of the first half's numbering).
pub(crate) fn number_after(first_half: &TeachingSegment, breaks: &[CalendarBreak]) -> u32 {
    let last_week = first_half.last_class.and_then(|last| {
        let first_only = TermResolution {
            teaching: vec![first_half.clone()],
            breaks: breaks
                .iter()
                .filter(|b| b.span.end <= last)
                .cloned()
                .collect(),
            ..TermResolution::default()
        };
        teaching_week_on(&first_only, last)
    });
    last_week.unwrap_or(0) + 1
}

/// Monday-to-Friday days inside `span`.
fn weekdays_in(span: DateSpan) -> i64 {
    let days = days_between(span.start, span.end) + 1;
    (0..days.clamp(0, 400))
        .map(|i| add_days(span.start, i))
        .filter(|day| !matches!(day.weekday(), Weekday::Sat | Weekday::Sun))
        .count() as i64
}

/// The calendar for a term override set in PageLamp 0.1 (`user_term_start`, `user_term_end`)
/// that survived the v3 clean-up (design §3.2): the start becomes the first class, and the
/// end a last day of classes ("end only", §6.6).
///
/// The start is always kept (the student typed it). The end is dropped when start → end
/// isn't a plausible teaching span: it is before the start, shorter than `MIN_TERM_DAYS`, or
/// longer than `MAX_YEAR_TERM_DAYS` (the student's own dates are allowed full-year length;
/// the 0.1 prefill of a whole enrollment window is longer and was cleared by v3 anyway).
pub fn legacy_calendar(start: NaiveDate, end: Option<NaiveDate>) -> CourseCalendar {
    let end = end.filter(|end| {
        let days = days_between(start, *end) + 1;
        (MIN_TERM_DAYS..=MAX_YEAR_TERM_DAYS).contains(&days)
    });
    CourseCalendar {
        segments: vec![TeachingSegment {
            first_class: start,
            last_class: end,
            first_week_number: 1,
        }],
        breaks: Vec::new(),
        exam_period: None,
        final_exam_on: None,
        weeks: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::BreakKind;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    /// The winter half's number: a reading week without a number of its own isn't counted, and a
    /// break that runs past the fall's last class changes nothing.
    #[test]
    fn the_numbers_go_on_after_the_first_half() {
        let fall = TeachingSegment {
            first_class: date(2026, 9, 8),
            last_class: Some(date(2026, 12, 8)),
            first_week_number: 1,
        };
        let pause = |start, end, numbered| CalendarBreak {
            kind: BreakKind::Other,
            span: DateSpan { start, end },
            numbered,
            label: String::new(),
        };
        let (october, january) = (date(2026, 10, 26), date(2027, 1, 8));
        let reading_week = |numbered| pause(october, date(2026, 10, 30), numbered);
        for (breaks, number) in [
            (vec![], 15),
            (vec![reading_week(false)], 14),
            (vec![reading_week(true)], 15),
            (vec![pause(date(2026, 12, 7), january, false)], 15),
        ] {
            assert_eq!(number_after(&fall, &breaks), number, "{breaks:?}");
        }
    }

    /// The day of the final exam is saved with the other dates. It can be on any day from the first
    /// class to 12 weeks after the last one, also outside the exam period.
    #[test]
    fn the_day_of_the_final_exam_is_saved() {
        let (first, last) = (date(2026, 9, 8), date(2026, 12, 8));
        let draft = |exam: NaiveDate, last_class| DatesDraft {
            first_class: first,
            first_week_number: 1,
            last_class,
            exams_end: last_class.map(|_| date(2026, 12, 21)),
            final_exam_on: Some(exam),
            breaks: Vec::new(),
            second_segment: None,
        };
        let far = add_days(last, MAX_EXAM_DAYS);
        for (exam, last_class, fits) in [
            (date(2026, 12, 14), Some(last), true),
            (date(2026, 12, 23), Some(last), true),
            (first, Some(last), true),
            (add_days(first, -1), Some(last), false),
            (far, Some(last), true),
            (add_days(far, 1), Some(last), false),
            (add_days(far, 1), None, true),
        ] {
            let problem = vec![DatesProblem::FinalExamOutsideCourse];
            let saved = calendar_from_dates(&draft(exam, last_class));
            let saved = saved.map(|calendar| calendar.final_exam_on);
            let expected = if fits { Ok(Some(exam)) } else { Err(problem) };
            assert_eq!(saved, expected, "{exam}");
        }
        // In the second half it counts from that one's last class.
        let mut year = draft(date(2027, 4, 20), Some(last));
        year.exams_end = None;
        year.second_segment = Some(SecondSegment {
            first_class: date(2027, 1, 11),
            last_class: Some(date(2027, 4, 9)),
            restart_numbering: false,
            first_week_number: None,
        });
        assert!(calendar_from_dates(&year).is_ok());
    }

    /// Answers to a proposal's questions don't have to fill what it leaves open.
    #[test]
    fn choices_may_leave_open_what_the_proposal_does() {
        let half = |first_class, last_class, first_week_number| TeachingSegment {
            first_class,
            last_class,
            first_week_number,
        };
        let exams = DateSpan {
            start: date(2026, 12, 10),
            end: date(2026, 12, 21),
        };
        let mut proposed = legacy_calendar(date(2026, 9, 8), None);
        proposed.exam_period = Some(exams);
        let draft = DatesDraft {
            first_class: date(2026, 9, 14),
            first_week_number: 1,
            last_class: None,
            exams_end: Some(exams.end),
            final_exam_on: None,
            breaks: Vec::new(),
            second_segment: None,
        };
        let problem = vec![DatesProblem::ExamsEndWithoutLastClass];
        assert_eq!(calendar_from_dates(&draft), Err(problem.clone()));
        let calendar = calendar_from_choices(&draft, &proposed).unwrap();
        assert_eq!(calendar.segments[0].first_class, date(2026, 9, 14));
        assert_eq!(calendar.exam_period, Some(exams));
        // One that the proposal has is asked for as in the form.
        proposed.segments[0].last_class = Some(date(2026, 12, 8));
        assert_eq!(calendar_from_choices(&draft, &proposed), Err(problem));

        // Two halves: the second one keeps its number, as there is no week to go on from.
        let (january, april) = (date(2027, 1, 11), date(2027, 4, 9));
        proposed.exam_period = None;
        proposed.segments = vec![
            half(date(2026, 9, 8), None, 1),
            half(january, Some(april), 14),
        ];
        let draft = DatesDraft {
            exams_end: None,
            final_exam_on: None,
            second_segment: Some(SecondSegment {
                first_class: january,
                last_class: Some(april),
                restart_numbering: false,
                first_week_number: None,
            }),
            ..draft
        };
        let problem = vec![DatesProblem::SecondSegmentOverlaps];
        assert_eq!(calendar_from_dates(&draft), Err(problem.clone()));
        let calendar = calendar_from_choices(&draft, &proposed).unwrap();
        assert_eq!(calendar.segments[0].last_class, None);
        assert_eq!(calendar.segments[1], proposed.segments[1]);
        let reversed = DatesDraft {
            first_class: date(2027, 1, 18),
            ..draft
        };
        assert_eq!(calendar_from_choices(&reversed, &proposed), Err(problem));
    }

    /// What a proposal may say about the exams can be saved as it is, and looking at the dates
    /// doesn't move their first day.
    #[test]
    fn the_dates_form_takes_the_exams_of_a_proposal() {
        let last = date(2026, 12, 8);
        let mut proposed = legacy_calendar(date(2026, 9, 8), Some(last));
        let exams = DateSpan {
            start: date(2026, 12, 10),
            end: date(2026, 12, 21),
        };
        proposed.exam_period = Some(exams);
        let draft = |end: NaiveDate| DatesDraft {
            first_class: date(2026, 9, 8),
            first_week_number: 1,
            last_class: Some(last),
            exams_end: Some(end),
            final_exam_on: None,
            breaks: Vec::new(),
            second_segment: None,
        };
        let same = calendar_from_choices(&draft(exams.end), &proposed).unwrap();
        assert_eq!(same.exam_period, Some(exams));
        // Another end is the student's own period, from the day after the last class.
        let other = calendar_from_choices(&draft(date(2026, 12, 18)), &proposed).unwrap();
        let from = other.exam_period.unwrap();
        assert_eq!(
            (from.start, from.end),
            (date(2026, 12, 9), date(2026, 12, 18))
        );
        // The latest end that a proposal can have, and the day after it.
        let latest = date(2027, 3, 5);
        assert!(calendar_from_dates(&draft(latest)).is_ok());
        assert_eq!(
            calendar_from_dates(&draft(add_days(latest, 1))),
            Err(vec![DatesProblem::ExamsTooLong])
        );
    }

    #[test]
    fn legacy_calendar_keeps_the_start_and_a_plausible_end() {
        let calendar = legacy_calendar(date(2026, 9, 8), Some(date(2026, 12, 8)));
        assert_eq!(
            calendar.segments,
            [TeachingSegment {
                first_class: date(2026, 9, 8),
                last_class: Some(date(2026, 12, 8)),
                first_week_number: 1,
            }]
        );
        assert!(calendar.breaks.is_empty() && calendar.weeks.is_empty());
        assert_eq!((calendar.exam_period, calendar.final_exam_on), (None, None));
        // A full-year span typed by the student is kept.
        let year = legacy_calendar(date(2026, 9, 8), Some(date(2027, 4, 9)));
        assert_eq!(year.segments[0].last_class, Some(date(2027, 4, 9)));
    }

    #[test]
    fn legacy_calendar_drops_an_implausible_end() {
        for end in [
            date(2026, 9, 1),  // before the start
            date(2026, 9, 20), // two weeks
            date(2027, 8, 31), // a year
        ] {
            let calendar = legacy_calendar(date(2026, 9, 8), Some(end));
            assert_eq!(calendar.segments[0].first_class, date(2026, 9, 8));
            assert_eq!(calendar.segments[0].last_class, None, "{end}");
        }
        assert_eq!(
            legacy_calendar(date(2026, 9, 8), None).segments[0].last_class,
            None
        );
    }

    #[test]
    fn calendar_json_round_trips() {
        let calendar = legacy_calendar(date(2026, 9, 8), Some(date(2026, 12, 8)));
        let json = serde_json::to_string(&calendar).unwrap();
        assert_eq!(
            json,
            r#"{"segments":[{"first_class":"2026-09-08","last_class":"2026-12-08","first_week_number":1}],"breaks":[],"exam_period":null,"final_exam_on":null,"weeks":[]}"#
        );
        let back: CourseCalendar = serde_json::from_str(&json).unwrap();
        assert_eq!(back, calendar);
    }
}
