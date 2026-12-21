//! A calendar feed read by an older version of the feed reader is read again: by the next
//! automatic run at once, or when the student syncs (Sources says so). What waits for the student
//! about a course whose entries a read changed is checked again without a model. Temporary data
//! dirs, in-memory secrets, local mock servers for the feed and the model; synthetic data only.

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Local, NaiveDate, SubsecRound, TimeDelta, Utc};
use pagelamp_app::ai::{BackendRef, ModelChoice};
use pagelamp_app::{App, AutoSync, AutoSyncTrigger, ReadCalendarOptions, SyncPrefs, SyncRequest};
use pagelamp_core::ai::{AiFeature, Effort, ProviderRow};
use pagelamp_core::auto_sync::{
    AUTO_SYNC_ATTEMPTS_KEY, AutoSyncAttempts, FEED_READS_KEY, FeedRead, FeedReads,
};
use pagelamp_core::calendar::assemble::{CalendarConflict, ConflictCode};
use pagelamp_core::calendar_entry::READER_VERSION;
use pagelamp_core::dates::{days_between, week_one_monday};
use pagelamp_core::model::*;
use pagelamp_core::secrets::MemorySecrets;
use pagelamp_core::store::Store;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const FOLDER: &str = "folder:demo";

fn day(offset: i64) -> NaiveDate {
    Local::now().date_naive() + TimeDelta::days(offset)
}

/// 15:00 UTC on the day `offset` days from now: the same day for every student in the Americas.
fn at(offset: i64) -> DateTime<Utc> {
    day(offset).and_hms_opt(15, 0, 0).unwrap().and_utc()
}

/// "September 16, 2026", as a syllabus writes it.
fn spoken(date: NaiveDate) -> String {
    date.format("%B %-d, %Y").to_string()
}

fn first_class_words() -> String {
    format!("Classes begin {}.", spoken(day(-13)))
}

fn last_class_words() -> String {
    format!("The last class is on {}.", spoken(day(70)))
}

/// Rows of the schedule near its start and its end, which show how the weeks are counted.
fn week_rows() -> String {
    let start = week_one_monday(day(-13));
    let weeks = days_between(start, day(70)) / 7;
    let row = |week: i64| {
        let tuesday = start + TimeDelta::days(7 * (week - 1) + 1);
        format!("Week {week} ({}): Topic {week}\n", spoken(tuesday))
    };
    format!("{}{}", row(2), row(weeks))
}

fn store(app: &App) -> Store {
    Store::open(&app.db_path()).unwrap()
}

/// DEMO101 in a course folder that was synced just now (so no automatic run reads it), in
/// classes since `day(-13)` by its syllabus.
fn app_with_a_course(dir: &Path) -> App {
    app_with_a_course_and(dir, Arc::new(MemorySecrets::new()))
}

fn app_with_a_course_and(dir: &Path, secrets: Arc<MemorySecrets>) -> App {
    let app = App::open_at_with_secrets(dir.join("data"), secrets).unwrap();
    let store = store(&app);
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
    store.record_sync(FOLDER, Utc::now(), None).unwrap();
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
    let material = format!("{FOLDER}/DEMO101/syllabus");
    store
        .upsert_material(&MaterialUpsert {
            id: material.clone(),
            course_id: format!("{FOLDER}/course/DEMO101"),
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
        .set_text_state(
            &material,
            TextStatus::Ok,
            None,
            Some("hash of the syllabus"),
        )
        .unwrap();
    let text = format!(
        "{} {} Office hours are posted on the course page every week, and the late policy \
         and the grading scheme are in the outline. Bring questions to tutorials: they are \
         the best place to practise before the tests.\n{}",
        first_class_words(),
        last_class_words(),
        week_rows()
    );
    store
        .replace_chunks(
            &material,
            &[Chunk {
                material_id: material.clone(),
                ord: 0,
                locator: Some("p. 1".into()),
                text,
            }],
        )
        .unwrap();
    app
}

/// A feed with one entry a week before the first class: a lab that is due. A reader that took it
/// for a class (as before v0.3.0-alpha.3) has the course start a week early.
fn feed_body(uid: &str, title: &str, minutes: i64) -> String {
    let stamp = |at: DateTime<Utc>| at.format("%Y%m%dT%H%M%SZ").to_string();
    let (start, end) = (stamp(at(-20)), stamp(at(-20) + TimeDelta::minutes(minutes)));
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Demo//EN\r\nBEGIN:VEVENT\r\n\
         UID:{uid}\r\nDTSTART:{start}\r\nDTEND:{end}\r\n\
         SUMMARY:{title}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// The feed server, answering `status` (200: the feed of the lab).
async fn serve(server: &MockServer, status: u16) {
    serve_body(
        server,
        status,
        feed_body("event-assignment-1", "Lab 1 [DEMO101]", 0),
    )
    .await;
}

async fn serve_body(server: &MockServer, status: u16, body: String) {
    server.reset().await;
    let answer = match status {
        200 => ResponseTemplate::new(200).set_body_string(body),
        other => ResponseTemplate::new(other),
    };
    Mock::given(method("GET"))
        .and(path("/feed.ics"))
        .respond_with(answer)
        .mount(server)
        .await;
}

/// Adds the feed and syncs it.
async fn add_feed(app: &App) -> (MockServer, String) {
    let server = MockServer::start().await;
    serve(&server, 200).await;
    let source = app
        .add_ical_source(&format!("{}/feed.ics", server.uri()), None)
        .await
        .unwrap();
    let synced = app
        .sync_source(&source.id, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert!(synced.ok, "{synced:?}");
    (server, source.id)
}

fn reads(app: &App) -> FeedReads {
    store(app)
        .setting_or_absent(FEED_READS_KEY)
        .unwrap()
        .unwrap_or_default()
}

/// The feed as an older PageLamp left it: its entries of the kinds that reader gave them, and no
/// record of the reader.
fn as_an_older_reader_left_it(app: &App, feed: &str) {
    let store = store(app);
    let mut events = store
        .list_events(DateTime::<Utc>::MIN_UTC, DateTime::<Utc>::MAX_UTC, None)
        .unwrap();
    events.retain(|event| event.source_id == feed);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::AssignmentDue);
    for event in &mut events {
        event.kind = EventKind::ClassEvent;
    }
    store.replace_events(feed, &events).unwrap();
    store.remove_setting(FEED_READS_KEY).unwrap();
}

fn kinds(app: &App) -> Vec<EventKind> {
    let events = store(app)
        .list_events(DateTime::<Utc>::MIN_UTC, DateTime::<Utc>::MAX_UTC, None)
        .unwrap();
    events.iter().map(|event| event.kind).collect()
}

fn asks_about_class_times(conflicts: &[CalendarConflict]) -> bool {
    let code = ConflictCode::DisagreesWithClassEvent;
    conflicts.iter().any(|conflict| conflict.code == code)
}

fn automatic(trigger: AutoSyncTrigger) -> SyncRequest {
    SyncRequest {
        automatic: Some(trigger),
        ..SyncRequest::default()
    }
}

fn due(app: &App) -> bool {
    app.startup_tasks(Utc::now()).unwrap().sync_due.unattended
}

fn says_older(app: &App) -> Vec<String> {
    app.status().unwrap().read_with_older_version
}

#[tokio::test]
async fn a_feed_read_by_an_older_reader_is_read_again_at_once_and_only_once() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let (server, feed) = add_feed(&app).await;
    let read = reads(&app).0[&feed];
    let source = store(&app).get_source(&feed).unwrap().unwrap();
    assert_eq!(
        (read.version, read.synced_at, read.tried_at),
        (READER_VERSION, source.last_synced_at, None)
    );
    assert!(says_older(&app).is_empty());
    assert!(!due(&app), "everything was read just now");

    // Read by a version before the record: due at once, whatever the interval, and the run reads
    // that feed alone.
    as_an_older_reader_left_it(&app, &feed);
    assert_eq!(says_older(&app), std::slice::from_ref(&feed));
    assert!(due(&app));
    let run = app
        .sync_all(automatic(AutoSyncTrigger::Unattended), |_| {})
        .await
        .unwrap();
    assert!(run.ok, "{run:?}");
    let read: Vec<&str> = run.results.iter().map(|r| r.source_id.as_str()).collect();
    assert_eq!(read, [feed.as_str()]);
    assert_eq!(kinds(&app), [EventKind::AssignmentDue]);
    assert_eq!(reads(&app).0[&feed].version, READER_VERSION);
    assert!(says_older(&app).is_empty());
    assert!(!due(&app));

    // A PageLamp from before the record read it after this one: older again. A read that fails
    // gets that one try; then the feed's interval decides, and Sources still says it.
    let source = store(&app).get_source(&feed).unwrap().unwrap();
    let earlier = source.last_synced_at.unwrap() - TimeDelta::hours(1);
    let record = FeedReads(
        [(
            feed.clone(),
            FeedRead {
                version: READER_VERSION,
                synced_at: Some(earlier),
                tried_at: None,
            },
        )]
        .into(),
    );
    store(&app).set_setting(FEED_READS_KEY, &record).unwrap();
    assert_eq!(says_older(&app), std::slice::from_ref(&feed));
    serve(&server, 503).await;
    let run = app
        .sync_all(automatic(AutoSyncTrigger::Attended), |_| {})
        .await
        .unwrap();
    assert!(!run.ok && run.results.len() == 1, "{run:?}");
    assert!(reads(&app).0[&feed].tried_at.is_some());
    assert!(!due(&app), "the one try was made");
    assert_eq!(says_older(&app), std::slice::from_ref(&feed));

    // With automatic sync off nothing is read; Sources says it, and the student's Sync reads it.
    app.set_sync_prefs(SyncPrefs {
        auto_sync: AutoSync::Off,
    })
    .unwrap();
    store(&app).set_setting(FEED_READS_KEY, &record).unwrap();
    assert!(!due(&app));
    assert_eq!(says_older(&app), std::slice::from_ref(&feed));
    serve(&server, 200).await;
    let run = app.sync_all(SyncRequest::default(), |_| {}).await.unwrap();
    // (Feeds first.)
    assert_eq!(run.results[0].source_id, feed);
    assert!(says_older(&app).is_empty());

    // A feed whose last sync failed has that message instead; a removed one leaves no record.
    store(&app).set_setting(FEED_READS_KEY, &record).unwrap();
    let failed = (SourceErrorKind::Network, "The feed couldn't be reached.");
    store(&app)
        .record_sync(&feed, Utc::now(), Some(failed))
        .unwrap();
    assert!(says_older(&app).is_empty());
    app.remove_source(&feed).unwrap();
    assert_eq!(reads(&app), FeedReads::default());
}

/// After an update What's new waits: an automatic run refused then reads nothing, and the feed
/// keeps its one try for when the run can go ahead (after the refusal's retry wait).
#[tokio::test]
async fn a_run_refused_while_whats_new_waits_leaves_the_feed_its_try() {
    let temp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let app = app_with_a_course_and(temp.path(), secrets.clone());
    let (_server, feed) = add_feed(&app).await;
    as_an_older_reader_left_it(&app, &feed);
    // An update: the next start shows What's new.
    store(&app).remove_setting("app.last_run_version").unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    assert!(app.startup_tasks(Utc::now()).unwrap().whats_new.is_some());
    let refused = app
        .sync_all(automatic(AutoSyncTrigger::Unattended), |_| {})
        .await;
    assert!(refused.is_err());
    assert_eq!(
        reads(&app).0.get(&feed).and_then(|read| read.tried_at),
        None
    );

    app.acknowledge_whats_new().unwrap();
    // The refusal's retry wait is over.
    let mut attempts: AutoSyncAttempts = store(&app)
        .setting_or_absent(AUTO_SYNC_ATTEMPTS_KEY)
        .unwrap()
        .unwrap();
    for wait in attempts.waits.values_mut() {
        wait.last_at = wait.last_at.map(|at| at - TimeDelta::hours(2));
        wait.full_last_at = wait.full_last_at.map(|at| at - TimeDelta::hours(2));
    }
    store(&app)
        .set_setting(AUTO_SYNC_ATTEMPTS_KEY, &attempts)
        .unwrap();
    assert!(due(&app));
    let run = app
        .sync_all(automatic(AutoSyncTrigger::Unattended), |_| {})
        .await
        .unwrap();
    assert!(run.ok && run.results.len() == 1, "{run:?}");
    assert_eq!(kinds(&app), [EventKind::AssignmentDue]);
    assert!(says_older(&app).is_empty());
}

#[tokio::test]
async fn a_waiting_scan_proposal_is_checked_again_when_the_feed_is_read_again() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let (_server, feed) = add_feed(&app).await;
    as_an_older_reader_left_it(&app, &feed);
    // Scanned before the feed was read again: the lab counts as the first class.
    let proposal = app
        .scan_course_calendar("DEMO101")
        .unwrap()
        .expect("dates in the syllabus");
    assert_eq!(proposal.calendar.segments[0].first_class, day(-13));
    assert!(asks_about_class_times(&proposal.conflicts), "{proposal:?}");

    let run = app
        .sync_all(automatic(AutoSyncTrigger::Unattended), |_| {})
        .await
        .unwrap();
    assert_eq!(run.results.len(), 1, "{run:?}");
    let view = app.course_calendar("DEMO101").unwrap();
    assert_eq!(view.proposals.len(), 1);
    let now = &view.proposals[0];
    assert_eq!(now.id, proposal.id, "the same card");
    assert_eq!(now.calendar, proposal.calendar);
    assert!(!asks_about_class_times(&now.conflicts), "{now:?}");
}

#[tokio::test]
async fn a_read_that_failed_leaves_the_question_until_a_read_changes_the_entries() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let (server, feed) = add_feed(&app).await;
    as_an_older_reader_left_it(&app, &feed);
    let proposal = app.scan_course_calendar("DEMO101").unwrap().unwrap();
    assert!(asks_about_class_times(&proposal.conflicts));

    serve(&server, 503).await;
    let run = app
        .sync_all(automatic(AutoSyncTrigger::Unattended), |_| {})
        .await
        .unwrap();
    assert!(!run.ok, "{run:?}");
    let asks = |app: &App| {
        let view = app.course_calendar("DEMO101").unwrap();
        asks_about_class_times(&view.proposals[0].conflicts)
    };
    assert!(asks(&app), "nothing new was read");

    // The student syncs the feed later: its read changes the entries, and the card is checked.
    serve(&server, 200).await;
    let synced = app
        .sync_source(&feed, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert!(synced.ok);
    assert!(!asks(&app));
    assert_eq!(
        app.course_calendar("DEMO101").unwrap().proposals[0].id,
        proposal.id
    );
}

/// Ollama at `base_url` (on this computer), its `local-model` chosen for syllabus reading and
/// its note accepted.
fn with_ollama_at(app: &App, base_url: &str) {
    store(app)
        .insert_model_provider(&ProviderRow {
            id: "ollama".into(),
            preset: "ollama".into(),
            label: "Ollama".into(),
            wire: "ollama_native".into(),
            base_url: base_url.into(),
            created_at: Utc::now().trunc_subsecs(0),
            last_probe_json: None,
        })
        .unwrap();
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    app.set_feature_model(
        AiFeature::CourseCalendar,
        Some(ModelChoice {
            backend: backend.clone(),
            model: "local-model".into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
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
}

/// Ollama's streamed answer carrying `answer` as the JSON text.
fn answer(answer: &serde_json::Value) -> ResponseTemplate {
    let lines = [
        json!({"model": "local-model", "created_at": "2026-09-29T10:00:00Z",
               "message": {"role": "assistant", "content": answer.to_string()}, "done": false}),
        json!({"model": "local-model", "created_at": "2026-09-29T10:00:01Z",
               "message": {"role": "assistant", "content": ""}, "done": true,
               "done_reason": "stop", "prompt_eval_count": 900, "eval_count": 80}),
    ];
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    ResponseTemplate::new(200)
        .insert_header("content-type", "application/x-ndjson")
        .set_body_string(body)
}

fn claim(kind: &str, date: NaiveDate, quote: &str) -> serde_json::Value {
    json!({"kind": kind, "date": date.to_string(), "end_date": null, "label": "",
           "quote": quote, "source": "c1"})
}

async fn chats(server: &MockServer) -> usize {
    let requests = server.received_requests().await.unwrap();
    requests
        .iter()
        .filter(|request| request.url.path() == "/api/chat")
        .count()
}

#[tokio::test]
async fn a_waiting_ai_proposal_is_assembled_again_from_its_answer_without_the_model() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let (feed_server, feed) = add_feed(&app).await;
    as_an_older_reader_left_it(&app, &feed);
    let model = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "models": [{ "name": "local-model" }]
        })))
        .mount(&model)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&json!({
            "stated_term": {"text": null, "quote": null, "source": null},
            "claims": [
                claim("first_class", day(-13), &first_class_words()),
                claim("last_class", day(70), &last_class_words()),
            ],
            "weeks": [],
            "not_found": ["breaks", "exam_period", "final_exam", "weeks"]
        })))
        .mount(&model)
        .await;
    with_ollama_at(&app, &model.uri());
    let proposal = app
        .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap();
    assert_eq!(proposal.origin, CalendarOrigin::Ai);
    assert!(asks_about_class_times(&proposal.conflicts), "{proposal:?}");
    assert_eq!(chats(&model).await, 1);

    let run = app
        .sync_all(automatic(AutoSyncTrigger::Unattended), |_| {})
        .await
        .unwrap();
    assert!(run.ok, "{run:?}");
    let view = app.course_calendar("DEMO101").unwrap();
    let now = view
        .proposals
        .iter()
        .find(|p| p.origin == CalendarOrigin::Ai)
        .unwrap();
    assert_eq!(now.id, proposal.id);
    assert_eq!(
        (&now.calendar, &now.dates),
        (&proposal.calendar, &proposal.dates)
    );
    assert_eq!(now.ai_label, proposal.ai_label);
    assert!(!asks_about_class_times(&now.conflicts), "{now:?}");
    assert_eq!(chats(&model).await, 1, "no model call");

    // The entry becomes a lecture: with its answer the proposal would ask again, but an answer
    // that is gone leaves it as it is.
    let store = store(&app);
    let mut generation = store.generation("gen-1").unwrap().unwrap();
    generation.output_json = None;
    store.record_generation(&generation).unwrap();
    let before = store.calendar_row(proposal.id).unwrap().unwrap();
    serve_body(
        &feed_server,
        200,
        feed_body("event-calendar-event-2", "Lecture 1 [DEMO101]", 60),
    )
    .await;
    app.sync_source(&feed, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert_eq!(kinds(&app), [EventKind::ClassEvent]);
    assert_eq!(store.calendar_row(proposal.id).unwrap().unwrap(), before);
}
