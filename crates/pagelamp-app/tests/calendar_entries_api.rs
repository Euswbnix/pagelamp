//! Calendar entries from a real feed, through a sync, to what PageLamp makes of them: which are
//! deadlines and which are classes. The kinds are never set by hand here. Synthetic data only; no
//! run leaves this computer.

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Duration, Local, NaiveDate, SubsecRound, Utc};
use pagelamp_app::ai::{BackendRef, ModelChoice, StudyPlanRequest, WeeklyNoteOptions};
use pagelamp_app::{App, ReminderKind, RemoveOptions, SyncRequest};
use pagelamp_core::ai::{AiFeature, Effort, ProviderRow};
use pagelamp_core::calendar::candidates::CandidateSignals;
use pagelamp_core::calendar::reading::reading_inputs;
use pagelamp_core::dates::{start_of_day, time_zone};
use pagelamp_core::model::*;
use pagelamp_core::secrets::MemorySecrets;
use pagelamp_core::store::Store;
use pagelamp_core::views::AsOf;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const FOLDER: &str = "folder:demo";

fn day(offset: i64) -> NaiveDate {
    Local::now().date_naive() + Duration::days(offset)
}

/// 15:00 UTC on the day `offset` days from now: the same day for every student in the Americas.
fn at(offset: i64) -> DateTime<Utc> {
    day(offset).and_hms_opt(15, 0, 0).unwrap().and_utc()
}

/// DEMO101 in a course folder, in classes for two weeks.
fn app_with_a_course(dir: &Path) -> App {
    app_with_courses(dir, &["DEMO101"])
}

/// Courses in a course folder, in classes for two weeks.
fn app_with_courses(dir: &Path, codes: &[&str]) -> App {
    let app = App::open_at_with_secrets(dir.join("data"), Arc::new(MemorySecrets::new())).unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    store
        .upsert_source(&SourceRecord {
            id: FOLDER.into(),
            kind: SourceKind::Folder,
            label: "Demo courses".into(),
            config: json!({ "path": "/demo/courses" }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    for code in codes {
        store
            .upsert_course(&CourseUpsert {
                id: format!("{FOLDER}/course/{code}"),
                source_id: FOLDER.into(),
                external_id: (*code).into(),
                code: Some((*code).into()),
                name: "Intro to Demo Studies".into(),
                term_start: Some(day(-14)),
                term_end: Some(day(90)),
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
    }
    app
}

/// One entry of a feed: at one moment, or `minutes` long.
fn entry(uid: &str, title: &str, when: DateTime<Utc>, minutes: i64) -> String {
    let end = when + Duration::minutes(minutes);
    let stamp = |at: DateTime<Utc>| at.format("%Y%m%dT%H%M%SZ").to_string();
    format!(
        "BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:{title}\r\nEND:VEVENT\r\n",
        stamp(when),
        stamp(end)
    )
}

/// Adds the feed of `entries` and syncs it.
async fn sync_feed(app: &App, entries: &[String]) -> (MockServer, String) {
    let server = MockServer::start().await;
    let feed = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Demo//EN\r\n{}END:VCALENDAR\r\n",
        entries.concat()
    );
    Mock::given(method("GET"))
        .and(path("/feed.ics"))
        .respond_with(ResponseTemplate::new(200).set_body_string(feed))
        .mount(&server)
        .await;
    let address = format!("{}/feed.ics", server.uri());
    let source = app.add_ical_source(&address, None).await.unwrap();
    app.sync_source(&source.id, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    (server, source.id)
}

/// Canvas's feed has a course's work and perhaps its classes. The first class of a course is
/// checked against the dates its syllabus gives: a lab that is due or an exam isn't one.
#[tokio::test]
async fn a_lab_or_an_exam_in_the_feed_is_not_the_first_class() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let work = [
        entry("event-assignment-1", "Lab 1 [DEMO101]", at(-9), 0),
        entry(
            "event-assignment-override-2",
            "Essai 1 [DEMO101]",
            at(-5),
            0,
        ),
        entry("event-calendar-event-3", "Midterm 1 [DEMO101]", at(-3), 60),
    ];
    let lecture = entry("event-calendar-event-4", "Lecture 3 [DEMO101]", at(-2), 60);
    let first_class = || {
        let store = Store::open(&app.db_path()).unwrap();
        let course = store.resolve_course("DEMO101").unwrap();
        let signals = CandidateSignals::default();
        let inputs = reading_inputs(&store, &course, AsOf::now_local(), &signals).unwrap();
        inputs.checks.first_class_event
    };
    let (_server, source) = sync_feed(&app, &work).await;
    let kinds: Vec<EventKind> = app
        .list_deadlines(Some("DEMO101"), 1, 30)
        .unwrap()
        .iter()
        .map(|d| d.event.kind)
        .collect();
    let due = EventKind::AssignmentDue;
    assert_eq!(kinds, [due, due, EventKind::Exam]);
    assert_eq!(first_class(), None);

    app.remove_source(&source).unwrap();
    sync_feed(&app, &[&work[..], &[lecture]].concat()).await;
    assert_eq!(first_class(), Some(day(-2)));
}

/// A local model for plans and notes that answers every call with `answer`.
async fn with_local_model(app: &App, answer: serde_json::Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "models": [{ "name": "local-model" }] })),
        )
        .mount(&server)
        .await;
    let lines = [
        json!({"model": "local-model", "created_at": "2026-09-29T10:00:00Z",
               "message": {"role": "assistant", "content": answer.to_string()}, "done": false}),
        json!({"model": "local-model", "created_at": "2026-09-29T10:00:01Z",
               "message": {"role": "assistant", "content": ""}, "done": true,
               "done_reason": "stop", "prompt_eval_count": 300, "eval_count": 80}),
    ];
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/x-ndjson")
                .set_body_string(body),
        )
        .mount(&server)
        .await;
    Store::open(&app.db_path())
        .unwrap()
        .insert_model_provider(&ProviderRow {
            id: "ollama".into(),
            preset: "ollama".into(),
            label: "Ollama".into(),
            wire: "ollama_native".into(),
            base_url: server.uri(),
            created_at: Utc::now().trunc_subsecs(0),
            last_probe_json: None,
        })
        .unwrap();
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    for feature in [AiFeature::WeeklyNote, AiFeature::StudyPlan] {
        let choice = ModelChoice {
            backend: backend.clone(),
            model: "local-model".into(),
            effort: Effort::Lowest,
        };
        app.set_feature_model(feature, Some(choice)).unwrap();
    }
    let version = app
        .ai_status()
        .unwrap()
        .backends
        .iter()
        .find(|b| b.backend == backend)
        .unwrap()
        .disclosure
        .version;
    app.acknowledge_ai_disclosure(&backend, version).unwrap();
    server
}

/// What a plan (of 7 days) and a note send of the courses: the text between the tags, of each.
async fn sent(app: &App) -> [String; 2] {
    let answer = json!({
        "note": "A quiet week.", "focus": [],
        "tasks": [{"title": "Go over the notes", "course_id": null, "material_ids": [],
                   "minutes": 30, "date": null, "reason": null}]
    });
    let server = with_local_model(app, answer).await;
    let request = StudyPlanRequest {
        horizon_days: Some(7),
        ..StudyPlanRequest::default()
    };
    // What becomes of the answer doesn't matter here: only what was sent.
    let _ = app.generate_study_plan(request, "plan", |_| {}).await;
    let options = WeeklyNoteOptions::default();
    let _ = app.write_weekly_note("note", options, |_| {}).await;
    let requests = server.received_requests().await.unwrap();
    let texts: Vec<String> = requests
        .iter()
        .filter(|request| request.url.path() != "/api/tags")
        .map(|request| {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            let messages = body["messages"].as_array().unwrap();
            let texts = messages.iter().filter_map(|m| m["content"].as_str());
            texts.collect::<Vec<_>>().join("\n")
        })
        .filter(|text| text.contains("<course_structure>"))
        .collect();
    let is_plan = |text: &&String| text.contains("\nThe plan: ");
    let plan = texts.iter().find(is_plan).expect("a plan's request");
    let note = texts.iter().find(|text| !is_plan(text));
    [plan.clone(), note.expect("a note's request").clone()]
}

/// "Tuesday, 2026-12-22, 10:00", as the computer's clock shows `when`.
fn told(when: DateTime<Utc>) -> String {
    when.with_timezone(&Local)
        .format("%A, %Y-%m-%d, %H:%M")
        .to_string()
}

/// From a feed to the text that is sent: work to hand in stands in a plan and a note by whatever
/// name the calendar has for it, and a lecture doesn't.
#[tokio::test]
async fn work_in_a_feed_is_in_what_a_plan_and_a_note_send() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let lecture = "The assignment is due next week";
    let with_text = entry("event-calendar-event-4", "Lecture 3 [DEMO101]", at(3), 60)
        .replace("SUMMARY:", &format!("DESCRIPTION:{lecture}\r\nSUMMARY:"));
    let entries = [
        entry("event-assignment-1", "Essay 1 [DEMO101]", at(2), 0),
        entry("another-platform-2", "Essay 2 [DEMO101]", at(4), 0),
        with_text,
    ];
    let _feed = sync_feed(&app, &entries).await;
    for text in sent(&app).await {
        let list = format!(
            ":\n- {}: Essay 1 (assignment_due)\n- {}: Essay 2 (calendar_entry)\n",
            told(at(2)),
            told(at(4))
        );
        assert!(text.contains(&list), "{text}");
        assert!(!text.contains("Lecture 3"), "{text}");
    }
}

/// A Canvas with DEMO101, whose planner answers with `items`.
async fn sync_canvas(app: &App, items: serde_json::Value) -> MockServer {
    let server = MockServer::start().await;
    let courses = json!([{"id": 101, "name": "Intro to Demo Studies", "course_code": "DEMO101",
        "workflow_state": "available", "start_at": at(-14).to_rfc3339(),
        "end_at": at(90).to_rfc3339(), "time_zone": "America/Toronto"}]);
    for (at, body) in [
        ("/users/self", json!({"id": 1, "name": "Demo Student"})),
        (
            "/users/self/profile",
            json!({"id": 1, "name": "Demo Student"}),
        ),
        ("/courses", courses),
        ("/planner/items", items),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/api/v1{at}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    // A course with nothing else in it.
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .with_priority(10)
        .mount(&server)
        .await;
    let source = app
        .add_canvas_source(&server.uri(), "demo-not-a-real-token")
        .await
        .unwrap();
    app.sync_source(&source.id, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    server
}

fn planner_item(kind: &str, id: u32, title: &str, when: DateTime<Utc>) -> serde_json::Value {
    let course = (kind != "planner_note").then_some(101);
    json!({"plannable_id": id, "plannable_type": kind, "course_id": course,
        "plannable_date": when.to_rfc3339(), "plannable": {"id": id, "title": title}})
}

/// From Canvas's planner to the text that is sent: a midterm that is only in the course's calendar,
/// with nothing to hand in. The student's own notes there aren't sent.
#[tokio::test]
async fn an_exam_in_canvas_s_calendar_is_in_what_a_plan_and_a_note_send() {
    let temp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    let later = at(5) + Duration::hours(1);
    let mut note_for_the_course = planner_item("planner_note", 4, "Ask for an extension", later);
    note_for_the_course["course_id"] = json!(101);
    let items = json!([
        planner_item("calendar_event", 1, "Midterm 1", at(3)),
        planner_item("calendar_event", 2, "Lecture 8", at(4)),
        planner_item("planner_note", 3, "Buy a lab coat", at(5)),
        // Put under the course, and a page the course wants read by then.
        note_for_the_course,
        planner_item("wiki_page", 5, "Read chapter 4", at(6)),
    ]);
    let _canvas = sync_canvas(&app, items).await;
    let titles: Vec<String> = app
        .list_deadlines(None, 7, 0)
        .unwrap()
        .into_iter()
        .map(|d| d.event.title)
        .collect();
    let seen = [
        "Midterm 1",
        "Lecture 8",
        "Buy a lab coat",
        "Ask for an extension",
        "Read chapter 4",
    ];
    assert_eq!(titles, seen, "the student sees all of them");
    for text in sent(&app).await {
        let line = format!("\n- {}: Midterm 1 (exam)\n", told(at(3)));
        assert!(text.contains(&line), "{text}");
        assert!(text.contains(": Read chapter 4 (planner_item)\n"), "{text}");
        for absent in ["Lecture 8", "lab coat", "extension"] {
            assert!(!text.contains(absent), "{absent}: {text}");
        }
    }
}

/// From a feed that names no course to the text that is sent: its deadlines are told, and that no
/// course is linked to them.
#[tokio::test]
async fn deadlines_of_no_course_are_in_what_a_plan_and_a_note_send() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let entries = [
        entry("1", "Assignment 1 is due", at(2), 0),
        entry("event-assignment-2", "Lab 3", at(4), 0),
        entry("3", "Pick up the parcel", at(5), 0),
    ];
    let _feed = sync_feed(&app, &entries).await;
    for text in sent(&app).await {
        let heading =
            "No course is linked to these entries of the student's calendar:\nDeadlines from ";
        let (_, block) = text.split_once(heading).expect("the block");
        let list = format!(
            ":\n- {}: Assignment 1 is due (assignment_due)\n- {}: Lab 3 (assignment_due)\n",
            told(at(2)),
            told(at(4))
        );
        assert!(block.contains(&list), "{text}");
        assert!(!text.contains("parcel"), "{text}");
    }
}

/// What a student keeps in the calendar for themselves. Canvas says it: an entry of its planner or
/// its feed that names no course is theirs. Another calendar doesn't, so there the title counts,
/// and not what only the description says.
#[tokio::test]
async fn the_student_s_own_entries_are_not_sent() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let described = |entry: String, text: &str| {
        entry.replace("SUMMARY:", &format!("DESCRIPTION:{text}\r\nSUMMARY:"))
    };
    let whole_day = format!(
        "BEGIN:VEVENT\r\nUID:4\r\nDTSTART;VALUE=DATE:{}\r\nSUMMARY:Dentist\r\nEND:VEVENT\r\n",
        day(3).format("%Y%m%d")
    );
    let entries = [
        entry("event-calendar-event-1", "Blood test", at(2), 30),
        entry("event-calendar-event-2", "Eye exam", at(2), 0),
        entry("event-calendar-event-3", "Quiz 4 [DEMO404 F]", at(3), 60),
        described(whole_day, "Payment due at the desk"),
        described(entry("5", "Therapy", at(3), 0), "Submit the form first"),
        entry("6", "Chemistry exam", at(4), 120),
    ];
    let _feed = sync_feed(&app, &entries).await;
    let own = |id, title| {
        let mut item = planner_item("calendar_event", id, title, at(5));
        item["course_id"] = json!(null);
        item
    };
    let items = json!([
        own(7, "Driving test"),
        own(8, "Submit the visa form"),
        planner_item("calendar_event", 9, "Midterm 1", at(5)),
    ]);
    let _canvas = sync_canvas(&app, items).await;
    let listed = app.list_deadlines(None, 7, 0).unwrap();
    assert_eq!(listed.len(), 9, "the student sees all of them");
    for text in sent(&app).await {
        let heading = "No course is linked to these entries of the student's calendar:\n";
        let (courses, block) = text.split_once(heading).expect("the block");
        let list = format!(
            ":\n- {}: Quiz 4 (quiz_due)\n- {}: Chemistry exam (exam)\n",
            told(at(3)),
            told(at(4))
        );
        assert!(block.contains(&list), "{text}");
        assert!(courses.contains(": Midterm 1 (exam)\n"), "{text}");
        for own in [
            "Blood test",
            "Eye exam",
            "Dentist",
            "Therapy",
            "Driving test",
            "visa form",
        ] {
            assert!(!text.contains(own), "{own}: {text}");
        }
    }
}

/// An entry of Canvas's feed is in the calendar that its address names, whatever the student typed
/// in brackets behind it.
#[tokio::test]
async fn canvas_s_feed_says_whose_an_entry_is_in_its_address() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let in_calendar = |context: &str, n: u32, title: &str| {
        let url = format!(
            "URL:https://lms.example.edu/calendar?include_contexts={context}&month=10&year=2026#{n}"
        );
        entry(&format!("event-calendar-event-{n}"), title, at(3), 60)
            .replace("SUMMARY:", &format!("{url}\r\nSUMMARY:"))
    };
    let entries = [
        in_calendar("user_7", 1, "Eye exam"),
        in_calendar("user_7", 2, "Blood test [left]"),
        in_calendar("user_7", 3, "Quiz myself [DEMO101]"),
        in_calendar("course_101", 4, "Midterm 1 [DEMO101 [2026F]]"),
        in_calendar("course_101", 5, "Midterm 2"),
        in_calendar("course_section_9", 6, "Midterm 3"),
        in_calendar("group_4", 7, "Midterm 4"),
        in_calendar("account_1", 8, "Midterm 5"),
        // An address that doesn't say it: the brackets do.
        in_calendar("", 9, "Midterm 6"),
        in_calendar("", 10, "Midterm 7 [DEMO404]"),
    ];
    let _feed = sync_feed(&app, &entries).await;
    assert_eq!(app.list_deadlines(None, 7, 0).unwrap().len(), 10);
    for text in sent(&app).await {
        let heading = "No course is linked to these entries of the student's calendar:\n";
        let (courses, block) = text.split_once(heading).expect("the block");
        assert!(courses.contains(": Midterm 1 (exam)\n"), "{text}");
        for n in [2, 3, 4, 5, 7] {
            assert!(
                block.contains(&format!(": Midterm {n} (exam)\n")),
                "{n}: {text}"
            );
        }
        for absent in ["Eye exam", "Blood test", "Quiz myself", "Midterm 6"] {
            assert!(!text.contains(absent), "{absent}: {text}");
        }
    }
}

/// Canvas's codes have more in them than a calendar writes, and a folder's less; a code can be an
/// ordinary word, and a course can have none.
#[tokio::test]
async fn a_hidden_course_is_known_by_its_code_or_its_name() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path(), &["DEMO202", "Math", "DEMO404"]);
    let store = Store::open(&app.db_path()).unwrap();
    for (n, code, name) in [
        (
            "1",
            Some("DEMO101H1 F LEC0101 20269"),
            "Intro to Demo Studies",
        ),
        ("2", Some("DEMO202H1 F LEC0101 20269"), "Demo Methods"),
        ("3", None, "Organic Chemistry"),
        ("4", Some("AB 12"), "Demo Systems"),
    ] {
        store
            .upsert_course(&CourseUpsert {
                id: format!("{FOLDER}/course/{n}"),
                source_id: FOLDER.into(),
                external_id: n.into(),
                code: code.map(Into::into),
                name: name.into(),
                term_start: Some(day(-14)),
                term_end: Some(day(90)),
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
    }
    // Last year's folder of a course that Canvas has this year.
    for hidden in ["1", "3", "4", "DEMO202", "Math"] {
        store
            .set_course_hidden(&format!("{FOLDER}/course/{hidden}"), true)
            .unwrap();
    }
    let left_out = [
        "DEMO101: Quiz 1",
        "DEMO101H1: Quiz 2",
        "Quiz 3 (demo 101)",
        "Organic Chemistry: Quiz 4",
        "Math: Quiz 5",
        "Quiz 6 (AB 12)",
    ];
    let listed = [
        "DEMO202: Quiz 7",
        "DEMO202H1: Quiz 8",
        "Math exam",
        "Organic Chemistry exam",
        "DEMO404 and DEMO101: Quiz 9",
    ];
    let entries: Vec<String> = left_out
        .iter()
        .chain(&listed)
        .enumerate()
        .map(|(n, title)| entry(&n.to_string(), title, at(3), 0))
        .collect();
    let _feed = sync_feed(&app, &entries).await;
    for text in sent(&app).await {
        for absent in left_out {
            assert!(!text.contains(absent), "{absent}: {text}");
        }
        for title in listed {
            assert!(text.contains(title), "{title}: {text}");
        }
    }
}

/// A course the student hid or removed is left out of plans and notes, also where its calendar
/// isn't linked to it: after the feed is read again, and where only the title names it.
#[tokio::test]
async fn entries_of_a_hidden_or_removed_course_are_not_sent() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path(), &["DEMO101", "DEMO202", "DEMO303", "DEMO404"]);
    let entries = [
        // The feed has the full code where the folder has the short one.
        entry("1", "Quiz 1 [DEMO101H1 F LEC0101]", at(2), 0),
        entry("2", "DEMO101: Quiz 2", at(2), 0),
        entry("3", "Quiz 3 (demo 202)", at(3), 0),
        entry("4", "DEMO303: Quiz 4", at(3), 0),
        entry("5", "DEMO1011: Quiz 5", at(4), 0),
        entry("6", "Quiz 6 (DEMO303 and DEMO202)", at(4), 0),
        entry("7", "Quiz 7 [Section 2 of DEMO202]", at(4), 0),
    ];
    let (_feed, source) = sync_feed(&app, &entries).await;
    let options = RemoveOptions {
        reason: None,
        keep_downloaded_files: false,
        purge_now: false,
        delete_pre_update_backup: false,
    };
    app.remove_courses(vec!["DEMO101".into()], options)
        .await
        .unwrap();
    app.set_course_hidden("DEMO202", true).unwrap();
    app.sync_source(&source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    for text in sent(&app).await {
        for absent in ["Quiz 1", "Quiz 2", "Quiz 3", "Quiz 7"] {
            assert!(!text.contains(absent), "{absent}: {text}");
        }
        for listed in ["DEMO303: Quiz 4", "DEMO1011: Quiz 5", "Quiz 6"] {
            assert!(text.contains(listed), "{listed}: {text}");
        }
    }
}

/// An all-day entry of Canvas's calendar is told with its day only: Canvas gives it the midnight
/// its day begins with, and PageLamp stores the end of that day.
#[tokio::test]
async fn an_all_day_entry_of_canvas_s_calendar_has_no_time() {
    let temp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    let zone = time_zone("America/Toronto").unwrap();
    let mut whole_day = planner_item("calendar_event", 1, "Assignment 2 due", at(3));
    whole_day["plannable_date"] = json!(start_of_day(day(3), &zone).to_rfc3339());
    whole_day["plannable"]["all_day"] = json!(true);
    let timed = planner_item("calendar_event", 2, "Assignment 3 due", at(4));
    let _canvas = sync_canvas(&app, json!([whole_day, timed])).await;
    for text in sent(&app).await {
        let list = format!(
            "\n- {}: Assignment 2 due (assignment_due)\n- {}: Assignment 3 due (assignment_due)\n",
            day(3).format("%A, %Y-%m-%d"),
            told(at(4))
        );
        assert!(text.contains(&list), "{text}");
    }
}

/// The titles of `calendar_titles.rs` at work: an exam or a quiz held in a class is reminded of,
/// a break, a help session and a class about a test aren't.
#[tokio::test]
async fn only_what_is_due_is_reminded_of() {
    let temp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    let soon = (Utc::now() + Duration::hours(20)).trunc_subsecs(0);
    let due = [
        "Midterm 1 - Lecture Hall 3",
        "Tutorial quiz 3",
        "Peer review due",
    ];
    let not_due = [
        "Midterm Break - No Classes",
        "Homework help session",
        "Class 12: t-test",
    ];
    let titles = || due.iter().chain(&not_due).enumerate();
    let items: Vec<_> = titles()
        .map(|(n, title)| planner_item("calendar_event", n as u32, title, soon))
        .collect();
    let _canvas = sync_canvas(&app, json!(items)).await;
    let entries: Vec<String> = titles()
        .map(|(n, title)| entry(&n.to_string(), &format!("{title} [DEMO101]"), soon, 60))
        .collect();
    let _feed = sync_feed(&app, &entries).await;
    let reminders = app.due_reminders(Utc::now()).unwrap().into_iter();
    let mut reminded: Vec<String> = reminders
        .filter(|r| r.kind == ReminderKind::DeadlineSoon)
        .filter_map(|r| r.title)
        .collect();
    reminded.sort_unstable();
    let mut twice: Vec<&str> = due.iter().chain(&due).copied().collect();
    twice.sort_unstable();
    assert_eq!(reminded, twice, "from Canvas and from the feed");
}

/// An entry an earlier version kept as a class gets its kind at the next sync, as the same event:
/// it is reminded of for the first time then, and once.
#[tokio::test]
async fn an_entry_whose_kind_changes_is_reminded_of_once() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let due = (Utc::now() + Duration::hours(20)).trunc_subsecs(0);
    let entries = [entry("event-assignment-1", "Lab 3 [DEMO101]", due, 0)];
    let (_feed, source) = sync_feed(&app, &entries).await;
    let reminded = || -> Vec<String> {
        let reminders = app.due_reminders(Utc::now()).unwrap();
        let soon = reminders.into_iter();
        soon.filter(|r| r.kind == ReminderKind::DeadlineSoon)
            .map(|r| r.id)
            .collect()
    };
    let now = reminded();
    assert_eq!(now.len(), 1);
    // As it was stored before.
    let store = Store::open(&app.db_path()).unwrap();
    let stored = app.list_deadlines(None, 2, 0).unwrap().remove(0).event;
    let before = Event {
        kind: EventKind::ClassEvent,
        ..stored.clone()
    };
    store.replace_events(&source, &[before]).unwrap();
    assert!(reminded().is_empty());
    let sync = || async {
        app.sync_source(&source, SyncRequest::default(), |_| {})
            .await
            .unwrap()
    };
    sync().await;
    let again = app.list_deadlines(None, 2, 0).unwrap().remove(0).event;
    assert_eq!((&again.id, again.kind), (&stored.id, stored.kind));
    assert_eq!(reminded(), now);
    app.mark_reminders_shown(&now).unwrap();
    sync().await;
    assert!(reminded().is_empty());
}
