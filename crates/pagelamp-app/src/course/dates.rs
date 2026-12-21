//! The course dates form, version 2 (docs/design/v0.3-course-calendar.md §7.10): first and
//! last day of classes, end of exams, breaks and a second segment for full-year courses.
//!
//! The input types come first (the alpha.2 contract agreed with the desktop);
//! `set_course_dates` arrives with the schema-v4 calendars (B6). The facade computes the week
//! numbering (a second segment continues after the first or restarts at 1), so surfaces do no
//! week arithmetic.

use chrono::NaiveDate;
use pagelamp_core::calendar::{
    CourseCalendar, DatesDraft, DatesProblem, SecondSegment, calendar_from_choices,
    calendar_from_dates,
};
use pagelamp_core::model::{BreakKind, CalendarBreak, DateSpan};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CourseDatesInput {
    pub first_class: Option<NaiveDate>,
    /// The number of the first week of classes: 0 for a schedule that starts with "Week 0";
    /// `None` is week 1. A calendar's own first week number (`TeachingSegment`) is sent back as
    /// it is, and so is its second part's (`SegmentInput::first_week_number`): saving its dates
    /// again then numbers its weeks the same.
    #[serde(default)]
    pub first_week_number: Option<u32>,
    pub last_class: Option<NaiveDate>,
    pub exams_end: Option<NaiveDate>,
    /// The day of the final exam. `None` says nothing about it: the one in force, or of the
    /// proposal that is accepted, stays.
    #[serde(default)]
    pub final_exam_on: Option<NaiveDate>,
    /// There is no final exam: the day in force goes.
    #[serde(default)]
    pub no_final_exam: bool,
    pub breaks: Vec<BreakInput>,
    /// The second half of a full-year course.
    pub second_segment: Option<SegmentInput>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BreakInput {
    pub kind: BreakKind,
    pub start: NaiveDate,
    pub end: NaiveDate,
    /// The break counts in the week numbering.
    pub numbered: bool,
    /// Shown to the student only (never over MCP); at most 80 characters.
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SegmentInput {
    pub first_class: NaiveDate,
    pub last_class: Option<NaiveDate>,
    /// True: this segment's first week is week 1; false: numbering continues.
    pub restart_numbering: bool,
    /// The number of this segment's first week, whatever `restart_numbering` says: a second part
    /// can start at "Week 0", or at another number than the one after the first part's last
    /// week. `None`: `restart_numbering` decides.
    #[serde(default)]
    pub first_week_number: Option<u32>,
}

/// A calendar's own dates, as the form sends them back.
impl From<&CourseCalendar> for CourseDatesInput {
    fn from(calendar: &CourseCalendar) -> Self {
        let first = calendar.segments.first();
        let breaks = calendar.breaks.iter().map(|off| BreakInput {
            kind: off.kind,
            start: off.span.start,
            end: off.span.end,
            numbered: off.numbered,
            label: Some(off.label.clone()),
        });
        CourseDatesInput {
            first_class: first.map(|half| half.first_class),
            first_week_number: first.map(|half| half.first_week_number),
            last_class: first.and_then(|half| half.last_class),
            exams_end: calendar.exam_period.map(|exams| exams.end),
            final_exam_on: calendar.final_exam_on,
            no_final_exam: calendar.final_exam_on.is_none(),
            breaks: breaks.collect(),
            second_segment: calendar.segments.get(1).map(|half| SegmentInput {
                first_class: half.first_class,
                last_class: half.last_class,
                restart_numbering: half.first_week_number <= 1,
                first_week_number: Some(half.first_week_number),
            }),
        }
    }
}

impl CourseDatesInput {
    /// Whether these dates say when the final exam is, or that there is none.
    pub(crate) fn says_final_exam(&self) -> bool {
        self.final_exam_on.is_some() || self.no_final_exam
    }

    /// These dates, with `day` for the final exam if they say nothing about it.
    pub(crate) fn or_final_exam(self, day: Option<NaiveDate>) -> Self {
        match self.says_final_exam() {
            true => self,
            false => CourseDatesInput {
                final_exam_on: day,
                ..self
            },
        }
    }

    /// The calendar these dates make (`calendar_from_dates` computes the week numbering);
    /// `Invalid` without a first day of classes, or listing every problem at once.
    pub(crate) fn to_calendar(&self) -> crate::Result<CourseCalendar> {
        calendar_from_dates(&self.draft()?).map_err(|problems| refused(&problems))
    }

    /// `to_calendar` for the student's choices in a proposal (`calendar_from_choices`).
    pub(crate) fn with_choices(&self, proposed: &CourseCalendar) -> crate::Result<CourseCalendar> {
        let chosen = calendar_from_choices(&self.draft()?, proposed);
        let chosen = chosen.map_err(|problems| refused(&problems))?;
        // The day of the final exam moves no week: the proposal's weeks stay.
        let otherwise = CourseDatesInput {
            final_exam_on: proposed.final_exam_on,
            ..self.clone()
        };
        Ok(match otherwise.is_of(proposed) {
            true => CourseCalendar {
                final_exam_on: self.final_exam_on,
                ..proposed.clone()
            },
            false => chosen,
        })
    }

    /// Whether these are the dates of `calendar`: the student chose what it already says.
    pub(crate) fn is_of(&self, calendar: &CourseCalendar) -> bool {
        let (first, second) = match calendar.segments.as_slice() {
            [first] => (first, None),
            [first, second] => (first, Some(second)),
            _ => return false,
        };
        let same_second = match (&self.second_segment, second) {
            (None, None) => true,
            (Some(own), Some(second)) => {
                own.first_class == second.first_class
                    && own.last_class == second.last_class
                    && own.first_week_number == Some(second.first_week_number)
            }
            _ => false,
        };
        // A break's label needn't be sent back.
        let is_break = |own: &BreakInput| {
            calendar.breaks.iter().any(|other| {
                let span = DateSpan {
                    start: own.start,
                    end: own.end,
                };
                (own.kind, span, own.numbered) == (other.kind, other.span, other.numbered)
                    && own.label.as_ref().is_none_or(|label| *label == other.label)
            })
        };
        self.first_class == Some(first.first_class)
            && self.first_week_number.unwrap_or(1) == first.first_week_number
            && self.last_class == first.last_class
            && self.exams_end == calendar.exam_period.map(|exams| exams.end)
            && self.final_exam_on == calendar.final_exam_on
            && self.breaks.len() == calendar.breaks.len()
            && self.breaks.iter().all(is_break)
            && same_second
    }

    fn draft(&self) -> crate::Result<DatesDraft> {
        let first_class = self.first_class.ok_or_else(|| {
            crate::AppError::new(
                crate::AppErrorKind::Invalid,
                "Set the first day of classes.",
            )
        })?;
        Ok(DatesDraft {
            first_class,
            first_week_number: self.first_week_number.unwrap_or(1),
            last_class: self.last_class,
            exams_end: self.exams_end,
            final_exam_on: self.final_exam_on,
            breaks: self
                .breaks
                .iter()
                .map(|b| CalendarBreak {
                    kind: b.kind,
                    span: DateSpan {
                        start: b.start,
                        end: b.end,
                    },
                    numbered: b.numbered,
                    label: b
                        .label
                        .as_deref()
                        .unwrap_or_default()
                        .trim()
                        .chars()
                        .take(pagelamp_core::calendar::validate::MAX_LABEL_CHARS)
                        .collect(),
                })
                .collect(),
            second_segment: self.second_segment.as_ref().map(|s| SecondSegment {
                first_class: s.first_class,
                last_class: s.last_class,
                restart_numbering: s.restart_numbering,
                first_week_number: s.first_week_number,
            }),
        })
    }
}

/// Every problem with the dates at once.
fn refused(problems: &[DatesProblem]) -> crate::AppError {
    let text: Vec<&str> = problems.iter().map(|p| p.message()).collect();
    crate::AppError::new(crate::AppErrorKind::Invalid, text.join("; "))
}
