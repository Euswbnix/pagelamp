//! The desktop's cases: every case of `questions.test.ts`, in its order, then the card's
//! (`proposals.test.tsx`) as the rules see them: the proposal, the dates in force, what the
//! student chooses, and what the card then says and sends. What only a screen can show (focus, a
//! toast, a label's words) and what the facade does with the dates are tested where they live;
//! each case keeps the part that is the card's. Then one test per rule. No clock: every date is
//! fixed.

use chrono::{DateTime, NaiveDate};
use pagelamp_core::calendar::CalendarWeek;
use pagelamp_core::model::{CalendarOrigin, CoursePhase};

use super::*;

fn d(day: &str) -> NaiveDate {
    NaiveDate::parse_from_str(day, "%Y-%m-%d").expect(day)
}

fn plus(day: &str, days: i64) -> NaiveDate {
    add_days(d(day), days)
}

fn quote(material: &str, words: &str) -> DateEvidence {
    DateEvidence {
        material_id: material.to_string(),
        title: material.to_string(),
        locator: None,
        quote: Some(words.to_string()),
        url: None,
        derived: false,
    }
}

/// A date or two days, as a reading: no words, no number.
fn alt(day: NaiveDate, end: Option<NaiveDate>) -> AlternativeDate {
    AlternativeDate {
        date: day,
        end,
        label: String::new(),
        evidence: Vec::new(),
        numbered: None,
        first_week_number: None,
    }
}

fn proposed(kind: DateKind, segment: u32, day: NaiveDate, end: Option<NaiveDate>) -> ProposedDate {
    ProposedDate {
        kind,
        segment,
        date: day,
        end,
        label: String::new(),
        evidence: Vec::new(),
        alternatives: Vec::new(),
        week: None,
        break_kind: None,
        numbered: None,
        from_institution: false,
    }
}

fn with_alternatives(date: ProposedDate, alternatives: Vec<AlternativeDate>) -> ProposedDate {
    ProposedDate {
        alternatives,
        ..date
    }
}

fn conflict(
    code: ConflictCode,
    kind: DateKind,
    segment: u32,
    options: Vec<AlternativeDate>,
) -> CalendarConflict {
    CalendarConflict {
        code,
        kind,
        segment,
        options,
    }
}

fn part(first: &str, last: Option<&str>, week: u32) -> TeachingSegment {
    TeachingSegment {
        first_class: d(first),
        last_class: last.map(d),
        first_week_number: week,
    }
}

fn off(start: &str, end: &str, label: &str) -> CalendarBreak {
    CalendarBreak {
        kind: BreakKind::ReadingWeek,
        span: DateSpan {
            start: d(start),
            end: d(end),
        },
        numbered: false,
        label: label.to_string(),
    }
}

fn span(start: &str, end: &str) -> Option<DateSpan> {
    Some(DateSpan {
        start: d(start),
        end: d(end),
    })
}

fn no_weeks() -> Vec<CalendarWeek> {
    Vec::new()
}

/// `questions.test.ts`'s course with every date that can be asked about.
fn in_force() -> CourseCalendar {
    CourseCalendar {
        segments: vec![
            part("2026-09-08", Some("2026-12-08"), 1),
            part("2027-01-11", Some("2027-04-09"), 13),
        ],
        breaks: vec![off("2026-10-24", "2026-11-01", "")],
        exam_period: span("2027-04-12", "2027-04-30"),
        final_exam_on: None,
        weeks: no_weeks(),
    }
}

fn proposal_of(
    calendar: CourseCalendar,
    dates: Vec<ProposedDate>,
    conflicts: Vec<CalendarConflict>,
) -> CalendarProposal {
    CalendarProposal {
        id: 7,
        course_id: "canvas:canvas.demo.test/course/332".to_string(),
        origin: CalendarOrigin::Ai,
        calendar,
        dates,
        conflicts,
        not_shown: Vec::new(),
        no_final_exam: Vec::new(),
        dropped: Vec::new(),
        low_quality: false,
        passing: false,
        lost_quotes_in: Vec::new(),
        ai_label: None,
        resulting_week_today: None,
        resulting_phase: CoursePhase::Unknown,
        changes: Vec::new(),
        created_at: DateTime::from_timestamp(1_790_000_000, 0).expect("a time"),
    }
}

fn no_calendar() -> CourseCalendar {
    CourseCalendar {
        segments: Vec::new(),
        breaks: Vec::new(),
        exam_period: None,
        final_exam_on: None,
        weeks: no_weeks(),
    }
}

type Days = (&'static str, Option<&'static str>);

fn days(days: Days) -> AlternativeDate {
    alt(d(days.0), days.1.map(d))
}

/// Whether the student must choose between `own` and `other`, with `calendar` in force.
fn must_choose(
    kind: DateKind,
    segment: u32,
    own: Days,
    other: Days,
    calendar: Option<&CourseCalendar>,
) -> bool {
    let date = proposed(kind, segment, d(own.0), own.1.map(d));
    let proposal = proposal_of(
        no_calendar(),
        vec![with_alternatives(date, vec![days(other)])],
        Vec::new(),
    );
    let questions = proposal_questions(&proposal, calendar);
    assert_eq!(questions.len(), 1, "{kind:?} {own:?} {other:?}");
    let question = &questions[0];
    // The proposal's own date is the first one still.
    assert_eq!(question.options[0].date, d(own.0));
    // Who must choose sees which of them is in force. (The day of the final exam is always
    // asked.)
    if question.required && kind != DateKind::FinalExam {
        let other = days(other);
        assert_eq!(question.now, Some(option_key(kind, other.date, other.end)));
    }
    question.required
}

// ----- a choice between the day in force and another one ---------------------------------------

#[test]
fn has_no_default_where_the_day_in_force_is_the_other_one() {
    let cases: [(DateKind, u32, Days, Days, Days); 7] = [
        (
            DateKind::FirstClass,
            0,
            ("2026-09-08", None),
            ("2026-09-10", None),
            ("2026-09-15", None),
        ),
        (
            DateKind::LastClass,
            0,
            ("2026-12-08", None),
            ("2026-12-04", None),
            ("2026-12-01", None),
        ),
        (
            DateKind::FirstClass,
            1,
            ("2027-01-11", None),
            ("2027-01-12", None),
            ("2027-01-18", None),
        ),
        (
            DateKind::LastClass,
            1,
            ("2027-04-09", None),
            ("2027-04-06", None),
            ("2027-04-02", None),
        ),
        (
            DateKind::ExamPeriod,
            0,
            ("2027-04-12", Some("2027-04-30")),
            ("2027-04-12", Some("2027-04-28")),
            ("2027-04-12", Some("2027-04-27")),
        ),
        // The same week with its weekends and without them.
        (
            DateKind::BreakSpan,
            0,
            ("2026-10-26", Some("2026-10-30")),
            ("2026-11-09", Some("2026-11-13")),
            ("2026-10-26", Some("2026-10-28")),
        ),
        (
            DateKind::BreakSpan,
            0,
            ("2026-10-24", Some("2026-11-01")),
            ("2026-11-09", Some("2026-11-13")),
            ("2026-10-27", Some("2026-10-30")),
        ),
    ];
    let calendar = in_force();
    for (kind, segment, now, other, third) in cases {
        let case = format!("{kind:?} of part {segment}");
        assert!(
            must_choose(kind, segment, other, now, Some(&calendar)),
            "{case}"
        );
        assert!(
            !must_choose(kind, segment, now, other, Some(&calendar)),
            "{case}"
        );
        assert!(
            !must_choose(kind, segment, other, third, Some(&calendar)),
            "{case}"
        );
    }
}

#[test]
fn has_no_default_for_the_day_of_the_final_exam_whichever_is_in_force() {
    let (own, other) = (("2026-12-14", None), ("2026-12-16", None));
    for day in [
        Some("2026-12-14"),
        Some("2026-12-16"),
        Some("2026-12-18"),
        None,
    ] {
        let calendar = CourseCalendar {
            final_exam_on: day.map(d),
            ..in_force()
        };
        assert!(
            must_choose(DateKind::FinalExam, 0, own, other, Some(&calendar)),
            "{day:?}"
        );
    }
}

#[test]
fn has_no_default_for_the_last_class_of_a_year_that_is_one_part_still() {
    let calendar = CourseCalendar {
        segments: vec![part("2026-09-08", Some("2027-04-09"), 1)],
        ..in_force()
    };
    let (sixth, ninth) = (("2027-04-06", None), ("2027-04-09", None));
    assert!(must_choose(
        DateKind::LastClass,
        1,
        sixth,
        ninth,
        Some(&calendar)
    ));
    assert!(!must_choose(
        DateKind::LastClass,
        1,
        ninth,
        sixth,
        Some(&calendar)
    ));
}

// Two parts are in force, and the new outline gives one: its last class is April's or December's.
#[test]
fn goes_by_the_day_that_the_questions_own_part_has_now_before_another_parts() {
    let calendar = in_force();
    let at = Some(&calendar);
    let day = |day: &'static str| (day, None);
    assert!(must_choose(
        DateKind::LastClass,
        0,
        day("2027-04-09"),
        day("2026-12-08"),
        at
    ));
    assert!(!must_choose(
        DateKind::LastClass,
        0,
        day("2026-12-08"),
        day("2027-04-09"),
        at
    ));
    assert!(must_choose(
        DateKind::FirstClass,
        0,
        day("2027-01-11"),
        day("2026-09-08"),
        at
    ));
    // Its own part has neither day.
    assert!(must_choose(
        DateKind::LastClass,
        0,
        day("2027-04-06"),
        day("2027-04-09"),
        at
    ));
    assert!(!must_choose(
        DateKind::LastClass,
        0,
        day("2027-04-09"),
        day("2027-04-06"),
        at
    ));
}

#[test]
fn has_one_while_no_dates_are_in_force_or_ones_without_that_date() {
    let own = ("2027-01-12", None);
    let half = CourseCalendar {
        segments: in_force().segments[..1].to_vec(),
        breaks: Vec::new(),
        exam_period: None,
        ..in_force()
    };
    let eleventh = ("2027-01-11", None);
    assert!(!must_choose(
        DateKind::FirstClass,
        1,
        own,
        eleventh,
        Some(&half)
    ));
    let week = ("2026-11-09", Some("2026-11-13"));
    let october = ("2026-10-26", Some("2026-10-30"));
    assert!(!must_choose(
        DateKind::BreakSpan,
        0,
        week,
        october,
        Some(&half)
    ));
    assert!(!must_choose(DateKind::FirstClass, 1, own, eleventh, None));
}

// ----- the answer that the dates in force have -------------------------------------------------

fn now_of(kind: DateKind, options: &[Days], calendar: Option<&CourseCalendar>) -> Option<String> {
    let options = options.iter().copied().map(days).collect();
    let asked = conflict(ConflictCode::Inconsistent, kind, 0, options);
    let proposal = proposal_of(no_calendar(), Vec::new(), vec![asked]);
    let questions = proposal_questions(&proposal, calendar);
    assert_eq!(questions.len(), 1);
    questions[0].now.clone()
}

fn some(answer: &str) -> Option<String> {
    Some(answer.to_string())
}

#[test]
fn the_answer_in_force_is_one_of_the_days_also_the_first() {
    let calendar = in_force();
    let at = Some(&calendar);
    let september = [("2026-09-08", None), ("2026-09-10", None)];
    assert_eq!(
        now_of(DateKind::FirstClass, &september, at),
        some("2026-09-08")
    );
    let reversed = [september[1], september[0]];
    assert_eq!(
        now_of(DateKind::FirstClass, &reversed, at),
        some("2026-09-08")
    );
    let exams = [
        ("2027-04-12", Some("2027-04-30")),
        ("2027-04-12", Some("2027-04-28")),
    ];
    assert_eq!(now_of(DateKind::ExamPeriod, &exams, at), some("2027-04-30"));
    let exam = |day: Option<&str>| {
        let calendar = CourseCalendar {
            final_exam_on: day.map(d),
            ..in_force()
        };
        let days = [("2026-12-14", None), ("2026-12-16", None)];
        now_of(DateKind::FinalExam, &days, Some(&calendar))
    };
    assert_eq!(exam(Some("2026-12-14")), some("2026-12-14"));
    assert_eq!(exam(Some("2026-12-16")), some("2026-12-16"));
    assert_eq!(exam(Some("2026-12-18")), None);
    assert_eq!(exam(None), None);
}

#[test]
fn the_answer_in_force_is_none_of_them_for_another_day_and_before_there_are_dates() {
    let calendar = in_force();
    let other = [("2026-09-09", None), ("2026-09-10", None)];
    assert_eq!(now_of(DateKind::FirstClass, &other, Some(&calendar)), None);
    let september = [("2026-09-08", None), ("2026-09-10", None)];
    assert_eq!(now_of(DateKind::FirstClass, &september, None), None);
    let november = [("2026-11-09", Some("2026-11-13"))];
    assert_eq!(now_of(DateKind::BreakSpan, &november, None), None);
}

#[test]
fn the_answer_in_force_is_no_break_only_where_there_is_none_on_any_of_the_days() {
    let calendar = in_force();
    let at = Some(&calendar);
    let november = ("2026-11-09", Some("2026-11-13"));
    let now = |options: &[Days]| now_of(DateKind::BreakSpan, options, at);
    assert_eq!(now(&[november]), some(NO_BREAK));
    assert_eq!(
        now(&[("2026-10-26", Some("2026-10-30")), november]),
        some("2026-10-26/2026-10-30")
    );
    // Part of the break in force: neither of the answers is what the course has.
    assert_eq!(now(&[("2026-10-26", Some("2026-10-28")), november]), None);
    assert_eq!(now(&[("2026-11-01", Some("2026-11-03"))]), None);
    assert_eq!(now(&[("2026-10-24", None)]), None);
    assert_eq!(now(&[("2026-11-02", Some("2026-11-03"))]), some(NO_BREAK));
}

// ----- the card (`proposals.test.tsx`) ---------------------------------------------------------

const OUTLINE: &str = "Course outline";

/// A one-term proposal as the scan or a model makes it: every date from the outline.
fn term_proposal() -> CalendarProposal {
    let calendar = CourseCalendar {
        segments: vec![part("2026-09-08", Some("2026-12-08"), 1)],
        breaks: vec![off("2026-10-26", "2026-10-30", "Reading Week")],
        exam_period: span("2026-12-09", "2026-12-22"),
        final_exam_on: None,
        weeks: no_weeks(),
    };
    let quoted = |date: ProposedDate, words: &str| ProposedDate {
        evidence: vec![quote(OUTLINE, words)],
        ..date
    };
    let dates = vec![
        quoted(
            proposed(DateKind::FirstClass, 0, d("2026-09-08"), None),
            "Classes begin September 8",
        ),
        quoted(
            proposed(DateKind::LastClass, 0, d("2026-12-08"), None),
            "Classes end December 8",
        ),
        ProposedDate {
            break_kind: Some(BreakKind::ReadingWeek),
            label: "Reading Week".to_string(),
            ..quoted(
                proposed(
                    DateKind::BreakSpan,
                    0,
                    d("2026-10-26"),
                    Some(d("2026-10-30")),
                ),
                "Reading Week: October 26-30",
            )
        },
        quoted(
            proposed(
                DateKind::ExamPeriod,
                0,
                d("2026-12-09"),
                Some(d("2026-12-22")),
            ),
            "Exams: December 9-22",
        ),
    ];
    proposal_of(calendar, dates, Vec::new())
}

/// `term_proposal` with `change` made to its dates and conflicts.
fn changed(
    change: impl FnOnce(&mut Vec<ProposedDate>, &mut Vec<CalendarConflict>),
) -> CalendarProposal {
    let mut proposal = term_proposal();
    change(&mut proposal.dates, &mut proposal.conflicts);
    proposal
}

fn own_of(date: &ProposedDate) -> AlternativeDate {
    AlternativeDate {
        date: date.date,
        end: date.end,
        label: date.label.clone(),
        evidence: date.evidence.clone(),
        numbered: None,
        first_week_number: None,
    }
}

fn of_kind(dates: &[ProposedDate], kind: DateKind) -> usize {
    dates.iter().position(|d| d.kind == kind).expect("the date")
}

/// The student's choice of the `option`th answer of `question`, with all it offered then.
fn choose(question: &ProposalQuestion, option: usize) -> ProposalAnswer {
    ProposalAnswer {
        key: question.key.clone(),
        answer: question.answers[option].clone(),
        among: question.answers.clone(),
    }
}

fn question<'a>(card: &'a ProposalCard, key: &str) -> &'a ProposalQuestion {
    card.questions
        .iter()
        .find(|q| q.key == key)
        .unwrap_or_else(|| panic!("no question {key}"))
}

fn value_of(card: &ProposalCard, key: &str) -> Option<String> {
    let index = card.questions.iter().position(|q| q.key == key);
    card.values[index.expect("the question")].clone()
}

#[test]
fn a_proposal_without_questions_is_accepted_as_it_is() {
    let proposal = term_proposal();
    let card = proposal_card(&proposal, None, &[]);
    assert!(card.questions.is_empty() && card.notices.is_empty());
    assert_eq!(card.shown, proposal.dates);
    assert!(!card.unanswered && !card.chose && !card.open_exam);
    assert_eq!(card.edits, None);
    // Its form starts from its dates.
    let term = &card.form.term;
    assert_eq!(term.teaching, proposal.calendar.segments);
    assert_eq!(term.breaks, proposal.calendar.breaks);
    assert_eq!(term.exams_end, Some(d("2026-12-22")));
    assert!(card.form.exam_days.is_empty() && !card.form.recount_second);
}

#[test]
fn asks_once_about_a_date_that_the_materials_and_canvas_disagree_about() {
    let first = |settled: bool| {
        changed(|dates, conflicts| {
            let own = own_of(&dates[0]);
            let later = AlternativeDate {
                date: plus("2026-09-08", 7),
                first_week_number: Some(2),
                ..own.clone()
            };
            let canvas = alt(plus("2026-09-08", -7), None);
            dates[0].alternatives = vec![later.clone()];
            if !settled {
                *conflicts = vec![
                    conflict(
                        ConflictCode::DisagreesWithLmsDates,
                        DateKind::FirstClass,
                        0,
                        vec![own.clone(), canvas],
                    ),
                    conflict(
                        ConflictCode::DisagreesWithClassEvent,
                        DateKind::FirstClass,
                        0,
                        vec![own, later],
                    ),
                ];
            }
        })
    };
    let proposal = first(false);
    let card = proposal_card(&proposal, None, &[]);
    assert_eq!(card.questions.len(), 1);
    let asked = &card.questions[0];
    assert_eq!(asked.key, "first_class-0");
    // Every reason, then whether the materials differ.
    assert_eq!(
        asked.codes,
        [
            ConflictCode::DisagreesWithLmsDates,
            ConflictCode::DisagreesWithClassEvent
        ]
    );
    assert!(asked.materials_differ);
    let options: Vec<NaiveDate> = asked.options.iter().map(|o| o.date).collect();
    assert_eq!(
        options,
        [
            d("2026-09-08"),
            plus("2026-09-08", 7),
            plus("2026-09-08", -7)
        ]
    );
    // One of the reasons has no default, so the question has none.
    assert!(asked.required);
    assert_eq!(card.values, [None]);
    assert!(card.unanswered);

    let answers = [choose(asked, 1)];
    // The answer is about the date: it stays when the materials are all that still disagree.
    let card = proposal_card(&first(true), None, &answers);
    assert_eq!(card.questions.len(), 1);
    assert_eq!(card.questions[0].options.len(), 2);
    assert_eq!(card.values, [some("2026-09-15")]);
    assert!(card.chose && !card.unanswered);
    let edits = card.edits.expect("the choice");
    assert_eq!(edits.first_class, Some(d("2026-09-15")));
    assert_eq!(edits.first_week_number, Some(2));
}

#[test]
fn says_beside_each_date_what_gives_it() {
    let proposal = changed(|dates, conflicts| {
        let own = own_of(&dates[0]);
        let read = AlternativeDate {
            evidence: vec![quote("Lecture schedule", "First lecture September 10")],
            ..alt(d("2026-09-10"), None)
        };
        let notes = alt(plus("2026-09-08", 14), None);
        let canvas = alt(plus("2026-09-08", -14), None);
        dates[0].alternatives = vec![read.clone()];
        let reading = &dates[of_kind(dates, DateKind::BreakSpan)];
        let school = alt(plus("2026-10-26", 7), Some(plus("2026-10-30", 7)));
        let first = |code, options| conflict(code, DateKind::FirstClass, 0, options);
        *conflicts = vec![
            first(ConflictCode::DisagreesWithNotes, vec![own.clone(), notes]),
            first(
                ConflictCode::DisagreesWithLmsDates,
                vec![own.clone(), canvas],
            ),
            first(
                ConflictCode::DisagreesWithClassEvent,
                vec![own, alt(read.date, None)],
            ),
            conflict(
                ConflictCode::DiffersFromInstitutionCalendar,
                DateKind::BreakSpan,
                0,
                vec![alt(reading.date, reading.end), school],
            ),
        ];
    });
    let card = proposal_card(&proposal, None, &[]);
    let gives = |q: &ProposalQuestion| -> Vec<(NaiveDate, Vec<String>, Vec<ConflictCode>)> {
        q.options
            .iter()
            .map(|o| {
                let titles = o.evidence.iter().map(|e| e.title.clone()).collect();
                (o.date, titles, o.sources.clone())
            })
            .collect()
    };
    assert_eq!(card.questions.len(), 2);
    assert_eq!(
        gives(&card.questions[0]),
        [
            (d("2026-09-08"), vec![OUTLINE.to_string()], vec![]),
            (
                d("2026-09-10"),
                vec!["Lecture schedule".to_string()],
                vec![ConflictCode::DisagreesWithClassEvent]
            ),
            (
                plus("2026-09-08", 14),
                vec![],
                vec![ConflictCode::DisagreesWithNotes]
            ),
            (
                plus("2026-09-08", -14),
                vec![],
                vec![ConflictCode::DisagreesWithLmsDates]
            ),
        ]
    );
    // PageLamp's own break gives nothing but itself ("the dates PageLamp worked out").
    let breaks = &card.questions[1];
    assert_eq!(
        gives(breaks),
        [
            (d("2026-10-26"), vec![], vec![]),
            (
                plus("2026-10-26", 7),
                vec![],
                vec![ConflictCode::DiffersFromInstitutionCalendar]
            ),
        ]
    );
    assert!(breaks.or_none);
    assert_eq!(
        breaks.answers,
        ["2026-10-26/2026-10-30", "2026-11-02/2026-11-06", NO_BREAK]
    );
}

#[test]
fn asks_again_when_a_conflict_brings_a_date_the_student_hasnt_seen() {
    let exams_end = |end: &str| alt(d("2026-12-09"), Some(d(end)));
    let fitted = |synced: bool| {
        changed(|dates, conflicts| {
            let first = &mut dates[0];
            first.alternatives = vec![alt(d("2026-09-10"), None)];
            if synced {
                first.alternatives.push(alt(d("2026-09-09"), None));
            }
            let other = if synced { "2026-12-23" } else { "2026-12-18" };
            *conflicts = vec![conflict(
                ConflictCode::Inconsistent,
                DateKind::ExamPeriod,
                0,
                vec![exams_end("2026-12-22"), exams_end(other)],
            )];
        })
    };
    let card = proposal_card(&fitted(false), None, &[]);
    let answers = [
        choose(question(&card, "exam_period-0"), 0),
        choose(question(&card, "first_class-0"), 1),
    ];
    let card = proposal_card(&fitted(false), None, &answers);
    assert!(!card.unanswered);

    let card = proposal_card(&fitted(true), None, &answers);
    assert_eq!(question(&card, "first_class-0").options.len(), 3);
    assert_eq!(value_of(&card, "exam_period-0"), None);
    assert!(card.unanswered);
    // Another reading of a date that has a default takes no choice away.
    assert_eq!(value_of(&card, "first_class-0"), some("2026-09-10"));
    let again = [choose(question(&card, "exam_period-0"), 0)];
    let answers = [answers[1].clone(), again[0].clone()];
    assert!(!proposal_card(&fitted(true), None, &answers).unanswered);
}

// A note that moves a date names both days, and which of them is the new one is easily misread.
#[test]
fn chooses_nothing_beforehand_when_the_day_in_force_is_one_of_the_others() {
    let proposal = changed(|dates, _| {
        dates[0].alternatives = vec![alt(d("2026-09-15"), None)];
    });
    let with_first = |day: NaiveDate| CourseCalendar {
        segments: vec![TeachingSegment {
            first_class: day,
            ..proposal.calendar.segments[0].clone()
        }],
        ..proposal.calendar.clone()
    };
    let calendar = with_first(d("2026-09-15"));
    let card = proposal_card(&proposal, Some(&calendar), &[]);
    let asked = question(&card, "first_class-0");
    assert_eq!(card.values, [None]);
    assert_eq!(asked.now, some("2026-09-15"));
    assert!(card.unanswered);

    // The proposal's own day, or one that is neither: nothing to mix up.
    for (day, now) in [
        (d("2026-09-08"), some("2026-09-08")),
        (plus("2026-09-08", 21), None),
    ] {
        let calendar = with_first(day);
        let card = proposal_card(&proposal, Some(&calendar), &[]);
        assert_eq!(card.values, [some("2026-09-08")]);
        assert_eq!(card.questions[0].now, now);
        assert!(!card.unanswered && !card.chose);
    }

    // The proposal's day can be the right one: choosing it is what accepts it.
    let answers = [choose(asked, 0)];
    let card = proposal_card(&proposal, Some(&calendar), &answers);
    assert!(!card.unanswered && card.chose);
    let edits = card.edits.expect("the choice");
    assert_eq!(edits.first_class, Some(d("2026-09-08")));
}

#[test]
fn shows_that_only_the_first_day_of_the_exams_differs_and_asks_nothing_about_it() {
    let proposal = changed(|dates, _| {
        let exams = of_kind(dates, DateKind::ExamPeriod);
        let later = AlternativeDate {
            date: plus("2026-12-09", 2),
            evidence: vec![quote("Exam page", "Exams")],
            ..own_of(&dates[exams])
        };
        dates[exams].alternatives = vec![later];
    });
    let card = proposal_card(&proposal, None, &[]);
    assert!(card.questions.is_empty());
    assert_eq!(card.notices.len(), 1);
    let notice = &card.notices[0];
    assert_eq!(notice.key, "alt-exam_period-0");
    assert_eq!(notice.code, None);
    let starts: Vec<NaiveDate> = notice.options.iter().map(|o| o.date).collect();
    assert_eq!(starts, [d("2026-12-09"), d("2026-12-11")]);
    // The period is saved, so it stays in the list of dates.
    assert!(card.shown.iter().any(|d| d.kind == DateKind::ExamPeriod));
    assert_eq!(card.edits, None);
}

/// The outline's day and an announcement's, which is the proposal's own; and a break to ask
/// about.
fn two_exam_days() -> (CalendarProposal, [NaiveDate; 2]) {
    let days = [plus("2026-12-08", 5), plus("2026-12-08", 7)];
    let proposal = changed(|dates, conflicts| {
        let exam = ProposedDate {
            label: "Final exam".to_string(),
            evidence: vec![quote(OUTLINE, "The final exam is at the end of term.")],
            alternatives: vec![AlternativeDate {
                label: "Final exam".to_string(),
                evidence: vec![quote("Exam moved", "it moves to the week after")],
                ..alt(days[1], None)
            }],
            ..proposed(DateKind::FinalExam, 0, days[0], None)
        };
        let breaks = dates
            .iter()
            .filter(|d| d.kind == DateKind::BreakSpan)
            .map(own_of)
            .collect();
        *conflicts = vec![conflict(
            ConflictCode::Inconsistent,
            DateKind::BreakSpan,
            0,
            breaks,
        )];
        dates.push(exam);
    });
    let proposal = CalendarProposal {
        calendar: CourseCalendar {
            final_exam_on: Some(days[1]),
            ..proposal.calendar.clone()
        },
        ..proposal
    };
    (proposal, days)
}

#[test]
fn lets_the_student_choose_the_final_exam_with_nothing_chosen_beforehand() {
    let (proposal, days) = two_exam_days();
    let card = proposal_card(&proposal, None, &[]);
    let exam = question(&card, "final_exam-0");
    let options: Vec<NaiveDate> = exam.options.iter().map(|o| o.date).collect();
    assert_eq!(options, days);
    assert!(exam.required);
    assert_eq!(value_of(&card, "final_exam-0"), None);
    // No day is listed as the course's while the question is open.
    assert!(card.shown.iter().all(|d| d.kind != DateKind::FinalExam));
    assert!(card.shown.iter().any(|d| d.kind == DateKind::ExamPeriod));
    assert!(card.unanswered && card.open_exam);

    // The other answer says nothing about the exam.
    let no_break = choose(question(&card, "break_span-2026-10-26/2026-10-30"), 1);
    assert_eq!(no_break.answer, NO_BREAK);
    let card = proposal_card(&proposal, None, std::slice::from_ref(&no_break));
    let edits = card.edits.clone().expect("the choice");
    assert!(edits.breaks.is_empty());
    assert_eq!((edits.final_exam_on, edits.no_final_exam), (None, false));
    assert!(card.unanswered);

    let answers = [no_break, choose(question(&card, "final_exam-0"), 1)];
    let card = proposal_card(&proposal, None, &answers);
    assert!(!card.unanswered && !card.open_exam);
    let edits = card.edits.expect("the choices");
    assert!(edits.breaks.is_empty());
    assert_eq!(
        (edits.final_exam_on, edits.no_final_exam),
        (Some(days[1]), false)
    );
}

#[test]
fn asks_for_the_day_of_the_final_exam_in_the_form_too_until_the_student_chose() {
    let (proposal, days) = two_exam_days();
    let card = proposal_card(&proposal, None, &[]);
    assert_eq!(card.form.exam_days, days);
    assert_eq!(card.form.term.final_exam_on, None);

    let answers = [choose(question(&card, "final_exam-0"), 1)];
    let card = proposal_card(&proposal, None, &answers);
    assert!(card.form.exam_days.is_empty());
    assert_eq!(card.form.term.final_exam_on, Some(days[1]));
}

#[test]
fn keeps_the_final_exam_of_a_proposal_in_its_form() {
    let on = plus("2026-12-08", 5);
    let proposal = term_proposal();
    let proposal = CalendarProposal {
        calendar: CourseCalendar {
            final_exam_on: Some(on),
            ..proposal.calendar.clone()
        },
        ..proposal
    };
    let card = proposal_card(&proposal, None, &[]);
    assert_eq!(card.form.term.final_exam_on, Some(on));
    assert!(card.form.exam_days.is_empty());
}

#[test]
fn asks_the_student_to_settle_conflicts_then_sends_their_choices() {
    let proposal = changed(|dates, conflicts| {
        dates[0].alternatives = vec![alt(d("2026-09-10"), None)];
        *conflicts = vec![conflict(
            ConflictCode::Inconsistent,
            DateKind::ExamPeriod,
            0,
            vec![
                alt(d("2026-12-09"), Some(d("2026-12-22"))),
                alt(d("2026-12-09"), Some(d("2026-12-18"))),
            ],
        )];
    });
    let card = proposal_card(&proposal, None, &[]);
    // The conflict has no default: Accept waits for a choice.
    assert!(card.unanswered);
    assert_eq!(value_of(&card, "first_class-0"), some("2026-09-08"));
    let answers = [
        choose(question(&card, "first_class-0"), 1),
        choose(question(&card, "exam_period-0"), 1),
    ];
    let card = proposal_card(&proposal, None, &answers);
    assert!(card.chose && !card.unanswered);
    let edits = card.edits.expect("the choices");
    assert_eq!(edits.first_class, Some(d("2026-09-10")));
    assert_eq!(edits.exams_end, Some(d("2026-12-18")));
}

#[test]
fn asks_about_a_break_and_shows_a_week_that_doesnt_fit_without_asking() {
    let proposal = changed(|dates, conflicts| {
        let reading = &dates[of_kind(dates, DateKind::BreakSpan)];
        let week = AlternativeDate {
            evidence: reading.evidence.clone(),
            ..alt(d("2026-11-04"), None)
        };
        *conflicts = vec![
            conflict(
                ConflictCode::Inconsistent,
                DateKind::BreakSpan,
                0,
                vec![own_of(reading)],
            ),
            conflict(
                ConflictCode::Inconsistent,
                DateKind::WeekStart,
                0,
                vec![week],
            ),
        ];
    });
    let card = proposal_card(&proposal, None, &[]);
    // The week is a notice with its date and words; only the break is a question.
    assert_eq!(card.notices.len(), 1);
    assert_eq!(card.notices[0].key, "inconsistent-week_start-0-2026-11-04/");
    assert_eq!(card.notices[0].code, Some(ConflictCode::Inconsistent));
    assert_eq!(card.questions.len(), 1);
    let answers = [choose(&card.questions[0], 1)];
    let card = proposal_card(&proposal, None, &answers);
    assert_eq!(card.edits.expect("the choice").breaks, []);
}

#[test]
fn marks_no_break_as_what_the_student_has_now() {
    let proposal = changed(|dates, conflicts| {
        let reading = own_of(&dates[of_kind(dates, DateKind::BreakSpan)]);
        *conflicts = vec![conflict(
            ConflictCode::DiffersFromInstitutionCalendar,
            DateKind::BreakSpan,
            0,
            vec![reading],
        )];
    });
    let calendar = CourseCalendar {
        breaks: Vec::new(),
        ..proposal.calendar.clone()
    };
    let card = proposal_card(&proposal, Some(&calendar), &[]);
    let asked = &card.questions[0];
    assert_eq!(asked.answers.len(), 2);
    assert_eq!(asked.now, some(NO_BREAK));
}

#[test]
fn asks_once_about_a_break_whatever_the_reasons_and_by_itself_about_another_one() {
    let moved = |date: &AlternativeDate, by: i64| AlternativeDate {
        date: add_days(date.date, by),
        end: date.end.map(|end| add_days(end, by)),
        ..date.clone()
    };
    let proposal = changed(|dates, conflicts| {
        let at = of_kind(dates, DateKind::BreakSpan);
        let own = own_of(&dates[at]);
        let (second, another) = (moved(&own, 7), moved(&own, -28));
        dates[at].alternatives = vec![second.clone()];
        let institution = ConflictCode::DiffersFromInstitutionCalendar;
        *conflicts = vec![
            conflict(
                ConflictCode::Inconsistent,
                DateKind::BreakSpan,
                0,
                vec![own.clone()],
            ),
            conflict(
                institution,
                DateKind::BreakSpan,
                0,
                vec![
                    own,
                    AlternativeDate {
                        numbered: Some(true),
                        ..second
                    },
                ],
            ),
            conflict(institution, DateKind::BreakSpan, 0, vec![another]),
        ];
    });
    let card = proposal_card(&proposal, None, &[]);
    assert_eq!(card.questions.len(), 2);
    let first = &card.questions[0];
    assert_eq!(first.key, "break_span-2026-10-26/2026-10-30");
    assert_eq!(
        first.codes,
        [
            ConflictCode::Inconsistent,
            ConflictCode::DiffersFromInstitutionCalendar
        ]
    );
    assert!(first.materials_differ);
    // Each reading once, and "No break then".
    assert_eq!(
        first.answers,
        ["2026-10-26/2026-10-30", "2026-11-02/2026-11-06", NO_BREAK]
    );
    let second = &card.questions[1];
    assert_eq!(second.key, "break_span-2026-09-28/2026-10-02");

    let answers = [choose(first, 1)];
    assert!(proposal_card(&proposal, None, &answers).unanswered);
    let answers = [choose(first, 1), choose(second, 1)];
    let card = proposal_card(&proposal, None, &answers);
    assert!(!card.unanswered);
    // With the number that its week has in the schedule.
    let breaks = card.edits.expect("the choices").breaks;
    assert_eq!(
        breaks,
        [BreakInput {
            kind: BreakKind::ReadingWeek,
            start: d("2026-11-02"),
            end: d("2026-11-06"),
            numbered: true,
            label: Some("Reading Week".to_string()),
        }]
    );
}

#[test]
fn says_which_reading_week_is_the_school_calendars_in_the_dates_and_in_a_question() {
    let proposal = changed(|dates, conflicts| {
        let at = of_kind(dates, DateKind::BreakSpan);
        let own = dates[at].clone();
        // The same first day as a day off of the outline's: two lines all the same.
        dates[at] = ProposedDate {
            label: String::new(),
            evidence: Vec::new(),
            from_institution: true,
            ..own.clone()
        };
        dates.push(ProposedDate {
            end: None,
            break_kind: Some(BreakKind::Holiday),
            ..own.clone()
        });
        *conflicts = vec![conflict(
            ConflictCode::DiffersFromInstitutionCalendar,
            DateKind::BreakSpan,
            0,
            vec![own_of(&own), alt(d("2026-11-09"), Some(d("2026-11-13")))],
        )];
    });
    let card = proposal_card(&proposal, None, &[]);
    let school: Vec<&ProposedDate> = card.shown.iter().filter(|d| d.from_institution).collect();
    assert_eq!(school.len(), 1);
    let asked = &card.questions[0];
    assert_eq!(asked.options[0].evidence[0].title, OUTLINE);
    assert_eq!(
        asked.options[1].sources,
        [ConflictCode::DiffersFromInstitutionCalendar]
    );
    assert_eq!(asked.answers[2], NO_BREAK);
}

#[test]
fn keeps_an_answer_with_its_question_when_another_one_comes_before_it() {
    let exams = conflict(
        ConflictCode::Inconsistent,
        DateKind::ExamPeriod,
        0,
        vec![
            alt(d("2026-12-09"), Some(d("2026-12-22"))),
            alt(d("2026-12-09"), Some(d("2026-12-18"))),
        ],
    );
    let fitted = |more: bool| {
        changed(|dates, conflicts| {
            *conflicts = vec![exams.clone()];
            if more {
                let last = own_of(&dates[of_kind(dates, DateKind::LastClass)]);
                let options = vec![last, alt(d("2026-12-01"), None)];
                let asked = conflict(ConflictCode::Inconsistent, DateKind::LastClass, 0, options);
                conflicts.insert(0, asked);
            }
        })
    };
    let card = proposal_card(&fitted(false), None, &[]);
    let answers = [choose(question(&card, "exam_period-0"), 1)];
    let card = proposal_card(&fitted(true), None, &answers);
    assert_eq!(card.questions[0].key, "last_class-0");
    assert_eq!(card.values, [None, some("2026-12-18")]);
}

#[test]
fn goes_on_from_the_students_choices_in_the_form() {
    let proposal = changed(|dates, conflicts| {
        // The schedule page puts the first class a week later.
        dates[0].alternatives = vec![alt(plus("2026-09-08", 7), None)];
        *conflicts = vec![conflict(
            ConflictCode::Inconsistent,
            DateKind::ExamPeriod,
            0,
            vec![
                alt(d("2026-12-09"), Some(d("2026-12-22"))),
                alt(d("2026-12-09"), Some(d("2026-12-18"))),
            ],
        )];
    });
    let card = proposal_card(&proposal, None, &[]);
    let answers = [
        choose(question(&card, "first_class-0"), 1),
        choose(question(&card, "exam_period-0"), 1),
    ];
    let card = proposal_card(&proposal, None, &answers);
    let term = &card.form.term;
    assert_eq!(term.teaching[0].first_class, d("2026-09-15"));
    assert_eq!(term.exams_end, Some(d("2026-12-18")));
    // The rest is the proposal's.
    assert_eq!(term.teaching[0].last_class, Some(d("2026-12-08")));
    assert_eq!(term.breaks, proposal.calendar.breaks);
    assert_eq!(term.anchor, TermResolution::default().anchor);
}

// ----- one test per rule -------------------------------------------------------------------------

#[test]
fn an_options_answer_is_what_choosing_it_saves() {
    let (day, end) = (d("2026-10-26"), Some(d("2026-10-30")));
    assert_eq!(option_key(DateKind::FirstClass, day, end), "2026-10-26");
    assert_eq!(option_key(DateKind::LastClass, day, None), "2026-10-26");
    assert_eq!(option_key(DateKind::FinalExam, day, None), "2026-10-26");
    assert_eq!(option_key(DateKind::ExamPeriod, day, end), "2026-10-30");
    assert_eq!(option_key(DateKind::ExamPeriod, day, None), "2026-10-26");
    assert_eq!(
        option_key(DateKind::BreakSpan, day, end),
        "2026-10-26/2026-10-30"
    );
    assert_eq!(
        option_key(DateKind::BreakSpan, day, None),
        "2026-10-26/2026-10-26"
    );
    assert_eq!(
        option_key(DateKind::WeekStart, day, None),
        "2026-10-26/2026-10-26"
    );
}

#[test]
fn a_break_is_the_same_with_the_weekends_around_it() {
    assert_eq!(
        weekdays_of(d("2026-10-24"), d("2026-11-01")),
        (d("2026-10-26"), d("2026-10-30"))
    );
    assert_eq!(
        weekdays_of(d("2026-10-25"), d("2026-10-31")),
        (d("2026-10-26"), d("2026-10-30"))
    );
    assert_eq!(
        weekdays_of(d("2026-10-27"), d("2026-10-29")),
        (d("2026-10-27"), d("2026-10-29"))
    );
}

#[test]
fn a_date_is_asked_about_once_with_all_that_gives_it() {
    let with = |material: &str, words: &str, label: &str| AlternativeDate {
        label: label.to_string(),
        evidence: vec![quote(material, words)],
        ..alt(d("2026-09-10"), None)
    };
    let proposal = changed(|dates, conflicts| {
        dates[0].alternatives = vec![with("Schedule", "Sept 10", "")];
        *conflicts = vec![conflict(
            ConflictCode::DisagreesWithLmsDates,
            DateKind::FirstClass,
            0,
            vec![
                own_of(&dates[0]),
                AlternativeDate {
                    first_week_number: Some(2),
                    ..with("Schedule", "Sept 10", "Week 2")
                },
                with("Syllabus", "September 10", ""),
            ],
        )];
    });
    let card = proposal_card(&proposal, None, &[]);
    let options = &card.questions[0].options;
    assert_eq!(options.len(), 2);
    let tenth = &options[1];
    // Each quote once, the first label there is, and the schedule's number.
    let quotes: Vec<&str> = tenth
        .evidence
        .iter()
        .map(|e| e.material_id.as_str())
        .collect();
    assert_eq!(quotes, ["Schedule", "Syllabus"]);
    assert_eq!(tenth.label, "Week 2");
    assert_eq!(tenth.first_week_number, Some(2));
    assert_eq!(tenth.sources, [ConflictCode::DisagreesWithLmsDates]);
}

#[test]
fn another_year_and_dates_that_dont_fit_bring_no_date_of_their_own() {
    for code in [
        ConflictCode::SyllabusFromAnotherYear,
        ConflictCode::Inconsistent,
    ] {
        let proposal = changed(|dates, conflicts| {
            let options = vec![own_of(&dates[0]), alt(d("2026-09-10"), None)];
            *conflicts = vec![conflict(code, DateKind::FirstClass, 0, options)];
        });
        let card = proposal_card(&proposal, None, &[]);
        assert!(
            card.questions[0]
                .options
                .iter()
                .all(|o| o.sources.is_empty())
        );
    }
}

#[test]
fn a_conflict_without_options_and_one_about_a_week_are_shown_without_asking() {
    let proposal = changed(|_, conflicts| {
        *conflicts = vec![
            conflict(
                ConflictCode::DisagreesWithNotes,
                DateKind::FirstClass,
                0,
                vec![],
            ),
            conflict(
                ConflictCode::DisagreesWithNotes,
                DateKind::WeekStart,
                0,
                vec![alt(d("2026-09-14"), None), alt(d("2026-09-21"), None)],
            ),
            conflict(
                ConflictCode::Inconsistent,
                DateKind::ExamPeriod,
                0,
                vec![
                    alt(d("2026-12-09"), Some(d("2026-12-22"))),
                    alt(d("2026-12-11"), Some(d("2026-12-22"))),
                ],
            ),
        ];
    });
    let card = proposal_card(&proposal, None, &[]);
    assert!(card.questions.is_empty());
    let keys: Vec<&str> = card.notices.iter().map(|n| n.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "disagrees_with_notes-first_class-0-",
            "disagrees_with_notes-week_start-0-2026-09-14/|2026-09-21/",
            "inconsistent-exam_period-0-2026-12-09/2026-12-22|2026-12-11/2026-12-22",
        ]
    );
    assert!(!card.unanswered && card.edits.is_none());
}

#[test]
fn questions_of_the_two_parts_are_two() {
    let second = |segment: u32, day: &str, other: &str| {
        with_alternatives(
            proposed(DateKind::FirstClass, segment, d(day), None),
            vec![alt(d(other), None)],
        )
    };
    let proposal = proposal_of(
        no_calendar(),
        vec![
            second(0, "2026-09-08", "2026-09-10"),
            second(1, "2027-01-11", "2027-01-12"),
        ],
        Vec::new(),
    );
    let card = proposal_card(&proposal, None, &[]);
    let keys: Vec<&str> = card.questions.iter().map(|q| q.key.as_str()).collect();
    assert_eq!(keys, ["first_class-0", "first_class-1"]);
}

#[test]
fn an_answer_it_no_longer_offers_counts_for_nothing() {
    let proposal = changed(|dates, _| {
        dates[0].alternatives = vec![alt(d("2026-09-10"), None)];
    });
    let card = proposal_card(&proposal, None, &[]);
    let gone = ProposalAnswer {
        answer: "2026-09-11".to_string(),
        ..choose(&card.questions[0], 1)
    };
    let card = proposal_card(&proposal, None, &[gone]);
    // Its default again.
    assert_eq!(card.values, [some("2026-09-08")]);
    assert!(!card.chose && card.edits.is_none());
}

#[test]
fn the_last_answer_to_a_question_counts() {
    let proposal = changed(|dates, _| {
        dates[0].alternatives = vec![alt(d("2026-09-10"), None)];
    });
    let card = proposal_card(&proposal, None, &[]);
    let asked = &card.questions[0];
    let card = proposal_card(&proposal, None, &[choose(asked, 1), choose(asked, 0)]);
    assert_eq!(card.values, [some("2026-09-08")]);
    // The proposal's own date chosen where it is the default changes nothing.
    assert!(!card.chose && card.edits.is_none());
}

/// A full-year proposal whose second part goes on from the first.
fn year_proposal(restart: bool) -> CalendarProposal {
    let calendar = CourseCalendar {
        segments: vec![
            part("2026-09-08", Some("2026-12-08"), 1),
            part(
                "2027-01-11",
                Some("2027-04-09"),
                if restart { 1 } else { 14 },
            ),
        ],
        breaks: vec![
            off("2026-10-26", "2026-10-30", "Reading Week"),
            off("2027-02-15", "2027-02-19", "Reading Week"),
        ],
        exam_period: span("2027-04-12", "2027-04-30"),
        final_exam_on: None,
        weeks: no_weeks(),
    };
    let first = |kind, segment, day: &str, other: &str| {
        with_alternatives(
            proposed(kind, segment, d(day), None),
            vec![alt(d(other), None)],
        )
    };
    let breaks = |start: &str, end: &str, other: (&str, &str)| {
        with_alternatives(
            proposed(DateKind::BreakSpan, 0, d(start), Some(d(end))),
            vec![alt(d(other.0), Some(d(other.1)))],
        )
    };
    let dates = vec![
        first(DateKind::FirstClass, 0, "2026-09-08", "2026-09-10"),
        first(DateKind::LastClass, 0, "2026-12-08", "2026-12-04"),
        first(DateKind::FirstClass, 1, "2027-01-11", "2027-01-12"),
        first(DateKind::LastClass, 1, "2027-04-09", "2027-04-06"),
        breaks("2026-10-26", "2026-10-30", ("2026-11-09", "2026-11-13")),
        breaks("2027-02-15", "2027-02-19", ("2027-02-22", "2027-02-26")),
    ];
    proposal_of(calendar, dates, Vec::new())
}

/// The second part as the card sends it after the `option`th answer to question `key`.
fn second_after(proposal: &CalendarProposal, key: &str, option: usize) -> (SegmentInput, bool) {
    let card = proposal_card(proposal, None, &[]);
    let answers = [choose(question(&card, key), option)];
    let card = proposal_card(proposal, None, &answers);
    let edits = card.edits.expect("a choice");
    (
        edits.second_segment.expect("two parts"),
        card.form.recount_second,
    )
}

#[test]
fn a_choice_in_the_first_part_counts_a_second_part_that_goes_on_again() {
    let proposal = year_proposal(false);
    for key in [
        "first_class-0",
        "last_class-0",
        "break_span-2026-10-26/2026-10-30",
    ] {
        let (second, recount) = second_after(&proposal, key, 1);
        assert_eq!(second.first_week_number, None, "{key}");
        assert!(recount, "{key}");
        // Its dates stay.
        assert_eq!(second.first_class, d("2027-01-11"));
    }
    // A choice in the second part, or of a break in it, keeps its number.
    for key in [
        "first_class-1",
        "last_class-1",
        "break_span-2027-02-15/2027-02-19",
    ] {
        let (second, recount) = second_after(&proposal, key, 1);
        assert_eq!(second.first_week_number, Some(14), "{key}");
        assert!(!recount, "{key}");
    }
    let (second, _) = second_after(&proposal, "first_class-1", 1);
    assert_eq!(second.first_class, d("2027-01-12"));
    let (second, _) = second_after(&proposal, "last_class-1", 1);
    assert_eq!(second.last_class, Some(d("2027-04-06")));
}

#[test]
fn a_second_part_that_starts_again_keeps_its_number() {
    let proposal = year_proposal(true);
    for key in [
        "first_class-0",
        "last_class-0",
        "break_span-2026-10-26/2026-10-30",
    ] {
        let (second, recount) = second_after(&proposal, key, 1);
        assert_eq!(second.first_week_number, Some(1), "{key}");
        assert!(second.restart_numbering && !recount, "{key}");
    }
}

#[test]
fn a_first_class_comes_with_the_number_its_schedule_gives_it() {
    let proposal = changed(|dates, _| {
        dates[0].alternatives = vec![AlternativeDate {
            first_week_number: Some(0),
            ..alt(d("2026-09-01"), None)
        }];
    });
    let card = proposal_card(&proposal, None, &[]);
    let card = proposal_card(&proposal, None, &[choose(&card.questions[0], 1)]);
    let edits = card.edits.expect("the choice");
    assert_eq!(edits.first_week_number, Some(0));
    assert_eq!(card.form.term.teaching[0].first_week_number, 0);
    // Without one, the proposal's stays.
    let proposal = changed(|dates, _| {
        dates[0].alternatives = vec![alt(d("2026-09-01"), None)];
    });
    let card = proposal_card(&proposal, None, &[]);
    let card = proposal_card(&proposal, None, &[choose(&card.questions[0], 1)]);
    assert_eq!(card.edits.expect("the choice").first_week_number, Some(1));
}

#[test]
fn a_break_the_calendar_doesnt_have_is_added_as_the_option_says() {
    let proposal = changed(|_, conflicts| {
        let school = AlternativeDate {
            numbered: Some(true),
            label: "Fall Break".to_string(),
            ..alt(d("2026-11-09"), Some(d("2026-11-13")))
        };
        *conflicts = vec![conflict(
            ConflictCode::DiffersFromInstitutionCalendar,
            DateKind::BreakSpan,
            0,
            vec![school],
        )];
    });
    let card = proposal_card(&proposal, None, &[]);
    let card = proposal_card(&proposal, None, &[choose(&card.questions[0], 0)]);
    let breaks = card.edits.expect("the choice").breaks;
    let added = BreakInput {
        kind: BreakKind::ReadingWeek,
        start: d("2026-11-09"),
        end: d("2026-11-13"),
        numbered: true,
        label: Some("Fall Break".to_string()),
    };
    // In order of their days, after the one the calendar has.
    assert_eq!(breaks.len(), 2);
    assert_eq!(breaks[0].start, d("2026-10-26"));
    assert_eq!(breaks[1], added);
}

#[test]
fn a_moved_break_keeps_its_kind_and_name_unless_the_option_has_its_own() {
    let holiday = |label: &str| {
        let mut proposal = term_proposal();
        proposal.calendar.breaks[0].kind = BreakKind::Holiday;
        proposal.calendar.breaks[0].label = label.to_string();
        let at = of_kind(&proposal.dates, DateKind::BreakSpan);
        proposal.dates[at].alternatives = vec![alt(d("2026-11-02"), Some(d("2026-11-06")))];
        proposal
    };
    for (label, kept) in [("Thanksgiving", Some("Thanksgiving")), ("", None)] {
        let proposal = holiday(label);
        let card = proposal_card(&proposal, None, &[]);
        let card = proposal_card(&proposal, None, &[choose(&card.questions[0], 1)]);
        let breaks = card.edits.expect("the choice").breaks;
        assert_eq!(breaks.len(), 1);
        assert_eq!(breaks[0].kind, BreakKind::Holiday);
        assert_eq!(breaks[0].label.as_deref(), kept);
        assert!(!breaks[0].numbered);
    }
}

#[test]
fn sends_the_proposals_dates_with_labels_only_where_it_has_them() {
    let mut proposal = term_proposal();
    proposal
        .calendar
        .breaks
        .push(off("2026-11-09", "2026-11-10", ""));
    proposal.dates[0].alternatives = vec![alt(d("2026-09-10"), None)];
    let card = proposal_card(&proposal, None, &[]);
    let card = proposal_card(&proposal, None, &[choose(&card.questions[0], 1)]);
    let edits = card.edits.expect("the choice");
    let labels: Vec<Option<&str>> = edits.breaks.iter().map(|b| b.label.as_deref()).collect();
    assert_eq!(labels, [Some("Reading Week"), None]);
    assert_eq!(edits.last_class, Some(d("2026-12-08")));
    assert_eq!(edits.exams_end, Some(d("2026-12-22")));
    // No day for the final exam: it says there is none.
    assert_eq!((edits.final_exam_on, edits.no_final_exam), (None, true));
    assert_eq!(edits.second_segment, None);
}

// ----- the student's choices (`calendarInput.test.ts`), where a rule had no case of its own ----

/// `proposal` with each of `breaks` asked about by the school's calendar too: "no break then" is
/// an answer to it.
fn asked_by_the_school(
    mut proposal: CalendarProposal,
    breaks: &[(&str, &str)],
) -> CalendarProposal {
    proposal.conflicts = breaks
        .iter()
        .map(|(start, end)| {
            let days = vec![alt(d(start), Some(d(end)))];
            conflict(
                ConflictCode::DiffersFromInstitutionCalendar,
                DateKind::BreakSpan,
                0,
                days,
            )
        })
        .collect();
    proposal
}

/// What Accept sends after `answer` to the question `key`.
fn sent_after(proposal: &CalendarProposal, key: &str, answer: &str) -> CourseDatesInput {
    let card = proposal_card(proposal, None, &[]);
    let asked = question(&card, key);
    let at = asked.answers.iter().position(|a| a == answer);
    let option = at.unwrap_or_else(|| panic!("{key} doesn't take {answer}"));
    proposal_card(proposal, None, &[choose(asked, option)])
        .edits
        .expect("a choice")
}

#[test]
fn a_second_part_that_starts_again_at_week_0_keeps_its_number() {
    let mut proposal = year_proposal(true);
    proposal.calendar.segments[1].first_week_number = 0;
    for key in [
        "first_class-0",
        "last_class-0",
        "break_span-2026-10-26/2026-10-30",
    ] {
        let (second, recount) = second_after(&proposal, key, 1);
        assert_eq!(second.first_week_number, Some(0), "{key}");
        assert!(second.restart_numbering && !recount, "{key}");
    }
}

#[test]
fn the_proposals_own_day_or_break_chosen_doesnt_count_the_second_part_again() {
    // Canvas disagrees about each: none has a default, and choosing the proposal's own is a choice.
    let mut proposal = year_proposal(false);
    let other = |kind, day: &str, end: Option<&str>| {
        let days = vec![alt(d(day), end.map(d))];
        conflict(ConflictCode::DisagreesWithLmsDates, kind, 0, days)
    };
    proposal.dates[4].alternatives.clear();
    proposal.conflicts = vec![
        other(DateKind::FirstClass, "2026-09-10", None),
        other(DateKind::LastClass, "2026-12-04", None),
        other(DateKind::BreakSpan, "2026-10-26", Some("2026-10-30")),
    ];
    for (key, own) in [
        ("first_class-0", "2026-09-08"),
        ("last_class-0", "2026-12-08"),
        ("break_span-2026-10-26/2026-10-30", "2026-10-26/2026-10-30"),
    ] {
        let sent = sent_after(&proposal, key, own);
        assert_eq!(sent, calendar_input(&proposal.calendar), "{key}");
        let second = sent.second_segment.expect("two parts");
        assert_eq!(second.first_week_number, Some(14), "{key}");
    }
}

#[test]
fn the_second_parts_first_class_comes_with_its_number_too() {
    let mut proposal = year_proposal(false);
    let first = proposal
        .dates
        .iter()
        .position(|date| date.kind == DateKind::FirstClass && date.segment == 1);
    proposal.dates[first.expect("the second part's")].alternatives = vec![AlternativeDate {
        first_week_number: Some(15),
        ..alt(d("2027-01-12"), None)
    }];
    let (second, recount) = second_after(&proposal, "first_class-1", 1);
    assert_eq!(second.first_class, d("2027-01-12"));
    assert_eq!(second.first_week_number, Some(15));
    assert!(!recount);
}

#[test]
fn no_break_takes_it_out_and_counts_only_a_second_part_after_it_again() {
    let (fall, winter) = (("2026-10-26", "2026-10-30"), ("2027-02-15", "2027-02-19"));
    let starts = |sent: &CourseDatesInput| -> Vec<NaiveDate> {
        sent.breaks.iter().map(|b| b.start).collect()
    };
    let number = |sent: &CourseDatesInput| {
        let second = sent.second_segment.as_ref().expect("two parts");
        second.first_week_number
    };
    let year = asked_by_the_school(year_proposal(false), &[fall, winter]);
    // Before the second part starts: it is counted again.
    let sent = sent_after(&year, "break_span-2026-10-26/2026-10-30", NO_BREAK);
    assert_eq!(starts(&sent), [d(winter.0)]);
    assert_eq!(number(&sent), None);
    // In it: its first week stays where it is.
    let sent = sent_after(&year, "break_span-2027-02-15/2027-02-19", NO_BREAK);
    assert_eq!(starts(&sent), [d(fall.0)]);
    assert_eq!(number(&sent), Some(14));
    // A calendar with one part has nothing to count again.
    let term = asked_by_the_school(term_proposal(), &[fall]);
    let sent = sent_after(&term, "break_span-2026-10-26/2026-10-30", NO_BREAK);
    assert_eq!(starts(&sent), []);
    assert_eq!(sent.second_segment, None);
    // A break that the calendar doesn't have: nothing changes, the second part's number neither.
    let other = asked_by_the_school(year_proposal(false), &[("2026-11-09", "2026-11-13")]);
    let other = CalendarProposal {
        dates: Vec::new(),
        ..other
    };
    let sent = sent_after(&other, "break_span-2026-11-09/2026-11-13", NO_BREAK);
    assert_eq!(sent, calendar_input(&other.calendar));
}

#[test]
fn a_break_of_one_day_starts_and_ends_on_it() {
    let proposal = changed(|dates, _| {
        let at = of_kind(dates, DateKind::BreakSpan);
        dates[at].alternatives = vec![alt(d("2026-10-28"), None)];
    });
    let sent = sent_after(
        &proposal,
        "break_span-2026-10-26/2026-10-30",
        "2026-10-28/2026-10-28",
    );
    assert_eq!(sent.breaks.len(), 1);
    assert_eq!(
        (sent.breaks[0].start, sent.breaks[0].end),
        (d("2026-10-28"), d("2026-10-28"))
    );
}

#[test]
fn a_break_before_the_calendars_own_is_added_before_it() {
    let proposal = asked_by_the_school(term_proposal(), &[("2026-09-21", "2026-09-25")]);
    let sent = sent_after(
        &proposal,
        "break_span-2026-09-21/2026-09-25",
        "2026-09-21/2026-09-25",
    );
    let starts: Vec<NaiveDate> = sent.breaks.iter().map(|b| b.start).collect();
    assert_eq!(starts, [d("2026-09-21"), d("2026-10-26")]);
    // Nobody named it or gave its week a number.
    assert_eq!(
        (sent.breaks[0].label.as_deref(), sent.breaks[0].numbered),
        (None, false)
    );
}

#[test]
fn a_moved_break_keeps_its_number_and_takes_the_options_own_name() {
    let moved = |label: &str, numbered: Option<bool>| {
        let mut proposal = term_proposal();
        proposal.calendar.breaks[0].numbered = true;
        let at = of_kind(&proposal.dates, DateKind::BreakSpan);
        proposal.dates[at].alternatives = vec![AlternativeDate {
            label: label.to_string(),
            numbered,
            ..alt(d("2026-11-02"), Some(d("2026-11-06")))
        }];
        let sent = sent_after(
            &proposal,
            "break_span-2026-10-26/2026-10-30",
            "2026-11-02/2026-11-06",
        );
        let [moved] = sent.breaks.as_slice() else {
            panic!("one break: {:?}", sent.breaks);
        };
        (moved.label.clone(), moved.numbered)
    };
    assert_eq!(moved("", None), (some("Reading Week"), true));
    assert_eq!(
        moved("Fall Study Week", None),
        (some("Fall Study Week"), true)
    );
    // What the schedule says about the other week goes first.
    assert_eq!(moved("", Some(false)), (some("Reading Week"), false));
}

#[test]
fn a_third_reason_joins_two_questions_about_breaks_into_one() {
    let (late, early) = (("2026-11-02", "2026-11-06"), ("2026-09-21", "2026-09-25"));
    let days = |days: (&str, &str)| alt(d(days.0), Some(d(days.1)));
    let two = changed(|dates, conflicts| {
        let at = of_kind(dates, DateKind::BreakSpan);
        dates[at].alternatives = vec![days(late)];
        *conflicts = vec![
            conflict(
                ConflictCode::DiffersFromInstitutionCalendar,
                DateKind::BreakSpan,
                0,
                vec![days(early)],
            ),
            conflict(
                ConflictCode::DisagreesWithLmsDates,
                DateKind::LastClass,
                0,
                vec![alt(d("2026-12-04"), None)],
            ),
        ];
    });
    let keys = |card: &ProposalCard| -> Vec<String> {
        card.questions.iter().map(|q| q.key.clone()).collect()
    };
    let before = proposal_card(&two, None, &[]);
    assert_eq!(
        keys(&before),
        [
            "break_span-2026-10-26/2026-10-30",
            "break_span-2026-09-21/2026-09-25",
            "last_class-0"
        ]
    );
    // One that names a day of each: both are about the same break. It stands where the first was.
    let mut three = two.clone();
    three.conflicts.push(conflict(
        ConflictCode::DisagreesWithNotes,
        DateKind::BreakSpan,
        0,
        vec![days(late), days(early)],
    ));
    let card = proposal_card(&three, None, &[]);
    assert_eq!(
        keys(&card),
        ["break_span-2026-10-26/2026-10-30", "last_class-0"]
    );
    let asked = &card.questions[0];
    assert_eq!(
        asked.answers,
        [
            "2026-10-26/2026-10-30",
            "2026-11-02/2026-11-06",
            "2026-09-21/2026-09-25",
            NO_BREAK
        ]
    );
    assert!(asked.materials_differ && asked.required);
    assert_eq!(
        asked.codes,
        [
            ConflictCode::DiffersFromInstitutionCalendar,
            ConflictCode::DisagreesWithNotes
        ]
    );
    // The student's one answer moves the one break.
    let sent = sent_after(&three, &asked.key, &asked.answers[2]);
    let spans: Vec<(NaiveDate, NaiveDate)> = sent.breaks.iter().map(|b| (b.start, b.end)).collect();
    assert_eq!(spans, [(d(early.0), d(early.1))]);
}
