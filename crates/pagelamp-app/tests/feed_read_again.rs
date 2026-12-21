//! A calendar feed read by an older version of the feed reader is read again: by the next
//! automatic run at once, or when the student syncs (Sources says so). What waits for the student
//! about a course whose entries a read changed is checked again without a model. Temporary data
//! dirs, in-memory secrets, local mock servers for the feed and the model; synthetic data only.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDate, SubsecRound, TimeDelta, Utc};
use pagelamp_app::ai::{BackendRef, ModelChoice};
use pagelamp_app::{App, AutoSync, AutoSyncTrigger, ReadCalendarOptions, SyncPrefs, SyncRequest};
use pagelamp_core::ai::{AiFeature, Effort, ProviderRow};
use pagelamp_core::auto_sync::{
    AUTO_SYNC_ATTEMPTS_KEY, AutoSyncAttempts, FEED_READS_KEY, FeedRead, FeedReads,
};
use pagelamp_core::calendar::assemble::{CalendarConflict, ConflictCode};
use pagelamp_core::calendar::proposal::CalendarProposal;
use pagelamp_core::calendar_entry::READER_VERSION;
use pagelamp_core::dates::{days_between, week_one_monday};
use pagelamp_core::model::*;
use pagelamp_core::read_again::READ_AGAIN_KEY;
use pagelamp_core::secrets::MemorySecrets;
use pagelamp_core::store::{CalendarState, Store};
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

/// A feed with one entry a week before the first class, `minutes` long.
fn feed_body(uid: &str, title: &str, minutes: i64) -> String {
    feed_with(uid, title, "", minutes)
}

fn feed_with(uid: &str, title: &str, description: &str, minutes: i64) -> String {
    let stamp = |at: DateTime<Utc>| at.format("%Y%m%dT%H%M%SZ").to_string();
    let (start, end) = (stamp(at(-20)), stamp(at(-20) + TimeDelta::minutes(minutes)));
    let description = match description {
        "" => String::new(),
        words => format!("DESCRIPTION:{words}\r\n"),
    };
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Demo//EN\r\nBEGIN:VEVENT\r\n\
         UID:{uid}\r\nDTSTART:{start}\r\nDTEND:{end}\r\n\
         SUMMARY:{title}\r\n{description}END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// The feed of a lab that is due: one moment, which only its description says is work to hand
/// in (a calendar that isn't Canvas's, so neither its UID nor its title says so). A reader that
/// took it for a class (as before v0.3.0-alpha.3) has the course start a week early; the deadline
/// lists can't tell it from a class either.
fn lab_feed() -> String {
    feed_with(
        "lab-1@example.edu",
        "Lab 1 [DEMO101]",
        "Submit it online",
        0,
    )
}

/// The feed server, answering `status` (200: the feed of the lab).
async fn serve(server: &MockServer, status: u16) {
    serve_body(server, status, lab_feed()).await;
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

/// The feed as an older PageLamp left it: its entries of the kinds that reader gave them (the lab a
/// class, which starts then and is due at no time), and no record of the reader.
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
        event.starts_at = event.due_at.take();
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
                ..FeedRead::default()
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
    let tried = reads(&app);
    assert!(tried.0[&feed].tried_at.is_some());
    assert_eq!(tried.0[&feed].tried_version, READER_VERSION);
    assert!(!due(&app), "the one try was made");
    assert_eq!(says_older(&app), std::slice::from_ref(&feed));
    // A try made for an older reader leaves this one its own.
    let mut for_older = tried.clone();
    for_older.0.get_mut(&feed).unwrap().tried_version = READER_VERSION - 1;
    store(&app).set_setting(FEED_READS_KEY, &for_older).unwrap();
    assert!(due(&app));
    store(&app).set_setting(FEED_READS_KEY, &tried).unwrap();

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

/// The feed server, answering with the lab's feed after a second and a half.
async fn serve_slowly(server: &MockServer) {
    server.reset().await;
    let body = lab_feed();
    let answer = ResponseTemplate::new(200)
        .set_body_string(body)
        .set_delay(Duration::from_millis(1500));
    Mock::given(method("GET"))
        .and(path("/feed.ics"))
        .respond_with(answer)
        .mount(server)
        .await;
}

async fn asked(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

/// Two feeds to read again, and the student stops the run while it reads the first: the second
/// keeps its try.
#[tokio::test]
async fn a_stop_during_one_feed_leaves_the_next_feed_its_try() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let (one, first) = add_feed(&app).await;
    let (other, second) = add_feed(&app).await;
    for feed in [&first, &second] {
        as_an_older_reader_left_it(&app, feed);
        // (The two entries are alike.)
        let events = store(&app)
            .list_events(DateTime::<Utc>::MIN_UTC, DateTime::<Utc>::MAX_UTC, None)
            .unwrap();
        assert_eq!(events.len(), 2);
    }
    serve_slowly(&one).await;
    serve_slowly(&other).await;
    assert!(due(&app));
    let (run, ()) = tokio::join!(
        app.sync_all(automatic(AutoSyncTrigger::Unattended), |_| {}),
        async {
            while asked(&one).await + asked(&other).await == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            app.cancel_sync();
        }
    );
    assert!(run.is_err(), "{run:?}");
    assert_eq!(asked(&one).await + asked(&other).await, 1);
    let reads = reads(&app);
    let sources = store(&app).list_sources().unwrap();
    let again = reads.to_read_again(&sources, READER_VERSION, Utc::now());
    // The one it read is read (or tried); the other has no record and is still to read again.
    assert_eq!(again.len(), 1, "{reads:?}");
    let left = again.first().unwrap();
    assert!([&first, &second].contains(&left));
    assert_eq!(reads.0.get(left), None);
    let read = if *left == first { &second } else { &first };
    assert!(reads.0.contains_key(read), "{reads:?}");
}

/// A card of a reading by AI that the student answered stays as it is: a dismissed one, and one
/// put in force (with its answer, assembled again, it would no longer ask).
#[tokio::test]
async fn cards_the_student_answered_are_left_as_they_are() {
    for accept in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_a_course(temp.path());
        let (_server, feed) = add_feed(&app).await;
        as_an_older_reader_left_it(&app, &feed);
        let (_model, proposal) = read_by_a_model(&app).await;
        if accept {
            app.accept_calendar_proposal(proposal.id, None).unwrap();
        } else {
            app.dismiss_calendar_proposal(proposal.id).unwrap();
        }
        let answered = store(&app).calendar_row(proposal.id).unwrap().unwrap();
        assert_ne!(answered.state, CalendarState::Proposed);

        let run = app
            .sync_all(automatic(AutoSyncTrigger::Unattended), |_| {})
            .await
            .unwrap();
        assert!(run.ok, "{run:?}");
        assert_eq!(kinds(&app), [EventKind::AssignmentDue]);
        let row = store(&app).calendar_row(proposal.id).unwrap().unwrap();
        assert_eq!(row, answered, "accepted: {accept}");
    }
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

/// The course's dates read by Ollama (on a local mock server): its answer gives the first and the
/// last class, quoting the syllabus. The proposal asks about class times (the feed's entry is a
/// class to an older reader).
async fn read_by_a_model(app: &App) -> (MockServer, CalendarProposal) {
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
    with_ollama_at(app, &model.uri());
    let proposal = app
        .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap();
    assert_eq!(proposal.origin, CalendarOrigin::Ai);
    assert!(asks_about_class_times(&proposal.conflicts), "{proposal:?}");
    assert_eq!(chats(&model).await, 1);
    (model, proposal)
}

fn ai_card(app: &App) -> CalendarProposal {
    let view = app.course_calendar("DEMO101").unwrap();
    let mut cards = view.proposals.into_iter();
    cards.find(|p| p.origin == CalendarOrigin::Ai).unwrap()
}

#[tokio::test]
async fn a_waiting_ai_proposal_is_assembled_again_from_its_answer_without_the_model() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let (feed_server, feed) = add_feed(&app).await;
    as_an_older_reader_left_it(&app, &feed);
    let (model, proposal) = read_by_a_model(&app).await;

    let run = app
        .sync_all(automatic(AutoSyncTrigger::Unattended), |_| {})
        .await
        .unwrap();
    assert!(run.ok, "{run:?}");
    let now = ai_card(&app);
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

/// The syllabus says a week off now: assembled again, the stored answer gives other dates than the
/// card's (with that break), and the card keeps its checks (a reading of the new text is the
/// student's to start).
#[tokio::test]
async fn a_waiting_ai_proposal_whose_answer_gives_other_dates_now_keeps_its_checks() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let (_feed_server, feed) = add_feed(&app).await;
    as_an_older_reader_left_it(&app, &feed);
    let (model, proposal) = read_by_a_model(&app).await;
    let store = store(&app);
    let syllabus = format!("{FOLDER}/DEMO101/syllabus");
    let mut chunks = store.get_chunks(&syllabus, 0, None).unwrap();
    // A week off now, which the outline didn't say when it was read.
    let monday = week_one_monday(day(27));
    let off = format!(
        " Reading week: {} to {} (no classes).",
        spoken(monday),
        spoken(monday + TimeDelta::days(4))
    );
    chunks[0].text = chunks[0].text.replacen(". ", &format!(".{off} "), 1);
    store.replace_chunks(&syllabus, &chunks).unwrap();
    let before = store.calendar_row(proposal.id).unwrap().unwrap();

    let run = app
        .sync_all(automatic(AutoSyncTrigger::Unattended), |_| {})
        .await
        .unwrap();
    assert!(run.ok, "{run:?}");
    assert_eq!(kinds(&app), [EventKind::AssignmentDue]);
    assert_eq!(store.calendar_row(proposal.id).unwrap().unwrap(), before);
    assert!(asks_about_class_times(&ai_card(&app).conflicts));
    assert_eq!(chats(&model).await, 1);
}

/// DEMO101 in a real course folder: its outline gives the dates, and has a table, which a newer
/// reader of tables reads again.
fn folder_with_a_course(root: &Path) {
    let course = root.join("DEMO101 Intro to Demo Studies");
    std::fs::create_dir_all(&course).unwrap();
    let weeks: String = week_rows()
        .lines()
        .map(|line| format!("<p>{line}</p>"))
        .collect();
    let outline = format!(
        "<html><body><p>{}</p><p>{}</p><p>Bring questions to tutorials.</p>{weeks}\
         <table><tr><th>Part</th><th>Weight</th></tr><tr><td>Labs</td><td>40%</td></tr>\
         <tr><td>Tests</td><td>60%</td></tr></table></body></html>",
        first_class_words(),
        last_class_words(),
    );
    std::fs::write(course.join("Course outline.html"), outline).unwrap();
}

/// An update raised both the feed reader and the readers of course texts: one sync reads the feed
/// first and the folder after it, and what waits about the course (whose text waited when the
/// feed was read) is checked once its text is read again, the reading by AI too, with no model.
#[tokio::test]
async fn one_sync_of_an_older_feed_and_a_folder_checks_what_waits_once_the_text_is_read_again() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Courses");
    folder_with_a_course(&root);
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let (_feed_server, feed) = add_feed(&app).await;
    app.add_folder_source(&root, None, None).unwrap();
    let first = app.sync_all(SyncRequest::default(), |_| {}).await.unwrap();
    assert!(first.ok, "{first:?}");
    assert_eq!(kinds(&app), [EventKind::AssignmentDue]);
    // As alpha.2 left it: the entry a class, and the texts as its readers made them.
    as_an_older_reader_left_it(&app, &feed);
    store(&app).remove_setting(READ_AGAIN_KEY).unwrap();
    let (model, proposal) = read_by_a_model(&app).await;

    let run = app.sync_all(SyncRequest::default(), |_| {}).await.unwrap();
    assert!(run.ok, "{run:?}");
    let order: Vec<SourceKind> = run.results.iter().map(|r| r.kind).collect();
    assert_eq!(order, [SourceKind::Ical, SourceKind::Folder]);
    assert_eq!(kinds(&app), [EventKind::AssignmentDue]);
    assert!(store(&app).text_to_read_again().unwrap().is_empty());
    let now = ai_card(&app);
    assert_eq!(now.id, proposal.id);
    assert_eq!(now.calendar, proposal.calendar);
    assert!(!asks_about_class_times(&now.conflicts), "{now:?}");
    assert_eq!(chats(&model).await, 1, "no model call");
    let view = app.course_calendar("DEMO101").unwrap();
    assert!(
        view.proposals
            .iter()
            .all(|p| !asks_about_class_times(&p.conflicts))
    );
}
