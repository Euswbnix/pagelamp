//! After an update, stored texts are read once more (`pagelamp_core::read_again`). Temporary data
//! dirs, in-memory secrets and a local stand-in for Canvas; synthetic data only.

use std::path::Path;
use std::sync::Arc;

use chrono::{Datelike, Local, NaiveDate, TimeDelta, Utc};
use pagelamp_app::{App, AutoSyncTrigger, SyncRequest};
use pagelamp_core::model::{Chunk, Material};
use pagelamp_core::read_again::READ_AGAIN_KEY;
use pagelamp_core::secrets::MemorySecrets;
use pagelamp_core::store::Store;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Never this computer's Trash.
struct NoTrash;

impl pagelamp_app::trash::FileTrash for NoTrash {
    fn trash(&self, _: &Path) -> Result<(), String> {
        Err("no Trash in these tests".into())
    }
}

fn open(data: &Path) -> App {
    let app =
        App::open_at_with_secrets(data.to_path_buf(), Arc::new(MemorySecrets::new())).unwrap();
    app.set_trash(Arc::new(NoTrash));
    app
}

fn store(data: &Path) -> Store {
    Store::open(&data.join("pagelamp.db")).unwrap()
}

/// Twelve weeks from the Monday four weeks ago.
fn weeks() -> Vec<(usize, String)> {
    let today = Local::now().date_naive();
    let monday = today - TimeDelta::days(i64::from(today.weekday().num_days_from_monday()) + 28);
    let day = |n: i64| {
        (monday + TimeDelta::weeks(n))
            .format("%B %-d, %Y")
            .to_string()
    };
    (1..).zip((0..12).map(day)).collect()
}

/// A course page with the schedule in a table.
fn schedule() -> String {
    let row = |(n, day): &(usize, String)| {
        format!("<tr><td>{n}</td><td>{day}</td><td>Glaze {n}</td></tr>")
    };
    let rows: String = weeks().iter().map(row).collect();
    format!("<p>Our plan</p><table><tr><th>Week</th><th>Date</th><th>Topic</th></tr>{rows}</table>")
}

/// What an earlier version stored of it: a line for each cell.
fn old_text() -> String {
    let row = |(n, day): &(usize, String)| format!("{n}\n{day}\nGlaze {n}");
    let rows: Vec<String> = weeks().iter().map(row).collect();
    format!("Our plan\n\nWeek\nDate\nTopic\n{}", rows.join("\n"))
}

/// A Canvas with DEMO101: a page with the schedule, and one that the calendar doesn't read.
async fn canvas(server: &MockServer, schedule_answers: ResponseTemplate) {
    server.reset().await;
    let get = |at: &str, answer: ResponseTemplate| {
        Mock::given(method("GET"))
            .and(path(format!("/api/v1{at}")))
            .respond_with(answer)
    };
    let body = |body: Value| ResponseTemplate::new(200).set_body_json(body);
    for mock in [
        get(
            "/users/self",
            body(json!({"id": 1, "name": "Demo Student"})),
        ),
        get(
            "/courses",
            body(json!([{"id": 101, "name": "Ceramics", "course_code": "DEMO101"}])),
        ),
        get(
            "/courses/101/tabs",
            body(json!([{"id": "home"}, {"id": "modules"}, {"id": "pages"}])),
        ),
        get("/courses/101/modules", body(json!([]))),
        get("/courses/101/assignments", body(json!([]))),
        get(
            "/courses/101/pages",
            body(json!([page(1, "schedule", None), page(2, "slips", None)])),
        ),
        get("/courses/101/pages/schedule", schedule_answers),
        get("/courses/101/pages/slips", body(slips())),
        get("/announcements", body(json!([]))),
        get("/planner/items", body(json!([]))),
    ] {
        mock.mount(server).await;
    }
}

fn page(id: u32, slug: &str, body: Option<String>) -> Value {
    let title = match slug {
        "schedule" => "Course schedule",
        _ => "About slips",
    };
    json!({"page_id": id, "url": slug, "title": title, "published": true,
        "updated_at": "2026-01-05T12:00:00Z", "body": body})
}

fn slips() -> Value {
    let table =
        "<table><tr><td>Slip</td><td>Water</td></tr><tr><td>A</td><td>40%</td></tr></table>";
    page(2, "slips", Some(table.into()))
}

fn readable() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(page(1, "schedule", Some(schedule())))
}

/// The pages the server was asked for since its last reset.
async fn pages_asked_for(server: &MockServer) -> Vec<String> {
    let requests = server.received_requests().await.unwrap();
    let paths = requests
        .iter()
        .map(|request| request.url.path().to_string());
    paths
        .filter_map(|path| Some(path.strip_prefix("/api/v1/courses/101/pages/")?.to_string()))
        .collect()
}

fn materials(data: &Path) -> Vec<Material> {
    let store = store(data);
    let course = store.list_all_courses().unwrap().remove(0);
    store.list_materials(&course.id).unwrap()
}

fn text_of(data: &Path, title: &str) -> String {
    let found = materials(data).into_iter().find(|m| m.title == title);
    let chunks = store(data).get_chunks(&found.unwrap().id, 0, None).unwrap();
    let texts: Vec<String> = chunks.into_iter().map(|chunk| chunk.text).collect();
    texts.join("\n\n")
}

/// Leave the data folder as a version without rows would have: another text of the schedule with the
/// same content hash, no list, no proposals, and the last sync 13 hours ago.
fn as_before_the_update(data: &Path) {
    let store = store(data);
    for material in materials(data) {
        let text = match material.title.as_str() {
            "About slips" => "Slip\nWater\nA\n40%".to_string(),
            _ => old_text(),
        };
        let chunk = Chunk {
            material_id: material.id.clone(),
            ord: 0,
            locator: None,
            text,
        };
        store.replace_chunks(&material.id, &[chunk]).unwrap();
    }
    store.remove_setting(READ_AGAIN_KEY).unwrap();
    for source in store.list_sources().unwrap() {
        let at = Utc::now() - TimeDelta::hours(13);
        store.record_sync(&source.id, at, None).unwrap();
    }
    let raw = rusqlite::Connection::open(data.join("pagelamp.db")).unwrap();
    raw.execute("DELETE FROM course_calendars", []).unwrap();
}

/// The first day of classes that waits for the student's answer.
fn proposed(data: &Path) -> Option<NaiveDate> {
    let store = store(data);
    let course = store.list_all_courses().unwrap().remove(0);
    let rows = store.calendar_proposals(&course.id).unwrap();
    rows.first()?.calendar.segments.first()?.first_class.into()
}

fn automatic(trigger: AutoSyncTrigger) -> SyncRequest {
    SyncRequest {
        automatic: Some(trigger),
        ..SyncRequest::default()
    }
}

const ROW: &str = "\tGlaze 1\n2\t";

/// The schedule's page is asked for once more, in the first sync that reads the course: not in one
/// that nobody is there for. Until then the old text gives no card.
#[tokio::test]
async fn a_page_of_the_calendar_is_read_once_more_when_the_student_is_there() {
    let server = MockServer::start().await;
    canvas(&server, readable()).await;
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let app = open(&data);
    app.add_canvas_source(&server.uri(), "demo-not-a-real-token")
        .await
        .unwrap();
    assert!(
        app.sync_all(SyncRequest::default(), |_| {})
            .await
            .unwrap()
            .ok
    );
    assert!(text_of(&data, "Course schedule").contains(ROW));
    let first_class = proposed(&data);
    assert!(first_class.is_some());
    as_before_the_update(&data);

    canvas(&server, readable()).await;
    let unattended = automatic(AutoSyncTrigger::Unattended);
    let light = app.sync_all(unattended, |_| {}).await.unwrap();
    assert!(light.ok && light.results.len() == 1, "{light:?}");
    assert_eq!(pages_asked_for(&server).await, Vec::<String>::new());
    assert_eq!(text_of(&data, "Course schedule"), old_text());
    assert_eq!(proposed(&data), None);
    let list: Value = store(&data).setting(READ_AGAIN_KEY).unwrap().unwrap();
    let tries: Vec<&Value> = list["materials"].as_object().unwrap().values().collect();
    assert_eq!(tries, [&json!(0)], "a light sync is no try");

    let attended = automatic(AutoSyncTrigger::Attended);
    let full = app.sync_all(attended.clone(), |_| {}).await.unwrap();
    assert!(full.ok && full.results.len() == 1, "{full:?}");
    assert_eq!(pages_asked_for(&server).await, ["schedule"]);
    assert!(text_of(&data, "Course schedule").contains(ROW));
    assert!(
        !text_of(&data, "About slips").contains('\t'),
        "not read again"
    );
    assert_eq!(proposed(&data), first_class);
    assert!(store(&data).text_to_read_again().unwrap().is_empty());

    // Once: the next sync leaves the unchanged page alone.
    canvas(&server, readable()).await;
    assert!(
        app.sync_all(SyncRequest::default(), |_| {})
            .await
            .unwrap()
            .ok
    );
    assert_eq!(pages_asked_for(&server).await, Vec::<String>::new());
}

/// A page that can't be had keeps its course waiting for two syncs, not for ever.
#[tokio::test]
async fn a_page_that_cannot_be_read_again_leaves_the_list() {
    let server = MockServer::start().await;
    canvas(&server, readable()).await;
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let app = open(&data);
    app.add_canvas_source(&server.uri(), "demo-not-a-real-token")
        .await
        .unwrap();
    assert!(
        app.sync_all(SyncRequest::default(), |_| {})
            .await
            .unwrap()
            .ok
    );
    as_before_the_update(&data);

    let mut waits = Vec::new();
    for _ in 0..3 {
        canvas(&server, ResponseTemplate::new(403)).await;
        assert!(
            app.sync_all(SyncRequest::default(), |_| {})
                .await
                .unwrap()
                .ok
        );
        let asked = pages_asked_for(&server).await.len();
        let listed = store(&data).text_to_read_again().unwrap().len();
        waits.push((asked, listed, proposed(&data).is_some()));
    }
    assert_eq!(text_of(&data, "Course schedule"), old_text());
    assert_eq!(waits, [(1, 1, false), (1, 0, true), (0, 0, true)]);
}

/// A course that Canvas no longer lists doesn't wait for ever either. A sync that is limited to
/// another course is no try.
#[tokio::test]
async fn a_course_that_left_canvas_is_scanned_with_the_text_it_has() {
    let server = MockServer::start().await;
    canvas(&server, readable()).await;
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let app = open(&data);
    app.add_canvas_source(&server.uri(), "demo-not-a-real-token")
        .await
        .unwrap();
    let sync = async |only_courses: &[&str]| {
        let request = SyncRequest {
            only_courses: only_courses.iter().map(|code| code.to_string()).collect(),
            ..SyncRequest::default()
        };
        let summary = app.sync_all(request, |_| {}).await.unwrap();
        assert!(summary.ok, "{summary:?}");
        let listed = store(&data).text_to_read_again().unwrap().len();
        (listed, proposed(&data).is_some())
    };
    sync(&[]).await;
    as_before_the_update(&data);

    canvas(&server, readable()).await;
    let others = json!([{"id": 102, "name": "Weaving", "course_code": "DEMO202"}]);
    Mock::given(method("GET"))
        .and(path("/api/v1/courses"))
        .respond_with(ResponseTemplate::new(200).set_body_json(others))
        .with_priority(1)
        .mount(&server)
        .await;
    let mut waits = Vec::new();
    for only in [&["DEMO202"][..], &["DEMO202"], &[], &[]] {
        waits.push(sync(only).await);
    }
    assert_eq!(waits, [(1, false), (1, false), (1, false), (0, true)]);
    assert_eq!(pages_asked_for(&server).await, Vec::<String>::new());
}

/// The files of a course folder are read with every sync, also when nobody is there.
#[tokio::test]
async fn a_folders_files_are_read_again_in_any_sync() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let root = temp.path().join("Courses");
    std::fs::create_dir_all(root.join("DEMO101 Ceramics")).unwrap();
    std::fs::write(
        root.join("DEMO101 Ceramics/Course schedule.html"),
        schedule(),
    )
    .unwrap();
    let app = open(&data);
    app.add_folder_source(&root, None, None).unwrap();
    assert!(
        app.sync_all(SyncRequest::default(), |_| {})
            .await
            .unwrap()
            .ok
    );
    let title = materials(&data).remove(0).title;
    assert!(text_of(&data, &title).contains(ROW));
    let first_class = proposed(&data);
    assert!(first_class.is_some());
    as_before_the_update(&data);
    assert_eq!(text_of(&data, &title), old_text());

    let unattended = automatic(AutoSyncTrigger::Unattended);
    let light = app.sync_all(unattended, |_| {}).await.unwrap();
    assert!(light.ok && light.results.len() == 1, "{light:?}");
    assert!(text_of(&data, &title).contains(ROW));
    assert_eq!(proposed(&data), first_class);
    assert!(store(&data).text_to_read_again().unwrap().is_empty());
}
