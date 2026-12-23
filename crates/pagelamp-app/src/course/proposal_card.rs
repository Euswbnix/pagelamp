//! A calendar proposal's card (docs/design/v0.3-course-calendar.md §7.10), so that every shell
//! asks the same: the questions a proposal leaves to the student, one for each date, and what it
//! only shows, because no answer would change what accepting saves; then, with the student's
//! answers, what is chosen, whether Accept waits, the dates Accept sends and where its form
//! ("Edit…") starts.
//!
//! Pure functions of the proposal, the calendar in force and the answers: no clock, no store, and
//! no change to `accept_calendar_proposal` or any other call. They are the desktop card's own
//! rules (`questions.ts`, `calendarInput.ts`, `ProposalCard.tsx`); the facade still checks what it
//! is sent.

use chrono::{Datelike, NaiveDate};
use pagelamp_core::calendar::CourseCalendar;
use pagelamp_core::calendar::assemble::{
    AlternativeDate, CalendarConflict, ConflictCode, DateKind, ProposedDate,
};
use pagelamp_core::calendar::proposal::CalendarProposal;
use pagelamp_core::calendar::validate::DateEvidence;
use pagelamp_core::dates::add_days;
use pagelamp_core::model::{BreakKind, CalendarBreak, DateSpan, TeachingSegment, TermResolution};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::dates::{BreakInput, CourseDatesInput, SegmentInput};
use super::dates_form::DatesFormProposal;

/// The answer that there is no break then; the others are an option's `answer`.
pub const NO_BREAK: &str = "none";

/// A date to choose, with what gives it besides the materials it quotes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProposalOption {
    pub date: NaiveDate,
    pub end: Option<NaiveDate>,
    /// Material text; empty for dates from PageLamp's own evidence.
    pub label: String,
    pub evidence: Vec<DateEvidence>,
    /// Of a break: whether the schedule gives its week a number.
    pub numbered: Option<bool>,
    /// Of a first class: the number of its week, as the schedule counts it.
    pub first_week_number: Option<u32>,
    /// What gives it besides the materials: the week numbers, Canvas, the class times, the
    /// school's calendar (never `SyllabusFromAnotherYear` or `Inconsistent`).
    pub sources: Vec<ConflictCode>,
    /// What choosing it saves: one day, the last day of the exams, or a break's two
    /// (`start/end`). The answer to send back in a `ProposalAnswer`.
    pub answer: String,
}

/// A choice between dates for one field: the proposal's own date first, then the others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProposalQuestion {
    /// Which question it is, from one reading of the proposal to the next (an answer stays with
    /// it).
    pub key: String,
    pub kind: DateKind,
    pub segment: u32,
    /// The materials give different dates.
    pub materials_differ: bool,
    /// What else disagrees, or doesn't fit.
    pub codes: Vec<ConflictCode>,
    pub options: Vec<ProposalOption>,
    /// No default, the student must choose: a conflict, the day of the final exam, or the day in
    /// force is one of the others. A note that moves a date names both days, and the proposal's
    /// own can be the wrong one.
    pub required: bool,
    /// "No break then" is an answer too (`NO_BREAK`).
    pub or_none: bool,
    /// The answer that the course's dates have now, if it is one of these.
    pub now: Option<String>,
    /// Every answer it takes: the options', then `NO_BREAK` if it takes that.
    pub answers: Vec<String>,
}

/// Dates the student reads and compares; `code` `None`: the materials give different ones.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProposalNotice {
    pub key: String,
    pub kind: DateKind,
    pub segment: u32,
    pub code: Option<ConflictCode>,
    pub options: Vec<AlternativeDate>,
}

/// The student's answer to a question, with every answer it took when they gave it
/// (`ProposalQuestion::answers`): a question that brings another date asks again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProposalAnswer {
    /// `ProposalQuestion::key`.
    pub key: String,
    /// `ProposalOption::answer`, or `NO_BREAK`.
    pub answer: String,
    pub among: Vec<String>,
}

/// The card as the student's answers leave it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProposalCard {
    pub questions: Vec<ProposalQuestion>,
    /// For each question, in order: the answer shown as chosen (theirs, or the proposal's own
    /// date where the question has a default); `None` while it waits for one.
    pub values: Vec<Option<String>>,
    pub notices: Vec<ProposalNotice>,
    /// The dates listed with their words: all but a final exam with several days, whose day is
    /// only in its question until the student says which.
    pub shown: Vec<ProposedDate>,
    /// A question without a default has no answer yet: Accept waits ("Choose a date for each
    /// question above first").
    pub unanswered: bool,
    /// The student chose something other than a default: "Accept with my choices".
    pub chose: bool,
    /// The day of the final exam isn't known while its question waits for an answer.
    pub open_exam: bool,
    /// What Accept sends (and what to preview): `None` is the proposal exactly as proposed.
    pub edits: Option<CourseDatesInput>,
    /// Where "Edit…" starts: the proposal with the student's answers in it.
    pub form: DatesFormProposal,
}

/// What choosing an option saves: one day, the last day of the exams, or a break's two.
pub fn option_key(kind: DateKind, date: NaiveDate, end: Option<NaiveDate>) -> String {
    match kind {
        DateKind::FirstClass | DateKind::LastClass | DateKind::FinalExam => date.to_string(),
        DateKind::ExamPeriod => end.unwrap_or(date).to_string(),
        DateKind::BreakSpan | DateKind::WeekStart => format!("{date}/{}", end.unwrap_or(date)),
    }
}

/// The materials give several days for the final exam: no day is known until the student says
/// so.
pub fn is_exam_question(date: &ProposedDate) -> bool {
    date.kind == DateKind::FinalExam && !date.alternatives.is_empty()
}

/// The card of `proposal`, with `in_force` the course's dates now (if it has any) and the
/// student's `answers` (the last one for a question counts).
pub fn proposal_card(
    proposal: &CalendarProposal,
    in_force: Option<&CourseCalendar>,
    answers: &[ProposalAnswer],
) -> ProposalCard {
    let questions = proposal_questions(proposal, in_force);
    let given: Vec<Option<String>> = questions.iter().map(|q| answer_to(q, answers)).collect();
    let values = questions
        .iter()
        .zip(&given)
        .map(|(q, answer)| answer.clone().or_else(|| by_default(q)))
        .collect();
    let unanswered = questions
        .iter()
        .zip(&given)
        .any(|(q, answer)| q.required && answer.is_none());
    let chose = questions
        .iter()
        .zip(&given)
        .any(|(q, answer)| answer.is_some() && *answer != by_default(q));
    let open_exam = questions
        .iter()
        .zip(&given)
        .find(|(q, answer)| q.kind == DateKind::FinalExam && answer.is_none())
        .map(|(q, _)| q);
    let edits = chose.then(|| {
        let mut input = calendar_input(&proposal.calendar);
        for (q, answer) in questions.iter().zip(&given) {
            let Some(answer) = answer else { continue };
            let choice = q.options.iter().find(|o| &o.answer == answer);
            input = apply_choice(input, q, choice);
        }
        match open_exam {
            Some(_) => CourseDatesInput {
                final_exam_on: None,
                no_final_exam: false,
                ..input
            },
            None => input,
        }
    });
    let term = proposal_as_term(&proposal.calendar, edits.as_ref());
    let form = DatesFormProposal {
        term: match open_exam {
            Some(_) => TermResolution {
                final_exam_on: None,
                ..term
            },
            None => term,
        },
        exam_days: open_exam
            .map(|q| q.options.iter().map(|o| o.date).collect())
            .unwrap_or_default(),
        recount_second: edits
            .as_ref()
            .and_then(|e| e.second_segment.as_ref())
            .is_some_and(|second| second.first_week_number.is_none()),
    };
    let open_exam = open_exam.is_some();
    ProposalCard {
        notices: proposal_notices(proposal),
        shown: proposal
            .dates
            .iter()
            .filter(|d| !is_exam_question(d))
            .cloned()
            .collect(),
        questions,
        values,
        unanswered,
        chose,
        open_exam,
        edits,
        form,
    }
}

/// The answer given to `question`; `None`: none yet, or one it doesn't offer any more. A conflict
/// that brings another date makes a question without a default new: the student hasn't chosen
/// with that one in view.
fn answer_to(question: &ProposalQuestion, answers: &[ProposalAnswer]) -> Option<String> {
    let given = answers.iter().rev().find(|a| a.key == question.key)?;
    if !question.answers.contains(&given.answer) {
        return None;
    }
    let seen = question.answers.iter().all(|a| given.among.contains(a));
    (seen || !question.required).then(|| given.answer.clone())
}

/// The proposal's own date, chosen until the student says otherwise.
fn by_default(question: &ProposalQuestion) -> Option<String> {
    match question.required {
        true => None,
        false => question.options.first().map(|own| own.answer.clone()),
    }
}

/// The reasons that bring a date of their own: the week numbers, Canvas, the two calendars.
fn is_source(code: ConflictCode) -> bool {
    !matches!(
        code,
        ConflictCode::SyllabusFromAnotherYear | ConflictCode::Inconsistent
    )
}

/// A date of the proposal as one of its readings.
fn reading_of(date: &ProposedDate) -> AlternativeDate {
    AlternativeDate {
        date: date.date,
        end: date.end,
        label: date.label.clone(),
        evidence: date.evidence.clone(),
        numbered: None,
        first_week_number: None,
    }
}

/// The proposal's own date, then the others the materials give.
fn readings(date: &ProposedDate) -> Vec<AlternativeDate> {
    std::iter::once(reading_of(date))
        .chain(date.alternatives.iter().cloned())
        .collect()
}

fn key_of(kind: DateKind, option: &AlternativeDate) -> String {
    option_key(kind, option.date, option.end)
}

/// The exams end on one day and only their first day differs. What accepting sends has no place
/// for that day: the proposal's own is saved, whatever is chosen.
fn same_exams_end(kind: DateKind, options: &[AlternativeDate]) -> bool {
    if kind != DateKind::ExamPeriod {
        return false;
    }
    let mut ends: Vec<String> = options.iter().map(|o| key_of(kind, o)).collect();
    ends.sort();
    ends.dedup();
    ends.len() == 1
}

/// The materials differ about a date that no choice changes.
fn is_date_notice(date: &ProposedDate) -> bool {
    !date.alternatives.is_empty() && same_exams_end(date.kind, &readings(date))
}

/// A conflict that no choice of a date settles: the student reads it, and edits if needed.
fn is_notice(conflict: &CalendarConflict) -> bool {
    conflict.options.is_empty()
        || conflict.kind == DateKind::WeekStart
        || same_exams_end(conflict.kind, &conflict.options)
}

/// The name of an enum value as the shells' texts have it (`snake_case`).
fn name_of(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}

/// The weekdays of a break: the week of October 26 is the same with the weekends around it.
fn weekdays_of(start: NaiveDate, end: NaiveDate) -> (NaiveDate, NaiveDate) {
    let from = i64::from(start.weekday().num_days_from_monday());
    let to = i64::from(end.weekday().num_days_from_monday());
    (
        add_days(start, if from > 4 { 7 - from } else { 0 }),
        add_days(end, if to > 4 { 4 - to } else { 0 }),
    )
}

/// Whether a calendar has this date. A first or last class counts in these `parts` of the year.
fn has_date(
    calendar: &CourseCalendar,
    parts: &[TeachingSegment],
    kind: DateKind,
    option: &ProposalOption,
) -> bool {
    let ProposalOption { date, end, .. } = *option;
    match kind {
        DateKind::BreakSpan => {
            let days = weekdays_of(date, end.unwrap_or(date));
            calendar
                .breaks
                .iter()
                .any(|b| weekdays_of(b.span.start, b.span.end) == days)
        }
        DateKind::ExamPeriod => calendar.exam_period.map(|p| p.end) == Some(end.unwrap_or(date)),
        DateKind::FinalExam => calendar.final_exam_on == Some(date),
        DateKind::FirstClass => parts.iter().any(|part| part.first_class == date),
        DateKind::LastClass | DateKind::WeekStart => {
            parts.iter().any(|part| part.last_class == Some(date))
        }
    }
}

/// Whether a calendar has no break on any of these days.
fn is_free(calendar: &CourseCalendar, options: &[ProposalOption]) -> bool {
    !calendar.breaks.iter().any(|b| {
        options
            .iter()
            .any(|o| b.span.start <= o.end.unwrap_or(o.date) && o.date <= b.span.end)
    })
}

/// What one reason asks, before the questions about the same date become one.
#[derive(Clone)]
struct Asked {
    kind: DateKind,
    segment: u32,
    materials_differ: bool,
    codes: Vec<ConflictCode>,
    options: Vec<ProposalOption>,
    required: bool,
    or_none: bool,
}

fn option_with(
    kind: DateKind,
    option: &AlternativeDate,
    sources: Vec<ConflictCode>,
) -> ProposalOption {
    ProposalOption {
        date: option.date,
        end: option.end,
        label: option.label.clone(),
        evidence: option.evidence.clone(),
        numbered: option.numbered,
        first_week_number: option.first_week_number,
        sources,
        answer: key_of(kind, option),
    }
}

/// The questions about a proposal. A date can be asked about for several reasons (the materials
/// differ, and Canvas has another one too): it is still one question, with every date that was
/// named for it, so that two answers can't contradict each other. A course can have several
/// breaks: two questions are about the same one if they share an option. `in_force`: the
/// course's dates now, if it has any.
pub fn proposal_questions(
    proposal: &CalendarProposal,
    in_force: Option<&CourseCalendar>,
) -> Vec<ProposalQuestion> {
    let CalendarProposal {
        dates, conflicts, ..
    } = proposal;
    // The proposal's own date. The breaks in its list are never of the second part.
    let is_own = |kind: DateKind, segment: u32, answer: &str| {
        dates.iter().any(|d| {
            d.kind == kind
                && (kind == DateKind::BreakSpan || d.segment == segment)
                && option_key(kind, d.date, d.end) == answer
        })
    };
    let from_dates = dates
        .iter()
        .filter(|d| !d.alternatives.is_empty() && !is_date_notice(d))
        .map(|d| Asked {
            kind: d.kind,
            segment: d.segment,
            materials_differ: true,
            codes: Vec::new(),
            options: readings(d)
                .iter()
                .map(|option| option_with(d.kind, option, Vec::new()))
                .collect(),
            required: is_exam_question(d),
            or_none: false,
        });
    let from_conflicts = conflicts.iter().filter(|c| !is_notice(c)).map(|c| Asked {
        kind: c.kind,
        segment: c.segment,
        materials_differ: false,
        codes: vec![c.code],
        // The proposal's own date is there to compare with: the reason gives the other one.
        options: c
            .options
            .iter()
            .map(|option| {
                let own = is_own(c.kind, c.segment, &key_of(c.kind, option));
                let sources = match is_source(c.code) && !own {
                    true => vec![c.code],
                    false => Vec::new(),
                };
                option_with(c.kind, option, sources)
            })
            .collect(),
        required: true,
        or_none: c.kind == DateKind::BreakSpan,
    });
    let mut questions: Vec<Asked> = Vec::new();
    for question in from_dates.chain(from_conflicts) {
        let same: Vec<usize> = (0..questions.len())
            .filter(|&i| same_date(&questions[i], &question))
            .collect();
        let merged = same
            .iter()
            .map(|&i| questions[i].clone())
            .chain(std::iter::once(question))
            .reduce(both)
            .expect("at least the question itself");
        match same.first() {
            Some(&first) => {
                questions = std::mem::take(&mut questions)
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, q)| match i == first {
                        true => Some(merged.clone()),
                        false => (!same.contains(&i)).then_some(q),
                    })
                    .collect();
            }
            None => questions.push(merged),
        }
    }
    let all = in_force.map(|c| c.segments.as_slice()).unwrap_or_default();
    questions
        .into_iter()
        .map(|question| {
            let Asked {
                kind,
                segment,
                or_none,
                ..
            } = question;
            let options = distinct(question.options);
            // Its date is what it asks, whatever the reasons: an answer stays when one of them
            // goes.
            let own = options
                .iter()
                .position(|o| is_own(kind, segment, &o.answer))
                .or((!options.is_empty()).then_some(0));
            let key = match (kind, own) {
                (DateKind::BreakSpan, Some(own)) => options[own].answer.clone(),
                _ => segment.to_string(),
            };
            let is_in = |parts: &[TeachingSegment], option: &ProposalOption| {
                in_force.is_some_and(|calendar| has_date(calendar, parts, kind, option))
            };
            // (The last class of a year stands in the first part while no start of a second one
            // is known. But the day that the question's own part has now goes first.)
            let index = usize::try_from(segment).unwrap_or(usize::MAX);
            let part = all.get(index..index.saturating_add(1)).unwrap_or_default();
            let parts = match options.iter().any(|o| is_in(part, o)) {
                true => part,
                false => all,
            };
            let same = match own {
                Some(own) if is_in(parts, &options[own]) => Some(own),
                _ => options.iter().position(|o| is_in(parts, o)),
            };
            let none = or_none && in_force.is_some_and(|calendar| is_free(calendar, &options));
            let now = match same {
                Some(same) => Some(options[same].answer.clone()),
                None => none.then(|| NO_BREAK.to_string()),
            };
            let answers = options
                .iter()
                .map(|o| o.answer.clone())
                .chain(or_none.then(|| NO_BREAK.to_string()))
                .collect();
            ProposalQuestion {
                key: format!("{}-{key}", name_of(kind)),
                kind,
                segment,
                materials_differ: question.materials_differ,
                codes: question.codes,
                required: question.required || same.is_some_and(|same| Some(same) != own),
                or_none,
                now,
                answers,
                options,
            }
        })
        .collect()
}

fn same_date(one: &Asked, other: &Asked) -> bool {
    if one.kind != other.kind {
        return false;
    }
    if one.kind != DateKind::BreakSpan {
        return one.segment == other.segment;
    }
    other
        .options
        .iter()
        .any(|option| one.options.iter().any(|o| o.answer == option.answer))
}

fn both(one: Asked, other: Asked) -> Asked {
    let mut codes = one.codes;
    for code in other.codes {
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    Asked {
        kind: other.kind,
        segment: other.segment,
        materials_differ: one.materials_differ || other.materials_differ,
        codes,
        options: one.options.into_iter().chain(other.options).collect(),
        required: one.required || other.required,
        or_none: one.or_none || other.or_none,
    }
}

/// Each date once, with all that gives it and what the schedule counts with it.
fn distinct(options: Vec<ProposalOption>) -> Vec<ProposalOption> {
    let mut all: Vec<ProposalOption> = Vec::new();
    for option in options {
        let Some(same) = all.iter_mut().find(|o| o.answer == option.answer) else {
            all.push(option);
            continue;
        };
        let more: Vec<DateEvidence> = option
            .evidence
            .into_iter()
            .filter(|e| {
                !same
                    .evidence
                    .iter()
                    .any(|s| s.material_id == e.material_id && s.quote == e.quote)
            })
            .collect();
        if same.label.is_empty() {
            same.label = option.label;
        }
        same.evidence.extend(more);
        for source in option.sources {
            if !same.sources.contains(&source) {
                same.sources.push(source);
            }
        }
        same.first_week_number = same.first_week_number.or(option.first_week_number);
        same.numbered = same.numbered.or(option.numbered);
    }
    all
}

/// What is shown about a proposal's dates without asking.
pub fn proposal_notices(proposal: &CalendarProposal) -> Vec<ProposalNotice> {
    let of_dates = proposal
        .dates
        .iter()
        .filter(|d| is_date_notice(d))
        .map(|d| ProposalNotice {
            key: format!("alt-{}-{}", name_of(d.kind), d.segment),
            kind: d.kind,
            segment: d.segment,
            code: None,
            options: readings(d),
        });
    let of_conflicts = proposal.conflicts.iter().filter(|c| is_notice(c)).map(|c| {
        let days: Vec<String> = c
            .options
            .iter()
            .map(|o| {
                let end = o.end.map(|end| end.to_string()).unwrap_or_default();
                format!("{}/{end}", o.date)
            })
            .collect();
        ProposalNotice {
            key: format!(
                "{}-{}-{}-{}",
                name_of(c.code),
                name_of(c.kind),
                c.segment,
                days.join("|")
            ),
            kind: c.kind,
            segment: c.segment,
            code: Some(c.code),
            options: c.options.clone(),
        }
    });
    of_dates.chain(of_conflicts).collect()
}

/// A calendar as the dates form's input (labels: `None` where empty).
fn calendar_input(calendar: &CourseCalendar) -> CourseDatesInput {
    let first = calendar.segments.first();
    CourseDatesInput {
        first_class: first.map(|part| part.first_class),
        first_week_number: first.map(|part| part.first_week_number),
        last_class: first.and_then(|part| part.last_class),
        exams_end: calendar.exam_period.map(|exams| exams.end),
        final_exam_on: calendar.final_exam_on,
        no_final_exam: calendar.final_exam_on.is_none(),
        breaks: calendar
            .breaks
            .iter()
            .map(|b| BreakInput {
                kind: b.kind,
                start: b.span.start,
                end: b.span.end,
                numbered: b.numbered,
                label: Some(b.label.clone()).filter(|label| !label.is_empty()),
            })
            .collect(),
        second_segment: calendar.segments.get(1).map(|part| SegmentInput {
            first_class: part.first_class,
            last_class: part.last_class,
            restart_numbering: part.first_week_number <= 1,
            // Its own number, which needn't be 1 or the one after the first part's last week.
            first_week_number: Some(part.first_week_number),
        }),
    }
}

/// The dates form's starting point for a proposal, in the shape the resolver gives it: its
/// dates, or `chosen`, the same with the student's answers in them (`apply_choice`). A second
/// part whose number went with an answer keeps the proposal's here: whether it is counted on or
/// starts again is read from it, and the form is told to count it anew.
fn proposal_as_term(
    calendar: &CourseCalendar,
    chosen: Option<&CourseDatesInput>,
) -> TermResolution {
    let input = chosen.cloned().unwrap_or_else(|| calendar_input(calendar));
    let (first, second) = (calendar.segments.first(), calendar.segments.get(1));
    let teaching = [
        input.first_class.map(|first_class| TeachingSegment {
            first_class,
            last_class: input.last_class,
            first_week_number: input
                .first_week_number
                .or(first.map(|part| part.first_week_number))
                .unwrap_or(1),
        }),
        input.second_segment.as_ref().map(|part| TeachingSegment {
            first_class: part.first_class,
            last_class: part.last_class,
            first_week_number: part
                .first_week_number
                .or(second.map(|part| part.first_week_number))
                .unwrap_or(1),
        }),
    ];
    TermResolution {
        teaching: teaching.into_iter().flatten().collect(),
        breaks: input
            .breaks
            .iter()
            .map(|b| CalendarBreak {
                kind: b.kind,
                span: DateSpan {
                    start: b.start,
                    end: b.end,
                },
                numbered: b.numbered,
                label: b.label.clone().unwrap_or_default(),
            })
            .collect(),
        exams_end: input.exams_end,
        final_exam_on: input.final_exam_on,
        ..TermResolution::default()
    }
}

/// `input` with one date replaced by the student's choice (`None`: none of the dates). Another
/// first or last day of the first part, or another break in it, changes the weeks a second part
/// continues from: its number goes then, and the facade counts it again (the dates form's rule).
/// A part that starts again keeps its own.
fn apply_choice(
    input: CourseDatesInput,
    question: &ProposalQuestion,
    choice: Option<&ProposalOption>,
) -> CourseDatesInput {
    if question.kind == DateKind::BreakSpan {
        return with_break(input, &question.options, choice);
    }
    let Some(choice) = choice else { return input };
    let second = input.second_segment.clone();
    // The second part after the first one's day changed from `before` to the chosen one.
    let following = |before: Option<NaiveDate>| match &second {
        Some(part) if !part.restart_numbering && Some(choice.date) != before => {
            Some(SegmentInput {
                first_week_number: None,
                ..part.clone()
            })
        }
        _ => second.clone(),
    };
    match question.kind {
        DateKind::FirstClass => match (&second, question.segment) {
            (Some(part), 1) => CourseDatesInput {
                second_segment: Some(SegmentInput {
                    first_class: choice.date,
                    first_week_number: choice.first_week_number.or(part.first_week_number),
                    ..part.clone()
                }),
                ..input
            },
            _ => CourseDatesInput {
                first_class: Some(choice.date),
                // The weeks counted with that first class, where the schedule's rows show them.
                first_week_number: choice.first_week_number.or(input.first_week_number),
                second_segment: following(input.first_class),
                ..input
            },
        },
        DateKind::LastClass => match (&second, question.segment) {
            (Some(part), 1) => CourseDatesInput {
                second_segment: Some(SegmentInput {
                    last_class: Some(choice.date),
                    ..part.clone()
                }),
                ..input
            },
            _ => CourseDatesInput {
                last_class: Some(choice.date),
                second_segment: following(input.last_class),
                ..input
            },
        },
        DateKind::ExamPeriod => CourseDatesInput {
            exams_end: Some(choice.end.unwrap_or(choice.date)),
            ..input
        },
        DateKind::FinalExam => CourseDatesInput {
            final_exam_on: Some(choice.date),
            no_final_exam: false,
            ..input
        },
        DateKind::BreakSpan | DateKind::WeekStart => input,
    }
}

/// The break one of `options` is, replaced by the chosen one. A break the calendar doesn't have
/// yet is added as the option says: the school's reading week, with a number if the schedule
/// gives its week one.
fn with_break(
    input: CourseDatesInput,
    options: &[ProposalOption],
    choice: Option<&ProposalOption>,
) -> CourseDatesInput {
    let is_option = |b: &BreakInput| {
        options
            .iter()
            .any(|o| o.date == b.start && o.end.unwrap_or(o.date) == b.end)
    };
    let asked = input.breaks.iter().find(|b| is_option(b)).cloned();
    let others: Vec<BreakInput> = input
        .breaks
        .iter()
        .filter(|b| !is_option(b))
        .cloned()
        .collect();
    // With `breaks`: a second part after one that changed is counted again.
    let having = |breaks: Vec<BreakInput>, changed: &[Option<NaiveDate>]| {
        let second_segment = match &input.second_segment {
            Some(part)
                if !part.restart_numbering
                    && changed.iter().flatten().any(|day| *day < part.first_class) =>
            {
                Some(SegmentInput {
                    first_week_number: None,
                    ..part.clone()
                })
            }
            part => part.clone(),
        };
        CourseDatesInput {
            breaks,
            second_segment,
            ..input.clone()
        }
    };
    let Some(choice) = choice else {
        return having(others, &[asked.as_ref().map(|b| b.start)]);
    };
    let chosen = BreakInput {
        kind: asked.as_ref().map_or(BreakKind::ReadingWeek, |b| b.kind),
        numbered: choice
            .numbered
            .or(asked.as_ref().map(|b| b.numbered))
            .unwrap_or(false),
        start: choice.date,
        end: choice.end.unwrap_or(choice.date),
        label: match choice.label.is_empty() {
            false => Some(choice.label.clone()),
            true => asked.as_ref().and_then(|b| b.label.clone()),
        },
    };
    let same = asked
        .as_ref()
        .is_some_and(|b| b.start == chosen.start && b.end == chosen.end);
    let changed = match same {
        true => Vec::new(),
        false => vec![asked.as_ref().map(|b| b.start), Some(chosen.start)],
    };
    let mut breaks = others;
    breaks.push(chosen);
    breaks.sort_by_key(|b| b.start);
    having(breaks, &changed)
}

#[cfg(test)]
#[path = "proposal_card_tests.rs"]
mod tests;
