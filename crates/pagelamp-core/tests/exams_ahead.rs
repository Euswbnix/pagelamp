//! Exams ahead (`views::exams_ahead`): one row per course from its own calendar in force: the
//! final exam day, else the exam period, or the end of exams the student gave alone. Synthetic
//! data only.

use chrono::{DateTime, NaiveDate, Utc};
use pagelamp_core::ai_gate::ManifestEntry;
use pagelamp_core::calendar::assemble::{DateKind, ProposedDate};
use pagelamp_core::calendar::validate::DateEvidence;
use pagelamp_core::calendar::{
    CourseCalendar, DatesDraft, calendar_from_choices, calendar_from_dates,
};
use pagelamp_core::model::*;
use pagelamp_core::removal::RemovalReason;
use pagelamp_core::store::{CalendarChecks, NewCalendarRow, Store};
use pagelamp_core::views::{self, AsOf, ExamAhead, ExamAheadKind, ExamAheadState};
use serde_json::json;

const SOURCE: &str = "canvas:lms.example.edu";

fn date(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
}

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&format!("{text}T12:00:00Z"))
        .unwrap()
        .with_timezone(&Utc)
}

fn on(today: &str) -> AsOf {
    AsOf::at(at(today), date(today))
}

fn course_id(code: &str) -> String {
    format!("{SOURCE}/course/{code}")
}

fn syllabus_id(code: &str) -> String {
    format!("{SOURCE}/syllabus/{code}")
}

fn store_with(codes: &[&str]) -> Store {
    let store = Store::open_in_memory().unwrap();
    store
        .upsert_source(&SourceRecord {
            id: SOURCE.into(),
            kind: SourceKind::Canvas,
            label: "Demo LMS".into(),
            config: json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    for code in codes {
        add_course(&store, code, LmsCourseInfo::default());
    }
    store
}

fn add_course(store: &Store, code: &str, lms: LmsCourseInfo) {
    store
        .upsert_course(&CourseUpsert {
            id: course_id(code),
            source_id: SOURCE.into(),
            external_id: code.into(),
            code: Some(code.into()),
            name: format!("{code} course"),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms,
        })
        .unwrap();
}

fn syllabus(store: &Store, code: &str, hash: &str, text: &str) {
    let id = syllabus_id(code);
    store
        .upsert_material(&MaterialUpsert {
            id: id.clone(),
            course_id: course_id(code),
            module_id: None,
            kind: MaterialKind::Syllabus,
            title: "Syllabus".into(),
            url: None,
            local_path: None,
            mime: None,
            published_at: None,
            week_hint: None,
        })
        .unwrap();
    store
        .set_text_state(&id, TextStatus::Ok, None, Some(hash))
        .unwrap();
    store
        .replace_chunks(
            &id,
            &[Chunk {
                material_id: id.clone(),
                ord: 0,
                locator: Some("p. 1".into()),
                text: text.into(),
            }],
        )
        .unwrap();
}

/// The dates form: classes from Sep 8 to Dec 8, and what else the student gave.
fn form(exams_end: Option<&str>, final_exam_on: Option<&str>) -> CourseCalendar {
    calendar_from_dates(&DatesDraft {
        first_class: date("2026-09-08"),
        first_week_number: 1,
        last_class: Some(date("2026-12-08")),
        exams_end: exams_end.map(date),
        final_exam_on: final_exam_on.map(date),
        breaks: Vec::new(),
        second_segment: None,
    })
    .unwrap()
}

fn save_form(store: &Store, code: &str, calendar: &CourseCalendar) {
    store
        .set_student_calendar(&course_id(code), Some(calendar), at("2026-09-20"))
        .unwrap();
}

fn evidence(code: &str, quote: &str) -> DateEvidence {
    DateEvidence {
        material_id: syllabus_id(code),
        title: "Syllabus".into(),
        locator: Some("p. 1".into()),
        quote: Some(quote.into()),
        url: None,
        derived: false,
    }
}

/// One of a proposal's dates, quoting the syllabus.
fn dated(
    kind: DateKind,
    on: NaiveDate,
    end: Option<NaiveDate>,
    code: &str,
    quote: &str,
) -> ProposedDate {
    ProposedDate {
        kind,
        segment: 0,
        date: on,
        end,
        label: "From the syllabus".into(),
        evidence: vec![evidence(code, quote)],
        alternatives: Vec::new(),
        week: None,
        break_kind: None,
        numbered: None,
        from_institution: false,
    }
}

/// A calendar read from the course's syllabus (which says `quote` for its first class) and
/// accepted as proposed.
fn accept_read(
    store: &Store,
    code: &str,
    calendar: CourseCalendar,
    quote: &str,
    checks: CalendarChecks,
) {
    let dates = vec![dated(
        DateKind::FirstClass,
        date("2026-09-08"),
        None,
        code,
        quote,
    )];
    let id = propose_read(store, code, calendar, dates, quote, checks);
    store
        .accept_calendar_proposal(id, None, at("2026-09-21"))
        .unwrap();
}

/// A proposal of `calendar` read from the course's syllabus (which says `quote`). Its id.
fn propose_read(
    store: &Store,
    code: &str,
    calendar: CourseCalendar,
    dates: Vec<ProposedDate>,
    quote: &str,
    checks: CalendarChecks,
) -> i64 {
    syllabus(store, code, "h1", quote);
    let row = NewCalendarRow {
        course_id: course_id(code),
        origin: CalendarOrigin::Scan,
        calendar,
        dates,
        checks: CalendarChecks {
            passing: true,
            ..checks
        },
        manifest: vec![ManifestEntry {
            material_id: syllabus_id(code),
            content_hash: Some("h1".into()),
            chunk_ords: vec![0],
        }],
        fingerprint: format!("f-{code}"),
        provenance: None,
    };
    store
        .insert_calendar_proposal(&row, at("2026-09-20"))
        .unwrap()
}

/// A read calendar with an exam period accepted through its dates form with `exams_end` (the end
/// it was read with, or another), as the facade does: the form's calendar
/// (`calendar_from_choices`), saved. The calendar in force.
fn accept_in_form(
    store: &Store,
    code: &str,
    calendar: CourseCalendar,
    exams_end: &str,
) -> CourseCalendar {
    let quote = "Classes begin Tuesday, September 8, 2026.";
    let period = calendar.exam_period.unwrap();
    let dates = vec![
        dated(DateKind::FirstClass, date("2026-09-08"), None, code, quote),
        dated(
            DateKind::ExamPeriod,
            period.start,
            Some(period.end),
            code,
            quote,
        ),
    ];
    let saved = CalendarChecks {
        saved: true,
        ..CalendarChecks::default()
    };
    let id = propose_read(store, code, calendar.clone(), dates.clone(), quote, saved);
    let draft = DatesDraft {
        first_class: date("2026-09-08"),
        first_week_number: 1,
        last_class: Some(date("2026-12-08")),
        exams_end: Some(date(exams_end)),
        final_exam_on: None,
        breaks: Vec::new(),
        second_segment: None,
    };
    let chosen = calendar_from_choices(&draft, &calendar).unwrap();
    store
        .accept_calendar_proposal(id, Some((chosen.clone(), dates)), at("2026-09-21"))
        .unwrap();
    chosen
}

/// Classes from Sep 8 to Dec 8 and an exam period, as read.
fn read_period(start: &str, end: &str) -> CourseCalendar {
    let mut calendar = form(None, None);
    calendar.exam_period = Some(DateSpan {
        start: date(start),
        end: date(end),
    });
    calendar
}

fn exams(store: &Store, today: &str, within_days: u32) -> Vec<ExamAhead> {
    views::exams_ahead(store, on(today), within_days).unwrap()
}

/// (code, kind, starts_on, ends_on, days_left, state)
fn rows(found: &[ExamAhead]) -> Vec<(String, ExamAheadKind, String, String, u32, ExamAheadState)> {
    found
        .iter()
        .map(|row| {
            (
                row.course_code.clone().unwrap(),
                row.kind,
                row.starts_on.to_string(),
                row.ends_on.to_string(),
                row.days_left,
                row.state,
            )
        })
        .collect()
}

fn row(
    code: &str,
    kind: ExamAheadKind,
    starts_on: &str,
    ends_on: &str,
    days_left: u32,
    state: ExamAheadState,
) -> (String, ExamAheadKind, String, String, u32, ExamAheadState) {
    (
        code.into(),
        kind,
        starts_on.into(),
        ends_on.into(),
        days_left,
        state,
    )
}

use ExamAheadKind::{ExamPeriod, ExamsEnd, FinalExam};
use ExamAheadState::{Running, Today, Upcoming};

#[test]
fn a_final_exam_day_is_shown_until_it_passes() {
    let store = store_with(&["DEMO101"]);
    save_form(
        &store,
        "DEMO101",
        &form(Some("2026-12-22"), Some("2026-12-16")),
    );
    let found = exams(&store, "2026-12-10", 30);
    assert_eq!(
        rows(&found),
        [row(
            "DEMO101",
            FinalExam,
            "2026-12-16",
            "2026-12-16",
            6,
            Upcoming
        )]
    );
    assert_eq!(found[0].course_id, course_id("DEMO101"));
    assert_eq!(found[0].course_name, "DEMO101 course");
    assert!(!found[0].in_doubt);
    assert_eq!(
        rows(&exams(&store, "2026-12-16", 30)),
        [row(
            "DEMO101",
            FinalExam,
            "2026-12-16",
            "2026-12-16",
            0,
            Today
        )]
    );
    // Past its own final exam, the course shows nothing, though its exam period still runs.
    assert!(exams(&store, "2026-12-17", 30).is_empty());
    // Only within the days asked for.
    assert!(exams(&store, "2026-12-10", 5).is_empty());
    assert_eq!(exams(&store, "2026-12-10", 6).len(), 1);
    // A calendar feed's exam the same day is in the deadline list, not a second row here.
    let feed = "ical:demo";
    store
        .upsert_source(&SourceRecord {
            id: feed.into(),
            kind: SourceKind::Ical,
            label: "Demo feed".into(),
            config: json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    store
        .replace_events(
            feed,
            &[Event {
                id: format!("{feed}/event/1"),
                source_id: feed.into(),
                course_id: Some(course_id("DEMO101")),
                kind: EventKind::Exam,
                title: "DEMO101 final exam".into(),
                starts_at: Some(at("2026-12-16")),
                ends_at: None,
                due_at: None,
                url: None,
                updated_at: at("2026-12-01"),
                course_hint: None,
            }],
        )
        .unwrap();
    assert_eq!(
        rows(&exams(&store, "2026-12-10", 30)),
        [row(
            "DEMO101",
            FinalExam,
            "2026-12-16",
            "2026-12-16",
            6,
            Upcoming
        )]
    );
}

#[test]
fn a_final_exam_day_without_an_end_of_exams_is_shown() {
    let store = store_with(&["DEMO101"]);
    let calendar = form(None, Some("2026-12-16"));
    assert_eq!(calendar.exam_period, None);
    save_form(&store, "DEMO101", &calendar);
    assert_eq!(
        rows(&exams(&store, "2026-12-10", 30)),
        [row(
            "DEMO101",
            FinalExam,
            "2026-12-16",
            "2026-12-16",
            6,
            Upcoming
        )]
    );
}

#[test]
fn days_count_from_the_students_day_not_from_utc() {
    use pagelamp_core::dates::time_zone;
    let store = store_with(&["DEMO101"]);
    save_form(
        &store,
        "DEMO101",
        &form(Some("2026-12-22"), Some("2026-12-16")),
    );
    let as_of = |instant: &str, zone: &str, today: &str| AsOf {
        now: DateTime::parse_from_rfc3339(instant)
            .unwrap()
            .with_timezone(&Utc),
        today: date(today),
        tz: time_zone(zone),
    };
    // 22:00 on the exam day at UTC-5, the next day in UTC; 07:00 on it at UTC+8, the day before.
    let evening = as_of("2026-12-17T03:00:00Z", "America/New_York", "2026-12-16");
    let morning = as_of("2026-12-15T23:00:00Z", "Asia/Shanghai", "2026-12-16");
    for at in [evening, morning] {
        assert!(at.tz.is_some());
        assert_eq!(
            rows(&views::exams_ahead(&store, at, 30).unwrap()),
            [row(
                "DEMO101",
                FinalExam,
                "2026-12-16",
                "2026-12-16",
                0,
                Today
            )]
        );
    }
    // The evening before at UTC-5 (in UTC the exam day) and the morning before at UTC+8 (in UTC
    // two days before).
    let evening = as_of("2026-12-16T03:00:00Z", "America/New_York", "2026-12-15");
    let morning = as_of("2026-12-14T23:00:00Z", "Asia/Shanghai", "2026-12-15");
    for at in [evening, morning] {
        assert_eq!(
            rows(&views::exams_ahead(&store, at, 30).unwrap()),
            [row(
                "DEMO101",
                FinalExam,
                "2026-12-16",
                "2026-12-16",
                1,
                Upcoming
            )]
        );
    }
    // The day after at UTC+8, in UTC still the exam day: nothing.
    let after = as_of("2026-12-16T23:00:00Z", "Asia/Shanghai", "2026-12-17");
    assert!(views::exams_ahead(&store, after, 30).unwrap().is_empty());
}

#[test]
fn an_end_of_exams_given_alone_is_shown_by_that_end() {
    let store = store_with(&["DEMO101"]);
    // The form makes the period start the day after the last class: PageLamp's guess.
    let calendar = form(Some("2026-12-22"), None);
    assert_eq!(calendar.exam_period.unwrap().start, date("2026-12-09"));
    save_form(&store, "DEMO101", &calendar);
    assert_eq!(
        rows(&exams(&store, "2026-12-10", 30)),
        [row(
            "DEMO101",
            ExamsEnd,
            "2026-12-22",
            "2026-12-22",
            12,
            Upcoming
        )]
    );
    assert!(!exams(&store, "2026-12-10", 30)[0].in_doubt);
    assert_eq!(
        rows(&exams(&store, "2026-12-22", 30)),
        [row(
            "DEMO101",
            ExamsEnd,
            "2026-12-22",
            "2026-12-22",
            0,
            Today
        )]
    );
    assert!(exams(&store, "2026-12-23", 30).is_empty());
}

#[test]
fn a_proposal_accepted_with_another_end_of_exams_is_shown_by_that_end() {
    let store = store_with(&["DEMO101", "DEMO102", "DEMO103"]);
    // Read from Dec 11 to Dec 22; the student changes the end: the form starts the period the day
    // after the last class, PageLamp's guess, and the calendar keeps the proposal's origin.
    let changed = accept_in_form(
        &store,
        "DEMO101",
        read_period("2026-12-11", "2026-12-22"),
        "2026-12-20",
    );
    assert_eq!(
        changed.exam_period,
        Some(DateSpan {
            start: date("2026-12-09"),
            end: date("2026-12-20"),
        })
    );
    let in_force = views::calendar_of(&store, &course_id("DEMO101"))
        .unwrap()
        .unwrap();
    assert_eq!(in_force.origin, CalendarOrigin::Scan);
    // Accepted with the end it was read with: the period as read, also one that the materials
    // start the day after the last class.
    accept_in_form(
        &store,
        "DEMO102",
        read_period("2026-12-11", "2026-12-22"),
        "2026-12-22",
    );
    accept_in_form(
        &store,
        "DEMO103",
        read_period("2026-12-09", "2026-12-21"),
        "2026-12-21",
    );
    assert_eq!(
        rows(&exams(&store, "2026-12-10", 30)),
        [
            row(
                "DEMO103",
                ExamPeriod,
                "2026-12-09",
                "2026-12-21",
                0,
                Running
            ),
            row(
                "DEMO102",
                ExamPeriod,
                "2026-12-11",
                "2026-12-22",
                1,
                Upcoming
            ),
            row(
                "DEMO101",
                ExamsEnd,
                "2026-12-20",
                "2026-12-20",
                10,
                Upcoming
            ),
        ]
    );
}

#[test]
fn an_exam_period_read_from_the_materials_runs_until_it_ends() {
    let store = store_with(&["DEMO101", "DEMO102"]);
    let quote = "Classes begin Tuesday, September 8, 2026.";
    accept_read(
        &store,
        "DEMO101",
        read_period("2026-12-11", "2026-12-22"),
        quote,
        CalendarChecks::default(),
    );
    // Read, not typed: a period from the day after the last class keeps its first day.
    accept_read(
        &store,
        "DEMO102",
        read_period("2026-12-09", "2026-12-20"),
        quote,
        CalendarChecks::default(),
    );
    assert_eq!(
        rows(&exams(&store, "2026-12-08", 30)),
        [
            row(
                "DEMO102",
                ExamPeriod,
                "2026-12-09",
                "2026-12-20",
                1,
                Upcoming
            ),
            row(
                "DEMO101",
                ExamPeriod,
                "2026-12-11",
                "2026-12-22",
                3,
                Upcoming
            ),
        ]
    );
    assert_eq!(
        rows(&exams(&store, "2026-12-11", 0)),
        [
            row("DEMO101", ExamPeriod, "2026-12-11", "2026-12-22", 0, Today),
            row(
                "DEMO102",
                ExamPeriod,
                "2026-12-09",
                "2026-12-20",
                0,
                Running
            ),
        ]
    );
    assert_eq!(
        rows(&exams(&store, "2026-12-21", 0)),
        [row(
            "DEMO101",
            ExamPeriod,
            "2026-12-11",
            "2026-12-22",
            0,
            Running
        )]
    );
    // Its own last day: still running.
    assert_eq!(
        rows(&exams(&store, "2026-12-22", 0)),
        [row(
            "DEMO101",
            ExamPeriod,
            "2026-12-11",
            "2026-12-22",
            0,
            Running
        )]
    );
    assert!(exams(&store, "2026-12-23", 30).is_empty());
}

#[test]
fn a_course_said_to_have_no_final_exam_shows_nothing() {
    let store = store_with(&["DEMO101"]);
    let words = "There is no final exam in this course.";
    accept_read(
        &store,
        "DEMO101",
        read_period("2026-12-11", "2026-12-22"),
        "Classes begin Tuesday, September 8, 2026.",
        CalendarChecks {
            no_final_exam: vec![evidence("DEMO101", words)],
            ..CalendarChecks::default()
        },
    );
    assert!(exams(&store, "2026-12-10", 30).is_empty());
}

#[test]
fn dates_in_doubt_ask_to_be_checked() {
    let store = store_with(&["DEMO101", "DEMO102"]);
    let quote = "Classes begin Tuesday, September 8, 2026.";
    let mut calendar = read_period("2026-12-11", "2026-12-22");
    calendar.final_exam_on = Some(date("2026-12-15"));
    accept_read(
        &store,
        "DEMO101",
        calendar,
        quote,
        CalendarChecks::default(),
    );
    assert!(!exams(&store, "2026-12-10", 30)[0].in_doubt);
    // The quoted words are gone from the syllabus: in doubt at once, without a sync.
    syllabus(
        &store,
        "DEMO101",
        "h2",
        "Classes begin Wednesday, September 9, 2026.",
    );
    let found = exams(&store, "2026-12-10", 30);
    assert_eq!(found[0].kind, FinalExam);
    assert!(found[0].in_doubt);

    // A copy of another course's dates: its end of exams may not be this course's.
    let store = store_with(&["DEMO101", "DEMO102"]);
    save_form(
        &store,
        "DEMO101",
        &form(Some("2026-12-22"), Some("2026-12-16")),
    );
    let source = views::calendar_of(&store, &course_id("DEMO101"))
        .unwrap()
        .unwrap();
    store
        .copy_calendar(&course_id("DEMO102"), &source, false, at("2026-09-22"))
        .unwrap();
    let found = exams(&store, "2026-12-10", 30);
    assert_eq!(
        rows(&found),
        [
            row(
                "DEMO101",
                FinalExam,
                "2026-12-16",
                "2026-12-16",
                6,
                Upcoming
            ),
            row(
                "DEMO102",
                ExamsEnd,
                "2026-12-22",
                "2026-12-22",
                12,
                Upcoming
            ),
        ]
    );
    assert!(!found[0].in_doubt);
    assert!(found[1].in_doubt);

    // So may a copy's exam period read from the other course's materials.
    let store = store_with(&["DEMO101", "DEMO102"]);
    accept_read(
        &store,
        "DEMO101",
        read_period("2026-12-11", "2026-12-22"),
        quote,
        CalendarChecks::default(),
    );
    let source = views::calendar_of(&store, &course_id("DEMO101"))
        .unwrap()
        .unwrap();
    store
        .copy_calendar(&course_id("DEMO102"), &source, false, at("2026-09-22"))
        .unwrap();
    let found = exams(&store, "2026-12-10", 30);
    assert_eq!(
        rows(&found),
        [
            row(
                "DEMO101",
                ExamPeriod,
                "2026-12-11",
                "2026-12-22",
                1,
                Upcoming
            ),
            row(
                "DEMO102",
                ExamPeriod,
                "2026-12-11",
                "2026-12-22",
                1,
                Upcoming
            ),
        ]
    );
    assert!(!found[0].in_doubt);
    assert!(found[1].in_doubt);
}

#[test]
fn hidden_removed_and_ended_courses_and_courses_without_a_calendar_show_nothing() {
    let store = store_with(&["DEMO101", "DEMO102", "DEMO103", "DEMO104"]);
    add_course(
        &store,
        "DEMO105",
        LmsCourseInfo {
            concluded: Some(true),
            ..LmsCourseInfo::default()
        },
    );
    for code in ["DEMO101", "DEMO102", "DEMO103", "DEMO105"] {
        save_form(&store, code, &form(Some("2026-12-22"), Some("2026-12-16")));
    }
    // DEMO104 has no calendar of its own: an exam in its deadline list isn't a row here.
    store
        .replace_events(
            SOURCE,
            &[Event {
                id: format!("{SOURCE}/assignment/1"),
                source_id: SOURCE.into(),
                course_id: Some(course_id("DEMO104")),
                kind: EventKind::Exam,
                title: "Final exam".into(),
                starts_at: Some(at("2026-12-15")),
                ends_at: None,
                due_at: None,
                url: None,
                updated_at: at("2026-12-01"),
                course_hint: None,
            }],
        )
        .unwrap();
    store
        .set_course_hidden(&course_id("DEMO102"), true)
        .unwrap();
    store
        .remove_course(
            &course_id("DEMO103"),
            RemovalReason::Other,
            false,
            false,
            at("2026-12-01"),
        )
        .unwrap();
    let found = exams(&store, "2026-12-10", 30);
    assert_eq!(
        rows(&found),
        [row(
            "DEMO101",
            FinalExam,
            "2026-12-16",
            "2026-12-16",
            6,
            Upcoming
        )]
    );
}

#[test]
fn rows_of_the_same_day_go_final_exam_exam_period_end_of_exams_then_by_code() {
    let store = store_with(&["DEMO104", "DEMO103", "DEMO102", "DEMO101"]);
    save_form(&store, "DEMO104", &form(Some("2026-12-14"), None));
    save_form(
        &store,
        "DEMO103",
        &form(Some("2026-12-22"), Some("2026-12-14")),
    );
    save_form(
        &store,
        "DEMO101",
        &form(Some("2026-12-22"), Some("2026-12-14")),
    );
    accept_read(
        &store,
        "DEMO102",
        read_period("2026-12-14", "2026-12-20"),
        "Classes begin Tuesday, September 8, 2026.",
        CalendarChecks::default(),
    );
    assert_eq!(
        rows(&exams(&store, "2026-12-10", 30)),
        [
            row(
                "DEMO101",
                FinalExam,
                "2026-12-14",
                "2026-12-14",
                4,
                Upcoming
            ),
            row(
                "DEMO103",
                FinalExam,
                "2026-12-14",
                "2026-12-14",
                4,
                Upcoming
            ),
            row(
                "DEMO102",
                ExamPeriod,
                "2026-12-14",
                "2026-12-20",
                4,
                Upcoming
            ),
            row("DEMO104", ExamsEnd, "2026-12-14", "2026-12-14", 4, Upcoming),
        ]
    );
}

#[test]
fn rows_serialise_in_snake_case() {
    let store = store_with(&["DEMO101"]);
    save_form(&store, "DEMO101", &form(Some("2026-12-22"), None));
    let value = serde_json::to_value(exams(&store, "2026-12-22", 30)).unwrap();
    assert_eq!(
        value,
        json!([{
            "course_id": course_id("DEMO101"),
            "course_code": "DEMO101",
            "course_name": "DEMO101 course",
            "kind": "exams_end",
            "starts_on": "2026-12-22",
            "ends_on": "2026-12-22",
            "days_left": 0,
            "state": "today",
            "in_doubt": false,
        }])
    );
}
