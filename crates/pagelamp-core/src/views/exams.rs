//! Exams ahead: the final exam day or the exam period of each course, from the course's own
//! calendar in force (accepted from its materials, saved with the dates form, or a copy). Not
//! from dates another course of the session lends, nor from the school's calendar; a calendar
//! feed's exams are in the deadline list already.
//!
//! One row per visible, not removed course whose lifecycle isn't Ended or Inactive:
//! - its final exam day, from today on; once that day has passed, nothing (even while the exam
//!   period still runs);
//! - without a final exam day, its exam period until it ends, unless the student accepted that
//!   the course has no final exam (then nothing);
//! - an exam period that the dates form made from the end of exams alone (the student's dates,
//!   or a proposal accepted with an end of exams the student changed: it starts the day after the
//!   last class) is shown by that end only, `ExamsEnd`: its first day is PageLamp's guess, its end
//!   is the student's.

use chrono::{Days, NaiveDate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AsOf, calendar_in_force, list_courses};
use crate::Result;
use crate::calendar::CalendarInForce;
use crate::calendar::answered::told_no_exam;
use crate::calendar::assemble::DateKind;
use crate::lifecycle::LifecycleState;
use crate::model::{CalendarOrigin, Course, DateSpan};
use crate::store::Store;

/// What a row of exams ahead is. (In this order on the same day.)
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ExamAheadKind {
    /// The day of the course's final exam.
    FinalExam,
    /// The course's exam period (it has no final exam day).
    ExamPeriod,
    /// The end of the course's exams, the only day of its exam period the student gave.
    ExamsEnd,
}

/// Where today is for a row, so that the apps don't compare dates themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExamAheadState {
    /// `starts_on` is after today.
    Upcoming,
    /// `starts_on` is today.
    Today,
    /// An exam period that started before today and ends today or later.
    Running,
}

/// A course's final exam day, exam period or end of exams, from today on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExamAhead {
    pub course_id: String,
    pub course_code: Option<String>,
    pub course_name: String,
    pub kind: ExamAheadKind,
    /// The final exam day, the exam period's first day, or the end of exams.
    pub starts_on: NaiveDate,
    /// The exam period's last day; `starts_on` for a final exam and for the end of exams.
    pub ends_on: NaiveDate,
    /// Whole days from today to `starts_on`: 0 on the day, and while the exam period runs.
    pub days_left: u32,
    pub state: ExamAheadState,
    /// PageLamp doubts these dates (`CalendarInForce::in_doubt`: a quote that is gone since, a
    /// disagreement, something the materials didn't show), or the exam period comes from another
    /// course's calendar that was copied (that course may have its exams when this one has
    /// none): "check the dates".
    pub in_doubt: bool,
}

/// The exams of the visible, not removed courses whose `starts_on` is at most `within_days`
/// days from today (every exam period that runs today included), soonest first: by
/// `days_left`, then final exam, exam period and end of exams, then the course's code, name and
/// id.
pub fn exams_ahead(store: &Store, at: AsOf, within_days: u32) -> Result<Vec<ExamAhead>> {
    let mut rows = Vec::new();
    for summary in list_courses(store, false, at)? {
        if matches!(
            summary.lifecycle.state,
            LifecycleState::Ended | LifecycleState::Inactive
        ) {
            continue;
        }
        let course = &summary.course;
        let Some(calendar) = calendar_in_force(store, &course.id)?.0 else {
            continue;
        };
        if let Some(row) = exam_of(store, course, &calendar, at.today)?
            && row.days_left <= within_days
        {
            rows.push(row);
        }
    }
    rows.sort_by(|a, b| {
        let key = |row: &ExamAhead| {
            (
                row.days_left,
                row.kind,
                row.course_code.clone(),
                row.course_name.clone(),
                row.course_id.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
    Ok(rows)
}

/// The course's one row, from today on (`None`: no exam ahead, or none known).
fn exam_of(
    store: &Store,
    course: &Course,
    in_force: &CalendarInForce,
    today: NaiveDate,
) -> Result<Option<ExamAhead>> {
    let calendar = &in_force.calendar;
    let row = |kind, starts_on: NaiveDate, ends_on: NaiveDate| {
        let state = if starts_on > today {
            ExamAheadState::Upcoming
        } else if starts_on == today {
            ExamAheadState::Today
        } else {
            ExamAheadState::Running
        };
        // (A copy never has a final exam day; its exam period may not be this course's.)
        let in_doubt = in_force.in_doubt() || (in_force.copied && kind != ExamAheadKind::FinalExam);
        ExamAhead {
            course_id: course.id.clone(),
            course_code: course.code.clone(),
            course_name: course.name.clone(),
            kind,
            starts_on,
            ends_on,
            days_left: u32::try_from((starts_on - today).num_days().max(0)).unwrap_or(u32::MAX),
            state,
            in_doubt,
        }
    };
    if let Some(day) = calendar.final_exam_on {
        return Ok((day >= today).then(|| row(ExamAheadKind::FinalExam, day, day)));
    }
    let Some(period) = calendar.exam_period.filter(|period| period.end >= today) else {
        return Ok(None);
    };
    if told_no_final_exam(store, &course.id)? {
        return Ok(None);
    }
    // The dates form's period for an end of exams alone: from the day after the last class. The
    // form makes it so for the student's own dates, and for a proposal accepted with a changed end
    // of exams (`calendar_from_choices`; the calendar keeps the proposal's origin, and is saved);
    // one accepted with the end it was read with keeps the period it was read with, which its
    // dates tell (`read_as_it_is`). Known limit: a proposal accepted as the student's own while
    // its quotes are gone keeps no dates, so a period read from the day after the last class is
    // shown by its end then (its first day is the same as the guess, only no longer told apart).
    let last_class = calendar.segments.last().and_then(|s| s.last_class);
    let guessed_start = last_class
        .and_then(|last| last.checked_add_days(Days::new(1)))
        .map(|next| next.min(period.end));
    if guessed_start == Some(period.start)
        && (in_force.origin == CalendarOrigin::User
            || (in_force.saved && !read_as_it_is(store, &course.id, period)?))
    {
        return Ok(Some(row(ExamAheadKind::ExamsEnd, period.end, period.end)));
    }
    // (One that runs keeps its first day: `days_left` is 0.)
    Ok(Some(row(
        ExamAheadKind::ExamPeriod,
        period.start,
        period.end,
    )))
}

/// Whether the course's calendar in force has the exam period its proposal was read with (its
/// dates' `ExamPeriod`): accepted with the end of exams it was read with, the period may start the
/// day after the last class because the materials say so.
fn read_as_it_is(store: &Store, course_id: &str, period: DateSpan) -> Result<bool> {
    let Some(in_force) = store.accepted_calendar(course_id)? else {
        return Ok(false);
    };
    let mut read = in_force
        .dates
        .iter()
        .filter(|date| date.kind == DateKind::ExamPeriod);
    Ok(read.any(|date| date.date == period.start && date.end.unwrap_or(date.date) == period.end))
}

/// Whether the student accepted that the course has no final exam: the calendar in force, or the
/// last one before it with no exam day since, was made where a material said so.
fn told_no_final_exam(store: &Store, course_id: &str) -> Result<bool> {
    let Some(in_force) = store.accepted_calendar(course_id)? else {
        return Ok(false);
    };
    let answered = store.answered_calendars(course_id)?;
    Ok(told_no_exam(&in_force, &answered).is_some())
}
