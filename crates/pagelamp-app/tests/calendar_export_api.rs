//! Export to a calendar app through the facade: the file is written where the student chose,
//! and PageLamp's own calendar feed reader reads it back as it was. Synthetic data only.

use std::sync::Arc;

use chrono::{Local, SubsecRound, TimeDelta, Utc};
use pagelamp_app::{App, AppErrorKind, CalendarExportOptions};
use pagelamp_core::model::*;
use pagelamp_core::secrets::MemorySecrets;
use pagelamp_core::store::Store;
use serde_json::json;

const SOURCE: &str = "canvas:lms.example.edu";

/// DEMO101 with an essay due in three days, a quiz in five (an hour long) and a study plan
/// task in two.
fn app_in(dir: &std::path::Path) -> App {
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
    let course = format!("{SOURCE}/course/101");
    store
        .upsert_course(&CourseUpsert {
            id: course.clone(),
            source_id: SOURCE.into(),
            external_id: "101".into(),
            code: Some("DEMO101".into()),
            name: "Demo Studies".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    let now = Utc::now().trunc_subsecs(0);
    let event = |id: &str, title: &str, kind, days| Event {
        id: format!("{SOURCE}/{id}"),
        source_id: SOURCE.into(),
        course_id: Some(course.clone()),
        kind,
        title: title.into(),
        starts_at: None,
        ends_at: None,
        due_at: Some(now + TimeDelta::days(days)),
        url: Some(format!(
            "https://lms.example.edu/courses/101/assignments/{id}"
        )),
        updated_at: now,
        course_hint: None,
    };
    let quiz = Event {
        starts_at: Some(now + TimeDelta::days(5)),
        ends_at: Some(now + TimeDelta::days(5) + TimeDelta::hours(1)),
        due_at: None,
        ..event("quiz", "Quiz 2", EventKind::QuizDue, 5)
    };
    store
        .replace_events(
            SOURCE,
            &[
                event("essay", "Essay, draft; part 1", EventKind::AssignmentDue, 3),
                quiz,
            ],
        )
        .unwrap();
    let today = Local::now().date_naive();
    store
        .save_study_plan(&StudyPlan {
            horizon_start: today,
            horizon_end: today + TimeDelta::days(7),
            items: vec![StudyPlanItem {
                date: today + TimeDelta::days(2),
                course_id: Some("DEMO101".into()),
                title: "Outline the essay".into(),
                description: None,
                material_ids: Vec::new(),
                minutes: Some(40),
                done: false,
            }],
            notes: None,
        })
        .unwrap();
    app
}

#[test]
fn the_saved_file_reads_back_as_it_was() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_in(temp.path());
    let path = temp.path().join("PageLamp.ics");
    let export = app
        .save_calendar_ics(&path, &CalendarExportOptions::default())
        .unwrap();
    assert_eq!(
        (export.deadlines, export.exams, export.plan_tasks),
        (2, 0, 1)
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text, export.ics);
    // What the preview gives is the same file (but for when it was made).
    let preview = app.calendar_ics(&CalendarExportOptions::default()).unwrap();
    let without_stamps = |ics: &str| {
        ics.split("\r\n")
            .filter(|line| !line.starts_with("DTSTAMP:") && !line.starts_with("SEQUENCE:"))
            .collect::<Vec<_>>()
            .join("\r\n")
    };
    assert_eq!(without_stamps(&preview.ics), without_stamps(&text));

    let store = Store::open(&app.db_path()).unwrap();
    let mut events = pagelamp_local::parse_ical("ical:read-back", &text, &[]).unwrap();
    events.sort_by_key(|event| event.when());
    let titles: Vec<&str> = events.iter().map(|event| event.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "DEMO101: Outline the essay (40 min)",
            "DEMO101: Essay, draft; part 1",
            "DEMO101: Quiz 2",
        ]
    );
    let stored = store
        .list_events(
            Utc::now() - TimeDelta::days(1),
            Utc::now() + TimeDelta::days(9),
            None,
        )
        .unwrap();
    let essay = stored
        .iter()
        .find(|e| e.title.starts_with("Essay"))
        .unwrap();
    let quiz = stored.iter().find(|e| e.title == "Quiz 2").unwrap();
    assert_eq!(events[1].due_at, essay.due_at);
    assert_eq!(events[1].url.as_deref(), essay.url.as_deref());
    assert_eq!(
        (events[2].starts_at, events[2].ends_at),
        (quiz.starts_at, quiz.ends_at)
    );
    // An all-day task: due at the end of its day, where the student is.
    let task_day = Local::now().date_naive() + TimeDelta::days(2);
    assert_eq!(
        events[0].due_at.unwrap().with_timezone(&Local).date_naive(),
        task_day
    );
}

#[test]
fn a_file_that_cant_be_written_is_an_error_and_leaves_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_in(temp.path());
    let missing = temp.path().join("no such folder").join("PageLamp.ics");
    let err = app
        .save_calendar_ics(&missing, &CalendarExportOptions::default())
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Internal);
    assert!(
        err.message
            .starts_with("The calendar file couldn't be saved")
    );
    assert!(!missing.exists());
}
