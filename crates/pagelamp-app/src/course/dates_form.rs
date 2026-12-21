//! The course dates form's rules (form v2, docs/design/v0.3-course-calendar.md §7.10), so that
//! every shell fills, checks and sends the form alike: what its fields start from, what Save does
//! (save the dates, confirm them, give them to the other courses of the session), what it asks
//! for before sending anything, and the dates it sends.
//!
//! Pure functions of the term in force and of the fields: no clock, no store, and no change to
//! `set_course_dates` or any other call. They are the desktop form's own rules
//! (`CourseDatesForm.tsx`, `SameSessionCourses.tsx`); the facade still checks what it is sent.
//!
//! A date field left empty is `None`. Where the desktop compares dates as text, an empty field
//! sorts before every date, which is also how `Option<NaiveDate>` orders.

use chrono::NaiveDate;
use pagelamp_core::calendar::take_the_same_week;
use pagelamp_core::dates::{add_days, days_between, monday_of};
use pagelamp_core::model::{
    BreakKind, Confidence, CourseTimeline, DateSpan, TermAnchorSource, TermResolution,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::dates::{BreakInput, CourseDatesInput, SegmentInput};
use super::session::SessionCourse;

/// An end of exams further after the last class belongs to other dates (the facade's limit).
pub const MAX_EXAM_DAYS: i64 = 87;

/// The form's fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DatesFormFields {
    /// The first day of classes (of the first part, when there are two).
    pub first_class: Option<NaiveDate>,
    /// The number of the first week: 1, 0 ("Week 0"), or another the calendar came with.
    pub first_week_number: u32,
    /// The last day of classes: of the first part, when there are two.
    pub last_class: Option<NaiveDate>,
    pub exams_end: Option<NaiveDate>,
    pub final_exam_on: Option<NaiveDate>,
    pub breaks: Vec<DatesFormBreak>,
    /// A full-year course: a second part follows the first.
    pub has_second_part: bool,
    pub second_first_class: Option<NaiveDate>,
    pub second_last_class: Option<NaiveDate>,
    /// The second part's weeks start again rather than go on from the first part's.
    pub restart_numbering: bool,
    /// The number the second part's first week came with; `None` without one.
    pub second_week_number: Option<u32>,
}

/// A break's row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DatesFormBreak {
    pub kind: BreakKind,
    pub start: Option<NaiveDate>,
    pub end: Option<NaiveDate>,
    /// The break counts in the week numbering.
    pub numbered: bool,
    pub label: String,
}

impl DatesFormBreak {
    /// A new row ("Add a break"): a reading week, its days still to be set.
    pub fn new_row() -> Self {
        DatesFormBreak {
            kind: BreakKind::ReadingWeek,
            start: None,
            end: None,
            numbered: false,
            label: String::new(),
        }
    }
}

/// A proposal the form edits instead of the course's dates (F3): Save accepts it with the
/// edits, and gives nothing to other courses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DatesFormProposal {
    /// The proposal's dates.
    pub term: TermResolution,
    /// The days the materials give for the final exam, while the student hasn't chosen one:
    /// the form then asks for the day.
    pub exam_days: Vec<NaiveDate>,
    /// The student's answers changed the first part: the second part's weeks are counted again.
    pub recount_second: bool,
}

/// The other courses of the session, as the form lists them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DatesFormOthers {
    /// How many courses are ticked ("also use these dates in"); none while the listing can't be
    /// had or the dates here start late.
    pub ticked: u32,
    /// The calendar in force here can't be copied (`SessionCourses::copy_refused`).
    pub copy_refused: bool,
}

/// Why the form doubts the calendar in force: saving it as it is, unchanged, is the student's
/// word for it (Save is offered without a change).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DatesFormDoubt {
    /// Read from materials that don't show all of it (`form.inDoubt`).
    InDoubt,
    /// Copied from another course that was in doubt (`form.copyInDoubt`).
    CopyInDoubt,
    /// It has no break where the school has a reading week (`form.breaksUnknown`).
    BreaksUnknown,
}

/// What the form says and offers before Save.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DatesFormStatus {
    /// Save can be pressed.
    pub can_save: bool,
    /// The fields differ from what they started with (always, for a proposal).
    pub changed: bool,
    /// Save writes the fields as the course's calendar; else it only confirms the dates or
    /// gives them on.
    pub saves_dates: bool,
    /// Save also gives the dates to the courses ticked.
    pub applies: bool,
    /// The course has dates of the student's own (a calendar in force, or term dates): a copy
    /// that failed after the save is said only then.
    pub own_dates: bool,
    /// The fields show dates that aren't the student's own: PageLamp's, filled in
    /// (`form.prefilled`).
    pub filled_in: bool,
    pub doubt: Option<DatesFormDoubt>,
    /// The others get a whole calendar (`sameSession.hintCalendar`), else only the first and
    /// last day of classes (`sameSession.hintDates`).
    pub gives_calendar: bool,
    /// The week the second part's numbering starts again at, for its choice's label.
    pub restart_week_number: u32,
    /// The earliest end of exams the field offers: the last day of classes shown (the first
    /// part's while the second part's is empty).
    pub exams_from: Option<NaiveDate>,
}

/// What the form finds wrong before sending anything (`calendar.form2.<name>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DatesFormProblem {
    /// No first day of classes.
    NeedsFirst,
    /// A second part without the first part's last day of classes.
    NeedsFirstLast,
    /// A second part without its first day.
    NeedsSecondFirst,
    /// An end of exams without the last day of classes.
    NeedsLast,
    /// The final exam's day, which only the student knows (a proposal with several days).
    NeedsFinalExam,
    /// A break without its first or last day (`DatesFormPlan::half_break` says which).
    NeedsBreakDates,
    /// Dates out of order, or a break that ends before it starts.
    Invalid,
    /// Two breaks decide about the same week.
    BreaksOverlap,
}

impl DatesFormProblem {
    /// The name in the form's texts (`calendar.form2.<name>`).
    pub fn as_str(self) -> &'static str {
        match self {
            DatesFormProblem::NeedsFirst => "needsFirst",
            DatesFormProblem::NeedsFirstLast => "needsFirstLast",
            DatesFormProblem::NeedsSecondFirst => "needsSecondFirst",
            DatesFormProblem::NeedsLast => "needsLast",
            DatesFormProblem::NeedsFinalExam => "needsFinalExam",
            DatesFormProblem::NeedsBreakDates => "needsBreakDates",
            DatesFormProblem::Invalid => "invalid",
            DatesFormProblem::BreaksOverlap => "breaksOverlap",
        }
    }
}

/// The first break row without its first or last day, and which of the two is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DatesFormHalfBreak {
    pub index: u32,
    /// Its first day is missing (else its last).
    pub start_missing: bool,
}

/// What Save does with the fields, or what it asks for first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DatesFormPlan {
    /// Asked for or said before anything is sent; nothing else happens then.
    pub problem: Option<DatesFormProblem>,
    /// For `NeedsBreakDates`: the row and its field.
    pub half_break: Option<DatesFormHalfBreak>,
    /// Save these dates: `set_course_dates`, or for a proposal its accept with these edits.
    pub dates: Option<CourseDatesInput>,
    /// Confirm the dates kept from version 0.1 (`confirm_course_dates`) instead of saving.
    pub confirm: bool,
    /// Then give the course's dates to the courses ticked (`apply_course_dates_to`).
    pub apply: bool,
}

impl DatesFormPlan {
    fn nothing() -> Self {
        DatesFormPlan {
            problem: None,
            half_break: None,
            dates: None,
            confirm: false,
            apply: false,
        }
    }

    fn asks(problem: DatesFormProblem, half_break: Option<DatesFormHalfBreak>) -> Self {
        DatesFormPlan {
            problem: Some(problem),
            half_break,
            ..DatesFormPlan::nothing()
        }
    }
}

/// The form's starting point: the dates the resolver uses now (never a Canvas window it set
/// aside), and before them the student's own first and last day of classes, also one the
/// resolver doesn't use: what Save confirms or gives to other courses is in the fields. Of the
/// dates borrowed around them (the school's), only what fits them is filled in. A calendar in
/// force is the student's, whole: its term dates only mirror its span, which ends with the
/// exams. A proposal starts from its own dates, and with its second part's weeks counted again
/// when the student's answers changed the first part.
pub fn dates_form_fields(
    term: &TermResolution,
    proposal: Option<&DatesFormProposal>,
) -> DatesFormFields {
    match proposal {
        None => initial_fields(term),
        Some(proposal) => {
            let fields = initial_fields(&proposal.term);
            match proposal.recount_second {
                true => DatesFormFields {
                    second_week_number: None,
                    ..fields
                },
                false => fields,
            }
        }
    }
}

fn initial_fields(term: &TermResolution) -> DatesFormFields {
    let first = term.teaching.first();
    let second = term.teaching.get(1);
    let breaks = term.breaks.iter().map(|b| DatesFormBreak {
        kind: b.kind,
        start: Some(b.span.start),
        end: Some(b.span.end),
        numbered: b.numbered,
        label: b.label.clone(),
    });
    let used = DatesFormFields {
        first_class: first.map(|s| s.first_class).or(term.week_one_monday),
        first_week_number: first.map_or(1, |s| s.first_week_number),
        last_class: first.and_then(|s| s.last_class),
        exams_end: term.exams_end,
        final_exam_on: term.final_exam_on,
        breaks: breaks.collect(),
        has_second_part: second.is_some(),
        second_first_class: second.map(|s| s.first_class),
        second_last_class: second.and_then(|s| s.last_class),
        restart_numbering: second.is_some_and(|s| s.first_week_number <= 1),
        second_week_number: second.map(|s| s.first_week_number),
    };
    let (start, end) = (term.student_start, term.student_end);
    if term.own_calendar || (start.is_none() && end.is_none()) {
        return used;
    }
    // A last day before the second part leaves one part; else it is the second part's.
    let has_second = second.is_some_and(|s| end.is_none_or(|end| end > s.first_class));
    let own = DatesFormFields {
        first_class: start.or(used.first_class),
        last_class: match has_second {
            true => used.last_class,
            false => end.or(used.last_class),
        },
        has_second_part: has_second,
        second_first_class: used.second_first_class.filter(|_| has_second),
        second_last_class: match has_second {
            true => end.or(used.second_last_class),
            false => None,
        },
        restart_numbering: has_second && used.restart_numbering,
        second_week_number: used.second_week_number.filter(|_| has_second),
        ..used
    };
    let last = own.last_day();
    let exams_fit = |exams: NaiveDate| {
        last.is_some_and(|last| exams > last && exams <= add_days(last, MAX_EXAM_DAYS))
    };
    let exams_end = own.exams_end.filter(|exams| exams_fit(*exams));
    let until = exams_end.or(last);
    let fits = |b: &DatesFormBreak| {
        b.start >= own.first_class && until.is_none_or(|until| b.end.is_some_and(|e| e <= until))
    };
    let breaks = own.breaks.iter().filter(|b| fits(b)).cloned().collect();
    DatesFormFields {
        exams_end,
        breaks,
        ..own
    }
}

impl DatesFormFields {
    /// The last day of classes of the course: of its second part, when it has one.
    pub fn last_day(&self) -> Option<NaiveDate> {
        match self.has_second_part {
            true => self.second_last_class,
            false => self.last_class,
        }
    }
}

/// Whether the fields `shown` show dates that aren't the student's own: PageLamp's, filled in.
/// Never for a calendar in force, which is the student's.
pub fn dates_form_filled_in(shown: &DatesFormFields, term: &TermResolution) -> bool {
    if term.own_calendar {
        return false;
    }
    let last = shown.last_day();
    (shown.first_class.is_some() && shown.first_class != term.student_start)
        || (last.is_some() && last != term.student_end)
        || shown.exams_end.is_some()
        || shown.has_second_part
        || !shown.breaks.is_empty()
}

/// "Week 0" ticked or unticked: the first week's number then. Unticked, the number the dates
/// came with (0 only where the form came with Week 0 ticked: then 1).
pub fn dates_form_week_zero(initial: &DatesFormFields, week_zero: bool) -> u32 {
    match (week_zero, initial.first_week_number) {
        (true, _) => 0,
        (false, 0) => 1,
        (false, number) => number,
    }
}

/// What the form says and offers, for `fields` that started as `initial` (`dates_form_fields`).
pub fn dates_form_status(
    timeline: &CourseTimeline,
    proposal: Option<&DatesFormProposal>,
    fields: &DatesFormFields,
    initial: &DatesFormFields,
    others: &DatesFormOthers,
) -> DatesFormStatus {
    let editing = proposal.is_some();
    let term = proposal.map_or(&timeline.term, |p| &p.term);
    // The student's own dates: a calendar in force, or term dates (a last day alone too).
    let own_dates = !editing
        && (term.anchor == TermAnchorSource::StudentConfirmed
            || term.own_calendar
            || term.student_start.is_some()
            || term.student_end.is_some());
    // A calendar PageLamp isn't sure about (read from materials that don't show all of it, or
    // copied): saving the dates here, as they are too, is the student's word for them. Or one
    // without a break where the school has a reading week: saved as it is, it has none.
    let in_force = !editing && term.own_calendar && !term.teaching.is_empty();
    let in_doubt = in_force && term.anchor_confidence != Confidence::High;
    let breaks_unknown = in_force
        && timeline
            .evidence_items
            .iter()
            .any(|item| item.code == "breaks_unknown");
    let doubt = match (in_doubt, term.copied_calendar, breaks_unknown) {
        (true, true, _) => Some(DatesFormDoubt::CopyInDoubt),
        (true, false, _) => Some(DatesFormDoubt::InDoubt),
        (false, _, true) => Some(DatesFormDoubt::BreaksUnknown),
        (false, _, false) => None,
    };
    // A proposal can be accepted as shown; the student's own dates only once changed.
    let changed = editing || fields != initial;
    // What goes to the courses ticked: what is saved here, or else the dates the student already
    // has (not a calendar the facade can't copy).
    let applies = !editing && others.ticked > 0 && (changed || (own_dates && !others.copy_refused));
    let saves_dates = changed || in_doubt || breaks_unknown;
    DatesFormStatus {
        can_save: saves_dates || applies,
        changed,
        saves_dates,
        applies,
        own_dates,
        filled_in: !editing && dates_form_filled_in(initial, term),
        doubt,
        gives_calendar: !(own_dates && !saves_dates && !term.own_calendar),
        restart_week_number: match initial.restart_numbering {
            true => initial.second_week_number.unwrap_or(1),
            false => 1,
        },
        exams_from: fields.last_day().or(fields.last_class),
    }
}

/// Save: what it asks for first, or what it sends. Dates only confirmed here must be in order
/// too (version 0.1 didn't check them); a missing date is asked for only when dates are saved.
/// `initial` is what `dates_form_fields` gave (every break of it has both days): the dates in
/// force are checked as they are, and only the fields' own half breaks are asked for.
pub fn dates_form_submit(
    timeline: &CourseTimeline,
    proposal: Option<&DatesFormProposal>,
    fields: &DatesFormFields,
    initial: &DatesFormFields,
    others: &DatesFormOthers,
) -> DatesFormPlan {
    let status = dates_form_status(timeline, proposal, fields, initial, others);
    if !status.can_save {
        return DatesFormPlan::nothing();
    }
    let term = proposal.map_or(&timeline.term, |p| &p.term);
    let unconfirmed = !term.student_dates_confirmed;
    let asks_exam = proposal.is_some_and(|p| !p.exam_days.is_empty());
    if status.saves_dates {
        let missing = missing_date(fields).or_else(|| {
            (asks_exam && fields.final_exam_on.is_none())
                .then_some(DatesFormProblem::NeedsFinalExam)
        });
        if let Some(problem) = missing {
            let half = half_break(fields).filter(|_| problem == DatesFormProblem::NeedsBreakDates);
            return DatesFormPlan::asks(problem, half);
        }
    }
    if status.saves_dates || unconfirmed {
        if !in_order(fields) {
            return DatesFormPlan::asks(DatesFormProblem::Invalid, None);
        }
        if breaks_overlap(fields) {
            return DatesFormPlan::asks(DatesFormProblem::BreaksOverlap, None);
        }
    }
    match status.applies {
        // Saved (or confirmed) here first, then given to the courses ticked.
        true => DatesFormPlan {
            dates: status
                .saves_dates
                .then(|| dates_form_input(fields, initial, false)),
            confirm: !status.saves_dates && unconfirmed,
            apply: true,
            ..DatesFormPlan::nothing()
        },
        false => DatesFormPlan {
            dates: Some(dates_form_input(fields, initial, proposal.is_some())),
            ..DatesFormPlan::nothing()
        },
    }
}

/// The first date that is missing for the others to be saved.
fn missing_date(s: &DatesFormFields) -> Option<DatesFormProblem> {
    if s.first_class.is_none() {
        return Some(DatesFormProblem::NeedsFirst);
    }
    // The second part comes after the first one's last day...
    if s.has_second_part && s.second_first_class.is_some() && s.last_class.is_none() {
        return Some(DatesFormProblem::NeedsFirstLast);
    }
    // ... and is no part without its first day: it would be left out.
    if s.has_second_part && s.second_first_class.is_none() {
        return Some(DatesFormProblem::NeedsSecondFirst);
    }
    if s.exams_end.is_some() && s.last_day().is_none() {
        return Some(DatesFormProblem::NeedsLast);
    }
    half_break(s).map(|_| DatesFormProblem::NeedsBreakDates)
}

/// The first break without its first or last day.
fn half_break(s: &DatesFormFields) -> Option<DatesFormHalfBreak> {
    let index = s
        .breaks
        .iter()
        .position(|b| b.start.is_none() || b.end.is_none())?;
    Some(DatesFormHalfBreak {
        index: index as u32,
        start_missing: s.breaks[index].start.is_none(),
    })
}

/// Dates in order, and no break ending before it starts (the facade checks the rest).
fn in_order(s: &DatesFormFields) -> bool {
    let second = match s.has_second_part {
        true => vec![s.second_first_class, s.second_last_class],
        false => Vec::new(),
    };
    let chain: Vec<NaiveDate> = [s.first_class, s.last_class]
        .into_iter()
        .chain(second)
        .chain([s.exams_end])
        .flatten()
        .collect();
    let chain_ok = chain.windows(2).all(|pair| pair[0] <= pair[1]);
    let second_ok = !s.has_second_part
        || match (s.last_class, s.second_first_class) {
            (Some(last), Some(second_first)) => second_first > last,
            _ => true,
        };
    let exam_ok = s
        .final_exam_on
        .is_none_or(|exam| Some(exam) >= s.first_class);
    chain_ok && second_ok && exam_ok && s.breaks.iter().all(|b| b.start <= b.end)
}

/// Two breaks that both decide about one week, or are the same days: the facade refuses that.
fn breaks_overlap(s: &DatesFormFields) -> bool {
    s.breaks.iter().enumerate().any(|(i, one)| {
        s.breaks[i + 1..]
            .iter()
            .any(|other| breaks_clash(one, other))
    })
}

fn breaks_clash(one: &DatesFormBreak, other: &DatesFormBreak) -> bool {
    if (one.start, one.end) == (other.start, other.end) {
        return true;
    }
    match (one.start, one.end, other.start, other.end) {
        (Some(a), Some(b), Some(c), Some(d)) => {
            take_the_same_week(DateSpan { start: a, end: b }, DateSpan { start: c, end: d })
        }
        // A half break is asked for before this is checked.
        _ => false,
    }
}

/// The dates Save sends. `initial`: what the form was filled with, for the numbering the student
/// left as it was. A final exam left as it was is no answer either to a proposal that adds one
/// or takes it away: the dates then say nothing about it, and the day in force stays.
/// (`accepts`: they are a proposal's own dates, which say all that it has.) Only after
/// `dates_form_submit`'s checks: a break without both days isn't sent.
fn dates_form_input(
    s: &DatesFormFields,
    initial: &DatesFormFields,
    accepts: bool,
) -> CourseDatesInput {
    let says_exam = accepts || s.final_exam_on != initial.final_exam_on;
    let second_segment = match (s.has_second_part, s.second_first_class) {
        (true, Some(first_class)) => Some(SegmentInput {
            first_class,
            last_class: s.second_last_class,
            restart_numbering: s.restart_numbering,
            first_week_number: kept_second_week(s, initial),
        }),
        _ => None,
    };
    let breaks = s.breaks.iter().filter_map(|b| {
        Some(BreakInput {
            kind: b.kind,
            start: b.start?,
            end: b.end?,
            numbered: b.numbered,
            label: Some(trimmed(&b.label).to_string()).filter(|label| !label.is_empty()),
        })
    });
    CourseDatesInput {
        first_class: s.first_class,
        first_week_number: Some(first_week_number(s, initial)),
        last_class: s.last_class,
        exams_end: s.exams_end,
        final_exam_on: s.final_exam_on.filter(|_| says_exam),
        no_final_exam: says_exam && s.final_exam_on.is_none(),
        breaks: breaks.collect(),
        second_segment,
    }
}

/// The number of the first week. One above 1 that the form was filled with belongs to the first
/// day it came with, and the form doesn't show it: it moves with that day by whole weeks, down
/// to 1. "Week 0" and week 1 are the first week's own, whatever day it starts on.
fn first_week_number(s: &DatesFormFields, initial: &DatesFormFields) -> u32 {
    if s.first_week_number <= 1 || s.first_week_number != initial.first_week_number {
        return s.first_week_number;
    }
    let (Some(first), Some(was)) = (s.first_class, initial.first_class) else {
        return s.first_week_number;
    };
    let moved = weeks_between(first_week_monday(was), first_week_monday(first));
    let number = (i64::from(s.first_week_number) + moved).clamp(1, i64::from(u32::MAX));
    u32::try_from(number).unwrap_or(u32::MAX)
}

/// A label without the space around it, as the desktop's `trim()` takes it: JavaScript's white
/// space and line ends. Rust's `trim` differs on two: it leaves the byte-order mark (U+FEFF)
/// and takes the next-line control (U+0085).
fn trimmed(label: &str) -> &str {
    label.trim_matches(|c: char| {
        matches!(
            c,
            '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202f}'
                    | '\u{205f}'
                    | '\u{3000}'
                    | '\u{feff}'
        )
    })
}

/// The Monday of the week that holds a first day of classes (a weekend start teaches from the
/// next Monday).
fn first_week_monday(first_class: NaiveDate) -> NaiveDate {
    monday_of(add_days(first_class, 2))
}

/// The weeks from one Monday to another; negative when the other is earlier.
fn weeks_between(monday: NaiveDate, other: NaiveDate) -> i64 {
    (days_between(monday, other) as f64 / 7.0).round() as i64
}

/// What the number after the first part's last week follows from.
fn first_part(s: &DatesFormFields) -> (Option<NaiveDate>, u32, Option<NaiveDate>, Vec<BreakDays>) {
    let breaks = s
        .breaks
        .iter()
        .filter(|b| s.last_class.is_none_or(|last| b.start <= Some(last)))
        .map(|b| (b.start, b.end, b.numbered));
    (
        s.first_class,
        s.first_week_number,
        s.last_class,
        breaks.collect(),
    )
}

type BreakDays = (Option<NaiveDate>, Option<NaiveDate>, bool);

/// The second part's first week as it came, unless the student changed the numbering: the
/// choice itself, or the weeks of the first part it continues from. `None`: the choice decides.
fn kept_second_week(s: &DatesFormFields, initial: &DatesFormFields) -> Option<u32> {
    if s.restart_numbering != initial.restart_numbering {
        return None;
    }
    match s.restart_numbering || first_part(s) == first_part(initial) {
        true => initial.second_week_number,
        false => None,
    }
}

/// "Also use these dates in": a course listed for the first time comes ticked when it has no
/// dates of its own; one with dates of its own comes unticked (ticking it replaces them).
pub fn dates_form_ticked_at_first(course: &SessionCourse) -> bool {
    !course.own_dates && !course.own_calendar
}

/// Whether the course can be ticked: not one with a calendar of its own, which counts its weeks
/// whatever its term dates say (a copy leaves it alone).
pub fn dates_form_can_tick(course: &SessionCourse) -> bool {
    !course.own_calendar
}

#[cfg(test)]
#[path = "dates_form_tests.rs"]
mod tests;
