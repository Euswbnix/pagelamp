//! The course-lane facade: timeline, lifecycle, "I'm still taking this", removal snoozes and
//! confirmed dates (docs/design/v0.3-course-calendar.md §4). All data is synthetic.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use chrono::{Local, NaiveDate, TimeDelta};
use pagelamp_app::{
    App, AppErrorKind, ApplySkipReason, GivenDates, KEEP_CURRENT_DAYS, NOT_NOW_DAYS, ReplacedDates,
    SkippedCourse, keep_forever,
};
use pagelamp_core::model::*;
use pagelamp_core::secrets::MemorySecrets;
use pagelamp_core::store::Store;
use pagelamp_core::term::{CONFIRMED_DATES_KEY, COPIED_DATES_KEY};
use serde_json::json;

const SOURCE: &str = "canvas:lms.example.edu";

fn date(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
}

fn course_id(external: &str) -> String {
    format!("{SOURCE}/course/{external}")
}

/// DEMO101 (visible) and DEMO303 (hidden) on a Canvas-like source, seeded directly.
fn app_with_courses(dir: &Path) -> App {
    let app = App::open_at_with_secrets(dir.join("data"), Arc::new(MemorySecrets::new())).unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    store
        .upsert_source(&SourceRecord {
            id: SOURCE.into(),
            kind: SourceKind::Canvas,
            label: "lms.example.edu".into(),
            config: json!({ "base_url": "https://lms.example.edu" }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    for (external, code) in [("101", "DEMO101"), ("303", "DEMO303")] {
        store
            .upsert_course(&CourseUpsert {
                id: course_id(external),
                source_id: SOURCE.into(),
                external_id: external.into(),
                code: Some(code.into()),
                name: format!("Demo course {external}"),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
    }
    store.set_course_hidden(&course_id("303"), true).unwrap();
    app
}

fn term_data(app: &App, id: &str) -> CourseTermData {
    Store::open(&app.db_path())
        .unwrap()
        .course_term_data(id)
        .unwrap()
        .unwrap()
}

fn confirmed(app: &App) -> BTreeSet<String> {
    Store::open(&app.db_path())
        .unwrap()
        .setting::<BTreeSet<String>>(CONFIRMED_DATES_KEY)
        .unwrap()
        .unwrap_or_default()
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

#[test]
fn keep_course_current_has_a_facade_default_and_can_be_undone() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let id = course_id("101");

    // No dates at all: today + 120 days.
    let course = app.keep_course_current("demo101", None).unwrap();
    assert_eq!(course.id, id);
    assert_eq!(
        term_data(&app, &id).keep_current_until,
        Some(today() + TimeDelta::days(KEEP_CURRENT_DAYS))
    );
    // An explicit date wins; hidden courses are addressable by code.
    let until = today() + TimeDelta::days(30);
    app.keep_course_current("DEMO303", Some(until)).unwrap();
    assert_eq!(
        term_data(&app, &course_id("303")).keep_current_until,
        Some(until)
    );
    app.clear_keep_course_current("DEMO101").unwrap();
    assert_eq!(term_data(&app, &id).keep_current_until, None);

    let err = app.keep_course_current("NOPE999", None).unwrap_err();
    assert_eq!(err.kind, AppErrorKind::NotFound);
    // A day in the past is refused (review 4).
    let err = app
        .keep_course_current("DEMO101", Some(today() - TimeDelta::days(1)))
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Invalid);
    assert_eq!(term_data(&app, &id).keep_current_until, None);
}

#[test]
fn removal_snoozes_are_computed_by_the_facade() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    app.snooze_removal_suggestions(vec!["DEMO101".into(), "DEMO303".into()], SnoozeKind::NotNow)
        .unwrap();
    let not_now = Some(today() + TimeDelta::days(NOT_NOW_DAYS));
    assert_eq!(
        term_data(&app, &course_id("101")).removal_snoozed_until,
        not_now
    );
    assert_eq!(
        term_data(&app, &course_id("303")).removal_snoozed_until,
        not_now
    );

    app.snooze_removal_suggestions(vec!["DEMO101".into()], SnoozeKind::Keep)
        .unwrap();
    assert_eq!(keep_forever(), date("9999-12-31"));
    assert_eq!(
        term_data(&app, &course_id("101")).removal_snoozed_until,
        Some(keep_forever())
    );

    app.clear_removal_snooze(vec!["DEMO101".into()]).unwrap();
    assert_eq!(
        term_data(&app, &course_id("101")).removal_snoozed_until,
        None
    );

    // One unknown course: nothing changes (one transaction).
    let err = app
        .snooze_removal_suggestions(vec!["DEMO303".into(), "NOPE".into()], SnoozeKind::Keep)
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::NotFound);
    assert_eq!(
        term_data(&app, &course_id("303")).removal_snoozed_until,
        not_now
    );
}

#[test]
fn saving_or_confirming_student_dates_marks_them_confirmed() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let id = course_id("101");
    assert!(confirmed(&app).is_empty());

    app.set_course_term("DEMO101", Some(date("2026-09-08")), None)
        .unwrap();
    assert!(confirmed(&app).contains(&id));
    // Clearing the dates takes the course off the list again.
    app.set_course_term("DEMO101", None, None).unwrap();
    assert!(!confirmed(&app).contains(&id));

    let timeline = app.confirm_course_dates("DEMO303").unwrap();
    assert!(timeline.term.student_start.is_none());
    assert_eq!(confirmed(&app), BTreeSet::from([course_id("303")]));
    // Confirming twice changes nothing.
    app.confirm_course_dates("DEMO303").unwrap();
    assert_eq!(confirmed(&app).len(), 1);
}

#[test]
fn a_failed_read_never_drops_the_confirmed_dates() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    app.confirm_course_dates("DEMO303").unwrap();
    let raw = rusqlite::Connection::open(app.db_path()).unwrap();

    // The list can't be read while writes still work (here it is stored as a blob): saving
    // or confirming DEMO101's dates fails and writes nothing. It never replaces the list with
    // DEMO101 alone.
    raw.execute(
        "UPDATE settings SET value = CAST(value AS BLOB) WHERE key = ?1",
        [CONFIRMED_DATES_KEY],
    )
    .unwrap();
    assert!(app.confirm_course_dates("DEMO101").is_err());
    assert!(
        app.set_course_term("DEMO101", Some(date("2026-09-08")), None)
            .is_err()
    );
    assert!(app.course_timeline("DEMO303").is_err());
    raw.execute(
        "UPDATE settings SET value = CAST(value AS TEXT) WHERE key = ?1",
        [CONFIRMED_DATES_KEY],
    )
    .unwrap();
    assert_eq!(confirmed(&app), BTreeSet::from([course_id("303")]));
    // The dates weren't saved either (one transaction).
    assert_eq!(term_data(&app, &course_id("101")).user_term_start, None);

    // The settings table can't be read at all.
    raw.execute_batch("ALTER TABLE settings RENAME TO settings_away")
        .unwrap();
    assert!(app.confirm_course_dates("DEMO101").is_err());
    assert!(app.course_timeline("DEMO303").is_err());
    assert!(app.list_courses().is_err());
    raw.execute_batch("ALTER TABLE settings_away RENAME TO settings")
        .unwrap();
    assert_eq!(confirmed(&app), BTreeSet::from([course_id("303")]));

    // Another version's shape counts as an empty list: confirming starts a new one.
    raw.execute(
        "UPDATE settings SET value = '{\"ids\": 3}' WHERE key = ?1",
        [CONFIRMED_DATES_KEY],
    )
    .unwrap();
    app.course_timeline("DEMO303").unwrap();
    app.confirm_course_dates("DEMO101").unwrap();
    assert_eq!(confirmed(&app), BTreeSet::from([course_id("101")]));
}

#[test]
fn course_timeline_and_lifecycle_summary_cover_hidden_courses() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let timeline = app.course_timeline("DEMO303").unwrap();
    assert_eq!(timeline.as_of, today());

    // No dates and no activity at all: both courses are Inactive (design §8.1 rule 7) and
    // suggested for removal, the hidden one too.
    let summary = app.lifecycle_summary().unwrap();
    let ids: Vec<&str> = summary
        .courses
        .iter()
        .map(|entry| entry.course_id.as_str())
        .collect();
    assert_eq!(ids, [course_id("101"), course_id("303")]);
    assert!(summary.courses[1].hidden);
    assert!(
        summary
            .courses
            .iter()
            .all(|entry| entry.lifecycle.state == LifecycleState::Inactive)
    );
    assert_eq!(summary.suggested, [course_id("101"), course_id("303")]);
    assert!(summary.show_banner);
    assert_eq!(summary.banner_snoozed_until, None);

    // "Not now" on the banner hides it for this set of courses…
    app.snooze_lifecycle_banner().unwrap();
    let summary = app.lifecycle_summary().unwrap();
    assert!(!summary.show_banner);
    assert_eq!(
        summary.banner_snoozed_until,
        Some(today() + TimeDelta::days(NOT_NOW_DAYS))
    );
    // …"Keep" takes a course off the suggestions…
    app.snooze_removal_suggestions(vec!["DEMO101".into()], SnoozeKind::Keep)
        .unwrap();
    let summary = app.lifecycle_summary().unwrap();
    assert_eq!(summary.suggested, [course_id("303")]);
    assert!(!summary.show_banner);
    // …and a newly suggested course shows the banner again.
    let store = Store::open(&app.db_path()).unwrap();
    store
        .upsert_course(&CourseUpsert {
            id: course_id("404"),
            source_id: SOURCE.into(),
            external_id: "404".into(),
            code: Some("DEMO404".into()),
            name: "Demo course 404".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    let summary = app.lifecycle_summary().unwrap();
    assert!(summary.show_banner);
}

// ----- the courses of one session ------------------------------------------------------------

/// The host whose course codes carry a session code (the session hint is host-gated).
const SESSION_HOST: &str = "canvas:q.utoronto.ca";

fn session_id(external: &str) -> String {
    format!("{SESSION_HOST}/course/{external}")
}

/// Four courses of a Fall 2026 session on campus 7 (the third with dates from PageLamp 0.1 the
/// student never confirmed) and one on campus 8. A school calendar file holds campuses 1, 3 and
/// 5 only, so no dates shipped with PageLamp reach these courses.
fn app_with_session(dir: &Path) -> App {
    let app = App::open_at_with_secrets(dir.join("data"), Arc::new(MemorySecrets::new())).unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    store
        .upsert_source(&SourceRecord {
            id: SESSION_HOST.into(),
            kind: SourceKind::Canvas,
            label: "Session LMS".into(),
            config: json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    for (external, code) in [
        ("1", "DEM240H7 F LEC0101 20269"),
        ("2", "DEM332H7 F LEC0102 20269"),
        ("3", "DEM205H7 LEC0101 20269"),
        ("4", "DEM101H8 F LEC0101 20269"),
        ("5", "DEM310H7 F LEC0101 20269"),
    ] {
        store
            .upsert_course(&CourseUpsert {
                id: session_id(external),
                source_id: SESSION_HOST.into(),
                external_id: external.into(),
                code: Some(code.into()),
                name: format!("Demo course {external}"),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
    }
    store
        .set_course_term(&session_id("3"), Some(date("2026-09-15")), None)
        .unwrap();
    app
}

fn copied(app: &App) -> BTreeMap<String, String> {
    Store::open(&app.db_path())
        .unwrap()
        .setting(COPIED_DATES_KEY)
        .unwrap()
        .unwrap_or_default()
}

#[test]
fn the_dates_of_one_course_apply_to_the_others_of_its_session_and_undo_exactly() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    app.set_course_term(
        "DEM240H7 F LEC0101 20269",
        Some(date("2026-09-08")),
        Some(date("2026-12-08")),
    )
    .unwrap();

    // The other courses of the session: two borrow its week 1 already, one has its own dates.
    let listed = app.session_courses(&session_id("1")).unwrap();
    assert_eq!(
        (listed.session.as_deref(), listed.campus),
        (Some("20269"), Some(7))
    );
    let rows: Vec<(&str, bool, Option<NaiveDate>, TermAnchorSource)> = listed
        .courses
        .iter()
        .map(|c| (c.course_id.as_str(), c.own_dates, c.student_start, c.anchor))
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                session_id("3").as_str(),
                true,
                Some(date("2026-09-15")),
                TermAnchorSource::StudentConfirmed
            ),
            (
                session_id("5").as_str(),
                false,
                None,
                TermAnchorSource::SameSession
            ),
            (
                session_id("2").as_str(),
                false,
                None,
                TermAnchorSource::SameSession
            ),
        ]
    );
    assert_eq!(listed.courses[2].week_one_monday, Some(date("2026-09-07")));
    // A course on another campus has no other course in its session.
    let alone = app.session_courses(&session_id("4")).unwrap();
    assert_eq!(
        (alone.session.as_deref(), alone.campus),
        (Some("20269"), Some(8))
    );
    assert!(alone.courses.is_empty());

    let report = app
        .apply_course_dates_to(
            &session_id("1"),
            vec![
                session_id("2"),
                "DEM205H7 LEC0101 20269".into(),
                // Named twice: once is enough (and the undo stays exact).
                session_id("2"),
                session_id("1"),
                session_id("4"),
                "NOPE999".into(),
            ],
        )
        .unwrap();
    assert_eq!(report.applied, vec![session_id("2"), session_id("3")]);
    assert_eq!(
        report.skipped,
        vec![
            SkippedCourse {
                course_id: session_id("1"),
                reason: ApplySkipReason::FromCourse
            },
            SkippedCourse {
                course_id: session_id("4"),
                reason: ApplySkipReason::NotSameSession
            },
            SkippedCourse {
                course_id: "NOPE999".into(),
                reason: ApplySkipReason::UnknownCourse
            },
        ]
    );
    let given = Some(GivenDates {
        from: session_id("1"),
        start: Some(date("2026-09-08")),
        end: Some(date("2026-12-08")),
        calendar_id: None,
    });
    assert_eq!(
        report.replaced,
        vec![
            ReplacedDates {
                course_id: session_id("2"),
                start: None,
                end: None,
                legacy: false,
                copied_from: None,
                calendar_id: None,
                given: given.clone(),
            },
            ReplacedDates {
                course_id: session_id("3"),
                start: Some(date("2026-09-15")),
                end: None,
                legacy: true,
                copied_from: None,
                calendar_id: None,
                given: given.clone(),
            },
        ]
    );
    // Both now have the dates as their own, confirmed, and say where they came from.
    for id in [session_id("2"), session_id("3")] {
        let data = term_data(&app, &id);
        assert_eq!(
            (data.user_term_start, data.user_term_end),
            (Some(date("2026-09-08")), Some(date("2026-12-08")))
        );
        assert!(confirmed(&app).contains(&id));
        let timeline = app.course_timeline(&id).unwrap();
        assert_eq!(timeline.term.anchor, TermAnchorSource::StudentConfirmed);
        assert!(
            timeline
                .evidence_items
                .iter()
                .any(|item| item.code == "dates_copied_from"
                    && item.param("course") == Some("DEM240H7 F LEC0101 20269")),
            "{id}"
        );
    }

    // Undo puts back exactly what was there, 0.1 dates unconfirmed again.
    app.restore_course_dates(report.replaced).unwrap();
    let two = term_data(&app, &session_id("2"));
    assert_eq!((two.user_term_start, two.user_term_end), (None, None));
    let three = term_data(&app, &session_id("3"));
    assert_eq!(three.user_term_start, Some(date("2026-09-15")));
    assert_eq!(
        confirmed(&app),
        BTreeSet::from([session_id("1")]),
        "only the course the student saved"
    );
    assert!(copied(&app).is_empty());

    // A course without dates of the student's has nothing to copy.
    let report = app
        .apply_course_dates_to(&session_id("2"), vec![session_id("5")])
        .unwrap();
    assert!(report.applied.is_empty());
    assert_eq!(report.skipped[0].reason, ApplySkipReason::NoDates);
}

/// 0.1 dates the student never confirmed aren't copied: saving them first confirms them.
#[test]
fn unconfirmed_dates_are_not_copied() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let report = app
        .apply_course_dates_to(&session_id("3"), vec![session_id("2")])
        .unwrap();
    assert!(report.applied.is_empty());
    assert_eq!(report.skipped[0].reason, ApplySkipReason::DatesNotConfirmed);
    assert_eq!(term_data(&app, &session_id("2")).user_term_start, None);

    app.set_course_term(&session_id("3"), Some(date("2026-09-15")), None)
        .unwrap();
    let report = app
        .apply_course_dates_to(&session_id("3"), vec![session_id("2")])
        .unwrap();
    assert_eq!(report.applied, vec![session_id("2")]);
}

/// One transaction: a course that can't be told apart (the query matches several) stops the
/// whole copy, and nothing of it stays.
#[test]
fn a_failed_apply_changes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    app.set_course_term(&session_id("1"), Some(date("2026-09-08")), None)
        .unwrap();
    let err = app
        .apply_course_dates_to(&session_id("1"), vec![session_id("2"), "DEM".into()])
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Ambiguous, "{err:?}");
    assert_eq!(term_data(&app, &session_id("2")).user_term_start, None);
    assert!(copied(&app).is_empty());
}

/// Undo puts back a course's earlier "copied from", and leaves a course removed since alone.
#[test]
fn undo_restores_the_earlier_copy_and_skips_removed_courses() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    app.set_course_term(&session_id("1"), Some(date("2026-09-08")), None)
        .unwrap();
    app.set_course_term(&session_id("5"), Some(date("2026-09-09")), None)
        .unwrap();
    // Course 2 first gets course 1's dates, then course 5's.
    app.apply_course_dates_to(&session_id("1"), vec![session_id("2")])
        .unwrap();
    let second = app
        .apply_course_dates_to(&session_id("5"), vec![session_id("2"), session_id("3")])
        .unwrap();
    assert_eq!(
        second.replaced[0].copied_from.as_deref(),
        Some(session_id("1").as_str())
    );
    // Course 3 is removed before the undo.
    let store = Store::open(&app.db_path()).unwrap();
    store
        .remove_course(
            &session_id("3"),
            pagelamp_core::removal::RemovalReason::Other,
            false,
            false,
            chrono::Utc::now(),
        )
        .unwrap();
    let restored = app.restore_course_dates(second.replaced).unwrap();
    assert_eq!(restored, [session_id("2")]);
    assert_eq!(
        term_data(&app, &session_id("2")).user_term_start,
        Some(date("2026-09-08"))
    );
    assert_eq!(
        copied(&app).get(&session_id("2")),
        Some(&session_id("1")),
        "copied from course 1 again"
    );
    assert_eq!(
        term_data(&app, &session_id("3")).user_term_start,
        Some(date("2026-09-09")),
        "a removed course is left as it was"
    );
}

#[test]
fn saving_a_course_s_own_dates_ends_their_copied_from_line() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    app.set_course_term(&session_id("1"), Some(date("2026-09-08")), None)
        .unwrap();
    app.apply_course_dates_to(&session_id("1"), vec![session_id("2")])
        .unwrap();
    let copied_line = |app: &App| {
        app.course_timeline(&session_id("2"))
            .unwrap()
            .evidence_items
            .iter()
            .any(|item| item.code == "dates_copied_from")
    };
    assert!(copied_line(&app));
    app.set_course_term(&session_id("2"), Some(date("2026-09-09")), None)
        .unwrap();
    assert!(!copied_line(&app));
}

/// The dates form's calendar of course 1, with an exam period: what `user_term_*` mirror ends
/// with the exams.
fn dates_form(first: &str, last: &str, exams_end: Option<&str>) -> pagelamp_app::CourseDatesInput {
    pagelamp_app::CourseDatesInput {
        first_class: Some(date(first)),
        first_week_number: None,
        last_class: Some(date(last)),
        exams_end: exams_end.map(date),
        final_exam_on: None,
        no_final_exam: false,
        breaks: vec![],
        second_segment: None,
    }
}

/// A copy from a course with a calendar in force gives the others that calendar, its exam
/// period included. A course with a calendar of its own is skipped: that calendar counts its
/// weeks, so nothing is copied there and it doesn't say its dates were copied.
#[test]
fn copies_read_a_calendar_in_force_and_leave_a_course_s_own_calendar_alone() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    app.set_course_dates(
        &session_id("1"),
        Some(dates_form("2026-09-08", "2026-12-08", Some("2026-12-22"))),
    )
    .unwrap();
    app.set_course_dates(
        &session_id("5"),
        Some(dates_form("2026-09-15", "2026-12-11", None)),
    )
    .unwrap();

    let listed = app.session_courses(&session_id("1")).unwrap();
    // The course copied from has a calendar of its own: a copy takes that calendar.
    assert!(
        app.course_timeline(&session_id("1"))
            .unwrap()
            .term
            .own_calendar
    );
    assert!(
        !app.course_timeline(&session_id("2"))
            .unwrap()
            .term
            .own_calendar
    );
    let own: Vec<(&str, bool)> = listed
        .courses
        .iter()
        .map(|c| (c.course_id.as_str(), c.own_calendar))
        .collect();
    assert!(own.contains(&(session_id("5").as_str(), true)), "{own:?}");
    assert!(own.contains(&(session_id("2").as_str(), false)), "{own:?}");

    let report = app
        .apply_course_dates_to(&session_id("1"), vec![session_id("2"), session_id("5")])
        .unwrap();
    assert_eq!(report.applied, vec![session_id("2")]);
    assert_eq!(
        report.skipped,
        vec![SkippedCourse {
            course_id: session_id("5"),
            reason: ApplySkipReason::OwnCalendar,
        }]
    );
    let two = app.course_timeline(&session_id("2")).unwrap();
    assert_eq!(two.term.teaching[0].last_class, Some(date("2026-12-08")));
    assert_eq!(two.term.exams_end, Some(date("2026-12-22")));
    // In force like one of the course's own, and known as a copy.
    assert!(two.term.own_calendar && two.term.copied_calendar);
    assert_eq!(two.term.anchor, TermAnchorSource::StudentConfirmed);
    assert_eq!(two.term.anchor_origin, Some(CalendarOrigin::User));
    assert!(two.term.student_dates_confirmed);
    assert!(two.evidence_items.iter().any(|item| {
        item.code == "dates_copied_from" && item.param("course") == Some("DEM240H7 F LEC0101 20269")
    }));
    assert_eq!(
        copied(&app),
        BTreeMap::from([(session_id("2"), session_id("1"))])
    );
    let five = app.course_timeline(&session_id("5")).unwrap();
    assert_eq!(five.term.teaching[0].first_class, date("2026-09-15"));
    assert!(five.term.own_calendar && !five.term.copied_calendar);
    assert!(
        five.evidence_items
            .iter()
            .all(|item| item.code != "dates_copied_from")
    );
}

/// A course that has a calendar of its own since a copy keeps it through an undo, as a copy
/// leaves it alone: its term dates mirror that calendar.
#[test]
fn an_undo_leaves_alone_a_course_with_a_calendar_of_its_own_since() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    app.set_course_term(
        &session_id("1"),
        Some(date("2026-09-08")),
        Some(date("2026-12-08")),
    )
    .unwrap();
    let report = app
        .apply_course_dates_to(&session_id("1"), vec![session_id("2")])
        .unwrap();
    app.set_course_dates(
        &session_id("2"),
        Some(dates_form("2026-09-15", "2026-12-11", Some("2026-12-20"))),
    )
    .unwrap();
    app.restore_course_dates(report.replaced).unwrap();
    let two = app.course_timeline(&session_id("2")).unwrap();
    assert!(two.term.own_calendar);
    assert_eq!(
        (two.term.student_start, two.term.student_end),
        (Some(date("2026-09-15")), Some(date("2026-12-20")))
    );
    assert_eq!(two.term.teaching[0].first_class, date("2026-09-15"));
}

/// What a course's dates are made of, to compare before a copy and after its undo: its term
/// dates, whether they are confirmed, where they were copied from, and every calendar row.
fn dates_record(app: &App, id: &str) -> String {
    let store = Store::open(&app.db_path()).unwrap();
    let data = term_data(app, id);
    let mut statement = store
        .conn()
        .prepare(
            "SELECT id, origin, state, calendar_json, evidence_json, checks_json, manifest_json,
                    fingerprint, created_at, decided_at
             FROM course_calendars WHERE course_id = ?1 ORDER BY id",
        )
        .unwrap();
    let rows: Vec<String> = statement
        .query_map([id], |row| {
            let id: i64 = row.get(0)?;
            let texts: Vec<Option<String>> = (1..10)
                .map(|column| row.get(column))
                .collect::<Result<_, _>>()?;
            Ok(format!("{id} {texts:?}"))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    format!(
        "{:?} {:?} confirmed {} copied {:?}\n{}",
        data.user_term_start,
        data.user_term_end,
        confirmed(app).contains(id),
        copied(app).get(id),
        rows.join("\n")
    )
}

/// What the v4 data step leaves for 0.1 dates: the dates, unconfirmed, and a `legacy` row.
fn migrated_dates(app: &App, id: &str, start: &str, end: &str) {
    let store = Store::open(&app.db_path()).unwrap();
    store
        .set_course_term(id, Some(date(start)), Some(date(end)))
        .unwrap();
    let calendar = pagelamp_core::calendar::legacy_calendar(date(start), Some(date(end)));
    store
        .conn()
        .execute(
            "INSERT INTO course_calendars
                 (course_id, origin, state, calendar_json, evidence_json, checks_json,
                  manifest_json, fingerprint, created_at, decided_at)
             VALUES (?1, 'legacy', 'accepted', ?2, '[]', '{}', '[]', 'legacy',
                     '2026-09-01T00:00:00Z', '2026-09-01T00:00:00Z')",
            [id, &serde_json::to_string(&calendar).unwrap()],
        )
        .unwrap();
}

/// A calendar in force is copied whole, whatever its shape: two parts, a break that skips a
/// week, one the weeks count, "Week 0", no last day of classes. The other course then counts
/// exactly the same weeks, and an undo leaves nothing of it.
#[test]
fn a_calendar_is_copied_whole() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let reading_week = |numbered| pagelamp_app::BreakInput {
        kind: BreakKind::ReadingWeek,
        start: date("2026-10-26"),
        end: date("2026-10-30"),
        numbered,
        label: None,
    };
    let plain = || dates_form("2026-09-08", "2026-12-08", None);
    let two_parts = pagelamp_app::CourseDatesInput {
        second_segment: Some(pagelamp_app::SegmentInput {
            first_class: date("2027-01-05"),
            last_class: Some(date("2027-04-06")),
            restart_numbering: false,
            first_week_number: None,
        }),
        ..plain()
    };
    let with_break = |numbered| pagelamp_app::CourseDatesInput {
        breaks: vec![reading_week(numbered)],
        exams_end: Some(date("2026-12-22")),
        final_exam_on: None,
        no_final_exam: false,
        ..plain()
    };
    let open_ended = pagelamp_app::CourseDatesInput {
        last_class: None,
        ..plain()
    };
    // A schedule from "Week 0", as a scan or a reading can propose it.
    let mut week_zero =
        pagelamp_core::calendar::legacy_calendar(date("2026-09-08"), Some(date("2026-12-08")));
    week_zero.segments[0].first_week_number = 0;
    let untouched = dates_record(&app, &session_id("2"));
    for form in [
        Some(two_parts),
        Some(with_break(false)),
        Some(with_break(true)),
        Some(open_ended),
        None,
    ] {
        match form {
            Some(form) => {
                app.set_course_dates(&session_id("1"), Some(form)).unwrap();
            }
            None => {
                Store::open(&app.db_path())
                    .unwrap()
                    .set_student_calendar(&session_id("1"), Some(&week_zero), chrono::Utc::now())
                    .unwrap();
            }
        }
        assert!(!app.session_courses(&session_id("1")).unwrap().copy_refused);
        let report = app
            .apply_course_dates_to(&session_id("1"), vec![session_id("2")])
            .unwrap();
        assert_eq!(report.applied, vec![session_id("2")]);
        let one = app.course_timeline(&session_id("1")).unwrap().term;
        let two = app.course_timeline(&session_id("2")).unwrap().term;
        assert_eq!(two.teaching, one.teaching);
        assert_eq!(two.breaks, one.breaks);
        assert_eq!(two.exams_end, one.exams_end);
        assert_eq!(two.week_one_monday, one.week_one_monday);
        assert_eq!(two.anchor_confidence, Confidence::High);
        app.restore_course_dates(report.replaced).unwrap();
        assert_eq!(dates_record(&app, &session_id("2")), untouched);
    }
}

/// A calendar without a first day of classes counts no weeks (nothing in PageLamp makes one):
/// a copy from it is refused, nothing changes, and the session's list says so beforehand.
#[test]
fn a_calendar_without_classes_isn_t_copied() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let mut empty = pagelamp_core::calendar::legacy_calendar(date("2026-09-08"), None);
    empty.segments.clear();
    Store::open(&app.db_path())
        .unwrap()
        .set_student_calendar(&session_id("1"), Some(&empty), chrono::Utc::now())
        .unwrap();
    assert!(app.session_courses(&session_id("1")).unwrap().copy_refused);
    let before = dates_record(&app, &session_id("2"));
    let err = app
        .apply_course_dates_to(&session_id("1"), vec![session_id("2")])
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Invalid);
    assert!(err.message.contains("no first day of classes"), "{err:?}");
    assert_eq!(dates_record(&app, &session_id("2")), before);
}

/// Dates that start later than the term (the student joined late) stay in their course, whether
/// they are a calendar that says so or a first day the posted weeks put later: the session's list
/// says it beforehand, and a copy skips every course. A first day in week 1 is copied again.
#[test]
fn dates_that_start_late_stay_in_their_course() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let empty = dates_record(&app, &session_id("2"));
    let dates = |first: &str, number| pagelamp_app::CourseDatesInput {
        first_week_number: Some(number),
        ..dates_form(first, "2026-12-08", None)
    };
    let late = |from: &str| app.session_courses(&session_id(from)).unwrap().starts_late;
    let copy = |from: &str, to: &str| {
        app.apply_course_dates_to(&session_id(from), vec![session_id(to)])
            .unwrap()
    };
    let refused = |from: &str, to: &str| {
        assert!(late(from));
        let report = copy(from, to);
        assert_eq!((report.applied, report.replaced), (vec![], vec![]));
        let skipped = SkippedCourse {
            course_id: session_id(to),
            reason: ApplySkipReason::StartsLate,
        };
        assert_eq!(report.skipped, vec![skipped]);
        assert_eq!(dates_record(&app, &session_id(to)), empty);
    };
    let given = |from: &str, to: &str| {
        assert!(!late(from));
        let report = copy(from, to);
        assert_eq!(report.applied, vec![session_id(to)]);
        app.restore_course_dates(report.replaced).unwrap();
        assert_eq!(dates_record(&app, &session_id(to)), empty);
    };

    assert!(!late("1"), "no dates of its own");
    app.set_course_dates(&session_id("1"), Some(dates("2026-09-21", 3)))
        .unwrap();
    refused("1", "2");
    app.set_course_dates(&session_id("1"), Some(dates("2026-09-08", 1)))
        .unwrap();
    given("1", "2");

    // A plain first day in courses the school calendar covers, and weekly posts that number the
    // term's weeks from September 8.
    let store = Store::open(&app.db_path()).unwrap();
    for (external, code) in [("6", "DEM332H5 F LEC0101"), ("7", "DEM240H5 F LEC0101")] {
        store
            .upsert_course(&CourseUpsert {
                id: session_id(external),
                source_id: SESSION_HOST.into(),
                external_id: external.into(),
                code: Some(format!("{code} 20269")),
                name: format!("Demo course {external}"),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
    }
    for week in 1..=5u32 {
        let posted = date("2026-09-08") + TimeDelta::days(7 * (i64::from(week) - 1));
        store
            .upsert_material(&MaterialUpsert {
                id: format!("{SESSION_HOST}/file/w{week}"),
                course_id: session_id("6"),
                module_id: None,
                kind: MaterialKind::File,
                title: format!("Week {week} slides.pdf"),
                url: None,
                local_path: None,
                mime: None,
                published_at: Some(posted.and_hms_opt(15, 0, 0).unwrap().and_utc()),
                week_hint: Some(week),
            })
            .unwrap();
    }
    app.set_course_term(&session_id("6"), Some(date("2026-09-21")), None)
        .unwrap();
    let term = app.course_timeline(&session_id("6")).unwrap().term;
    assert_eq!(term.teaching[0].first_week_number, 3, "{term:?}");
    refused("6", "7");
    app.set_course_term(&session_id("6"), Some(date("2026-09-08")), None)
        .unwrap();
    given("6", "7");
}

/// Undoing a copied calendar puts a course back exactly: plain dates, a last day alone, the
/// calendar the update from 0.1 made of unchecked dates, and an earlier copy.
#[test]
fn undoing_a_copied_calendar_puts_every_kind_of_dates_back_exactly() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    for (external, first) in [("1", "2026-09-08"), ("5", "2026-09-14")] {
        app.set_course_dates(
            &session_id(external),
            Some(dates_form(first, "2026-12-08", Some("2026-12-22"))),
        )
        .unwrap();
    }
    let target = session_id("2");
    let copy_and_undo = |from: &str| {
        let before = dates_record(&app, &target);
        let report = app
            .apply_course_dates_to(&session_id(from), vec![target.clone()])
            .unwrap();
        assert_eq!(report.applied, vec![target.clone()]);
        let term = app.course_timeline(&target).unwrap().term;
        let source = app.course_timeline(&session_id(from)).unwrap().term;
        assert_eq!(term.teaching, source.teaching, "over {before}");
        assert_eq!(term.exams_end, Some(date("2026-12-22")));
        app.restore_course_dates(report.replaced).unwrap();
        assert_eq!(dates_record(&app, &target), before);
    };
    copy_and_undo("1");
    app.set_course_term(&target, Some(date("2026-09-15")), Some(date("2026-12-11")))
        .unwrap();
    copy_and_undo("1");
    app.set_course_term(&target, None, Some(date("2026-12-11")))
        .unwrap();
    copy_and_undo("1");
    // An earlier copy: copied dates aren't a calendar of the course's own, so they are offered
    // and replaced like any others.
    app.apply_course_dates_to(&session_id("1"), vec![target.clone()])
        .unwrap();
    let listed = app.session_courses(&session_id("5")).unwrap();
    let row = listed
        .courses
        .iter()
        .find(|c| c.course_id == target)
        .unwrap();
    assert!(row.own_dates && !row.own_calendar);
    copy_and_undo("5");
    assert_eq!(copied(&app).get(&target), Some(&session_id("1")));
    app.set_course_term(&target, None, None).unwrap();

    // 0.1 dates the student never checked, and the calendar made of them.
    let target = session_id("3");
    migrated_dates(&app, &target, "2026-09-15", "2026-12-11");
    let before = dates_record(&app, &target);
    let report = app
        .apply_course_dates_to(&session_id("1"), vec![target.clone()])
        .unwrap();
    assert!(report.replaced[0].legacy);
    assert!(report.replaced[0].calendar_id.is_some());
    assert_eq!(
        app.course_timeline(&target).unwrap().term.teaching[0].first_class,
        date("2026-09-08")
    );
    app.restore_course_dates(report.replaced).unwrap();
    assert_eq!(dates_record(&app, &target), before);
    let term = app.course_timeline(&target).unwrap().term;
    assert!(!term.student_dates_confirmed);
    assert_eq!(term.anchor_origin, Some(CalendarOrigin::Legacy));
}

/// Plain dates take the place of a copied calendar, copied over it or saved there: the dates
/// given last count the weeks. Undoing the copy brings the copied calendar back.
#[test]
fn plain_dates_take_the_place_of_a_copied_calendar() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let target = session_id("2");
    app.set_course_dates(
        &session_id("1"),
        Some(dates_form("2026-09-08", "2026-12-08", Some("2026-12-22"))),
    )
    .unwrap();
    app.set_course_term(
        &session_id("5"),
        Some(date("2026-09-14")),
        Some(date("2026-12-11")),
    )
    .unwrap();
    app.apply_course_dates_to(&session_id("1"), vec![target.clone()])
        .unwrap();
    let before = dates_record(&app, &target);

    let report = app
        .apply_course_dates_to(&session_id("5"), vec![target.clone()])
        .unwrap();
    let first_class = |app: &App| {
        let term = app.course_timeline(&target).unwrap().term;
        (term.teaching[0].first_class, term.own_calendar)
    };
    assert_eq!(first_class(&app), (date("2026-09-14"), false));
    app.restore_course_dates(report.replaced).unwrap();
    assert_eq!(dates_record(&app, &target), before);

    app.set_course_term(&target, Some(date("2026-09-21")), None)
        .unwrap();
    assert_eq!(first_class(&app), (date("2026-09-21"), false));
    assert!(!copied(&app).contains_key(&target));
}

/// A syllabus a scan reads dates from, with rows that show how its weeks are counted.
const SYLLABUS: &str = "Classes begin September 15, 2026. The last class is on December 8, 2026. \
    Office hours are posted on the course page every week, and the late policy and the \
    grading scheme are in the outline. Bring questions to tutorials.\n\
    Week 2 (September 22): Topic 2\nWeek 13 (December 8): Topic 13";

/// Gives a course of the session a syllabus page with `text` (or replaces it).
fn add_syllabus(app: &App, external: &str, text: &str) {
    let material = format!("{SESSION_HOST}/syllabus/{external}");
    let store = Store::open(&app.db_path()).unwrap();
    store
        .upsert_material(&MaterialUpsert {
            id: material.clone(),
            course_id: session_id(external),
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
    let hash = format!("hash of {} letters", text.len());
    store
        .set_text_state(&material, TextStatus::Ok, None, Some(&hash))
        .unwrap();
    store
        .replace_chunks(
            &material,
            &[Chunk {
                material_id: material.clone(),
                ord: 0,
                locator: None,
                text: text.into(),
            }],
        )
        .unwrap();
}

/// A calendar PageLamp doubts (here: a date it was read from is gone from the syllabus) is
/// copied with the doubt: the listing says so beforehand, and the copy counts weeks at Medium
/// until the student saves the dates in that course.
#[test]
fn a_copy_carries_the_doubt_about_its_calendar() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let (source, target) = (session_id("2"), session_id("5"));
    add_syllabus(&app, "2", SYLLABUS);
    let proposal = app.scan_course_calendar(&source).unwrap().unwrap();
    app.accept_calendar_proposal(proposal.id, None).unwrap();
    let term = |id: &str| app.course_timeline(id).unwrap().term;
    let copy = || {
        app.apply_course_dates_to(&source, vec![target.clone()])
            .unwrap()
    };
    assert!(!app.session_courses(&source).unwrap().copy_in_doubt);
    let sure = copy();
    assert_eq!(term(&target).anchor_confidence, Confidence::High);
    app.restore_course_dates(sure.replaced).unwrap();

    add_syllabus(
        &app,
        "2",
        "This term's dates will be announced. Office hours are posted on the course page.",
    );
    assert_eq!(term(&source).anchor_confidence, Confidence::Medium);
    assert!(app.session_courses(&source).unwrap().copy_in_doubt);
    copy();
    let copied_term = term(&target);
    assert_eq!(copied_term.teaching, term(&source).teaching);
    assert_eq!(copied_term.anchor_confidence, Confidence::Medium);
    // The copy is in doubt as a source too.
    assert!(app.session_courses(&target).unwrap().copy_in_doubt);

    let saved = dates_form("2026-09-15", "2026-12-11", None);
    app.set_course_dates(&target, Some(saved)).unwrap();
    assert_eq!(term(&target).anchor_confidence, Confidence::High);
    assert!(!app.session_courses(&target).unwrap().copy_in_doubt);
}

/// Adds two courses of a campus whose calendar has a reading week (October 26-30) to the session.
fn add_courses_of_a_known_campus(app: &App) -> (String, String) {
    let store = Store::open(&app.db_path()).unwrap();
    for (external, code) in [
        ("61", "DEM361H5 F LEC0101 20269"),
        ("62", "DEM362H5 F LEC0101 20269"),
    ] {
        store
            .upsert_course(&CourseUpsert {
                id: session_id(external),
                source_id: SESSION_HOST.into(),
                external_id: external.into(),
                code: Some(code.into()),
                name: format!("Demo course {external}"),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
    }
    (session_id("61"), session_id("62"))
}

/// A course that has classes in the school's reading week, by its own schedule: the calendar read
/// from it misses no break. One accepted before the school's weeks were known may: a copy of it
/// is in doubt, and the student can say in either course that the dates are right.
#[test]
fn a_calendar_that_may_miss_a_break_is_copied_in_doubt_and_can_be_confirmed() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let (source, target) = add_courses_of_a_known_campus(&app);
    let mut outline = String::from(
        "The first class is on September 9, 2026.\nThe last class is on December 2, 2026.\n",
    );
    // Sentences: a row with a class in the reading week would leave nothing in doubt.
    for week in 0..13 {
        let on = date("2026-09-09") + TimeDelta::weeks(week);
        let line = format!("In week {} ({}): Topic.\n", week + 1, on.format("%B %-d"));
        outline.push_str(&line);
    }
    add_syllabus(&app, "61", &outline);
    let proposal = app.scan_course_calendar(&source).unwrap().unwrap();
    assert!(proposal.calendar.breaks.is_empty() && proposal.passing);
    app.accept_calendar_proposal(proposal.id, None).unwrap();
    let copy_in_doubt = |id: &str| app.session_courses(id).unwrap().copy_in_doubt;
    assert!(!copy_in_doubt(&source));
    // Nothing to confirm.
    let accepted = || {
        Store::open(&app.db_path())
            .unwrap()
            .accepted_calendar(&source)
    };
    app.confirm_course_calendar(&source).unwrap();
    let row = accepted().unwrap().unwrap();
    assert_eq!(row.id, proposal.id);

    // As it was stored before.
    let mut checks = row.checks.clone();
    assert!(checks.school_weeks_known);
    checks.school_weeks_known = false;
    let store = Store::open(&app.db_path()).unwrap();
    store.set_calendar_checks(row.id, &checks).unwrap();
    assert!(copy_in_doubt(&source));
    app.apply_course_dates_to(&source, vec![target.clone()])
        .unwrap();
    let term = |id: &str| app.course_timeline(id).unwrap().term;
    assert_eq!(term(&target).teaching, term(&source).teaching);
    assert_eq!(term(&target).anchor_confidence, Confidence::Medium);
    assert!(copy_in_doubt(&target));

    for id in [&source, &target] {
        app.confirm_course_calendar(id).unwrap();
        assert!(!copy_in_doubt(id));
        assert_eq!(term(id).anchor_confidence, Confidence::High);
    }
    assert_ne!(accepted().unwrap().unwrap().id, proposal.id);
}

/// A copied calendar takes a course out of the syllabi offered for reading, like one of its own;
/// the undo brings the offer back.
#[test]
fn a_course_with_a_copied_calendar_is_not_offered_for_reading() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let target = session_id("2");
    add_syllabus(&app, "2", SYLLABUS);
    // Current whatever the day this test runs on.
    app.keep_course_current(&target, None).unwrap();
    let offered = || -> Vec<String> {
        let offers = app.syllabus_reading_offers().unwrap();
        offers.into_iter().map(|offer| offer.course_id).collect()
    };
    assert_eq!(offered(), [target.as_str()]);
    app.set_course_dates(
        &session_id("1"),
        Some(dates_form("2026-09-08", "2026-12-08", None)),
    )
    .unwrap();
    let report = app
        .apply_course_dates_to(&session_id("1"), vec![target.clone()])
        .unwrap();
    assert!(offered().is_empty());
    app.restore_course_dates(report.replaced).unwrap();
    assert_eq!(offered(), [target.as_str()]);
}

/// An undo touches only a course that still holds that very copy: dates saved, cleared or copied
/// there since stay, whether the copy was a calendar or two dates, and whatever it replaced.
#[test]
fn an_undo_leaves_alone_a_course_whose_dates_changed_since_the_copy() {
    for with_calendar in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_session(temp.path());
        let (first, last) = (date("2026-09-08"), date("2026-12-08"));
        if with_calendar {
            let form = dates_form("2026-09-08", "2026-12-08", None);
            app.set_course_dates(&session_id("1"), Some(form)).unwrap();
        } else {
            app.set_course_term(&session_id("1"), Some(first), Some(last))
                .unwrap();
        }
        app.set_course_term(&session_id("5"), Some(date("2026-09-14")), None)
            .unwrap();
        let target = session_id("2");
        type Change<'a> = &'a dyn Fn();
        let saved = || {
            app.set_course_term(&target, Some(date("2026-09-21")), None)
                .unwrap();
        };
        // The same dates, now the student's own there.
        let saved_again = || {
            app.set_course_term(&target, Some(first), Some(last))
                .unwrap();
        };
        let cleared = || {
            app.set_course_term(&target, None, None).unwrap();
        };
        let copied_again = || {
            app.apply_course_dates_to(&session_id("5"), vec![target.clone()])
                .unwrap();
        };
        let changes: [Change<'_>; 4] = [&saved, &saved_again, &cleared, &copied_again];
        for (n, change) in changes.into_iter().enumerate() {
            for with_0_1_dates in [false, true] {
                app.set_course_dates(&target, None).unwrap();
                if with_0_1_dates {
                    migrated_dates(&app, &target, "2026-09-15", "2026-12-11");
                }
                let report = app
                    .apply_course_dates_to(&session_id("1"), vec![target.clone()])
                    .unwrap();
                assert_eq!(report.applied, vec![target.clone()]);
                change();
                let since = dates_record(&app, &target);
                let restored = app.restore_course_dates(report.replaced).unwrap();
                assert!(restored.is_empty());
                assert_eq!(
                    dates_record(&app, &target),
                    since,
                    "calendar {with_calendar}, change {n}, 0.1 dates {with_0_1_dates}"
                );
            }
        }
    }
}

/// A copied calendar says nothing about the course's own materials: a scan still proposes what
/// its syllabus says, and accepting that gives the course a calendar of its own.
#[test]
fn a_copied_calendar_doesn_t_stop_a_scan_of_the_course_s_own_syllabus() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let target = session_id("2");
    add_syllabus(&app, "2", SYLLABUS);
    app.set_course_dates(
        &session_id("1"),
        Some(dates_form("2026-09-08", "2026-12-08", Some("2026-12-22"))),
    )
    .unwrap();
    app.apply_course_dates_to(&session_id("1"), vec![target.clone()])
        .unwrap();

    let proposal = app
        .scan_course_calendar(&target)
        .unwrap()
        .expect("the syllabus's own dates");
    assert_eq!(
        proposal.calendar.segments[0].first_class,
        date("2026-09-15")
    );
    assert!(copied(&app).contains_key(&target), "nothing changes yet");
    app.accept_calendar_proposal(proposal.id, None).unwrap();
    assert!(!copied(&app).contains_key(&target));
    let listed = app.session_courses(&session_id("1")).unwrap();
    assert!(
        listed
            .courses
            .iter()
            .any(|c| c.course_id == target && c.own_calendar)
    );
}

/// Saved in the dates form, a copied calendar becomes the course's own: it no longer says where
/// it came from, another copy leaves it alone, and so does undoing the first one.
#[test]
fn a_copied_calendar_saved_again_is_the_course_s_own() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let target = session_id("2");
    let form = || dates_form("2026-09-08", "2026-12-08", Some("2026-12-22"));
    app.set_course_dates(&session_id("1"), Some(form()))
        .unwrap();
    let report = app
        .apply_course_dates_to(&session_id("1"), vec![target.clone()])
        .unwrap();
    app.set_course_dates(&target, Some(form())).unwrap();
    assert!(copied(&app).is_empty());
    let own = dates_record(&app, &target);
    let again = app
        .apply_course_dates_to(&session_id("1"), vec![target.clone()])
        .unwrap();
    assert_eq!(again.skipped[0].reason, ApplySkipReason::OwnCalendar);
    app.restore_course_dates(report.replaced).unwrap();
    assert_eq!(dates_record(&app, &target), own);
}

/// The dates form keeps a calendar's "Week 0": saved with it, read back and saved again, the
/// weeks stay the same. Without a number the first week is week 1 (also from a shell that
/// doesn't know the field), and a number no course can have is refused.
#[test]
fn the_dates_form_keeps_a_calendar_s_week_zero() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let one = session_id("1");
    let form = |first_week_number| pagelamp_app::CourseDatesInput {
        first_week_number,
        ..dates_form("2026-09-08", "2026-12-08", None)
    };
    let save = |dates| {
        let view = app.set_course_dates(&one, Some(dates)).unwrap();
        view.accepted.unwrap().calendar.segments[0].first_week_number
    };
    assert_eq!(save(form(Some(0))), 0);
    let term = app.course_timeline(&one).unwrap().term;
    assert_eq!(term.week_one_monday, Some(date("2026-09-14")));
    // As a form sends back what it was filled with.
    assert_eq!(save(form(Some(term.teaching[0].first_week_number))), 0);
    assert_eq!(save(form(None)), 1);
    let old: pagelamp_app::CourseDatesInput = serde_json::from_value(json!({
        "first_class": "2026-09-08", "last_class": null, "exams_end": null, "breaks": [],
        "second_segment": null
    }))
    .unwrap();
    assert_eq!(old.first_week_number, None);
    let err = app
        .set_course_dates(&one, Some(form(Some(37))))
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Invalid);
    assert!(
        err.message.contains("higher than a course can have"),
        "{err:?}"
    );
}

/// A second part's own number comes back as it was too: "Week 0" again in January, or a number
/// other than the one after the first part's last week. Without one, the numbering choice
/// decides, also for a shell that doesn't know the field.
#[test]
fn the_dates_form_keeps_a_second_part_s_first_week_number() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let one = session_id("1");
    let form = |first_week_number, restart_numbering| pagelamp_app::CourseDatesInput {
        second_segment: Some(pagelamp_app::SegmentInput {
            first_class: date("2027-01-11"),
            last_class: Some(date("2027-04-12")),
            restart_numbering,
            first_week_number,
        }),
        ..dates_form("2026-09-08", "2026-12-08", None)
    };
    for number in [0, 13] {
        for restart in [false, true] {
            app.set_course_dates(&one, Some(form(Some(number), restart)))
                .unwrap();
            let term = app.course_timeline(&one).unwrap().term;
            assert_eq!(term.teaching[1].first_week_number, number);
        }
    }
    for (restart, number) in [(true, 1), (false, 15)] {
        let mut sent = serde_json::to_value(form(None, restart)).unwrap();
        let second = sent["second_segment"].as_object_mut().unwrap();
        second.remove("first_week_number");
        let old = serde_json::from_value(sent).unwrap();
        app.set_course_dates(&one, Some(old)).unwrap();
        let term = app.course_timeline(&one).unwrap().term;
        assert_eq!(term.teaching[1].first_week_number, number);
    }
}

/// An undo kept by a shell from before `calendar_id` and `given` still reads. It doesn't say
/// what the copy gave, so it changes nothing.
#[test]
fn replaced_dates_without_a_calendar_id_read_as_none() {
    let old: ReplacedDates = serde_json::from_value(json!({
        "course_id": session_id("2"), "start": null, "end": null, "legacy": false,
        "copied_from": null
    }))
    .unwrap();
    assert_eq!((old.calendar_id, &old.given), (None, &None));
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    app.set_course_term(&session_id("2"), Some(date("2026-09-08")), None)
        .unwrap();
    let before = dates_record(&app, &session_id("2"));
    app.restore_course_dates(vec![old]).unwrap();
    assert_eq!(dates_record(&app, &session_id("2")), before);
}

/// Undoing a copy puts back the course's earlier "copied from" only while that course is still
/// there: a course gone meanwhile isn't written back into the record.
#[test]
fn an_undo_doesn_t_bring_back_a_copied_from_course_that_is_gone() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    for external in ["1", "5"] {
        app.set_course_term(
            &session_id(external),
            Some(date("2026-09-08")),
            Some(date("2026-12-08")),
        )
        .unwrap();
    }
    app.apply_course_dates_to(&session_id("1"), vec![session_id("2")])
        .unwrap();
    let second = app
        .apply_course_dates_to(&session_id("5"), vec![session_id("2")])
        .unwrap();
    assert_eq!(
        second.replaced[0].copied_from.as_deref(),
        Some(session_id("1").as_str())
    );
    // Course 1 goes (its source no longer lists it) before the undo.
    let keep: Vec<String> = ["2", "3", "4", "5"].into_iter().map(session_id).collect();
    Store::open(&app.db_path())
        .unwrap()
        .prune_courses(SESSION_HOST, &keep)
        .unwrap();
    app.restore_course_dates(second.replaced).unwrap();
    assert!(!copied(&app).contains_key(&session_id("2")));
}

/// A course with 0.1 dates the student never checked is restored as it was (its migrated
/// `legacy` calendar stays one): after remove, purge and restore it still lends nothing, it
/// has no calendar of its own, and its dates can't be copied before they are confirmed.
#[test]
fn a_restored_unchecked_0_1_course_lends_and_copies_nothing() {
    use pagelamp_core::removal::RemovalReason;

    let temp = tempfile::tempdir().unwrap();
    let app = app_with_session(temp.path());
    let one = session_id("1");
    migrated_dates(&app, &one, "2026-09-08", "2026-12-08");
    let store = Store::open(&app.db_path()).unwrap();
    let now = chrono::Utc::now();
    store
        .remove_course(&one, RemovalReason::Other, false, false, now)
        .unwrap();
    store.purge_course(&one, now, false).unwrap();
    // The sync a restore runs brings the course row back, then its settings.
    store
        .upsert_course(&CourseUpsert {
            id: one.clone(),
            source_id: SESSION_HOST.into(),
            external_id: "1".into(),
            code: Some("DEM240H7 F LEC0101 20269".into()),
            name: "Demo course 1".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    store.apply_restored_settings(&one, now).unwrap();
    drop(store);

    let restored = app.course_timeline(&one).unwrap();
    assert!(!restored.term.own_calendar);
    assert!(!restored.term.student_dates_confirmed);
    let two = app.course_timeline(&session_id("2")).unwrap();
    assert_ne!(two.term.anchor, TermAnchorSource::SameSession);
    let report = app
        .apply_course_dates_to(&one, vec![session_id("2")])
        .unwrap();
    assert_eq!(
        report.skipped,
        vec![SkippedCourse {
            course_id: session_id("2"),
            reason: ApplySkipReason::DatesNotConfirmed,
        }]
    );
    assert!(report.applied.is_empty());
}
