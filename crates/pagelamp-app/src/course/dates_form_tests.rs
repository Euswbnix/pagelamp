//! The desktop form's cases (`CourseDatesForm.test.tsx`), in its order, as the rules see them:
//! the term the form opens on, what the student changes, and what Save sends or asks for. What
//! only a screen can show (focus, a toast, a pending button) and what the facade does with the
//! dates (apply, Undo) are tested where they live; each case keeps the part that is the form's.
//! Then one test per rule. No clock: every date is fixed.

use chrono::NaiveDate;
use pagelamp_core::model::{
    BreakKind, CalendarBreak, CalendarStatus, Confidence, CoursePhase, CourseTimeline, DateSpan,
    EvidenceItem, TeachingSegment, TermAnchorSource, TermResolution,
};

use super::*;
use crate::course::dates::{BreakInput, CourseDatesInput, SegmentInput};
use crate::course::session::SessionCourse;

fn d(day: &str) -> NaiveDate {
    NaiveDate::parse_from_str(day, "%Y-%m-%d").expect(day)
}

fn timeline(term: TermResolution, codes: &[&str]) -> CourseTimeline {
    let evidence_items = codes.iter().map(|code| EvidenceItem {
        code: code.to_string(),
        params: Vec::new(),
    });
    CourseTimeline {
        as_of: d("2026-10-01"),
        current_week: None,
        confidence: Confidence::Low,
        evidence: Vec::new(),
        current_module_ids: Vec::new(),
        outside_term: false,
        phase: CoursePhase::Unknown,
        phase_confidence: Confidence::Low,
        starts_on: None,
        default_week: None,
        break_after_week: None,
        last_teaching_week: None,
        current_break_kind: None,
        notes_week: None,
        term,
        calendar: CalendarStatus::NoCalendar,
        evidence_items: evidence_items.collect(),
    }
}

/// The calendar `set_course_dates` saves for `dates`, as the resolver then reports it (the
/// second part's first week number given, as in these cases).
fn saved(dates: &CourseDatesInput) -> TermResolution {
    let first_class = dates.first_class.expect("a first day");
    let mut teaching = vec![TeachingSegment {
        first_class,
        last_class: dates.last_class,
        first_week_number: dates.first_week_number.unwrap_or(1),
    }];
    if let Some(second) = &dates.second_segment {
        teaching.push(TeachingSegment {
            first_class: second.first_class,
            last_class: second.last_class,
            first_week_number: second.first_week_number.expect("given in these cases"),
        });
    }
    let breaks = dates.breaks.iter().map(|b| CalendarBreak {
        kind: b.kind,
        span: DateSpan {
            start: b.start,
            end: b.end,
        },
        numbered: b.numbered,
        label: b.label.clone().unwrap_or_default(),
    });
    let end = dates
        .exams_end
        .or(teaching.last().and_then(|part| part.last_class));
    TermResolution {
        week_one_monday: Some(pagelamp_core::dates::week_one_monday(first_class)),
        teaching,
        breaks: breaks.collect(),
        exams_end: dates.exams_end,
        final_exam_on: dates.final_exam_on,
        anchor: TermAnchorSource::StudentConfirmed,
        anchor_confidence: Confidence::High,
        student_start: Some(first_class),
        student_end: end,
        own_calendar: true,
        ..TermResolution::default()
    }
}

fn reading_week(start: &str, end: &str, label: &str) -> BreakInput {
    BreakInput {
        kind: BreakKind::ReadingWeek,
        start: d(start),
        end: d(end),
        numbered: false,
        label: Some(label.to_string()),
    }
}

/// A calendar with everything that goes along: "Week 0", a break and the end of exams.
fn calendar() -> CourseDatesInput {
    CourseDatesInput {
        first_class: Some(d("2026-09-08")),
        first_week_number: Some(0),
        last_class: Some(d("2026-12-04")),
        exams_end: Some(d("2026-12-22")),
        final_exam_on: None,
        no_final_exam: false,
        breaks: vec![reading_week("2026-10-26", "2026-10-30", "Reading Week")],
        second_segment: None,
    }
}

/// What the school's calendar gives a fall course: both days, a reading week and the exams.
fn school() -> TermResolution {
    TermResolution {
        anchor: TermAnchorSource::InstitutionCalendar,
        anchor_confidence: Confidence::High,
        week_one_monday: Some(d("2026-09-07")),
        teaching: vec![TeachingSegment {
            first_class: d("2026-09-08"),
            last_class: Some(d("2026-12-08")),
            first_week_number: 1,
        }],
        breaks: vec![CalendarBreak {
            kind: BreakKind::ReadingWeek,
            span: DateSpan {
                start: d("2026-10-26"),
                end: d("2026-10-30"),
            },
            numbered: false,
            label: "Reading week".into(),
        }],
        exams_end: Some(d("2026-12-22")),
        ..TermResolution::default()
    }
}

/// No dates at all: the Canvas window was set aside.
fn unlabelled() -> TermResolution {
    TermResolution::default()
}

/// The week counted from the professor's posts: a Monday, no last day.
fn fitted() -> TermResolution {
    TermResolution {
        anchor: TermAnchorSource::PublishedWeekLabels,
        anchor_confidence: Confidence::Medium,
        week_one_monday: Some(d("2026-09-07")),
        teaching: vec![TeachingSegment {
            first_class: d("2026-09-07"),
            last_class: None,
            first_week_number: 1,
        }],
        ..TermResolution::default()
    }
}

/// The form over `term`: its fields, as it opened.
struct Form {
    timeline: CourseTimeline,
    proposal: Option<DatesFormProposal>,
    initial: DatesFormFields,
    fields: DatesFormFields,
    others: DatesFormOthers,
}

impl Form {
    fn open(term: TermResolution) -> Self {
        Form::over(timeline(term, &[]))
    }

    fn over(timeline: CourseTimeline) -> Self {
        let initial = dates_form_fields(&timeline.term, None);
        Form {
            timeline,
            proposal: None,
            fields: initial.clone(),
            initial,
            others: DatesFormOthers::default(),
        }
    }

    fn editing(term: TermResolution, proposal: DatesFormProposal) -> Self {
        let initial = dates_form_fields(&term, Some(&proposal));
        Form {
            timeline: timeline(term, &[]),
            proposal: Some(proposal),
            fields: initial.clone(),
            initial,
            others: DatesFormOthers::default(),
        }
    }

    fn ticking(mut self, ticked: u32) -> Self {
        self.others.ticked = ticked;
        self
    }

    fn status(&self) -> DatesFormStatus {
        let proposal = self.proposal.as_ref();
        dates_form_status(
            &self.timeline,
            proposal,
            &self.fields,
            &self.initial,
            &self.others,
        )
    }

    fn submit(&self) -> DatesFormPlan {
        let proposal = self.proposal.as_ref();
        dates_form_submit(
            &self.timeline,
            proposal,
            &self.fields,
            &self.initial,
            &self.others,
        )
    }

    /// What Save sends; panics when it asks for something first.
    fn sent(&self) -> CourseDatesInput {
        let plan = self.submit();
        assert_eq!(plan.problem, None, "{plan:?}");
        plan.dates.expect("dates are saved")
    }

    fn asks(&self) -> Option<DatesFormProblem> {
        let plan = self.submit();
        if plan.problem.is_some() {
            assert_eq!(
                (plan.dates.clone(), plan.confirm, plan.apply),
                (None, false, false)
            );
        }
        plan.problem
    }

    fn add_break(&mut self, start: Option<&str>, end: Option<&str>) {
        let mut row = DatesFormBreak::new_row();
        row.start = start.map(d);
        row.end = end.map(d);
        self.fields.breaks.push(row);
    }

    /// The dates in force are what was saved: the form starts again from them.
    fn saved_as(&self, dates: &CourseDatesInput) -> Self {
        let mut again = Form::open(saved(dates));
        again.others = self.others.clone();
        again
    }
}

fn plan_dates(dates: CourseDatesInput) -> DatesFormPlan {
    DatesFormPlan {
        problem: None,
        half_break: None,
        dates: Some(dates),
        confirm: false,
        apply: false,
    }
}

// ----- course dates form v2 ---------------------------------------------------------------------

#[test]
fn saves_classes_the_end_of_exams_and_a_break() {
    let mut form = Form::open(unlabelled()).ticking(1);
    // Nothing to prefill: the Canvas window was set aside.
    assert_eq!(form.fields.first_class, None);
    assert!(form.fields.breaks.is_empty());
    form.fields.first_class = Some(d("2026-09-08"));
    form.fields.last_class = Some(d("2026-12-08"));
    form.fields.exams_end = Some(d("2026-12-22"));
    form.add_break(Some("2026-10-12"), Some("2026-10-16"));
    form.fields.breaks[0].label = "Reading Week".into();
    let expected = CourseDatesInput {
        first_class: Some(d("2026-09-08")),
        first_week_number: Some(1),
        last_class: Some(d("2026-12-08")),
        exams_end: Some(d("2026-12-22")),
        final_exam_on: None,
        no_final_exam: false,
        breaks: vec![reading_week("2026-10-12", "2026-10-16", "Reading Week")],
        second_segment: None,
    };
    // Saved, and used in the course ticked.
    assert_eq!(
        form.submit(),
        DatesFormPlan {
            apply: true,
            ..plan_dates(expected)
        }
    );
}

#[test]
fn refuses_two_breaks_in_one_week_and_says_which_rule_that_is() {
    let mut form = Form::open(unlabelled());
    form.fields.first_class = Some(d("2026-09-08"));
    form.fields.last_class = Some(d("2026-12-08"));
    form.add_break(Some("2026-10-14"), Some("2026-10-16"));
    form.add_break(Some("2026-10-12"), Some("2026-10-16"));
    assert_eq!(form.asks(), Some(DatesFormProblem::BreaksOverlap));
    // A holiday in the reading week is one of its own.
    form.fields.breaks[0].start = Some(d("2026-10-16"));
    assert_eq!(form.sent().breaks.len(), 2);
}

#[test]
fn refuses_dates_out_of_order_before_saving() {
    let mut form = Form::open(unlabelled());
    form.fields.first_class = Some(d("2026-12-08"));
    form.fields.last_class = Some(d("2026-09-08"));
    assert_eq!(form.asks(), Some(DatesFormProblem::Invalid));
}

#[test]
fn removes_a_break() {
    // A new row is a reading week with its days to set; removed, nothing of it is sent.
    let mut form = Form::open(unlabelled());
    form.fields.first_class = Some(d("2026-09-08"));
    form.add_break(None, None);
    assert_eq!(form.fields.breaks[0].kind, BreakKind::ReadingWeek);
    assert!(!form.fields.breaks[0].numbered);
    form.fields.breaks.remove(0);
    assert!(form.sent().breaks.is_empty());
}

/// A full-year course with a calendar of the student's: 12 weeks, then week 13 on.
fn full_year() -> CourseDatesInput {
    CourseDatesInput {
        first_week_number: Some(1),
        exams_end: None,
        second_segment: Some(SegmentInput {
            first_class: d("2027-01-11"),
            last_class: Some(d("2027-04-09")),
            restart_numbering: false,
            first_week_number: Some(13),
        }),
        ..calendar()
    }
}

#[test]
fn prefills_a_full_year_courses_second_part_and_saves_how_its_weeks_are_numbered() {
    let mut form = Form::open(saved(&full_year()));
    assert!(form.fields.has_second_part);
    assert_eq!(form.fields.second_first_class, Some(d("2027-01-11")));
    // The numbering continues (week 13 after 12 weeks).
    assert!(!form.fields.restart_numbering);
    assert_eq!(form.fields.breaks.len(), 1);
    form.fields.restart_numbering = true;
    let second = form.sent().second_segment.expect("a second part");
    assert!(second.restart_numbering);
    assert_eq!(second.first_week_number, None, "the choice decides");
}

#[test]
fn clears_the_students_calendar() {
    // "Clear my dates" (`set_course_dates` with nothing) is offered for the student's own.
    assert!(Form::open(saved(&full_year())).status().own_dates);
    assert!(!Form::open(fitted()).status().own_dates);
}

// ----- the student's own dates are in the fields ------------------------------------------------

#[test]
fn shows_a_last_day_saved_alone_before_the_schools_and_keeps_it_on_save() {
    let term = TermResolution {
        student_end: Some(d("2026-12-04")),
        ..school()
    };
    let mut form = Form::open(term).ticking(1);
    assert_eq!(form.fields.first_class, Some(d("2026-09-08")));
    assert_eq!(form.fields.last_class, Some(d("2026-12-04")));
    assert_eq!(form.fields.exams_end, Some(d("2026-12-22")));
    assert_eq!(form.fields.breaks.len(), 1);
    // The first day, the break and the exams are PageLamp's.
    assert!(form.status().filled_in);
    form.fields.breaks.clear();
    let plan = form.submit();
    assert!(plan.apply);
    assert_eq!(plan.dates.expect("saved").last_class, Some(d("2026-12-04")));
}

#[test]
fn shows_a_last_day_saved_alone_where_pagelamp_has_no_dates() {
    let term = TermResolution {
        student_end: Some(d("2026-12-04")),
        ..unlabelled()
    };
    let mut form = Form::open(term).ticking(1);
    assert_eq!(form.fields.first_class, None);
    assert_eq!(form.fields.last_class, Some(d("2026-12-04")));
    assert!(!form.status().filled_in);
    form.fields.first_class = Some(d("2026-09-08"));
    let sent = form.sent();
    assert_eq!(
        (sent.first_class, sent.last_class),
        (Some(d("2026-09-08")), Some(d("2026-12-04")))
    );
}

#[test]
fn shows_a_01_last_day_pagelamp_set_aside_so_an_unchanged_save_confirms_what_is_shown() {
    let term = TermResolution {
        student_start: Some(d("2026-09-08")),
        student_end: Some(d("2026-09-20")),
        student_dates_confirmed: false,
        ..school()
    };
    let form = Form::open(term).ticking(1);
    assert_eq!(form.fields.first_class, Some(d("2026-09-08")));
    assert_eq!(form.fields.last_class, Some(d("2026-09-20")));
    // The school's other dates don't fit that end: they aren't offered as if they did.
    assert_eq!(form.fields.exams_end, None);
    assert!(form.fields.breaks.is_empty());
    let expected = DatesFormPlan {
        confirm: true,
        apply: true,
        ..DatesFormPlan::nothing()
    };
    assert_eq!(form.submit(), expected);
}

#[test]
fn confirms_no_01_dates_out_of_order_which_01_didnt_check() {
    let term = TermResolution {
        student_start: Some(d("2026-12-04")),
        student_end: Some(d("2026-09-08")),
        student_dates_confirmed: false,
        ..fitted()
    };
    let form = Form::open(term).ticking(1);
    assert_eq!(form.asks(), Some(DatesFormProblem::Invalid));
}

#[test]
fn puts_a_last_day_of_a_full_year_course_in_the_part_it_ends() {
    let year = TermResolution {
        teaching: vec![
            TeachingSegment {
                first_class: d("2026-09-08"),
                last_class: Some(d("2026-12-04")),
                first_week_number: 1,
            },
            TeachingSegment {
                first_class: d("2027-01-11"),
                last_class: Some(d("2027-04-09")),
                first_week_number: 14,
            },
        ],
        breaks: Vec::new(),
        exams_end: None,
        ..school()
    };
    for (end, parts) in [
        ("2027-04-02", vec!["2026-12-04", "2027-04-02"]),
        ("2026-12-01", vec!["2026-12-01"]),
        // Ending on the second part's first day: no second part (it starts after the end).
        ("2027-01-11", vec!["2027-01-11"]),
    ] {
        let term = TermResolution {
            student_end: Some(d(end)),
            ..year.clone()
        };
        let fields = Form::open(term).fields;
        let mut shown = vec![fields.last_class];
        if fields.has_second_part {
            shown.push(fields.second_last_class);
        }
        let parts: Vec<_> = parts.into_iter().map(|day| Some(d(day))).collect();
        assert_eq!(shown, parts, "{end}");
    }
}

#[test]
fn says_which_dates_go_along_two_of_them_or_a_whole_calendar_once_one_is_saved() {
    let term = TermResolution {
        student_start: Some(d("2026-09-08")),
        ..school()
    };
    let mut form = Form::open(term).ticking(1);
    // The fields show the school's break and exams: these aren't what Save gives now.
    assert_eq!(form.fields.exams_end, Some(d("2026-12-22")));
    assert!(!form.status().gives_calendar);
    form.fields.exams_end = None;
    assert!(form.status().gives_calendar);
    // Saved: a calendar now, which goes along whole without a change too.
    let again = form.saved_as(&form.sent());
    assert!(again.status().gives_calendar);
    assert!(again.status().can_save);
}

// ----- a calendar PageLamp isn't sure about -----------------------------------------------------

fn in_doubt() -> TermResolution {
    TermResolution {
        anchor_confidence: Confidence::Medium,
        ..saved(&calendar())
    }
}

#[test]
fn lets_its_dates_be_saved_as_they_are_the_students_word_here_and_where_they_go() {
    let form = Form::open(in_doubt()).ticking(1);
    let status = form.status();
    assert_eq!(status.doubt, Some(DatesFormDoubt::InDoubt));
    assert!(!status.changed);
    let plan = form.submit();
    assert!(plan.apply);
    // As they are: the calendar's own dates.
    assert_eq!(plan.dates, Some(calendar()));
    // Saved, nothing is left to say.
    let again = form.saved_as(&calendar()).ticking(0);
    assert_eq!(again.status().doubt, None);
}

#[test]
fn lets_the_copy_be_saved_as_it_is_which_settles_it() {
    let copy = TermResolution {
        copied_calendar: true,
        ..in_doubt()
    };
    // Every course unticked.
    let form = Form::open(copy);
    assert_eq!(form.status().doubt, Some(DatesFormDoubt::CopyInDoubt));
    assert!(form.status().can_save);
    assert_eq!(form.submit(), plan_dates(calendar()));
    // Saved: settled, and nothing left to save.
    assert!(!form.saved_as(&calendar()).status().can_save);
}

#[test]
fn lets_a_calendar_without_a_break_be_saved_as_it_is_where_the_school_has_one() {
    let dates = CourseDatesInput {
        breaks: Vec::new(),
        ..calendar()
    };
    let form = Form::over(timeline(saved(&dates), &["breaks_unknown"]));
    assert_eq!(form.status().doubt, Some(DatesFormDoubt::BreaksUnknown));
    assert!(form.status().can_save);
    assert_eq!(form.sent().breaks, Vec::new());
    assert!(!form.saved_as(&dates).status().can_save);
}

#[test]
fn asks_nothing_about_a_copy_of_a_calendar_nobody_doubts() {
    let copy = TermResolution {
        copied_calendar: true,
        ..saved(&calendar())
    };
    assert_eq!(Form::open(copy).ticking(1).status().doubt, None);
}

// ----- also use these dates in ------------------------------------------------------------------

fn session_course(id: &str, own_dates: bool, own_calendar: bool) -> SessionCourse {
    SessionCourse {
        course_id: id.into(),
        name: id.into(),
        code: Some(id.into()),
        hidden: false,
        own_dates,
        student_start: own_dates.then(|| d("2026-09-08")),
        student_end: None,
        own_calendar,
        week_one_monday: Some(d("2026-09-07")),
        anchor: TermAnchorSource::PublishedWeekLabels,
    }
}

#[test]
fn offers_the_other_courses_and_says_that_breaks_week_numbers_and_exams_go_along() {
    assert!(Form::open(fitted()).status().gives_calendar);
    let without = session_course("DEM240H5", false, false);
    let with_own = session_course("DEM205H5", true, false);
    assert!(dates_form_ticked_at_first(&without));
    // Has its own dates: they would be replaced.
    assert!(!dates_form_ticked_at_first(&with_own));
    assert!(dates_form_can_tick(&with_own));
}

#[test]
fn gives_the_calendar_saved_here_to_the_courses_ticked_whole_and_says_so_once() {
    let mut form = Form::open(unlabelled()).ticking(1);
    form.fields.first_class = Some(d("2026-09-08"));
    form.fields.last_class = Some(d("2026-12-04"));
    form.fields.exams_end = Some(d("2026-12-22"));
    form.add_break(Some("2026-10-26"), Some("2026-10-30"));
    let plan = form.submit();
    assert!(plan.apply);
    let sent = plan.dates.expect("saved here first");
    assert_eq!(sent.exams_end, Some(d("2026-12-22")));
    // The one that got them is unticked now, and nothing is left to give: Save waits.
    let again = form.saved_as(&sent).ticking(0);
    assert!(!again.status().can_save);
    assert_eq!(again.submit(), DatesFormPlan::nothing());
}

#[test]
fn gives_on_what_the_student_has_here_without_a_change_and_saves_nothing_here() {
    let plain = TermResolution {
        student_start: Some(d("2026-09-08")),
        ..fitted()
    };
    for (term, whole) in [(saved(&calendar()), true), (plain, false)] {
        let form = Form::open(term).ticking(1);
        let status = form.status();
        assert!(status.can_save && status.applies && !status.saves_dates);
        assert_eq!(status.gives_calendar, whole);
        let expected = DatesFormPlan {
            apply: true,
            ..DatesFormPlan::nothing()
        };
        assert_eq!(form.submit(), expected);
    }
}

#[test]
fn confirms_dates_kept_from_version_01_here_before_giving_them_on() {
    let legacy = TermResolution {
        student_start: Some(d("2026-09-14")),
        student_dates_confirmed: false,
        ..school()
    };
    let form = Form::open(legacy).ticking(2);
    // As they are: the student's date, not what the form was filled in with around it.
    let expected = DatesFormPlan {
        confirm: true,
        apply: true,
        ..DatesFormPlan::nothing()
    };
    assert_eq!(form.submit(), expected);
}

#[test]
fn gives_on_a_last_day_of_classes_kept_alone_from_version_01_once_confirmed() {
    // A last day is no anchor of its own, but it is the student's: to give on, and to clear.
    let end = add_days(d("2026-09-07"), 88);
    let term = TermResolution {
        student_end: Some(end),
        student_dates_confirmed: false,
        ..fitted()
    };
    let form = Form::open(term).ticking(1);
    assert!(form.status().own_dates);
    assert_eq!(form.fields.last_class, Some(end));
    let plan = form.submit();
    assert_eq!((plan.dates, plan.confirm, plan.apply), (None, true, true));
}

#[test]
fn gives_nothing_when_this_course_has_no_dates_of_the_students_a_prefill_isnt_theirs() {
    let form = Form::open(fitted()).ticking(1);
    assert!(form.fields.first_class.is_some());
    assert!(!form.status().can_save);
    assert_eq!(form.submit(), DatesFormPlan::nothing());
}

#[test]
fn gives_nothing_from_a_calendar_that_cant_be_copied_until_its_dates_are_saved() {
    // A calendar in force with no first day of classes: the weeks come from elsewhere.
    let term = TermResolution {
        own_calendar: true,
        teaching: Vec::new(),
        ..fitted()
    };
    let mut form = Form::open(term).ticking(1);
    form.others.copy_refused = true;
    let status = form.status();
    // It is the student's all the same: to clear here, or to give a first day.
    assert!(status.own_dates);
    assert!(!status.can_save);
    // A first day given: saved here first, then given on, though the listing read before the
    // change still says the copy is refused (the desktop doesn't read it again before Save).
    form.fields.first_class = Some(d("2026-09-08"));
    assert!(form.others.copy_refused);
    let status = form.status();
    assert!(status.can_save && status.applies && status.saves_dates);
    let plan = form.submit();
    assert!(plan.apply);
    assert_eq!(
        plan.dates.expect("saved").first_class,
        Some(d("2026-09-08"))
    );
}

#[test]
fn offers_no_other_course_where_these_dates_start_later_than_the_term() {
    let late = CourseDatesInput {
        first_class: Some(d("2026-09-21")),
        first_week_number: Some(3),
        ..calendar()
    };
    // The listing says `starts_late`: nothing is ticked.
    let mut form = Form::open(saved(&late));
    form.fields.exams_end = None;
    let expected = CourseDatesInput {
        exams_end: None,
        ..late
    };
    assert_eq!(form.submit(), plan_dates(expected));
}

#[test]
fn replaces_a_copied_calendar_when_ticked() {
    // Copied, so not a calendar of its own: offered, unticked, and said that it is replaced.
    let copied = session_course("DEM240H5", true, false);
    assert!(!dates_form_ticked_at_first(&copied));
    assert!(dates_form_can_tick(&copied));
    // One with a calendar of its own stays out.
    assert!(!dates_form_can_tick(&session_course(
        "DEM205H5", true, true
    )));
    let here = CourseDatesInput {
        first_class: Some(d("2026-09-14")),
        first_week_number: None,
        last_class: None,
        exams_end: None,
        breaks: Vec::new(),
        ..calendar()
    };
    // Ticked: the dates saved here go there (Undo is `restore_course_dates`').
    let plan = Form::open(saved(&here)).ticking(1).submit();
    assert_eq!((plan.dates, plan.apply), (None, true));
}

#[test]
fn leaves_a_course_whose_dates_changed_since_as_it_is_on_undo() {
    // Undo is the facade's (`restore_course_dates`); the form gives the calendar to both.
    let plan = Form::open(saved(&calendar())).ticking(2).submit();
    assert_eq!((plan.dates, plan.confirm, plan.apply), (None, false, true));
}

#[test]
fn ticks_a_course_again_that_undo_emptied() {
    // Listed again with no dates of its own: ticked, and Save gives the calendar again.
    assert!(dates_form_ticked_at_first(&session_course(
        "DEM240H5", false, false
    )));
    assert!(Form::open(saved(&calendar())).ticking(1).status().can_save);
}

#[test]
fn says_where_a_calendar_of_its_own_is_changed() {
    // Nothing is saved here, only given: the report's skips say the rest.
    let term = TermResolution {
        student_start: Some(d("2026-09-08")),
        ..fitted()
    };
    let plan = Form::open(term).ticking(1).submit();
    assert_eq!((plan.dates, plan.confirm, plan.apply), (None, false, true));
}

#[test]
fn says_when_the_other_courses_werent_changed() {
    let mut form = Form::open(fitted()).ticking(1);
    form.fields.last_class = Some(add_days(d("2026-09-07"), 88));
    form.fields.exams_end = Some(add_days(d("2026-09-07"), 106));
    let plan = form.submit();
    assert!(plan.dates.is_some() && plan.apply);
    // Said only while the dates here are the student's own.
    let sent = plan.dates.expect("saved");
    assert!(form.saved_as(&sent).status().own_dates);
}

#[test]
fn stops_saying_so_once_the_dates_here_are_cleared_though_the_ones_shown_stay() {
    // The school's calendar has the same day, so it stays filled in without the student's.
    let term = TermResolution {
        teaching: vec![TeachingSegment {
            first_class: d("2026-09-16"),
            last_class: None,
            first_week_number: 1,
        }],
        breaks: Vec::new(),
        exams_end: None,
        ..school()
    };
    let form = Form::open(term);
    assert_eq!(form.fields.first_class, Some(d("2026-09-16")));
    assert!(!form.status().own_dates);
}

#[test]
fn stops_saying_so_once_the_dates_here_are_cleared_or_replaced_elsewhere() {
    // The message that the dates are saved here holds while they are the student's own, and for
    // the dates it was said about: the form read again over other dates starts from those.
    let mut form = Form::open(fitted()).ticking(1);
    form.fields.first_class = Some(d("2026-09-16"));
    let sent = form.sent();
    assert!(form.saved_as(&sent).status().own_dates);
    // Cleared elsewhere: PageLamp's dates again, none of the student's.
    assert!(!Form::open(fitted()).status().own_dates);
    // Replaced elsewhere: the form starts from the new calendar.
    let replaced = form.saved_as(&calendar());
    assert_eq!(replaced.initial.first_class, Some(d("2026-09-08")));
    assert_ne!(replaced.initial, form.saved_as(&sent).initial);
}

#[test]
fn takes_one_save_at_a_time() {
    // The shell's: Save and the list wait while one runs. What it sends doesn't change.
    let form = Form::open(saved(&calendar())).ticking(1);
    assert_eq!(form.submit(), form.submit());
}

#[test]
fn saves_here_only_when_the_other_courses_cant_be_listed() {
    // Not listed: nothing is ticked.
    let mut form = Form::open(fitted());
    form.fields.last_class = Some(add_days(d("2026-09-07"), 88));
    let plan = form.submit();
    assert!(plan.dates.is_some());
    assert!(!plan.apply);
}

/// A proposal's dates: a calendar nobody saved yet.
fn proposal_term(dates: &CourseDatesInput) -> TermResolution {
    TermResolution {
        anchor: TermAnchorSource::NoAnchor,
        own_calendar: false,
        student_start: None,
        student_end: None,
        ..saved(dates)
    }
}

fn proposed() -> TermResolution {
    proposal_term(&calendar())
}

#[test]
fn isnt_offered_while_a_proposal_is_edited_and_accepting_it_gives_nothing_away() {
    let proposal = DatesFormProposal {
        term: proposed(),
        exam_days: Vec::new(),
        recount_second: false,
    };
    let form = Form::editing(fitted(), proposal).ticking(1);
    let status = form.status();
    assert!(status.can_save && status.changed && !status.applies);
    assert!(!status.own_dates && !status.filled_in);
    let plan = form.submit();
    assert!(!plan.apply);
    // A proposal's own dates say all that it has: no final exam.
    let sent = plan.dates.expect("accepted with these dates");
    assert!(sent.no_final_exam);
}

// ----- Week 0 -----------------------------------------------------------------------------------

#[test]
fn is_under_more_options_and_saved_with_the_dates() {
    let dates = CourseDatesInput {
        first_week_number: None,
        ..calendar()
    };
    let mut form = Form::open(saved(&dates)).ticking(1);
    // Not ticked: under More options.
    assert_eq!(form.initial.first_week_number, 1);
    form.fields.first_week_number = dates_form_week_zero(&form.initial, true);
    let plan = form.submit();
    assert!(plan.apply);
    assert_eq!(plan.dates, Some(calendar()));
}

#[test]
fn shows_at_once_for_a_calendar_that_has_one_and_stays_when_its_dates_are_saved() {
    let mut form = Form::open(saved(&calendar())).ticking(1);
    assert_eq!(form.initial.first_week_number, 0);
    form.fields.exams_end = Some(d("2026-12-21"));
    let sent = form.sent();
    let expected = CourseDatesInput {
        exams_end: Some(d("2026-12-21")),
        ..calendar()
    };
    assert_eq!(sent, expected);
    // Unticked, the first week is week 1.
    let mut again = form.saved_as(&sent);
    again.fields.first_week_number = dates_form_week_zero(&again.initial, false);
    assert_eq!(again.sent().first_week_number, Some(1));
}

#[test]
fn says_something_about_the_final_exam_only_when_its_field_was_changed() {
    let with_exam = CourseDatesInput {
        final_exam_on: Some(d("2026-12-15")),
        ..calendar()
    };
    let mut form = Form::open(saved(&with_exam));
    assert_eq!(form.fields.final_exam_on, Some(d("2026-12-15")));
    form.fields.exams_end = None;
    let dates = CourseDatesInput {
        exams_end: None,
        ..calendar()
    };
    assert_eq!(form.sent(), dates);
    assert_eq!((dates.final_exam_on, dates.no_final_exam), (None, false));

    form.fields.final_exam_on = Some(d("2026-12-17"));
    let moved = CourseDatesInput {
        final_exam_on: Some(d("2026-12-17")),
        ..dates.clone()
    };
    assert_eq!(form.sent(), moved);

    let mut again = form.saved_as(&moved);
    again.fields.final_exam_on = None;
    let none = CourseDatesInput {
        no_final_exam: true,
        ..dates
    };
    assert_eq!(again.sent(), none);
}

#[test]
fn passes_on_another_first_week_number_it_was_given() {
    let dates = CourseDatesInput {
        first_week_number: Some(3),
        ..calendar()
    };
    let mut form = Form::open(saved(&dates));
    form.fields.exams_end = None;
    let expected = CourseDatesInput {
        exams_end: None,
        ..dates
    };
    assert_eq!(form.sent(), expected);
}

#[test]
fn moves_that_number_with_the_first_day_down_to_week_1() {
    // Joined late: the posts call the first week week 3.
    let late = CourseDatesInput {
        first_class: Some(d("2026-09-21")),
        first_week_number: Some(3),
        ..calendar()
    };
    for (day, number) in [
        ("2026-09-08", 1), // the week of the 7th is two weeks earlier
        ("2026-08-31", 1), // never below it
        ("2026-09-18", 2),
        ("2026-09-19", 3), // a Saturday counts for the next Monday
        ("2026-09-20", 3), // a Sunday too
        ("2026-09-25", 3),
        ("2026-09-28", 4),
        ("2026-09-21", 3), // back as it came
    ] {
        // As the desktop types it: the first day, then the end of exams, then Save.
        let mut form = Form::open(saved(&late));
        form.fields.first_class = Some(d(day));
        form.fields.exams_end = Some(d("2026-12-21"));
        let sent = form.sent();
        assert_eq!(
            (sent.first_class, sent.first_week_number),
            (Some(d(day)), Some(number)),
            "{day}"
        );
    }
    // Across the new year: a winter course whose posts call its first week week 5.
    let winter = CourseDatesInput {
        first_class: Some(d("2027-01-11")),
        first_week_number: Some(5),
        last_class: Some(d("2027-04-09")),
        exams_end: Some(d("2027-04-30")),
        breaks: vec![reading_week("2027-02-15", "2027-02-19", "Reading Week")],
        ..calendar()
    };
    for (day, number) in [
        ("2026-12-21", 2),
        ("2026-12-31", 3), // a Thursday: the week of Monday 28 December
        ("2027-01-02", 4), // a Saturday: the next Monday, 4 January
        ("2027-01-03", 4), // a Sunday: the same
        ("2027-01-04", 4),
    ] {
        let mut form = Form::open(saved(&winter));
        form.fields.first_class = Some(d(day));
        let sent = form.sent();
        assert_eq!(sent.first_week_number, Some(number), "{day}");
    }
}

#[test]
fn moves_it_for_a_proposals_dates_too() {
    let proposal_dates = CourseDatesInput {
        first_class: Some(d("2026-09-15")),
        first_week_number: Some(2),
        ..calendar()
    };
    let proposal = DatesFormProposal {
        term: proposal_term(&proposal_dates),
        exam_days: Vec::new(),
        recount_second: false,
    };
    let mut form = Form::editing(fitted(), proposal);
    form.fields.first_class = Some(d("2026-09-08"));
    let sent = form.sent();
    assert_eq!(
        (sent.first_class, sent.first_week_number),
        (Some(d("2026-09-08")), Some(1))
    );
}

#[test]
fn goes_back_to_that_number_when_week_0_is_ticked_and_unticked() {
    let dates = CourseDatesInput {
        first_week_number: Some(3),
        ..calendar()
    };
    // Starts late: nothing ticked.
    let mut form = Form::open(saved(&dates));
    form.fields.first_week_number = dates_form_week_zero(&form.initial, true);
    assert!(form.status().can_save);
    form.fields.first_week_number = dates_form_week_zero(&form.initial, false);
    // As it was: nothing to save.
    assert!(!form.status().can_save);
}

// ----- the second part's week numbers -----------------------------------------------------------

/// A full-year course: after the first part's 13 weeks, the second one starts at `number`.
fn year(number: u32, restart: bool) -> CourseDatesInput {
    CourseDatesInput {
        first_week_number: Some(1),
        exams_end: None,
        second_segment: Some(SegmentInput {
            first_class: d("2027-01-11"),
            last_class: Some(d("2027-04-09")),
            restart_numbering: restart,
            first_week_number: Some(number),
        }),
        ..calendar()
    }
}

fn second(form: &Form) -> SegmentInput {
    form.sent().second_segment.expect("a second part")
}

#[test]
fn stay_as_they_came_when_something_else_changes() {
    // Continuing would give 13 (12 numbered weeks before it).
    let mut form = Form::open(saved(&year(12, false)));
    form.fields.exams_end = Some(d("2027-04-23"));
    let sent = second(&form);
    assert_eq!(
        (sent.restart_numbering, sent.first_week_number),
        (false, Some(12))
    );
}

#[test]
fn follow_the_choice_once_it_is_changed_and_come_back_with_it() {
    let mut form = Form::open(saved(&year(12, false)));
    assert!(!form.fields.restart_numbering);
    form.fields.restart_numbering = true;
    assert!(form.status().can_save);
    form.fields.restart_numbering = false;
    assert!(!form.status().can_save);
    form.fields.restart_numbering = true;
    let sent = second(&form);
    assert_eq!(
        (sent.restart_numbering, sent.first_week_number),
        (true, None)
    );
}

#[test]
fn continue_from_the_first_parts_weeks_when_those_change() {
    let form = Form::open(saved(&year(12, false)));
    let mut last_day = Form::open(saved(&year(12, false)));
    last_day.fields.last_class = Some(d("2026-11-27"));
    let mut no_break = Form::open(saved(&year(12, false)));
    no_break.fields.breaks.clear();
    for (what, changed) in [("its last day", last_day), ("a break in it", no_break)] {
        assert_eq!(second(&changed).first_week_number, None, "{what}");
    }
    assert_eq!(form.fields.second_week_number, Some(12));
}

#[test]
fn say_that_they_start_again_at_week_0_where_they_do() {
    let mut form = Form::open(saved(&year(0, true)));
    assert!(form.fields.restart_numbering);
    assert_eq!(form.status().restart_week_number, 0);
    // The first part's days are nothing to a numbering of its own.
    form.fields.last_class = Some(d("2026-11-27"));
    let sent = second(&form);
    assert_eq!(
        (sent.restart_numbering, sent.first_week_number),
        (true, Some(0))
    );
}

// ----- what goes wrong --------------------------------------------------------------------------

#[test]
fn says_what_the_facade_refused() {
    // A break longer than 5 weeks is the facade's to refuse: the form sends it.
    let dates = CourseDatesInput {
        breaks: vec![BreakInput {
            kind: BreakKind::Holiday,
            start: d("2026-10-12"),
            end: d("2026-10-12"),
            numbered: false,
            label: None,
        }],
        ..calendar()
    };
    let mut form = Form::open(saved(&dates));
    form.fields.breaks[0].end = Some(d("2026-11-30"));
    assert_eq!(form.sent().breaks[0].end, d("2026-11-30"));
}

#[test]
fn says_another_failure_by_its_kind_and_keeps_the_dates_typed() {
    // The facade's failure is the shell's to show; the fields are the shell's to keep.
    let mut form = Form::open(fitted());
    let typed = add_days(d("2026-09-07"), 88);
    form.fields.last_class = Some(typed);
    assert_eq!(form.sent().last_class, Some(typed));
}

#[test]
fn asks_for_a_first_day_of_classes_before_sending_anything() {
    let mut form = Form::open(unlabelled()).ticking(1);
    form.fields.last_class = Some(d("2026-12-04"));
    assert_eq!(form.asks(), Some(DatesFormProblem::NeedsFirst));
    form.fields.first_class = Some(d("2026-09-08"));
    assert_eq!(form.asks(), None);
}

#[test]
fn asks_for_a_missing_date_before_sending_anything() {
    struct Case {
        first: Option<&'static str>,
        last: Option<&'static str>,
        second_first: Option<&'static str>,
        second_last: Option<&'static str>,
        exams: Option<&'static str>,
        asks: DatesFormProblem,
    }
    let cases = [
        // the second part's first day
        Case {
            first: Some("2026-09-08"),
            last: Some("2026-12-04"),
            second_first: None,
            second_last: Some("2027-04-09"),
            exams: None,
            asks: DatesFormProblem::NeedsSecondFirst,
        },
        // the first part's last day, with a second part
        Case {
            first: Some("2026-09-08"),
            last: None,
            second_first: Some("2027-01-11"),
            second_last: Some("2027-04-09"),
            exams: None,
            asks: DatesFormProblem::NeedsFirstLast,
        },
        // the last day, with an end of exams
        Case {
            first: Some("2026-09-08"),
            last: None,
            second_first: None,
            second_last: None,
            exams: Some("2026-12-22"),
            asks: DatesFormProblem::NeedsLast,
        },
        // the second part's last day, with an end of exams
        Case {
            first: Some("2026-09-08"),
            last: Some("2026-12-04"),
            second_first: Some("2027-01-11"),
            second_last: None,
            exams: Some("2027-04-23"),
            asks: DatesFormProblem::NeedsLast,
        },
    ];
    for case in cases {
        let mut form = Form::open(unlabelled()).ticking(1);
        form.fields.first_class = case.first.map(d);
        form.fields.last_class = case.last.map(d);
        form.fields.exams_end = case.exams.map(d);
        if case.second_first.is_some() || case.second_last.is_some() {
            form.fields.has_second_part = true;
            form.fields.second_first_class = case.second_first.map(d);
            form.fields.second_last_class = case.second_last.map(d);
        }
        assert_eq!(form.asks(), Some(case.asks));
    }
}

#[test]
fn asks_for_a_breaks_missing_day_in_that_field_and_takes_a_one_day_break() {
    for (start, end, start_missing) in [
        (Some("2026-11-11"), None, false),
        (None, Some("2026-11-11"), true),
        (None, None, true),
    ] {
        let mut form = Form::open(unlabelled()).ticking(1);
        form.fields.first_class = Some(d("2026-09-08"));
        form.add_break(Some("2026-10-12"), Some("2026-10-16"));
        form.add_break(start, end);
        let plan = form.submit();
        assert_eq!(plan.problem, Some(DatesFormProblem::NeedsBreakDates));
        assert_eq!(
            plan.half_break,
            Some(DatesFormHalfBreak {
                index: 1,
                start_missing
            })
        );
        form.fields.breaks[1].start = Some(d("2026-11-11"));
        form.fields.breaks[1].end = Some(d("2026-11-11"));
        let days: Vec<_> = form
            .sent()
            .breaks
            .iter()
            .map(|b| (b.start, b.end))
            .collect();
        assert_eq!(
            days,
            [
                (d("2026-10-12"), d("2026-10-16")),
                (d("2026-11-11"), d("2026-11-11"))
            ]
        );
    }
}

#[test]
fn says_that_no_break_can_end_before_it_starts() {
    let mut form = Form::open(unlabelled());
    form.fields.first_class = Some(d("2026-09-08"));
    form.add_break(Some("2026-10-16"), Some("2026-10-12"));
    assert_eq!(form.asks(), Some(DatesFormProblem::Invalid));
}

#[test]
fn starts_the_end_of_exams_after_the_last_day_shown_not_a_second_parts_unticked() {
    let mut form = Form::open(saved(&full_year()));
    assert_eq!(form.status().exams_from, Some(d("2027-04-09")));
    form.fields.has_second_part = false;
    assert_eq!(form.status().exams_from, Some(d("2026-12-04")));
    // The second part's last day still empty: the first part's.
    form.fields.has_second_part = true;
    form.fields.second_last_class = None;
    assert_eq!(form.status().exams_from, Some(d("2026-12-04")));
}

#[test]
fn drops_its_message_when_the_dates_in_force_change_elsewhere() {
    let mut form = Form::open(fitted());
    form.fields.first_class = None;
    assert_eq!(form.asks(), Some(DatesFormProblem::NeedsFirst));
    // Read again: the form starts from the dates in force, with nothing to ask.
    let again = form.saved_as(&calendar());
    assert_eq!(again.fields.first_class, Some(d("2026-09-08")));
    assert_eq!(again.asks(), None);
}

#[test]
fn keeps_the_focus_in_a_breaks_field_when_enter_saves() {
    // A one-day break on the first Monday is saved like any other.
    let mut form = Form::open(fitted()).ticking(1);
    form.add_break(Some("2026-09-07"), Some("2026-09-07"));
    let plan = form.submit();
    assert!(plan.apply);
    assert_eq!(plan.dates.expect("saved").breaks.len(), 1);
}

// ----- one test per rule ------------------------------------------------------------------------

#[test]
fn the_students_dates_come_first() {
    let term = TermResolution {
        student_start: Some(d("2026-09-14")),
        student_end: Some(d("2026-12-02")),
        ..school()
    };
    let fields = Form::open(term).fields;
    assert_eq!(fields.first_class, Some(d("2026-09-14")));
    assert_eq!(fields.last_class, Some(d("2026-12-02")));
    // Without them, the dates in use; without teaching, week 1's Monday.
    assert_eq!(
        Form::open(school()).fields.first_class,
        Some(d("2026-09-08"))
    );
    let monday_only = TermResolution {
        teaching: Vec::new(),
        ..school()
    };
    assert_eq!(
        Form::open(monday_only).fields.first_class,
        Some(d("2026-09-07"))
    );
}

#[test]
fn the_schools_dates_fill_in_only_where_they_fit() {
    // A break before the student's first day, or after the last one, isn't filled in.
    let term = TermResolution {
        student_start: Some(d("2026-10-28")),
        ..school()
    };
    assert!(Form::open(term).fields.breaks.is_empty());
    let term = TermResolution {
        student_end: Some(d("2026-10-27")),
        exams_end: None,
        ..school()
    };
    assert!(Form::open(term).fields.breaks.is_empty());
    let term = TermResolution {
        student_end: Some(d("2026-10-30")),
        exams_end: None,
        ..school()
    };
    assert_eq!(Form::open(term).fields.breaks.len(), 1);
}

#[test]
fn a_calendar_in_force_is_shown_whole() {
    // Its term dates mirror its span (the end of exams): not the last day of classes.
    let fields = Form::open(saved(&calendar())).fields;
    assert_eq!(fields.last_class, Some(d("2026-12-04")));
    assert_eq!(fields.exams_end, Some(d("2026-12-22")));
    assert_eq!(fields.breaks.len(), 1);
    assert!(!Form::open(saved(&calendar())).status().filled_in);
}

#[test]
fn the_end_of_exams_fills_in_up_to_87_days_after_the_last_day() {
    let with_exams = |exams: &str| {
        let term = TermResolution {
            student_end: Some(d("2026-12-04")),
            exams_end: Some(d(exams)),
            ..school()
        };
        Form::open(term).fields.exams_end
    };
    let last = d("2026-12-04");
    let limit = add_days(last, MAX_EXAM_DAYS).to_string();
    let past = add_days(last, MAX_EXAM_DAYS + 1).to_string();
    assert_eq!(with_exams(&limit), Some(d(&limit)));
    assert_eq!(with_exams(&past), None);
    // Not on the last day itself.
    assert_eq!(with_exams("2026-12-04"), None);
}

#[test]
fn the_first_weeks_number_moves_with_the_first_day() {
    let initial = DatesFormFields {
        first_class: Some(d("2026-09-21")),
        first_week_number: 3,
        ..Form::open(unlabelled()).fields
    };
    let moved = |day: &str, number: u32| DatesFormFields {
        first_class: Some(d(day)),
        first_week_number: number,
        ..initial.clone()
    };
    let number = |fields: &DatesFormFields| first_week_number(fields, &initial);
    assert_eq!(number(&moved("2026-10-05", 3)), 5);
    assert_eq!(number(&moved("2026-08-24", 3)), 1);
    // A number the student set, Week 0 and week 1 stay.
    assert_eq!(number(&moved("2026-10-05", 4)), 4);
    let zero = DatesFormFields {
        first_week_number: 0,
        ..initial.clone()
    };
    assert_eq!(first_week_number(&moved("2026-10-05", 0), &zero), 0);
    // No first day: as it is.
    let empty = DatesFormFields {
        first_class: None,
        ..initial.clone()
    };
    assert_eq!(number(&empty), 3);
    // The largest number stays the largest a week later: never back round to Week 0.
    let top = DatesFormFields {
        first_week_number: u32::MAX,
        ..initial.clone()
    };
    let later = DatesFormFields {
        first_class: Some(d("2026-09-28")),
        ..top.clone()
    };
    assert_eq!(first_week_number(&later, &top), u32::MAX);
}

#[test]
fn the_second_parts_number_is_kept_until_the_numbering_changes() {
    let form = Form::open(saved(&year(12, false)));
    assert_eq!(kept_second_week(&form.fields, &form.initial), Some(12));
    // A break after the first part's last day is nothing to its weeks.
    let mut later = form.fields.clone();
    later.breaks.push(DatesFormBreak {
        start: Some(d("2027-02-15")),
        end: Some(d("2027-02-19")),
        ..DatesFormBreak::new_row()
    });
    assert_eq!(kept_second_week(&later, &form.initial), Some(12));
    // The first week's number is part of them.
    let mut renumbered = form.fields.clone();
    renumbered.first_week_number = 0;
    assert_eq!(kept_second_week(&renumbered, &form.initial), None);
}

#[test]
fn missing_dates_are_asked_for_in_order_only_when_dates_are_saved() {
    let mut fields = Form::open(unlabelled()).fields;
    fields.has_second_part = true;
    fields.exams_end = Some(d("2027-04-23"));
    fields.breaks.push(DatesFormBreak::new_row());
    let mut asked = Vec::new();
    loop {
        let problem = missing_date(&fields);
        asked.extend(problem);
        match problem {
            Some(DatesFormProblem::NeedsFirst) => fields.first_class = Some(d("2026-09-08")),
            Some(DatesFormProblem::NeedsSecondFirst) => {
                fields.second_first_class = Some(d("2027-01-11"))
            }
            Some(DatesFormProblem::NeedsFirstLast) => fields.last_class = Some(d("2026-12-04")),
            Some(DatesFormProblem::NeedsLast) => fields.second_last_class = Some(d("2027-04-09")),
            Some(DatesFormProblem::NeedsBreakDates) => {
                fields.breaks[0].start = Some(d("2026-10-26"));
                fields.breaks[0].end = Some(d("2026-10-30"));
            }
            Some(other) => panic!("{other:?}"),
            None => break,
        }
    }
    let order = [
        DatesFormProblem::NeedsFirst,
        DatesFormProblem::NeedsSecondFirst,
        DatesFormProblem::NeedsFirstLast,
        DatesFormProblem::NeedsLast,
        DatesFormProblem::NeedsBreakDates,
    ];
    assert_eq!(asked, order);
    // Only confirming (unchanged 0.1 dates): nothing is asked for, the order is checked.
    let legacy = TermResolution {
        student_end: Some(d("2026-12-04")),
        student_dates_confirmed: false,
        ..unlabelled()
    };
    let form = Form::open(legacy).ticking(1);
    let plan = form.submit();
    assert_eq!((plan.problem, plan.confirm, plan.apply), (None, true, true));
}

#[test]
fn what_save_asks_for_comes_in_order() {
    // Everything wrong at once: a half break, no final exam chosen, the end of exams before the
    // last day, and two breaks in one week. Each is asked for once those before it are right.
    let proposal = DatesFormProposal {
        term: proposed(),
        exam_days: vec![d("2026-12-14"), d("2026-12-16")],
        recount_second: false,
    };
    let mut form = Form::editing(fitted(), proposal);
    form.add_break(Some("2026-10-27"), Some("2026-10-29"));
    form.add_break(Some("2026-11-09"), None);
    form.fields.exams_end = Some(d("2026-12-01"));
    let mut asked = Vec::new();
    loop {
        let problem = form.asks();
        asked.extend(problem);
        match problem {
            Some(DatesFormProblem::NeedsBreakDates) => {
                form.fields.breaks[2].end = Some(d("2026-11-13"))
            }
            Some(DatesFormProblem::NeedsFinalExam) => {
                form.fields.final_exam_on = Some(d("2026-12-16"))
            }
            Some(DatesFormProblem::Invalid) => form.fields.exams_end = Some(d("2026-12-22")),
            Some(DatesFormProblem::BreaksOverlap) => {
                form.fields.breaks.remove(1);
            }
            Some(other) => panic!("{other:?}"),
            None => break,
        }
    }
    let order = [
        DatesFormProblem::NeedsBreakDates,
        DatesFormProblem::NeedsFinalExam,
        DatesFormProblem::Invalid,
        DatesFormProblem::BreaksOverlap,
    ];
    assert_eq!(asked, order);
    assert_eq!(form.sent().breaks.len(), 2);
}

#[test]
fn dates_kept_from_version_01_are_checked_until_confirmed() {
    // 0.1 dates with two of the school's breaks in one week, given on unchanged: confirming
    // them checks them first.
    let clashing = TermResolution {
        student_start: Some(d("2026-09-08")),
        student_end: Some(d("2026-12-04")),
        student_dates_confirmed: false,
        breaks: vec![
            CalendarBreak {
                kind: BreakKind::ReadingWeek,
                span: DateSpan {
                    start: d("2026-10-26"),
                    end: d("2026-10-30"),
                },
                numbered: false,
                label: "Reading week".into(),
            },
            CalendarBreak {
                kind: BreakKind::Holiday,
                span: DateSpan {
                    start: d("2026-10-27"),
                    end: d("2026-10-29"),
                },
                numbered: false,
                label: String::new(),
            },
        ],
        ..school()
    };
    let form = Form::open(clashing.clone()).ticking(1);
    assert_eq!(form.fields.breaks.len(), 2);
    let status = form.status();
    assert!(status.applies && !status.saves_dates);
    assert_eq!(form.asks(), Some(DatesFormProblem::BreaksOverlap));
    // Confirmed: given on as they are, unchecked (no longer the form's to check).
    let confirmed = TermResolution {
        student_dates_confirmed: true,
        ..clashing
    };
    let plan = Form::open(confirmed).ticking(1).submit();
    assert_eq!(
        (plan.problem, plan.dates, plan.confirm, plan.apply),
        (None, None, false, true)
    );
    // The same for dates out of order.
    let reversed = TermResolution {
        student_start: Some(d("2026-12-04")),
        student_end: Some(d("2026-09-08")),
        student_dates_confirmed: true,
        ..school()
    };
    let plan = Form::open(reversed.clone()).ticking(1).submit();
    assert_eq!(
        (plan.problem, plan.confirm, plan.apply),
        (None, false, true)
    );
    let unconfirmed = TermResolution {
        student_dates_confirmed: false,
        ..reversed
    };
    assert_eq!(
        Form::open(unconfirmed).ticking(1).asks(),
        Some(DatesFormProblem::Invalid)
    );
}

#[test]
fn dates_in_order() {
    let mut fields = Form::open(saved(&full_year())).fields;
    assert!(in_order(&fields));
    // The second part after the first one's last day, not on it.
    fields.second_first_class = Some(d("2026-12-04"));
    assert!(!in_order(&fields));
    fields.second_first_class = Some(d("2027-01-11"));
    // The final exam not before the first day.
    fields.final_exam_on = Some(d("2026-09-07"));
    assert!(!in_order(&fields));
    fields.final_exam_on = Some(d("2026-09-08"));
    assert!(in_order(&fields));
    // The end of exams after the second part's last day.
    fields.exams_end = Some(d("2027-04-08"));
    assert!(!in_order(&fields));
    // Equal days are in order.
    fields.exams_end = Some(d("2027-04-09"));
    assert!(in_order(&fields));
}

#[test]
fn breaks_that_decide_about_the_same_week_overlap() {
    let row = |start: &str, end: &str| DatesFormBreak {
        start: Some(d(start)),
        end: Some(d(end)),
        ..DatesFormBreak::new_row()
    };
    // The same days.
    assert!(breaks_clash(
        &row("2026-10-12", "2026-10-12"),
        &row("2026-10-12", "2026-10-12")
    ));
    // Three weekdays or more of one week in each.
    assert!(breaks_clash(
        &row("2026-10-12", "2026-10-14"),
        &row("2026-10-14", "2026-10-16")
    ));
    // A holiday in a reading week takes no week out of the count.
    assert!(!breaks_clash(
        &row("2026-10-12", "2026-10-16"),
        &row("2026-10-16", "2026-10-16")
    ));
    // Weeks apart.
    assert!(!breaks_clash(
        &row("2026-10-12", "2026-10-16"),
        &row("2026-11-09", "2026-11-13")
    ));
    // Two weekdays each, one shared: neither takes the week.
    assert!(!breaks_clash(
        &row("2026-10-12", "2026-10-13"),
        &row("2026-10-13", "2026-10-14")
    ));
    // Weekends only.
    assert!(!breaks_clash(
        &row("2026-10-17", "2026-10-18"),
        &row("2026-10-18", "2026-10-18")
    ));
    // A long break and a short one in its middle week.
    assert!(breaks_clash(
        &row("2026-10-05", "2026-10-23"),
        &row("2026-10-13", "2026-10-15")
    ));
}

#[test]
fn the_final_exam_is_sent_only_when_changed_or_accepted() {
    let with_exam = CourseDatesInput {
        final_exam_on: Some(d("2026-12-15")),
        ..calendar()
    };
    let form = Form::open(saved(&with_exam));
    let unchanged = dates_form_input(&form.fields, &form.initial, false);
    assert_eq!(
        (unchanged.final_exam_on, unchanged.no_final_exam),
        (None, false)
    );
    // A proposal's own dates say it.
    let accepted = dates_form_input(&form.fields, &form.initial, true);
    assert_eq!(accepted.final_exam_on, Some(d("2026-12-15")));
    // Through Save: the course's own, another field changed, leaves the day in force...
    let mut changed = Form::open(saved(&with_exam));
    changed.fields.exams_end = Some(d("2026-12-21"));
    let sent = changed.sent();
    assert_eq!((sent.final_exam_on, sent.no_final_exam), (None, false));
    // ... and a proposal's, accepted unchanged, sends its day.
    let proposal = DatesFormProposal {
        term: proposal_term(&with_exam),
        exam_days: Vec::new(),
        recount_second: false,
    };
    let sent = Form::editing(fitted(), proposal).sent();
    assert_eq!(
        (sent.final_exam_on, sent.no_final_exam),
        (Some(d("2026-12-15")), false)
    );
}

#[test]
fn break_labels_lose_the_space_around_them_as_on_the_desktop() {
    for (typed, label) in [
        ("  Reading Week  ", Some("Reading Week")),
        (" \t\n ", None),
        ("\u{feff}Reading Week\u{3000}", Some("Reading Week")),
        ("\u{feff}", None),
        // JavaScript's trim() leaves the next-line control.
        ("\u{85}Reading Week", Some("\u{85}Reading Week")),
    ] {
        let mut typing = Form::open(unlabelled());
        typing.fields.first_class = Some(d("2026-09-08"));
        typing.add_break(Some("2026-10-26"), Some("2026-10-30"));
        typing.fields.breaks[0].label = typed.to_string();
        let sent = typing.sent();
        assert_eq!(sent.breaks[0].label.as_deref(), label, "{typed:?}");
    }
}

#[test]
fn an_emptied_final_exam_says_there_is_none() {
    let with_exam = CourseDatesInput {
        final_exam_on: Some(d("2026-12-15")),
        ..calendar()
    };
    let mut form = Form::open(saved(&with_exam));
    form.fields.final_exam_on = None;
    let sent = dates_form_input(&form.fields, &form.initial, false);
    assert_eq!((sent.final_exam_on, sent.no_final_exam), (None, true));
    // Left empty where there was none: nothing said.
    let none = Form::open(saved(&calendar()));
    let sent = dates_form_input(&none.fields, &none.initial, false);
    assert!(!sent.no_final_exam);
}

#[test]
fn a_proposal_with_exam_days_asks_for_the_day() {
    let proposal = DatesFormProposal {
        term: proposed(),
        exam_days: vec![d("2026-12-14"), d("2026-12-16")],
        recount_second: false,
    };
    let mut form = Form::editing(fitted(), proposal);
    assert_eq!(form.asks(), Some(DatesFormProblem::NeedsFinalExam));
    form.fields.final_exam_on = Some(d("2026-12-16"));
    assert_eq!(form.sent().final_exam_on, Some(d("2026-12-16")));
}

#[test]
fn a_recounted_proposal_counts_its_second_part_again() {
    let proposal = DatesFormProposal {
        term: proposal_term(&year(12, false)),
        exam_days: Vec::new(),
        recount_second: true,
    };
    let form = Form::editing(fitted(), proposal);
    assert_eq!(form.fields.second_week_number, None);
    assert_eq!(second(&form).first_week_number, None);
}

#[test]
fn the_problems_are_named_as_in_the_forms_texts() {
    let names = [
        DatesFormProblem::NeedsFirst,
        DatesFormProblem::NeedsFirstLast,
        DatesFormProblem::NeedsSecondFirst,
        DatesFormProblem::NeedsLast,
        DatesFormProblem::NeedsFinalExam,
        DatesFormProblem::NeedsBreakDates,
        DatesFormProblem::Invalid,
        DatesFormProblem::BreaksOverlap,
    ]
    .map(DatesFormProblem::as_str);
    let texts = include_str!("../../../../apps/desktop/src/i18n/locales/en/calendar.json");
    let texts: serde_json::Value = serde_json::from_str(texts).expect("calendar.json");
    for name in names {
        assert!(texts["form2"].get(name).is_some(), "calendar.form2.{name}");
    }
}
