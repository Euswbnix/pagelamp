//! Calendar entries from a real feed, through a sync, to what PageLamp makes of them: which are
//! deadlines and which are classes. The kinds are never set by hand here. Synthetic data only; no
//! run leaves this computer.

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use pagelamp_app::{App, SyncRequest};
use pagelamp_core::calendar::candidates::CandidateSignals;
use pagelamp_core::calendar::reading::reading_inputs;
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
    store
        .upsert_course(&CourseUpsert {
            id: format!("{FOLDER}/course/DEMO101"),
            source_id: FOLDER.into(),
            external_id: "DEMO101".into(),
            code: Some("DEMO101".into()),
            name: "Intro to Demo Studies".into(),
            term_start: Some(day(-14)),
            term_end: Some(day(90)),
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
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
