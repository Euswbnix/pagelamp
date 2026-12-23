//! The AI weekly note through the facade (model-access design §5.3; beta.2): the courses'
//! structure and the plan's progress only (the policy golden), the answer checked (graded work
//! and made-up course ids dropped, bad output), kept notes and their deletion, a run listed in
//! `activity()`, and "prepare it when I open PageLamp on Monday" for API keys and local models
//! only (plan D27): once a Monday whatever the outcome, never over the budget, on the student's
//! Monday across a DST change, and what becomes of it when PageLamp is closed meanwhile. Synthetic data only; no run leaves this computer.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, SubsecRound, TimeZone, Utc};
use pagelamp_app::ai::{
    BackendRef, CostBasis, EstimateRequest, GenEvent, GenStage, ModelChoice, WeeklyNote,
    WeeklyNoteOptions,
};
use pagelamp_app::{App, AppErrorKind, BreakInput, CourseDatesInput};
use pagelamp_core::ai::{
    AiFeature, BlockReason, Effort, MaterialSharing, ModelErrorKind, ProviderRow,
};
use pagelamp_core::model::*;
use pagelamp_core::secrets::{MemorySecrets, SecretBackend};
use pagelamp_core::store::{GenerationRecord, GenerationStatus, Store};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SOURCE: &str = "canvas:lms.example.edu";

fn course_id(external: &str) -> String {
    format!("{SOURCE}/course/{external}")
}

fn day(offset: i64) -> NaiveDate {
    Local::now().date_naive() + Duration::days(offset)
}

/// This week's Monday on the computer's clock.
fn this_monday() -> NaiveDate {
    let today = Local::now().date_naive();
    today - Duration::days(i64::from(today.weekday().num_days_from_monday()))
}

/// Next Monday at 14:00 UTC: a Monday morning in Toronto, inside every fixture term.
fn next_monday() -> DateTime<Utc> {
    (this_monday() + Duration::days(7))
        .and_hms_opt(14, 0, 0)
        .unwrap()
        .and_utc()
}

fn add_course(store: &Store, external: &str, start: NaiveDate, end: NaiveDate) {
    store
        .upsert_course(&CourseUpsert {
            id: course_id(external),
            source_id: SOURCE.into(),
            external_id: external.into(),
            code: Some(format!("DEMO{external}")),
            name: format!("Demo course {external}"),
            term_start: Some(start),
            term_end: Some(end),
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
}

/// A material of `external` whose text is a canary: it must never reach a note's prompt.
fn canary_material(store: &Store, external: &str) {
    let id = format!("{SOURCE}/file/{external}-slides");
    store
        .upsert_material(&MaterialUpsert {
            id: id.clone(),
            course_id: course_id(external),
            module_id: None,
            kind: MaterialKind::File,
            title: "Lecture slides".into(),
            url: None,
            local_path: None,
            mime: None,
            published_at: None,
            week_hint: None,
        })
        .unwrap();
    store
        .set_text_state(&id, TextStatus::Ok, None, Some("hash-1"))
        .unwrap();
    store
        .replace_chunks(
            &id,
            &[Chunk {
                material_id: id.clone(),
                ord: 0,
                locator: None,
                text: format!("Canary {external} text."),
            }],
        )
        .unwrap();
}

fn open(dir: &std::path::Path) -> (App, Arc<MemorySecrets>) {
    let secrets = Arc::new(MemorySecrets::new());
    let app = App::open_at_with_secrets(dir.join("data"), secrets.clone()).unwrap();
    Store::open(&app.db_path())
        .unwrap()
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
    (app, secrets)
}

fn deadline(id: &str, external: &str, title: &str, days: i64) -> Event {
    Event {
        id: format!("{SOURCE}/assignment/{id}"),
        source_id: SOURCE.into(),
        course_id: Some(course_id(external)),
        kind: EventKind::AssignmentDue,
        title: title.into(),
        starts_at: None,
        ends_at: None,
        due_at: Some(Utc::now() + Duration::days(days)),
        url: None,
        updated_at: Utc::now(),
        course_hint: None,
    }
}

/// DEMO101 readable (in a reading week the student labelled), DEMO202 prohibited, DEMO303
/// turned off, DEMO404 hidden, DEMO505 over long ago, DEMO606 starting in two months (not
/// active) but with a deadline this week; every course has canary text. A deadline in two
/// days and a study plan with last week's progress.
fn app_with_courses(dir: &std::path::Path) -> (App, Arc<MemorySecrets>) {
    let (app, secrets) = open(dir);
    let store = Store::open(&app.db_path()).unwrap();
    for external in ["101", "202", "303", "404"] {
        add_course(&store, external, day(-30), day(60));
        canary_material(&store, external);
    }
    add_course(&store, "505", day(-400), day(-300));
    add_course(&store, "606", day(60), day(150));
    for external in ["505", "606"] {
        canary_material(&store, external);
    }
    store
        .replace_events(
            SOURCE,
            &[
                deadline("ps2", "101", "Problem Set 2", 2),
                deadline("survey", "606", "Pre-course survey", 3),
            ],
        )
        .unwrap();
    let item = |date: NaiveDate, title: &str, done: bool| StudyPlanItem {
        date,
        course_id: Some(course_id("101")),
        title: title.into(),
        description: None,
        material_ids: Vec::new(),
        minutes: Some(30),
        done,
    };
    store
        .save_study_plan(&StudyPlan {
            horizon_start: day(-7),
            horizon_end: day(7),
            items: vec![
                item(day(-3), "Review week 2", true),
                item(day(-2), "Practice problems", false),
                item(day(0), "Read chapter 4", false),
                // DEMO404's, by id and by code: hidden below, so never sent.
                StudyPlanItem {
                    course_id: Some(course_id("404")),
                    ..item(day(-1), "Canary plan item 404 by id", true)
                },
                StudyPlanItem {
                    course_id: Some("DEMO404".into()),
                    ..item(day(0), "Canary plan item 404 by code", false)
                },
            ],
            notes: None,
        })
        .unwrap();
    drop(store);
    app.set_course_dates(
        "DEMO101",
        Some(CourseDatesInput {
            first_week_number: None,
            first_class: Some(this_monday() - Duration::days(21)),
            last_class: Some(this_monday() + Duration::days(60)),
            exams_end: None,
            final_exam_on: None,
            no_final_exam: false,
            breaks: vec![BreakInput {
                kind: BreakKind::ReadingWeek,
                start: this_monday(),
                end: this_monday() + Duration::days(4),
                numbered: false,
                label: Some("Canary break label".into()),
            }],
            second_segment: None,
        }),
    )
    .unwrap();
    app.set_course_policy("DEMO202", AiPolicy::Prohibited, None)
        .unwrap();
    app.set_course_ai_access("DEMO303", false).unwrap();
    app.set_course_hidden("DEMO404", true).unwrap();
    (app, secrets)
}

/// A model on this computer (an Ollama mock, mode D), chosen for weekly notes and disclosed.
async fn with_local_model(app: &App) -> MockServer {
    with_local_model_listing(app, tags(json!([{ "name": "local-model" }]))).await
}

/// The requests to the model itself, not for its list.
async fn chat_requests(server: &MockServer) -> Vec<wiremock::Request> {
    server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.url.path() != "/api/tags")
        .collect()
}

/// Ollama's model list (`/api/tags`), as its daemon gives it.
fn tags(models: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "models": models }))
}

/// `with_local_model`, its daemon answering the model list with `list`: a run asks for it to
/// learn where the model runs.
async fn with_local_model_listing(app: &App, list: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(list)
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
    choose(app, backend.clone(), "local-model");
    acknowledge(app, &backend);
    server
}

fn choose(app: &App, backend: BackendRef, model: &str) {
    app.set_feature_model(
        AiFeature::WeeklyNote,
        Some(ModelChoice {
            backend,
            model: model.into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
}

/// A choice `set_feature_model` can't make in this build (the plans), written as stored.
fn route_to(app: &App, backend: BackendRef) {
    let routing = BTreeMap::from([(
        AiFeature::WeeklyNote,
        ModelChoice {
            backend,
            model: "plan-model".into(),
            effort: Effort::Lowest,
        },
    )]);
    Store::open(&app.db_path())
        .unwrap()
        .set_setting("ai.routing", &routing)
        .unwrap();
}

fn acknowledge(app: &App, backend: &BackendRef) {
    let version = app
        .ai_status()
        .unwrap()
        .backends
        .iter()
        .find(|b| &b.backend == backend)
        .unwrap()
        .disclosure
        .version;
    app.acknowledge_ai_disclosure(backend, version).unwrap();
}

fn answer(answer: &serde_json::Value) -> ResponseTemplate {
    let lines = [
        json!({"model": "local-model", "created_at": "2026-09-29T10:00:00Z",
               "message": {"role": "assistant", "content": answer.to_string()}, "done": false}),
        json!({"model": "local-model", "created_at": "2026-09-29T10:00:01Z",
               "message": {"role": "assistant", "content": ""}, "done": true,
               "done_reason": "stop", "prompt_eval_count": 300, "eval_count": 80}),
    ];
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    ResponseTemplate::new(200)
        .insert_header("content-type", "application/x-ndjson")
        .set_body_string(body)
}

fn a_note() -> serde_json::Value {
    json!({
        "note": "  It is reading week for DEMO101, and Problem Set 2 is due soon. Last week you \
                 did one of two planned items.  ",
        "focus": [
            {"text": "Re-read the week 3 slides before Problem Set 2", "course_id": course_id("101")},
            {"text": "Write Problem Set 2's answers", "course_id": course_id("101")},
            {"text": "Catch up on DEMO303", "course_id": "canvas:made.up/course/9"},
            {"text": "Plan next week", "course_id": null},
            {"text": "A fourth thing", "course_id": null}
        ]
    })
}

fn click() -> WeeklyNoteOptions {
    WeeklyNoteOptions {
        ui_language: Some("en".into()),
        ..WeeklyNoteOptions::default()
    }
}

/// The body of the `n`th request to the model (the model list a run asks for first left out).
async fn sent(server: &MockServer, n: usize) -> String {
    let requests = chat_requests(server).await;
    String::from_utf8(requests[n].body.clone()).unwrap()
}

/// The mock daemon emptied, still listing its model (a run asks for the list first).
async fn reset_listing(server: &MockServer) {
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(tags(json!([{ "name": "local-model" }])))
        .mount(server)
        .await;
}

/// Policy golden: the prompt holds every visible, active course's structure (titles, weeks,
/// phase, deadlines) and the plan's progress, and no material text of any course; prohibited
/// and turned-off courses appear as structure only, hidden and ended ones not at all (a hidden
/// course's plan items neither, nor in the progress count), and a break by its kind, never its
/// label.
#[tokio::test]
async fn a_note_is_written_from_structure_and_progress_only() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()))
        .mount(&server)
        .await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let note = app
        .write_weekly_note("note-1", click(), move |event| {
            sink.lock().unwrap().push(event)
        })
        .await
        .unwrap();

    let body = sent(&server, 0).await;
    for external in ["101", "202", "303", "404", "505", "606"] {
        assert!(
            !body.contains(&format!("Canary {external}")),
            "{external}: {body}"
        );
    }
    assert!(!body.contains("Canary break label"), "{body}");
    assert!(!body.contains("Canary plan item 404"), "hidden: {body}");
    for external in ["101", "202", "303"] {
        assert!(
            body.contains(&format!("Demo course {external}")),
            "{external}"
        );
    }
    assert!(!body.contains("Demo course 404"), "hidden");
    assert!(!body.contains("Demo course 505"), "ended, no deadline");
    // Not active, but a deadline this week: its deadlines only, like the digest.
    assert!(body.contains("Demo course 606"), "{body}");
    assert!(body.contains("not active: its deadlines only"), "{body}");
    assert!(body.contains("Pre-course survey"), "{body}");
    assert!(body.contains("no (the course does not allow AI use)"));
    assert!(body.contains("no (turned off in PageLamp)"));
    assert!(body.contains("Phase: break (reading_week)"), "{body}");
    assert!(body.contains("Problem Set 2"));
    // The plan was saved just now, and has items from three days ago on.
    let since = day(-3).format("%A, %Y-%m-%d");
    let progress = format!("progress: since {since}: 1 of 2 items done");
    assert!(body.contains(&progress), "{body}");
    assert!(body.contains("Read chapter 4"));

    // The answer, checked: graded work and a made-up course id go, at most three items.
    assert_eq!(
        note.text,
        "It is reading week for DEMO101, and Problem Set 2 is due soon. Last week you did one \
         of two planned items."
    );
    let focus: Vec<(&str, Option<&str>)> = note
        .focus
        .iter()
        .map(|item| (item.text.as_str(), item.course_id.as_deref()))
        .collect();
    assert_eq!(
        focus,
        [
            (
                "Re-read the week 3 slides before Problem Set 2",
                Some(course_id("101").as_str())
            ),
            ("Catch up on DEMO303", None),
            ("Plan next week", None),
        ]
    );
    assert_eq!(note.graded_work_left_out, 1);
    assert_eq!((note.from, note.to), (day(0), day(7)));
    assert!(!note.automatic);
    assert_eq!(note.meta.feature, AiFeature::WeeklyNote);
    assert!(note.meta.on_device);
    let courses: Vec<&str> = note
        .meta
        .context
        .courses
        .iter()
        .map(|c| c.course_id.as_str())
        .collect();
    assert_eq!(
        courses,
        [
            course_id("101"),
            course_id("202"),
            course_id("303"),
            course_id("606")
        ]
    );
    assert!(note.meta.context.courses.iter().all(|c| !c.text_included));
    assert_eq!(
        events.lock().unwrap().last(),
        Some(&GenEvent::Finished { ok: true })
    );

    // Kept with its AI label.
    let kept = app.weekly_notes().unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].meta.generation_id, "note-1");
    assert_eq!(kept[0].meta.backend_label, "Ollama");
}

/// The note's own text says what to do as much as the focus does: a sentence that asks for graded
/// work goes, and is counted. The model is told the day and those the note covers, and gets room to
/// think;
/// what it writes doesn't grow with that.
#[tokio::test]
async fn the_note_s_text_is_checked_like_its_focus() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&json!({
            "note": "Problem Set 2 is due soon. Write Problem Set 2's answers today. It is \
                     reading week for DEMO101.",
            "focus": [{
                "text": format!("Re-read the week 3 slides. {}", "And then read on. ".repeat(40)),
                "course_id": null
            }],
        })))
        .mount(&server)
        .await;
    let note = app
        .write_weekly_note("note-graded", click(), |_| {})
        .await
        .unwrap();
    assert_eq!(
        note.text,
        "Problem Set 2 is due soon. It is reading week for DEMO101."
    );
    assert_eq!(note.graded_work_left_out, 1);
    let focus = &note.focus[0].text;
    assert!(
        focus.chars().count() <= 240 && focus.ends_with("read on."),
        "{focus}"
    );

    let body = sent(&server, 0).await;
    for told in [
        format!("Today: {}", day(0).format("%A, %Y-%m-%d")),
        format!(
            "The note covers: {} to {}",
            day(0).format("%A, %Y-%m-%d"),
            day(7).format("%A, %Y-%m-%d")
        ),
        "\"num_predict\":3000".into(),
    ] {
        assert!(body.contains(&told), "{told:?} is not in {body}");
    }

    // Nothing left of it is no note, and neither is one that had nothing to focus on.
    for (note, focus) in [
        (
            "Write Problem Set 2's answers.",
            json!([{ "text": "Rest", "course_id": null }]),
        ),
        ("A calm week. Write Problem Set 2's answers.", json!([])),
    ] {
        reset_listing(&server).await;
        Mock::given(method("POST"))
            .respond_with(answer(&json!({ "note": note, "focus": focus })))
            .mount(&server)
            .await;
        let err = app
            .write_weekly_note("note-none", click(), |_| {})
            .await
            .unwrap_err();
        assert_eq!(err.model_error, Some(ModelErrorKind::BadOutput), "{note}");
    }
}

#[tokio::test]
async fn an_empty_answer_is_bad_output_and_nothing_to_write_about_is_blocked() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&json!({"note": " ", "focus": []})))
        .mount(&server)
        .await;
    let err = app
        .write_weekly_note("note-bad", click(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Model);
    assert_eq!(err.model_error, Some(ModelErrorKind::BadOutput));
    assert!(app.weekly_notes().unwrap().is_empty());

    // Only a course that ended long ago, no deadline and no plan: nothing to write about,
    // nothing sent.
    let other = tempfile::tempdir().unwrap();
    let (app, _) = open(other.path());
    add_course(
        &Store::open(&app.db_path()).unwrap(),
        "505",
        day(-400),
        day(-300),
    );
    let server = with_local_model(&app).await;
    let err = app
        .write_weekly_note("note-none", click(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(
        (err.kind, err.blocked),
        (AppErrorKind::Blocked, Some(BlockReason::NothingToWrite))
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

/// Wait until a run has asked the mock daemon for its model list (and waits for the answer).
async fn listing_asked(server: &MockServer) {
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while !server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .any(|r| r.url.path() == "/api/tags")
    {
        assert!(
            Instant::now() < deadline,
            "the run never asked for the list"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// A slow model list, as a busy daemon gives it.
fn slow_tags() -> ResponseTemplate {
    tags(json!([{ "name": "local-model" }])).set_delay(std::time::Duration::from_secs(2))
}

/// The note's context is built again once Ollama has said where the model runs (its list can
/// take up to its timeout): a course hidden while it lists isn't sent, and hiding the only
/// course leaves nothing to write about, before anything is sent.
#[tokio::test]
async fn a_course_hidden_while_ollama_lists_its_models_is_not_sent() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model_listing(&app, slow_tags()).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()))
        .mount(&server)
        .await;
    let start = |app: &App, id: &'static str| {
        let app = app.clone();
        tokio::spawn(async move { app.write_weekly_note(id, click(), |_| {}).await })
    };
    let wait = std::time::Duration::from_secs(10);

    let run = start(&app, "note-hidden-meanwhile");
    listing_asked(&server).await;
    app.set_course_hidden("DEMO303", true).unwrap();
    tokio::time::timeout(wait, run)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let body = sent(&server, 0).await;
    assert!(!body.contains("Demo course 303"), "{body}");
    assert!(!body.contains(&course_id("303")), "{body}");
    assert!(body.contains("Demo course 101"), "{body}");

    // One active course, no deadline and no plan: hidden meanwhile, nothing to write about.
    let other = tempfile::tempdir().unwrap();
    let (app, _) = open(other.path());
    add_course(
        &Store::open(&app.db_path()).unwrap(),
        "101",
        day(-30),
        day(60),
    );
    let server = with_local_model_listing(&app, slow_tags()).await;
    let run = start(&app, "note-only-hidden-meanwhile");
    listing_asked(&server).await;
    app.set_course_hidden("DEMO101", true).unwrap();
    let err = tokio::time::timeout(wait, run)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(
        (err.kind, err.blocked),
        (AppErrorKind::Blocked, Some(BlockReason::NothingToWrite))
    );
    assert!(chat_requests(&server).await.is_empty());
    assert!(app.weekly_notes().unwrap().is_empty());
}

/// A week with nothing to write about is known before the click: the estimate says so (after
/// no model chosen, as the run checks), a click is blocked before anything is sent, and
/// Monday's note isn't due, so that Monday's try stays for a course synced later that day.
#[tokio::test]
async fn nothing_to_write_about_is_known_before_the_click_and_spends_no_monday() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = open(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let estimate = || {
        app.estimate_generation(&EstimateRequest::WeeklyNote)
            .unwrap()
    };
    assert_eq!(estimate().would_block, Some(BlockReason::NoModelChosen));
    let server = with_local_model(&app).await;
    let blocked = estimate();
    assert_eq!(
        (
            blocked.would_block,
            blocked.input_tokens,
            blocked.micro_usd_upper
        ),
        (Some(BlockReason::NothingToWrite), 0, None)
    );

    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let err = app
        .write_weekly_note("note-none", click(), move |event| {
            sink.lock().unwrap().push(event)
        })
        .await
        .unwrap_err();
    assert_eq!(
        (err.kind, err.blocked),
        (AppErrorKind::Blocked, Some(BlockReason::NothingToWrite))
    );
    assert_eq!(
        *events.lock().unwrap(),
        [
            GenEvent::Stage {
                stage: GenStage::BuildingContext
            },
            GenEvent::Finished { ok: false }
        ]
    );
    assert!(app.weekly_notes().unwrap().is_empty());

    // Monday 2026-11-02, 09:00 in Toronto, opted in: not due, and an automatic run records no
    // try.
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let monday = Utc.with_ymd_and_hms(2026, 11, 2, 14, 0, 0).unwrap();
    let prepare = |at| app.startup_tasks(at).unwrap().prepare_weekly_note;
    assert!(!prepare(monday), "nothing to write about");
    let automatic = WeeklyNoteOptions {
        automatic: true,
        ..click()
    };
    let err = app
        .write_weekly_note_at(monday, "auto-empty", automatic.clone(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Invalid);
    let tried: Option<NaiveDate> = Store::open(&app.db_path())
        .unwrap()
        .setting_or_absent("ai.weekly_note_tried_on")
        .unwrap();
    assert_eq!(tried, None, "no try recorded");
    assert!(server.received_requests().await.unwrap().is_empty());

    // A course synced later that Monday: due, and prepared then.
    add_course(
        &Store::open(&app.db_path()).unwrap(),
        "101",
        NaiveDate::from_ymd_opt(2026, 9, 8).unwrap(),
        NaiveDate::from_ymd_opt(2026, 12, 18).unwrap(),
    );
    let later = monday + Duration::hours(1);
    assert!(prepare(later));
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()))
        .mount(&server)
        .await;
    let note = app
        .write_weekly_note_at(later, "auto-later", automatic, |_| {})
        .await
        .unwrap();
    assert!(note.automatic);
    assert!(!prepare(later + Duration::hours(1)));
}

/// A study plan item today is something to write about, with no course at all.
#[tokio::test]
async fn a_plan_item_alone_is_something_to_write_about() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = open(temp.path());
    let _server = with_local_model(&app).await;
    Store::open(&app.db_path())
        .unwrap()
        .save_study_plan(&StudyPlan {
            horizon_start: day(0),
            horizon_end: day(6),
            items: vec![StudyPlanItem {
                date: day(0),
                course_id: None,
                title: "Read chapter 1".into(),
                description: None,
                material_ids: Vec::new(),
                minutes: Some(30),
                done: false,
            }],
            notes: None,
        })
        .unwrap();
    let estimate = app
        .estimate_generation(&EstimateRequest::WeeklyNote)
        .unwrap();
    assert_eq!(estimate.would_block, None);
    assert!(estimate.input_tokens > 0);
}

/// The latest 5 are kept; deleting a course's generated content deletes the notes that
/// covered it; one note can be deleted.
#[tokio::test]
async fn notes_are_kept_and_deleted_with_the_courses_they_cover() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()))
        .mount(&server)
        .await;
    for n in 0..6 {
        app.write_weekly_note(&format!("note-{n}"), click(), |_| {})
            .await
            .unwrap();
    }
    let kept: Vec<String> = app
        .weekly_notes()
        .unwrap()
        .into_iter()
        .map(|note| note.meta.generation_id)
        .collect();
    assert_eq!(kept.len(), 5);
    assert!(!kept.contains(&"note-0".to_string()), "the oldest goes");

    // DEMO505 ended: no note covered it.
    assert_eq!(app.delete_generated(Some("DEMO505")).unwrap(), 0);
    assert_eq!(app.weekly_notes().unwrap().len(), 5);
    app.delete_weekly_note("note-5").unwrap();
    assert_eq!(
        app.delete_weekly_note("note-5").unwrap_err().kind,
        AppErrorKind::NotFound
    );
    // DEMO303 (turned off) was in every note as structure.
    assert_eq!(app.delete_generated(Some("DEMO303")).unwrap(), 4);
    assert!(app.weekly_notes().unwrap().is_empty());
}

/// Failed runs never push kept notes out (a Monday whose local model isn't running adds a
/// failed row every week).
#[tokio::test]
async fn failed_runs_never_push_kept_notes_out() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()))
        .mount(&server)
        .await;
    for n in 0..5 {
        app.write_weekly_note(&format!("note-{n}"), click(), |_| {})
            .await
            .unwrap();
    }
    reset_listing(&server).await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    for n in 0..3 {
        assert!(
            app.write_weekly_note(&format!("failed-{n}"), click(), |_| {})
                .await
                .is_err()
        );
    }
    assert_eq!(app.weekly_notes().unwrap().len(), 5);
}

/// Plan D27 (revised 2026-09-29): "prepare it when I open PageLamp on Monday" is for the
/// student's own API key (mode C) and a model on this computer (mode D); the ChatGPT plan
/// (mode A) and the Claude plan (mode B) never run in the background.
#[tokio::test]
async fn preparing_on_monday_is_for_api_keys_and_local_models_only() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = open(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    // A course with fixed dates around those Mondays: the note has something to write about.
    add_course(
        &Store::open(&app.db_path()).unwrap(),
        "101",
        NaiveDate::from_ymd_opt(2026, 9, 8).unwrap(),
        NaiveDate::from_ymd_opt(2026, 12, 18).unwrap(),
    );
    // Monday 2026-11-02, 09:00 in Toronto; the Tuesday after.
    let monday = Utc.with_ymd_and_hms(2026, 11, 2, 14, 0, 0).unwrap();
    let tuesday = monday + Duration::days(1);
    let prepare = |at| app.startup_tasks(at).unwrap().prepare_weekly_note;

    // No model chosen yet: not offered.
    let settings = app.weekly_note_settings().unwrap();
    assert!(!settings.prepare_on_monday && !settings.prepare_on_monday_allowed);
    assert_eq!(
        app.set_prepare_weekly_note_on_monday(true)
            .unwrap_err()
            .kind,
        AppErrorKind::Invalid
    );

    // Mode D: Ollama on this computer.
    let _server = with_local_model(&app).await;
    assert!(!prepare(monday), "not opted in");
    let settings = app.set_prepare_weekly_note_on_monday(true).unwrap();
    assert!(settings.prepare_on_monday && settings.prepare_on_monday_allowed);
    assert!(prepare(monday));
    assert!(!prepare(tuesday));

    // Mode C: the student's own API key.
    Store::open(&app.db_path())
        .unwrap()
        .insert_model_provider(&ProviderRow {
            id: "openai".into(),
            preset: "openai".into(),
            label: "OpenAI".into(),
            wire: "openai_responses".into(),
            base_url: "https://api.openai.com/v1".into(),
            created_at: Utc::now().trunc_subsecs(0),
            last_probe_json: None,
        })
        .unwrap();
    secrets.set("llm:openai", "sk-demo-not-a-real-key").unwrap();
    choose(
        &app,
        BackendRef::Provider {
            provider_id: "openai".into(),
        },
        "gpt-demo",
    );
    assert!(
        app.weekly_note_settings()
            .unwrap()
            .prepare_on_monday_allowed
    );
    assert!(prepare(monday));

    // Modes A and B: the plans. The stored answer stays, but nothing is prepared, and it
    // can't be turned on again; turning it off always works.
    for plan in [BackendRef::Codex, BackendRef::ClaudeCode] {
        route_to(&app, plan.clone());
        let settings = app.weekly_note_settings().unwrap();
        assert!(
            settings.prepare_on_monday && !settings.prepare_on_monday_allowed,
            "{plan:?}"
        );
        assert!(!prepare(monday), "{plan:?}");
        assert_eq!(
            app.set_prepare_weekly_note_on_monday(true)
                .unwrap_err()
                .kind,
            AppErrorKind::Invalid,
            "{plan:?}"
        );
        // An automatic run is refused before anything else.
        let err = app
            .write_weekly_note(
                "auto",
                WeeklyNoteOptions {
                    automatic: true,
                    ..click()
                },
                |_| {},
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, AppErrorKind::Invalid, "{plan:?}");
    }
    assert!(
        !app.set_prepare_weekly_note_on_monday(false)
            .unwrap()
            .prepare_on_monday
    );

    // A note the student wrote that Monday is the week's: nothing more is prepared. One that
    // failed doesn't count (only an automatic try does, see below).
    choose(
        &app,
        BackendRef::Provider {
            provider_id: "ollama".into(),
        },
        "local-model",
    );
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let record = |id: &str, status| GenerationRecord {
        id: id.into(),
        feature: AiFeature::WeeklyNote,
        course_id: None,
        week: None,
        backend: "provider:ollama".into(),
        model: "local-model".into(),
        status,
        created_at: monday - Duration::hours(1),
        prompt_version: 4,
        output_json: None,
        summary_json: None,
        error_kind: None,
        week_starts_on: None,
    };
    let store = Store::open(&app.db_path()).unwrap();
    store
        .record_generation(&record("failed", GenerationStatus::Failed))
        .unwrap();
    assert!(prepare(monday));
    store
        .record_generation(&record("written", GenerationStatus::Accepted))
        .unwrap();
    assert!(!prepare(monday));
    assert!(prepare(monday + Duration::days(7)), "the next Monday");
}

/// An automatic note is tried once a Monday whatever its outcome: it is recorded as its request
/// goes out, so a surface that asks again every hour never repeats a failed (paid) run.
#[tokio::test]
async fn an_automatic_note_is_tried_once_a_monday_whatever_the_outcome() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&json!({"note": "", "focus": []})))
        .mount(&server)
        .await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let monday = next_monday();
    let prepare = |at| app.startup_tasks(at).unwrap().prepare_weekly_note;
    let automatic = || WeeklyNoteOptions {
        automatic: true,
        ..click()
    };

    assert!(prepare(monday));
    let err = app
        .write_weekly_note_at(monday, "auto-1", automatic(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.model_error, Some(ModelErrorKind::BadOutput));
    assert!(!prepare(monday + Duration::hours(1)), "tried once");
    let again = app
        .write_weekly_note_at(monday + Duration::hours(1), "auto-2", automatic(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(again.kind, AppErrorKind::Invalid);
    assert_eq!(chat_requests(&server).await.len(), 1);
    // A click still works that Monday.
    reset_listing(&server).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()))
        .mount(&server)
        .await;
    let note = app
        .write_weekly_note_at(monday + Duration::hours(2), "click", click(), |_| {})
        .await
        .unwrap();
    assert!(!note.automatic);

    // The next Monday: prepared once, and it says so.
    let next = monday + Duration::days(7);
    assert!(prepare(next));
    let note = app
        .write_weekly_note_at(next, "auto-3", automatic(), |_| {})
        .await
        .unwrap();
    assert!(note.automatic);
    assert!(
        !prepare(next + Duration::hours(1)),
        "this week's note exists"
    );
}

fn automatic() -> WeeklyNoteOptions {
    WeeklyNoteOptions {
        automatic: true,
        ..click()
    }
}

fn cut_off_on(app: &App, at: DateTime<Utc>) -> Option<NaiveDate> {
    app.weekly_note_settings_at(at).unwrap().cut_off_on
}

/// The usage ledger goes by the real clock: a request of a made-up Monday is dated there.
fn dated(app: &App, at: DateTime<Utc>) {
    let changed = rusqlite::Connection::open(app.db_path())
        .unwrap()
        .execute("UPDATE ai_usage SET at = ?1", [at.to_rfc3339()])
        .unwrap();
    assert_eq!(changed, 1, "one run asked");
}

async fn asked_for_the_note(server: &MockServer) {
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while chat_requests(server).await.is_empty() {
        assert!(Instant::now() < deadline, "the note was never asked for");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Monday's note as a run of its own; `abort` ends it as closing PageLamp does.
fn preparing(
    app: &App,
    id: &'static str,
    at: DateTime<Utc>,
) -> tokio::task::JoinHandle<pagelamp_app::Result<WeeklyNote>> {
    let app = app.clone();
    tokio::spawn(async move { app.write_weekly_note_at(at, id, automatic(), |_| {}).await })
}

/// PageLamp is closed while it still gathers for Monday's note: nothing was asked, the Monday is
/// free, and the next start writes the note.
#[tokio::test]
async fn a_note_cut_off_before_its_request_is_written_at_the_next_start() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model_listing(&app, slow_tags()).await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let monday = next_monday();
    let closed = preparing(&app, "closed", monday);
    listing_asked(&server).await;
    closed.abort();
    assert!(closed.await.unwrap_err().is_cancelled());
    drop(app);

    let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    let soon = monday + Duration::minutes(5);
    assert!(app.startup_tasks(soon).unwrap().prepare_weekly_note);
    assert_eq!(
        cut_off_on(&app, soon),
        None,
        "nothing to say: it is written now"
    );
    reset_listing(&server).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()))
        .mount(&server)
        .await;
    let note = preparing(&app, "again", soon).await.unwrap().unwrap();
    assert!(note.automatic);
    assert_eq!(chat_requests(&server).await.len(), 1);
    assert!(!app.startup_tasks(soon).unwrap().prepare_weekly_note);
}

/// PageLamp is closed after it asked for Monday's note: no second request by itself, since the first
/// may have cost something. It says so for the rest of that day, until a note is written.
#[tokio::test]
async fn a_note_cut_off_after_its_request_is_not_asked_for_again_and_says_so() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()).set_delay(std::time::Duration::from_secs(10)))
        .mount(&server)
        .await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let monday = next_monday();
    let closed = preparing(&app, "closed", monday);
    asked_for_the_note(&server).await;
    dated(&app, monday);
    assert_eq!(cut_off_on(&app, monday), None, "it is being written");
    closed.abort();
    assert!(closed.await.unwrap_err().is_cancelled());
    drop(app);

    let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    let soon = monday + Duration::minutes(5);
    assert!(!app.startup_tasks(soon).unwrap().prepare_weekly_note);
    let err = preparing(&app, "again", soon).await.unwrap().unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Invalid);
    assert_eq!(chat_requests(&server).await.len(), 1);
    let day = Some(this_monday() + Duration::days(7));
    assert_eq!(cut_off_on(&app, soon), day);
    // It goes with the day, and the next Monday has its note again.
    assert_eq!(cut_off_on(&app, monday + Duration::days(1)), None);
    let next = monday + Duration::days(7);
    assert_eq!(cut_off_on(&app, next), None);
    assert!(app.startup_tasks(next).unwrap().prepare_weekly_note);

    // Or with a note that the student writes.
    reset_listing(&server).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()))
        .mount(&server)
        .await;
    app.write_weekly_note_at(soon, "click", click(), |_| {})
        .await
        .unwrap();
    assert_eq!(cut_off_on(&app, soon), None);
}

/// A run that ends by itself was that Monday's try, also when it never asked for anything: it isn't
/// repeated within the day, and nothing was cut off.
#[tokio::test]
async fn a_run_that_ends_by_itself_uses_up_the_monday_and_was_not_cut_off() {
    let monday = next_monday();
    let used_up = |app: &App| {
        let later = monday + Duration::hours(1);
        assert!(!app.startup_tasks(later).unwrap().prepare_weekly_note);
        assert_eq!(cut_off_on(app, later), None);
    };

    // Its model's server isn't there.
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    drop(with_local_model_listing(&app, slow_tags()).await);
    let gone = "http://127.0.0.1:9";
    rusqlite::Connection::open(app.db_path())
        .unwrap()
        .execute("UPDATE model_providers SET base_url = ?1", [gone])
        .unwrap();
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let err = preparing(&app, "no-server", monday)
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(
        err.model_error,
        Some(ModelErrorKind::Network),
        "{}",
        err.message
    );
    used_up(&app);

    // Stopped while it gathers.
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model_listing(&app, slow_tags()).await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let run = preparing(&app, "stopped-early", monday);
    listing_asked(&server).await;
    app.cancel_generation("stopped-early").unwrap();
    let err = run.await.unwrap().unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Cancelled);
    assert!(chat_requests(&server).await.is_empty());
    used_up(&app);

    // Stopped while the model writes.
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()).set_delay(std::time::Duration::from_secs(10)))
        .mount(&server)
        .await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let run = preparing(&app, "stopped-late", monday);
    asked_for_the_note(&server).await;
    app.cancel_generation("stopped-late").unwrap();
    let err = run.await.unwrap().unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Cancelled);
    dated(&app, monday);
    used_up(&app);

    // Its provider went while the model wrote: nothing of the run is kept but its use.
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()).set_delay(std::time::Duration::from_millis(500)))
        .mount(&server)
        .await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let run = preparing(&app, "provider-gone", monday);
    asked_for_the_note(&server).await;
    provider_added_again(&Store::open(&app.db_path()).unwrap());
    run.await.unwrap().unwrap_err();
    let runs = Store::open(&app.db_path())
        .unwrap()
        .course_free_generations(AiFeature::WeeklyNote, None)
        .unwrap();
    assert!(runs.is_empty());
    dated(&app, monday);
    used_up(&app);

    // Today's try, and a request that was cut off, but on another day.
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()).set_delay(std::time::Duration::from_secs(10)))
        .mount(&server)
        .await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let closed = preparing(&app, "closed", monday);
    asked_for_the_note(&server).await;
    closed.abort();
    assert!(closed.await.unwrap_err().is_cancelled());
    dated(&app, monday - Duration::days(1));
    assert_eq!(cut_off_on(&app, monday), None, "a row of another day");
}

/// Two PageLamps on one computer (two windows, the desktop app and the Mac app) that are told at the
/// same moment to prepare the note: one of them does, and one note is asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_pagelamps_at_once_prepare_one_note() {
    let temp = tempfile::tempdir().unwrap();
    let (first, secrets) = app_with_courses(temp.path());
    first.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model(&first).await;
    // Slow, so that both are at it at once.
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()).set_delay(std::time::Duration::from_millis(300)))
        .mount(&server)
        .await;
    first.set_prepare_weekly_note_on_monday(true).unwrap();
    let second = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    let monday = next_monday();
    for app in [&first, &second] {
        assert!(app.startup_tasks(monday).unwrap().prepare_weekly_note);
    }
    let run = |app: &App, id: &'static str| {
        let app = app.clone();
        let options = WeeklyNoteOptions {
            automatic: true,
            ..click()
        };
        tokio::spawn(async move { app.write_weekly_note_at(monday, id, options, |_| {}).await })
    };
    // The same window twice as well.
    let runs = [
        run(&first, "one"),
        run(&second, "two"),
        run(&first, "three"),
    ];
    let mut written = 0;
    for run in runs {
        match run.await.unwrap() {
            Ok(note) => {
                assert!(note.automatic);
                written += 1;
            }
            Err(err) => assert_eq!(err.kind, AppErrorKind::Invalid, "{}", err.message),
        }
    }
    assert_eq!(written, 1);
    assert_eq!(chat_requests(&server).await.len(), 1);
    assert_eq!(second.weekly_notes().unwrap().len(), 1);
    // The others sent nothing: they are no failed runs, and nothing was cut off.
    let runs = Store::open(&first.db_path())
        .unwrap()
        .course_free_generations(AiFeature::WeeklyNote, None)
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(cut_off_on(&first, monday), None);
}

/// The computer slept between the answer "prepare it" and the run: what counts is the day the run
/// starts. On the Tuesday nothing is asked, nothing is recorded, and the next Monday has its note.
#[tokio::test]
async fn an_answer_from_before_a_sleep_starts_nothing_on_another_day() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model(&app).await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let prepare = |at| app.startup_tasks(at).unwrap().prepare_weekly_note;
    let monday = next_monday();
    assert!(prepare(monday));
    let tuesday = monday + Duration::days(1);
    let err = app
        .write_weekly_note_at(
            tuesday,
            "auto-woken",
            WeeklyNoteOptions {
                automatic: true,
                ..click()
            },
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Invalid);
    assert!(chat_requests(&server).await.is_empty());
    assert!(!prepare(tuesday));
    assert!(prepare(monday + Duration::days(7)));
}

/// "Remove all AI data" ends it: a note being prepared stops and keeps nothing, the switch is off,
/// and it stays off when the student sets up a model again.
#[tokio::test]
async fn removing_all_ai_data_ends_the_notes_on_mondays() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model(&app).await;
    // An answer that would take long: a stopped run doesn't wait for it.
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()).set_delay(std::time::Duration::from_secs(10)))
        .mount(&server)
        .await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let monday = next_monday();
    let preparing = {
        let app = app.clone();
        let options = WeeklyNoteOptions {
            automatic: true,
            ..click()
        };
        tokio::spawn(async move {
            app.write_weekly_note_at(monday, "auto", options, |_| {})
                .await
        })
    };
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while chat_requests(&server).await.is_empty() {
        assert!(Instant::now() < deadline, "the note was never asked for");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let removed_at = Instant::now();
    app.remove_all_ai_data().unwrap();
    let err = preparing.await.unwrap().unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Cancelled);
    assert!(removed_at.elapsed() < std::time::Duration::from_secs(5));
    assert!(app.weekly_notes().unwrap().is_empty());
    // The run that was stopped doesn't write its Monday down again.
    let tried: Option<NaiveDate> = Store::open(&app.db_path())
        .unwrap()
        .setting_or_absent("ai.weekly_note_tried_on")
        .unwrap();
    assert_eq!(tried, None);

    let off = |app: &App| {
        let settings = app.weekly_note_settings().unwrap();
        let next = monday + Duration::days(7);
        !settings.prepare_on_monday
            && [monday, next]
                .iter()
                .all(|at| !app.startup_tasks(*at).unwrap().prepare_weekly_note)
    };
    assert!(off(&app));
    let _server = with_local_model(&app).await;
    let settings = app.weekly_note_settings().unwrap();
    assert!(settings.prepare_on_monday_allowed, "a model again");
    assert!(off(&app), "but nobody turned it on");
}

/// An automatic run never goes over the monthly budget, whatever its options say.
#[tokio::test]
async fn an_automatic_note_never_goes_over_the_budget() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_with_courses(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    Store::open(&app.db_path())
        .unwrap()
        .insert_model_provider(&ProviderRow {
            id: "openai".into(),
            preset: "openai".into(),
            label: "OpenAI".into(),
            wire: "openai_responses".into(),
            base_url: "https://api.openai.com/v1".into(),
            created_at: Utc::now().trunc_subsecs(0),
            last_probe_json: None,
        })
        .unwrap();
    secrets.set("llm:openai", "sk-demo-not-a-real-key").unwrap();
    let backend = BackendRef::Provider {
        provider_id: "openai".into(),
    };
    choose(&app, backend.clone(), "gpt-6-luna");
    acknowledge(&app, &backend);
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    app.set_monthly_budget(Some(1)).unwrap();
    let err = app
        .write_weekly_note_at(
            next_monday(),
            "auto-over",
            WeeklyNoteOptions {
                automatic: true,
                override_budget: true,
                ..click()
            },
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::BudgetReached));
    assert_eq!(cut_off_on(&app, next_monday()), None);
    // The try counts: nothing more that Monday.
    assert!(
        !app.startup_tasks(next_monday() + Duration::hours(1))
            .unwrap()
            .prepare_weekly_note
    );
}

/// A note run is a generation in `activity()` (the install gate waits for it) until it ends.
#[tokio::test]
async fn a_note_run_is_listed_in_activity_while_it_runs() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()).set_delay(std::time::Duration::from_millis(800)))
        .mount(&server)
        .await;
    let task = {
        let app = app.clone();
        tokio::spawn(async move { app.write_weekly_note("note-busy", click(), |_| {}).await })
    };
    let listed = |app: &App| {
        app.activity()
            .items
            .iter()
            .any(|item| item.generation_id.as_deref() == Some("note-busy"))
    };
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while !listed(&app) {
        assert!(
            Instant::now() < deadline,
            "the run never showed in activity()"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    task.await.unwrap().unwrap();
    assert!(!listed(&app), "gone once it ends");
}

/// "Monday" is the student's wall-clock Monday in the reminder zone, as for the digest: Toronto
/// leaves DST on 2026-11-01.
#[tokio::test]
async fn monday_is_the_student_s_monday_across_the_end_of_dst() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = open(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_local_model(&app).await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    // A course with fixed dates, so the note has something to say on those Mondays.
    add_course(
        &Store::open(&app.db_path()).unwrap(),
        "101",
        NaiveDate::from_ymd_opt(2026, 9, 8).unwrap(),
        NaiveDate::from_ymd_opt(2026, 12, 18).unwrap(),
    );
    let prepare = |y, m, d, h, min| {
        app.startup_tasks(Utc.with_ymd_and_hms(y, m, d, h, min, 0).unwrap())
            .unwrap()
            .prepare_weekly_note
    };
    // After the change (UTC-5): 04:30 UTC is still Sunday 23:30, 05:30 UTC is Monday 00:30.
    assert!(!prepare(2026, 11, 2, 4, 30));
    assert!(prepare(2026, 11, 2, 5, 30));
    // The Monday before (UTC-4): 04:30 UTC is already Monday 00:30.
    assert!(!prepare(2026, 10, 26, 3, 30));
    assert!(prepare(2026, 10, 26, 4, 30));

    // The automatic run itself checks the same Monday: refused on Sunday 23:30, run at Monday
    // 00:30.
    Mock::given(method("POST"))
        .respond_with(answer(&a_note()))
        .mount(&server)
        .await;
    let automatic = WeeklyNoteOptions {
        automatic: true,
        ..click()
    };
    let sunday_night = Utc.with_ymd_and_hms(2026, 11, 2, 4, 30, 0).unwrap();
    let err = app
        .write_weekly_note_at(sunday_night, "auto-sunday", automatic.clone(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Invalid);
    assert!(server.received_requests().await.unwrap().is_empty());
    let monday_night = Utc.with_ymd_and_hms(2026, 11, 2, 5, 30, 0).unwrap();
    let note = app
        .write_weekly_note_at(monday_night, "auto-monday", automatic, |_| {})
        .await
        .unwrap();
    assert!(note.automatic);
    let date = |d| NaiveDate::from_ymd_opt(2026, 11, d).unwrap();
    assert_eq!((note.from, note.to), (date(2), date(9)));
}

/// On every weekday a note covers the day it is written, in the student's time zone, and the 7
/// after it: what its model is told, what it is kept with and what the CLI and the apps show are
/// the same days. A stray `<br>` of the model's isn't kept.
#[tokio::test]
async fn a_note_is_kept_with_the_days_it_covers() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = open(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let date = |text: &str| text.parse::<NaiveDate>().unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    add_course(&store, "101", date("2026-09-08"), date("2026-12-18"));
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&json!({
            "note": "Nothing is due.<br>Go over week 7.</br>",
            "focus": [{ "text": "Go over the week 7 notes<br/>", "course_id": null }],
        })))
        .mount(&server)
        .await;
    let named = |day: NaiveDate| day.format("%A, %Y-%m-%d").to_string();
    // Monday, Thursday, Saturday and Sunday, late in the evening: the next day in UTC.
    for (n, (today, to)) in [
        ("2026-10-19", "2026-10-26"),
        ("2026-10-22", "2026-10-29"),
        ("2026-10-24", "2026-10-31"),
        ("2026-10-25", "2026-11-01"),
    ]
    .into_iter()
    .enumerate()
    {
        let (today, to) = (date(today), date(to));
        let evening = (today + Duration::days(1)).and_hms_opt(3, 30, 0).unwrap();
        let note = app
            .write_weekly_note_at(evening.and_utc(), &format!("note-{n}"), click(), |_| {})
            .await
            .unwrap();
        assert_eq!((note.from, note.to), (today, to));
        assert_eq!(note.text, "Nothing is due. Go over week 7.");
        assert_eq!(note.focus[0].text, "Go over the week 7 notes");
        let body = sent(&server, n).await;
        let covers = format!("The note covers: {} to {}", named(today), named(to));
        assert!(body.contains(&covers), "{covers} is not in {body}");
        let kept = &app.weekly_notes().unwrap()[0];
        assert_eq!((kept.from, kept.to), (today, to));
    }
}

/// Accept the note of the cloud models of Ollama here (a model it runs in the cloud needs its
/// own, apart from the server's).
fn acknowledge_cloud_note(app: &App, backend: &BackendRef) {
    let (facts, acknowledged) = app.model_disclosure(backend, false).unwrap();
    assert!(!acknowledged && !facts.on_device);
    app.acknowledge_model_disclosure(backend, false, facts.version)
        .unwrap();
}

/// A note sends no material text, but where its model runs is still the run's own answer: a
/// model Ollama here runs in the cloud needs its note and its unknown price accepted first,
/// and the note and the usage line say it ran in the cloud.
#[tokio::test]
async fn a_note_by_a_cloud_model_through_a_local_server_is_labelled_and_billed_as_the_cloud() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let cloud = tags(json!([{ "name": "local-model", "remote_host": "https://ollama.com:443" }]));
    let server = with_local_model_listing(&app, cloud).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&a_note()))
        .mount(&server)
        .await;
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    let err = app
        .write_weekly_note("n1", click(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::DisclosureNotAcknowledged));
    acknowledge_cloud_note(&app, &backend);
    let err = app
        .write_weekly_note("n2", click(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::PriceUnknownNotAcknowledged));
    app.acknowledge_unpriced_model(&backend, "local-model")
        .unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let on_event = move |event: GenEvent| sink.lock().unwrap().push(event);
    let note = app
        .write_weekly_note("n3", click(), on_event)
        .await
        .unwrap();
    assert!(events.lock().unwrap().iter().any(|e| matches!(
        e,
        GenEvent::Started {
            on_device: false,
            ..
        }
    )));
    assert!(!note.meta.on_device);
    assert_eq!(note.meta.est_cost_micro_usd, None);
    assert!(!app.weekly_notes().unwrap()[0].meta.on_device);
    let usage = app.usage_summary(None).unwrap();
    assert!(
        usage
            .rows
            .iter()
            .all(|r| r.cost_basis == CostBasis::Unpriced),
        "{usage:?}"
    );
}

/// Something another PageLamp process does to DEMO101, one of the courses of the note, while this
/// one's run goes on.
type Elsewhere = fn(&Store);

/// The provider removed and the same one added again: the same id, and only the time it was added
/// says that it isn't the one a run started with.
fn provider_added_again(store: &Store) {
    let mut row = store.model_provider("ollama").unwrap().unwrap();
    assert!(store.delete_model_provider("ollama").unwrap());
    row.created_at += chrono::Duration::hours(1);
    store.insert_model_provider(&row).unwrap();
}

fn removed(store: &Store) {
    let other = pagelamp_core::removal::RemovalReason::Other;
    store
        .remove_course(&course_id("101"), other, true, false, Utc::now())
        .unwrap();
}

/// A weekly note during which `change` happens as its first request arrives; the model gives
/// `replies` in turn: its error, the status of its row, how many requests it sent, and what the
/// error says.
async fn changed_while_the_model_is_asked(
    change: Elsewhere,
    replies: &[ResponseTemplate],
) -> (
    (Option<AppErrorKind>, Option<GenerationStatus>, usize),
    String,
) {
    changed_after(|_| {}, change, replies).await
}

/// The same in an app that `before` changed first.
async fn changed_after(
    before: impl Fn(&Store),
    change: Elsewhere,
    replies: &[ResponseTemplate],
) -> (
    (Option<AppErrorKind>, Option<GenerationStatus>, usize),
    String,
) {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    before(&Store::open(&app.db_path()).unwrap());
    let server = with_local_model(&app).await;
    let (db, replies) = (app.db_path(), replies.to_vec());
    let asked = std::sync::atomic::AtomicUsize::new(0);
    Mock::given(method("POST"))
        .respond_with(move |_: &wiremock::Request| {
            let n = asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                change(&Store::open(&db).unwrap());
            }
            replies[n.min(replies.len() - 1)].clone()
        })
        .mount(&server)
        .await;
    let result = app.write_weekly_note("run-1", click(), |_| {}).await;
    let row = Store::open(&app.db_path())
        .unwrap()
        .generation("run-1")
        .unwrap();
    let kept = row.as_ref().is_some_and(|row| row.output_json.is_some());
    assert_eq!(kept, result.is_ok(), "what a stopped run wrote isn't kept");
    let message = match &result {
        Ok(_) => String::new(),
        Err(err) => err.message.clone(),
    };
    // The request went out, so it is in the usage ledger, also when its provider is gone.
    assert_eq!(app.usage_summary(None).unwrap().rows.len(), 1, "{message}");
    (
        (
            result.as_ref().err().map(|err| err.kind),
            row.map(|row| row.status),
            chat_requests(&server).await.len(),
        ),
        message,
    )
}

/// The server turns the first request away for now.
fn later() -> ResponseTemplate {
    ResponseTemplate::new(429).insert_header("retry-after", "0")
}

/// A weekly note describes several courses: one of them hidden or removed while it runs,
/// whichever process did it, stops it before a retry and before it is kept. Whether AI may read
/// a course's materials changes nothing: none of their text is in it.
#[tokio::test]
async fn a_note_stops_once_one_of_its_courses_is_hidden_or_removed() {
    let good = answer(&a_note());
    let hides: [(&str, Elsewhere); 2] = [
        ("hidden", |store| {
            store.set_course_hidden(&course_id("101"), true).unwrap()
        }),
        ("removed", removed),
    ];
    for (name, change) in hides {
        for replies in [vec![good.clone()], vec![later(), good.clone()]] {
            let (ended, _) = changed_while_the_model_is_asked(change, &replies).await;
            let stopped = (
                Some(AppErrorKind::Cancelled),
                Some(GenerationStatus::Cancelled),
                1,
            );
            assert_eq!(ended, stopped, "{name}, {} replies", replies.len());
        }
    }
    let goes_on: [(&str, Elsewhere); 4] = [
        ("nothing", |_| {}),
        ("prohibited", |store| {
            store
                .set_course_policy(&course_id("101"), AiPolicy::Prohibited, None)
                .unwrap()
        }),
        ("AI off", |store| {
            store
                .set_course_ai_access(&course_id("101"), false)
                .unwrap()
        }),
        ("not allowed", |store| {
            store
                .set_course_material_sharing(&course_id("101"), MaterialSharing::NotAllowed)
                .unwrap()
        }),
    ];
    for (name, change) in goes_on {
        let (ended, _) = changed_while_the_model_is_asked(change, &[later(), good.clone()]).await;
        assert_eq!(ended, (None, Some(GenerationStatus::Accepted), 2), "{name}");
    }
}

/// A course can be in a note only through today's study plan: DEMO505 ended long ago and has
/// nothing due. Its item's title was sent all the same, so hiding or removing it stops the run
/// like any course of the note, however the item names it.
#[tokio::test]
async fn a_note_stops_once_the_course_of_a_plan_item_is_hidden_or_removed() {
    fn planned_today(reference: &str) -> impl Fn(&Store) + '_ {
        move |store| {
            let item = StudyPlanItem {
                date: day(0),
                course_id: Some(reference.into()),
                title: "Review the old exam".into(),
                description: None,
                material_ids: Vec::new(),
                minutes: Some(30),
                done: false,
            };
            store
                .save_study_plan(&StudyPlan {
                    horizon_start: day(0),
                    horizon_end: day(6),
                    items: vec![item],
                    notes: None,
                })
                .unwrap();
        }
    }
    let good = answer(&a_note());
    let by_id = course_id("505");
    let hides: [(&str, Elsewhere); 2] = [
        ("hidden", |store| {
            store.set_course_hidden(&course_id("505"), true).unwrap()
        }),
        ("removed", |store| {
            let other = pagelamp_core::removal::RemovalReason::Other;
            store
                .remove_course(&course_id("505"), other, true, false, Utc::now())
                .unwrap();
        }),
    ];
    for reference in [by_id.as_str(), "demo 505", "Demo course 505"] {
        for (name, change) in hides {
            for replies in [vec![good.clone()], vec![later(), good.clone()]] {
                let (ended, _) = changed_after(planned_today(reference), change, &replies).await;
                let stopped = (
                    Some(AppErrorKind::Cancelled),
                    Some(GenerationStatus::Cancelled),
                    1,
                );
                let replies = replies.len();
                assert_eq!(ended, stopped, "{reference} {name}, {replies} replies");
            }
        }
    }
    // Left alone, the same note is written; so is one whose item names no course PageLamp has.
    for reference in ["demo 505", "DEMO909"] {
        let replies = [later(), good.clone()];
        let (ended, _) = changed_after(planned_today(reference), |_| {}, &replies).await;
        let written = (None, Some(GenerationStatus::Accepted), 2);
        assert_eq!(ended, written, "{reference}");
    }
}

/// A run that one of its courses was deleted from, or whose provider was removed, while it ran
/// keeps nothing, however the model answers.
#[tokio::test]
async fn a_note_whose_course_or_provider_is_gone_keeps_nothing() {
    let gone: [(&str, Elsewhere); 3] = [
        ("deleted", |store| {
            removed(store);
            store
                .purge_course(&course_id("101"), Utc::now(), false)
                .unwrap();
        }),
        ("provider removed", |store| {
            assert!(store.delete_model_provider("ollama").unwrap());
        }),
        ("provider added again", provider_added_again),
    ];
    for (name, change) in gone {
        for (n, replies) in [
            vec![answer(&a_note())],
            vec![answer(&json!({"note": " ", "focus": []}))],
            vec![ResponseTemplate::new(401)],
            vec![later(), answer(&a_note())],
        ]
        .iter()
        .enumerate()
        {
            let (ended, message) = changed_while_the_model_is_asked(change, replies).await;
            assert_eq!(
                ended,
                (Some(AppErrorKind::Cancelled), None, 1),
                "{name} {n}"
            );
            let says_so = message.contains("the weekly note was written");
            assert_eq!(says_so, name != "deleted", "{name} {n}: {message}");
        }
    }
}
