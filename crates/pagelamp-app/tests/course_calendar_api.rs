//! The course calendar facade (docs/design/v0.3-course-calendar.md §4, §7): the view with its
//! candidates and why AI reading can't run, the reading offers, the scan, accepting and
//! dismissing, the dates form, and reading the syllabus with a model (a local mock server:
//! no real provider is ever called). All data is synthetic; dates follow today, since the
//! facade reads the clock.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Local, NaiveDate, SubsecRound, TimeDelta, Utc};
use pagelamp_app::ai::{
    BackendRef, BackendState, CostBasis, CostEstimate, CostKind, EstimateRequest, GenEvent,
    GenStage, HeldCourse, ModelChoice, RetentionFact,
};
use pagelamp_app::{
    ActivityItem, ActivityKind, App, AppError, AppErrorKind, BreakInput, CalendarBatchEvent,
    CourseDatesInput, ReadCalendarOptions,
};
use pagelamp_core::ai::{
    AiFeature, BlockReason, Effort, MaterialSharing, ModelErrorKind, ProviderRow, UsageRecord,
};
use pagelamp_core::calendar::CourseCalendar;
use pagelamp_core::calendar::assemble::CalendarChange;
use pagelamp_core::calendar::candidates::{CandidateLeftOut, CandidateReason};
use pagelamp_core::calendar::proof::NotShownCode;
use pagelamp_core::calendar::proposal::CalendarProposal;
use pagelamp_core::dates::{days_between, monday_of, week_one_monday};
use pagelamp_core::model::*;
use pagelamp_core::secrets::{MemorySecrets, SecretBackend};
use pagelamp_core::store::{GenerationStatus, MIGRATED_FINGERPRINT, NewCalendarRow, Store};
use pagelamp_core::term::CalendarStatus;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SOURCE: &str = "canvas:lms.example.edu";

fn course_id(external: &str) -> String {
    format!("{SOURCE}/course/{external}")
}

fn day(offset: i64) -> NaiveDate {
    Local::now().date_naive() + TimeDelta::days(offset)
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

fn add_material(
    store: &Store,
    course: &str,
    id: &str,
    kind: MaterialKind,
    title: &str,
    text: &str,
) {
    let material = format!("{SOURCE}/{id}");
    store
        .upsert_material(&MaterialUpsert {
            id: material.clone(),
            course_id: course_id(course),
            module_id: None,
            kind,
            title: title.into(),
            url: None,
            local_path: None,
            mime: None,
            published_at: None,
            week_hint: None,
        })
        .unwrap();
    if text.is_empty() {
        return;
    }
    store
        .set_text_state(
            &material,
            TextStatus::Ok,
            None,
            Some(&format!("hash of {id}")),
        )
        .unwrap();
    store
        .replace_chunks(
            &material,
            &[Chunk {
                material_id: material.clone(),
                ord: 0,
                locator: Some("p. 1".into()),
                text: text.into(),
            }],
        )
        .unwrap();
}

/// DEMO101 (a syllabus and an outline), DEMO202 (slides only), DEMO303 (hidden), DEMO404
/// (prohibited) and DEMO505 (AI access off); the last three have an outline too.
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
    for external in ["101", "202", "303", "404", "505"] {
        store
            .upsert_course(&CourseUpsert {
                id: course_id(external),
                source_id: SOURCE.into(),
                external_id: external.into(),
                code: Some(format!("DEMO{external}")),
                name: format!("Demo course {external}"),
                // Teaching now, so every course is current.
                term_start: Some(day(-14)),
                term_end: Some(day(90)),
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
    }
    let syllabus = format!(
        "{} {} Office hours are posted on the course page every week, and the late policy \
         and the grading scheme are in the outline. Bring questions to tutorials: they are \
         the best place to practise before the tests.\n{}",
        first_class_words(),
        last_class_words(),
        week_rows()
    );
    add_material(
        &store,
        "101",
        "syllabus/101",
        MaterialKind::Syllabus,
        "Syllabus",
        &syllabus,
    );
    add_material(
        &store,
        "101",
        "file/outline",
        MaterialKind::File,
        "DEMO101 Course Outline.pdf",
        "Week 1 Basics",
    );
    add_material(
        &store,
        "101",
        "file/schedule",
        MaterialKind::File,
        "Lecture schedule",
        "",
    );
    add_material(
        &store,
        "202",
        "file/slides",
        MaterialKind::File,
        "Week 3 slides",
        "Stomata open in light.",
    );
    for external in ["303", "404", "505"] {
        add_material(
            &store,
            external,
            &format!("file/outline{external}"),
            MaterialKind::File,
            "Course outline",
            "Week 1 Basics",
        );
    }
    drop(store);
    app.set_course_hidden("DEMO303", true).unwrap();
    app.set_course_policy("DEMO404", AiPolicy::Prohibited, None)
        .unwrap();
    app.set_course_ai_access("DEMO505", false).unwrap();
    app
}

/// A model on this computer (an Ollama mock), chosen for syllabus reading and disclosed.
async fn with_local_model(app: &App) -> MockServer {
    with_local_model_listing(app, tags(json!([{ "name": "local-model" }]))).await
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
    with_ollama_at(app, &server.uri());
    server
}

/// A server of the student's own on this computer, its `local-model` chosen for syllabus reading,
/// and its note and its unknown price accepted.
async fn with_custom_server(app: &App) -> MockServer {
    let server = MockServer::start().await;
    Store::open(&app.db_path())
        .unwrap()
        .insert_model_provider(&ProviderRow {
            id: "custom".into(),
            preset: "custom".into(),
            label: "My server".into(),
            wire: "openai_chat".into(),
            base_url: format!("{}/v1", server.uri()),
            created_at: Utc::now().trunc_subsecs(0),
            last_probe_json: None,
        })
        .unwrap();
    let backend = BackendRef::Provider {
        provider_id: "custom".into(),
    };
    let choice = ModelChoice {
        backend: backend.clone(),
        model: "local-model".into(),
        effort: Effort::Lowest,
    };
    app.set_feature_model(AiFeature::CourseCalendar, Some(choice))
        .unwrap();
    acknowledge_cloud_note(app, &backend).await;
    app.acknowledge_unpriced_model(&backend, "local-model")
        .unwrap();
    server
}

/// Ollama at `base_url` (on this computer), its `local-model` chosen for syllabus reading and
/// its note accepted.
fn with_ollama_at(app: &App, base_url: &str) {
    Store::open(&app.db_path())
        .unwrap()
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

fn claim(kind: &str, date: NaiveDate, quote: &str, source: &str) -> serde_json::Value {
    json!({"kind": kind, "date": date.to_string(), "end_date": null, "label": "",
           "quote": quote, "source": source})
}

/// What a model reading DEMO101's syllabus (handle c1) answers.
fn good_extraction() -> serde_json::Value {
    json!({
        "stated_term": {"text": null, "quote": null, "source": null},
        "claims": [
            claim("first_class", day(-13), &first_class_words(), "c1"),
            claim("last_class", day(70), &last_class_words(), "c1"),
        ],
        "weeks": [],
        "not_found": ["breaks", "exam_period", "final_exam", "weeks"]
    })
}

fn collect() -> (Arc<Mutex<Vec<GenEvent>>>, impl Fn(GenEvent) + Send + Sync) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    (events, move |event| sink.lock().unwrap().push(event))
}

/// Wait until the mock model has been asked (the run is waiting for its answer; a run first
/// asks the server here for its model list).
async fn wait_for_request(server: &MockServer) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.url.path() == "/api/tags")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the run never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The generations `activity()` lists, by id.
fn running_generations(app: &App) -> Vec<String> {
    app.activity()
        .items
        .into_iter()
        .map(|item: ActivityItem| {
            assert_eq!(
                (item.kind, item.source_id),
                (ActivityKind::Generation, None)
            );
            item.generation_id.unwrap()
        })
        .collect()
}

#[test]
fn the_view_lists_candidates_and_why_ai_reading_cannot_run() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let view = app.course_calendar("DEMO101").unwrap();
    assert_eq!(view.course_id, course_id("101"));
    assert_eq!(view.status, CalendarStatus::NoCalendar);
    assert!(view.accepted.is_none() && view.proposals.is_empty());
    let candidates: Vec<(&str, CandidateReason, bool, Option<CandidateLeftOut>)> = view
        .candidates
        .iter()
        .map(|c| (c.title.as_str(), c.reason, c.included, c.left_out))
        .collect();
    assert_eq!(
        candidates,
        [
            ("Syllabus", CandidateReason::Syllabus, true, None),
            (
                "DEMO101 Course Outline.pdf",
                CandidateReason::TitleOutline,
                true,
                None
            ),
            (
                "Lecture schedule",
                CandidateReason::TitleSchedule,
                false,
                Some(CandidateLeftOut::NoText)
            ),
        ]
    );
    assert_eq!(app.calendar_candidates("DEMO101").unwrap(), view.candidates);
    // No model is chosen yet.
    assert_eq!(view.blocked, Some(BlockReason::NoModelChosen));
    // The course's own reason comes first; hidden courses are addressable.
    for (course, reason) in [
        ("DEMO303", BlockReason::CourseHidden),
        ("DEMO404", BlockReason::CoursePolicyProhibited),
        ("DEMO505", BlockReason::CourseAiTurnedOff),
    ] {
        assert_eq!(
            app.course_calendar(course).unwrap().blocked,
            Some(reason),
            "{course}"
        );
    }
    let wire = serde_json::to_value(&view).unwrap();
    assert_eq!(wire["status"], "none");
    assert_eq!(wire["blocked"], "no_model_chosen");
    assert_eq!(wire["candidates"][2]["left_out"], "no_text");
}

#[tokio::test]
async fn the_outline_a_folder_s_course_toml_names_is_a_candidate() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let course = temp.path().join("Courses").join("DEMO707 Field Methods");
    std::fs::create_dir_all(course.join("Admin")).unwrap();
    // A title no rule would pick: only course.toml says it is the outline.
    std::fs::write(
        course.join("Admin").join("info.md"),
        format!(
            "# Field Methods\n\n{}\n",
            "Classes, fieldwork and the final exam. ".repeat(12)
        ),
    )
    .unwrap();
    std::fs::write(course.join("notes.md"), "# Notes\n\nSampling notes.\n").unwrap();
    std::fs::write(course.join("course.toml"), "outline = \"Admin/info.md\"\n").unwrap();
    let source = app
        .add_folder_source(&temp.path().join("Courses"), None, None)
        .unwrap();
    app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {})
        .await
        .unwrap();
    let candidates: Vec<(String, CandidateReason, bool)> = app
        .calendar_candidates("DEMO707")
        .unwrap()
        .into_iter()
        .map(|c| (c.title, c.reason, c.included))
        .collect();
    assert_eq!(
        candidates,
        [(
            "info.md".to_string(),
            CandidateReason::NamedInCourseToml,
            true
        )]
    );
}

#[test]
fn reading_offers_skip_hidden_withheld_and_empty_courses() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let offers = app.syllabus_reading_offers().unwrap();
    assert_eq!(offers.len(), 1, "{offers:?}");
    let offer = &offers[0];
    assert_eq!(offer.course_id, course_id("101"));
    assert_eq!(offer.reason_code, "no_calendar");
    assert_eq!((offer.candidates, offer.has_text), (3, true));
}

/// A course whose dates the student set, in whichever form, needs no reading; one whose AI
/// proposal waits has been read. A scan's proposal doesn't take the offer away.
#[tokio::test]
async fn reading_offers_skip_courses_with_the_student_s_dates_or_an_ai_proposal() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let offered = || !app.syllabus_reading_offers().unwrap().is_empty();
    app.set_course_term("DEMO101", Some(day(-13)), None)
        .unwrap();
    assert!(!offered(), "the form of 0.3.0-alpha.1 and alpha.2");
    app.set_course_term("DEMO101", None, None).unwrap();
    assert!(app.scan_course_calendar("DEMO101").unwrap().is_some());
    assert!(offered());

    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let options = ReadCalendarOptions::default();
    let proposal = app
        .read_course_calendar("DEMO101", "gen-1", options, |_| {})
        .await
        .unwrap();
    assert!(!offered());
    app.dismiss_calendar_proposal(proposal.id).unwrap();
    assert!(offered());
}

/// The student paid for an AI reading, so its proposal waits when its words go from the
/// materials. It says so, isn't accepted with others, and the course is offered again.
#[tokio::test]
async fn an_ai_proposal_whose_words_are_gone_waits_and_says_so() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let options = ReadCalendarOptions::default();
    let read = app
        .read_course_calendar("DEMO101", "gen-1", options, |_| {})
        .await
        .unwrap();
    assert!(read.passing && read.lost_quotes_in.is_empty(), "{read:?}");
    let waiting = || app.course_calendar("DEMO101").unwrap().proposals.remove(0);
    assert_eq!(waiting(), read);
    assert!(app.syllabus_reading_offers().unwrap().is_empty());

    let store = Store::open(&app.db_path()).unwrap();
    let syllabus = format!("{SOURCE}/syllabus/101");
    // While the changed text can't be read, nobody knows: no second reading is offered.
    store
        .set_text_state(&syllabus, TextStatus::Error, None, Some("another hash"))
        .unwrap();
    assert!(!waiting().passing);
    assert!(app.syllabus_reading_offers().unwrap().is_empty());
    store
        .set_text_state(&syllabus, TextStatus::Ok, None, Some("another hash"))
        .unwrap();
    let chunk = Chunk {
        material_id: syllabus.clone(),
        ord: 0,
        locator: None,
        text: "The dates will be posted here.".into(),
    };
    store.replace_chunks(&syllabus, &[chunk]).unwrap();
    let left = waiting();
    assert_eq!(left.id, read.id);
    assert_eq!(left.lost_quotes_in, ["Syllabus"]);
    assert!(!left.passing);
    let refused = app.accept_passing_proposals(vec![read.id]).unwrap_err();
    assert_eq!(refused.kind, AppErrorKind::Invalid);
    assert_eq!(app.syllabus_reading_offers().unwrap().len(), 1);
    // Their own decision still counts.
    let view = app.accept_calendar_proposal(read.id, None).unwrap();
    assert!(view.accepted.unwrap().stale);
}

/// The outline gets another id while an AI's proposal waits: its file was renamed, or uploaded
/// again as it was. All its words are there, so the proposal stays as it is and no second reading
/// is offered. Another text under another id has them no more, nor has one the student took out.
#[tokio::test]
async fn an_ai_proposal_waits_unchanged_while_its_outline_gets_another_id() {
    for own in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_courses(temp.path());
        let server = with_local_model(&app).await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(answer(&good_extraction()))
            .mount(&server)
            .await;
        let options = ReadCalendarOptions::default();
        let read = app
            .read_course_calendar("DEMO101", "gen-1", options, |_| {})
            .await
            .unwrap();
        let waiting = || app.course_calendar("DEMO101").unwrap().proposals.remove(0);
        let offers = || app.syllabus_reading_offers().unwrap().len();
        assert_eq!((waiting(), offers()), (read.clone(), 0));

        let store = Store::open(&app.db_path()).unwrap();
        let (old, new) = ("syllabus/101", "file/syllabus-again");
        let sql = "UPDATE materials SET id = ?2 WHERE id = ?1";
        let ids = (format!("{SOURCE}/{old}"), format!("{SOURCE}/{new}"));
        let text = store.get_chunks(&ids.0, 0, None).unwrap();
        store.replace_chunks(&ids.0, &[]).unwrap();
        assert_eq!(store.conn().execute(sql, ids.clone()).unwrap(), 1);
        let moved = text.into_iter().map(|chunk| Chunk {
            material_id: ids.1.clone(),
            ..chunk
        });
        let moved: Vec<Chunk> = moved.collect();
        store.replace_chunks(&ids.1, &moved).unwrap();
        assert!(waiting().passing);
        assert_eq!((waiting(), offers()), (read.clone(), 0));

        app.set_calendar_sources("DEMO101", vec![], vec![ids.1.clone()])
            .unwrap();
        assert_eq!(waiting().lost_quotes_in, ["Syllabus"]);
        app.set_calendar_sources("DEMO101", vec![ids.1.clone()], vec![])
            .unwrap();
        assert!(waiting().passing);

        // The dates in force are offered the new words, so there the old ones count as gone. Dates that
        // the student saved in the form don't need them.
        let view = match own {
            true => app.save_proposal_dates(read.id, plain_form()),
            false => app.accept_calendar_proposal(read.id, None),
        };
        let accepted = view.unwrap().accepted.unwrap();
        assert_eq!((accepted.stale, accepted.in_doubt), (!own, !own));
    }
}

/// The same when the file under the new id has another text.
#[tokio::test]
async fn an_ai_proposal_says_so_when_another_outline_replaced_its_own() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let options = ReadCalendarOptions::default();
    app.read_course_calendar("DEMO101", "gen-1", options, |_| {})
        .await
        .unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    let (old, new) = (
        format!("{SOURCE}/syllabus/101"),
        format!("{SOURCE}/file/syllabus-again"),
    );
    store.replace_chunks(&old, &[]).unwrap();
    let sql = "UPDATE materials SET id = ?2, content_hash = 'another text' WHERE id = ?1";
    assert_eq!(store.conn().execute(sql, (&old, &new)).unwrap(), 1);
    let left = app.course_calendar("DEMO101").unwrap().proposals.remove(0);
    assert_eq!(left.lost_quotes_in, ["Syllabus"]);
    assert!(!left.passing);
    assert_eq!(app.syllabus_reading_offers().unwrap().len(), 1);
}

#[test]
fn the_student_chooses_which_materials_are_read() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let slides = format!("{SOURCE}/file/outline");
    let candidates = app
        .set_calendar_sources("DEMO101", vec![], vec![slides.clone()])
        .unwrap();
    let outline = candidates.iter().find(|c| c.material_id == slides).unwrap();
    assert_eq!(outline.left_out, Some(CandidateLeftOut::ExcludedByStudent));
    // A material of another course is refused.
    let other = format!("{SOURCE}/file/slides");
    let err = app
        .set_calendar_sources("DEMO101", vec![other], vec![])
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Invalid);
}

#[tokio::test]
async fn the_scan_proposes_and_the_student_decides() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let proposal = app
        .scan_course_calendar("DEMO101")
        .unwrap()
        .expect("dates in the syllabus");
    assert_eq!(proposal.origin, CalendarOrigin::Scan);
    assert_eq!(proposal.calendar.segments[0].first_class, day(-13));
    assert_eq!(proposal.calendar.segments[0].last_class, Some(day(70)));
    assert!(proposal.ai_label.is_none());
    let view = app.course_calendar("DEMO101").unwrap();
    assert_eq!(view.status, CalendarStatus::Proposed);
    assert_eq!(view.proposals[0].id, proposal.id);

    // Dismissed: the same materials aren't scanned into a proposal again.
    app.dismiss_calendar_proposal(proposal.id).unwrap();
    assert!(app.scan_course_calendar("DEMO101").unwrap().is_none());
    assert_eq!(
        app.dismiss_calendar_proposal(proposal.id).unwrap_err().kind,
        AppErrorKind::NotFound
    );

    // The dates form puts the student's own calendar in force; "Undo" clears it.
    let view = app
        .set_course_dates(
            "DEMO101",
            Some(pagelamp_app::CourseDatesInput {
                first_class: Some(day(-13)),
                first_week_number: None,
                last_class: Some(day(70)),
                exams_end: None,
                final_exam_on: None,
                no_final_exam: false,
                breaks: vec![],
                second_segment: None,
            }),
        )
        .unwrap();
    assert_eq!(view.status, CalendarStatus::Accepted);
    assert_eq!(view.accepted.unwrap().origin, CalendarOrigin::User);
    let timeline = app.course_timeline("DEMO101").unwrap();
    assert_eq!(timeline.term.anchor_origin, Some(CalendarOrigin::User));
    let view = app.set_course_dates("DEMO101", None).unwrap();
    assert!(view.accepted.is_none());
    // Dates the form can't take are all reported.
    let err = app
        .set_course_dates(
            "DEMO101",
            Some(pagelamp_app::CourseDatesInput {
                first_class: Some(day(10)),
                first_week_number: None,
                last_class: Some(day(0)),
                exams_end: None,
                final_exam_on: None,
                no_final_exam: false,
                breaks: vec![],
                second_segment: None,
            }),
        )
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Invalid);
    // Downloading chosen files takes the course's own files only.
    for ids in [vec![], vec![format!("{SOURCE}/syllabus/101")]] {
        let err = app
            .download_material_files("DEMO101", ids, |_| {})
            .await
            .unwrap_err();
        assert_eq!(err.kind, AppErrorKind::Invalid);
    }
}

#[tokio::test]
async fn a_model_reads_the_syllabus_into_a_proposal_the_student_accepts() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    assert_eq!(app.course_calendar("DEMO101").unwrap().blocked, None);
    let estimate = app
        .estimate_generation(&EstimateRequest::CourseCalendar {
            courses: vec!["DEMO101".into()],
        })
        .unwrap();
    assert_eq!(estimate.would_block, None, "{estimate:?}");
    assert!(estimate.input_tokens > 0);

    let (events, on_event) = collect();
    let proposal = app
        .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), on_event)
        .await
        .unwrap();
    assert_eq!(proposal.origin, CalendarOrigin::Ai);
    assert_eq!(proposal.calendar.segments[0].first_class, day(-13));
    assert!(proposal.passing, "{proposal:?}");
    let label = proposal.ai_label.clone().unwrap();
    assert_eq!(
        (label.backend_label.as_str(), label.model.as_str()),
        ("Ollama", "local-model")
    );
    assert!(label.on_device);
    let first = &proposal.dates[0].evidence[0];
    assert_eq!(first.quote.as_deref(), Some(first_class_words().as_str()));

    // Progress, from building the context to the end.
    let events = events.lock().unwrap().clone();
    assert!(matches!(events.first(), Some(GenEvent::Stage { .. })));
    assert!(events.iter().any(|e| matches!(
        e,
        GenEvent::Started {
            on_device: true,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(e, GenEvent::Usage { .. })));
    assert_eq!(events.last(), Some(&GenEvent::Finished { ok: true }));

    // The prompt carried the candidates' text as data, and nothing of another course.
    let chat = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.url.path() == "/api/chat")
        .unwrap();
    let sent = String::from_utf8(chat.body).unwrap();
    assert!(sent.contains("course_material") && sent.contains("Classes begin"));
    assert!(!sent.contains("Stomata"));

    // The run is on record: its usage (free here) and its generation.
    let usage = app.usage_summary(None).unwrap();
    assert_eq!(usage.rows.len(), 1);
    assert_eq!(usage.rows[0].cost_basis, CostBasis::FreeOnDevice);
    let store = Store::open(&app.db_path()).unwrap();
    assert_eq!(
        store.generation("gen-1").unwrap().unwrap().status,
        GenerationStatus::Accepted
    );

    // The proposal waits for the student; accepting puts it in force.
    let view = app.course_calendar("DEMO101").unwrap();
    assert_eq!(
        (view.status, view.proposals.len()),
        (CalendarStatus::Proposed, 1)
    );
    let view = app.accept_calendar_proposal(proposal.id, None).unwrap();
    assert_eq!(view.status, CalendarStatus::Accepted);
    let accepted = view.accepted.unwrap();
    assert_eq!(accepted.origin, CalendarOrigin::Ai);
    assert!(accepted.ai_label.unwrap().on_device);
    let timeline = app.course_timeline("DEMO101").unwrap();
    assert_eq!(timeline.term.anchor_origin, Some(CalendarOrigin::Ai));
    assert!(timeline.term.week_one_monday.is_some());
}

/// What the materials state in plain words is looked up beside the model's answer: in the
/// outlines that are read, never in one the student removed, nor in another material whose
/// dated part went along.
#[tokio::test]
async fn a_removed_outline_is_not_searched_for_dates_either() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let other_dates = format!(
        "Classes begin {}. The last class is on {}.",
        spoken(day(-12)),
        spoken(day(71))
    );
    let store = Store::open(&app.db_path()).unwrap();
    for (id, title) in [
        ("file/old", "Old course outline.pdf"),
        ("file/notes", "Notes for tutorials"),
    ] {
        add_material(&store, "101", id, MaterialKind::File, title, &other_dates);
    }
    drop(store);
    let notes = format!("{SOURCE}/file/notes");
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let read = async |id: &str| {
        let options = ReadCalendarOptions::default();
        app.read_course_calendar("DEMO101", id, options, |_| {})
            .await
            .unwrap()
    };
    let sources = |proposal: &CalendarProposal| -> Vec<String> {
        let conflicts = proposal.conflicts.iter().flat_map(|c| &c.options);
        conflicts
            .flat_map(|option| &option.evidence)
            .map(|evidence| evidence.title.clone())
            .collect()
    };

    // Read too: its dates, which the model passed over, are shown beside the others.
    app.set_calendar_sources("DEMO101", vec![], vec![notes.clone()])
        .unwrap();
    let proposal = read("gen-1").await;
    assert!(!proposal.passing);
    assert!(sources(&proposal).contains(&"Old course outline.pdf".to_string()));

    let old = format!("{SOURCE}/file/old");
    app.set_calendar_sources("DEMO101", vec![], vec![old])
        .unwrap();
    let proposal = read("gen-2").await;
    assert!(proposal.passing, "{proposal:?}");

    // The notes' dated part goes to the model, and the notes are still no outline.
    app.set_calendar_sources("DEMO101", vec![notes], vec![])
        .unwrap();
    let proposal = read("gen-3").await;
    assert_eq!(sources(&proposal), Vec::<String>::new());
}

/// The notes' "class events (which can include some deadlines)": the events a calendar feed says
/// are an assignment, a quiz or an exam stay here, but a due item it doesn't say that of is a
/// class event, and goes with its title and day.
#[tokio::test]
async fn a_reading_sends_class_events_and_the_deadlines_no_feed_marks() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let on = day(5);
    let event = |id: &str, title: &str, end: &str| {
        let on = on.format("%Y%m%d");
        format!(
            "BEGIN:VEVENT\r\nUID:{id}\r\nDTSTART:{on}T120000Z\r\nDTEND:{on}T{end}Z\r\n\
             SUMMARY:{title} [DEMO101]\r\nEND:VEVENT\r\n"
        )
    };
    // The same start and end: due then, as Canvas writes its assignments.
    let due = "120000";
    let feed = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Demo//EN\r\n{}{}{}{}{}END:VCALENDAR\r\n",
        event("tutorial", "Tutorial", "130000"),
        event("essay", "Essay draft", due),
        event("ps", "Problem set 2", due),
        event("quiz", "Quiz 3", due),
        event("exam", "Midterm exam", "140000"),
    );
    Mock::given(method("GET"))
        .and(path("/feed.ics"))
        .respond_with(ResponseTemplate::new(200).set_body_string(feed))
        .mount(&server)
        .await;
    let source = app
        .add_ical_source(&format!("{}/feed.ics", server.uri()), None)
        .await
        .unwrap();
    app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {})
        .await
        .unwrap();
    let listed = app.list_deadlines(Some("DEMO101"), 30, 0).unwrap();
    let essay = listed
        .iter()
        .find(|d| d.event.title == "Essay draft")
        .unwrap();
    assert!(essay.event.due_at.is_some(), "a deadline: {listed:?}");

    app.read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap();
    let chat = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.url.path() == "/api/chat")
        .unwrap();
    let sent = String::from_utf8(chat.body).unwrap();
    for title in ["Tutorial", "Essay draft"] {
        assert!(
            sent.contains(&format!("- {on}: {title}")),
            "{title}: {sent}"
        );
    }
    for title in ["Problem set 2", "Quiz 3", "Midterm exam"] {
        assert!(!sent.contains(title), "{title}: {sent}");
    }
}

#[tokio::test]
async fn an_answer_without_supported_dates_is_bad_output() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    let invented = json!({
        "stated_term": {"text": null, "quote": null, "source": null},
        "claims": [claim("first_class", day(-6), "Classes begin whenever you like.", "c1")],
        "weeks": [],
        "not_found": []
    });
    Mock::given(method("POST"))
        .respond_with(answer(&invented))
        .mount(&server)
        .await;
    let (events, on_event) = collect();
    let err = app
        .read_course_calendar("DEMO101", "gen-2", ReadCalendarOptions::default(), on_event)
        .await
        .unwrap_err();
    assert_eq!(
        (err.kind, err.model_error),
        (AppErrorKind::Model, Some(ModelErrorKind::BadOutput))
    );
    assert_eq!(
        events.lock().unwrap().last(),
        Some(&GenEvent::Finished { ok: false })
    );
    let store = Store::open(&app.db_path()).unwrap();
    let run = store.generation("gen-2").unwrap().unwrap();
    assert_eq!(
        (run.status, run.error_kind.as_deref()),
        (GenerationStatus::Failed, Some("bad_output"))
    );
    assert!(app.course_calendar("DEMO101").unwrap().proposals.is_empty());
}

/// The tokens and outcome of the one line in the usage ledger: input, output, whether they are
/// estimated, and how the run ended.
fn only_usage_line(app: &App) -> (u64, u64, bool, String) {
    let store = Store::open(&app.db_path()).unwrap();
    let day = TimeDelta::days(1);
    let lines = store
        .ai_usage_between(Utc::now() - day, Utc::now() + day)
        .unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    (
        line.input_uncached,
        line.output,
        line.estimated,
        line.outcome.clone(),
    )
}

/// A reading that brings no answer says why, and what the model used counts all the same: a
/// provider bills a cut-off, an unusable and a broken-off answer, but not a refused request.
#[tokio::test]
async fn a_reading_without_an_answer_says_why_and_counts_its_tokens() {
    let stream = |lines: &[serde_json::Value]| {
        let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
        ResponseTemplate::new(200)
            .insert_header("content-type", "application/x-ndjson")
            .set_body_string(body)
    };
    let some_text = json!({"model": "local-model", "done": false,
                           "message": {"role": "assistant", "content": "{\"claims\": ["}});
    let done = |reason: &str, output: u32| {
        json!({"model": "local-model", "done": true, "done_reason": reason,
               "message": {"role": "assistant", "content": ""},
               "prompt_eval_count": 900, "eval_count": output})
    };
    let cut_off = stream(&[some_text.clone(), done("length", 4000)]);
    let unusable = stream(&[some_text.clone(), done("stop", 80)]);
    let broke_off = stream(&[some_text, json!({"error": "the model runner has stopped"})]);
    let refused =
        ResponseTemplate::new(404).set_body_json(json!({"error": "model 'local-model' not found"}));
    for (response, kind, outcome, input, output, estimated) in [
        (cut_off, ModelErrorKind::CutOff, "cut_off", 900, 4000, false),
        (
            unusable,
            ModelErrorKind::BadOutput,
            "failed",
            900,
            80,
            false,
        ),
        (
            refused,
            ModelErrorKind::ModelNotFound,
            "failed",
            0,
            0,
            false,
        ),
        (broke_off, ModelErrorKind::Overloaded, "failed", 0, 8, true),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_courses(temp.path());
        let server = with_local_model(&app).await;
        Mock::given(method("POST"))
            .respond_with(response)
            .mount(&server)
            .await;
        let options = ReadCalendarOptions::default();
        let err = app
            .read_course_calendar("DEMO101", "gen-1", options, |_| {})
            .await
            .unwrap_err();
        assert_eq!(
            (err.kind, err.model_error),
            (AppErrorKind::Model, Some(kind))
        );
        let run = Store::open(&app.db_path())
            .unwrap()
            .generation("gen-1")
            .unwrap()
            .unwrap();
        assert_eq!(
            (run.status, run.error_kind.as_deref()),
            (GenerationStatus::Failed, Some(kind.as_str()))
        );
        let line = only_usage_line(&app);
        if estimated {
            assert!(line.0 > 1000, "the prompt was read: {line:?}");
            assert_eq!((line.1, line.2, line.3.as_str()), (output, true, outcome));
        } else {
            assert_eq!(line, (input, output, false, outcome.to_string()));
        }
        assert!(app.course_calendar("DEMO101").unwrap().proposals.is_empty());
    }
}

/// A full-year table of two lectures a week fits into a cloud answer. On this computer the
/// limit is lower, since the memory the model takes grows with it. The estimate counts the
/// limit the request then sends.
#[tokio::test]
async fn a_reading_may_write_more_in_the_cloud_than_on_this_computer() {
    for (cloud, limit) in [(true, 8_000), (false, 4_000)] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_courses(temp.path());
        let model = if cloud {
            json!([{ "name": "local-model", "remote_host": "https://ollama.com:443" }])
        } else {
            json!([{ "name": "local-model" }])
        };
        let server = with_local_model_listing(&app, tags(model)).await;
        let backend = BackendRef::Provider {
            provider_id: "ollama".into(),
        };
        if cloud {
            acknowledge_cloud_note(&app, &backend).await;
            app.acknowledge_unpriced_model(&backend, "local-model")
                .unwrap();
            app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
                .unwrap();
        }
        app.list_models(&backend).await.unwrap();
        Mock::given(method("POST"))
            .respond_with(answer(&good_extraction()))
            .mount(&server)
            .await;
        let estimate = app
            .estimate_generation(&EstimateRequest::CourseCalendar {
                courses: vec!["DEMO101".into()],
            })
            .unwrap();
        assert_eq!(estimate.max_output_tokens, limit);
        app.read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
            .await
            .unwrap();
        let requests = server.received_requests().await.unwrap();
        let sent: serde_json::Value =
            serde_json::from_slice(&requests.last().unwrap().body).unwrap();
        assert_eq!(sent["options"]["num_predict"], limit);
    }
}

/// A server of the student's own on this computer (`custom`) counts as the cloud for what may be
/// sent, since it can't say where its models run, but its window is as small as that of other
/// models here, and unknown: it is asked for no more than they are.
#[tokio::test]
async fn a_server_of_ones_own_here_is_the_cloud_but_gets_the_local_limit() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_custom_server(&app).await;
    let request = EstimateRequest::CourseCalendar {
        courses: vec!["DEMO101".into()],
    };
    let blocked = app.estimate_generation(&request).unwrap().would_block;
    assert_eq!(blocked, Some(BlockReason::MaterialSharingUnanswered));
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    let chunk = json!({ "model": "local-model", "choices": [{
        "delta": { "content": good_extraction().to_string() }, "finish_reason": "stop" }] });
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {chunk}\n\ndata: [DONE]\n\n")),
        )
        .mount(&server)
        .await;
    let estimate = app.estimate_generation(&request).unwrap();
    assert_eq!(estimate.max_output_tokens, 4_000);
    app.read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    let sent: serde_json::Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
    assert_eq!(sent["max_tokens"], 4_000);
}

#[tokio::test]
async fn activity_lists_a_generation_until_it_ends() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    let read = |generation_id: &'static str| {
        let app = app.clone();
        tokio::spawn(async move {
            app.read_course_calendar(
                "DEMO101",
                generation_id,
                ReadCalendarOptions::default(),
                |_| {},
            )
            .await
        })
    };

    // Completed: listed while the model answers, gone once the proposal is stored.
    Mock::given(method("POST"))
        .respond_with(answer(&good_extraction()).set_delay(Duration::from_millis(1500)))
        .mount(&server)
        .await;
    let task = read("gen-done");
    wait_for_request(&server).await;
    assert_eq!(running_generations(&app), ["gen-done"]);
    task.await.unwrap().unwrap();
    assert!(app.activity().items.is_empty());

    // Failed: the answer is checked (and fails) before the run ends.
    reset_listing(&server).await;
    let invented = json!({
        "stated_term": {"text": null, "quote": null, "source": null},
        "claims": [claim("first_class", day(-6), "Classes begin whenever you like.", "c1")],
        "weeks": [],
        "not_found": []
    });
    Mock::given(method("POST"))
        .respond_with(answer(&invented).set_delay(Duration::from_millis(1500)))
        .mount(&server)
        .await;
    let task = read("gen-failed");
    wait_for_request(&server).await;
    assert_eq!(running_generations(&app), ["gen-failed"]);
    let err = task.await.unwrap().unwrap_err();
    assert_eq!(err.model_error, Some(ModelErrorKind::BadOutput));
    assert!(app.activity().items.is_empty());

    // Blocked by the gate: nothing left behind.
    let err = app
        .read_course_calendar(
            "DEMO505",
            "gen-blocked",
            ReadCalendarOptions::default(),
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::CourseAiTurnedOff));
    assert!(app.activity().items.is_empty());

    // Cancelled: a second reading with the same id is busy, and the stop ends the run.
    reset_listing(&server).await;
    Mock::given(method("POST"))
        .respond_with(answer(&good_extraction()).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;
    let task = read("gen-stopped");
    wait_for_request(&server).await;
    assert_eq!(running_generations(&app), ["gen-stopped"]);
    let busy = app
        .read_course_calendar(
            "DEMO101",
            "gen-stopped",
            ReadCalendarOptions::default(),
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(busy.kind, AppErrorKind::Busy);
    assert_eq!(running_generations(&app), ["gen-stopped"]);
    app.cancel_generation("gen-stopped").unwrap();
    let err = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Cancelled);
    assert!(app.activity().items.is_empty());
}

#[tokio::test]
async fn changing_a_course_s_ai_settings_stops_its_reading() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    let read = |generation_id: &'static str| {
        let app = app.clone();
        tokio::spawn(async move {
            app.read_course_calendar(
                "DEMO101",
                generation_id,
                ReadCalendarOptions::default(),
                |_| {},
            )
            .await
        })
    };
    let slow = |delay: Duration| {
        let server = &server;
        async move {
            server.reset().await;
            Mock::given(method("GET"))
                .and(path("/api/tags"))
                .respond_with(tags(json!([{ "name": "local-model" }])))
                .mount(server)
                .await;
            Mock::given(method("POST"))
                .respond_with(answer(&good_extraction()).set_delay(delay))
                .mount(server)
                .await;
        }
    };
    // Another window turns the course's AI off, hides it or marks it prohibited while the
    // model is being asked: the reading stops.
    type Change = fn(&App);
    let changes: [(&'static str, Change, Change); 3] = [
        (
            "gen-off",
            |app| app.set_course_ai_access("DEMO101", false).unwrap(),
            |app| app.set_course_ai_access("DEMO101", true).unwrap(),
        ),
        (
            "gen-hidden",
            |app| app.set_course_hidden("DEMO101", true).unwrap(),
            |app| app.set_course_hidden("DEMO101", false).unwrap(),
        ),
        (
            "gen-prohibited",
            |app| {
                app.set_course_policy("DEMO101", AiPolicy::Prohibited, None)
                    .unwrap()
            },
            |app| {
                app.set_course_policy("DEMO101", AiPolicy::Unknown, None)
                    .unwrap()
            },
        ),
    ];
    for (id, change, undo) in changes {
        slow(Duration::from_secs(30)).await;
        let task = read(id);
        wait_for_request(&server).await;
        change(&app);
        let err = tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(err.kind, AppErrorKind::Cancelled, "{id}");
        undo(&app);
    }
    // Question (b) stops cloud runs only: this model is on this computer, so no answer does.
    slow(Duration::from_millis(1500)).await;
    let task = read("gen-local");
    wait_for_request(&server).await;
    for answer in MaterialSharing::ALL {
        app.set_course_material_sharing("DEMO101", answer).unwrap();
    }
    let proposal = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap();
    assert!(proposal.is_ok(), "{proposal:?}");
}

/// Taking "allowed" back, whatever the new answer, stops the course's reading with a cloud
/// model at once: a retry or a repair would send the text again. Saying "allowed" once more, or
/// answering for another course, stops nothing.
#[tokio::test]
async fn leaving_allowed_stops_a_cloud_reading() {
    for (index, (answer_now, reason)) in HELD.into_iter().enumerate() {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_courses(temp.path());
        let server = with_cloud_model(&app).await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(answer(&good_extraction()).set_delay(Duration::from_secs(30)))
            .mount(&server)
            .await;
        let task = {
            let app = app.clone();
            tokio::spawn(async move {
                app.read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
                    .await
            })
        };
        wait_for_request(&server).await;
        app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
            .unwrap();
        app.set_course_material_sharing("DEMO202", MaterialSharing::NotSure)
            .unwrap();
        app.set_course_material_sharing("DEMO202", MaterialSharing::NotAllowed)
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!task.is_finished(), "{answer_now:?}");

        app.set_course_material_sharing("DEMO101", answer_now)
            .unwrap();
        let err = tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(err.kind, AppErrorKind::Cancelled, "{answer_now:?}");
        assert_eq!(chats(&server).await.len(), 1, "{answer_now:?}");
        // From then on it is held, like a course that never was allowed.
        let err = app
            .read_course_calendar("DEMO101", "gen-2", ReadCalendarOptions::default(), |_| {})
            .await
            .unwrap_err();
        assert_eq!(err.blocked, Some(reason), "{index}");
        assert_eq!(chats(&server).await.len(), 1, "{answer_now:?}");
    }
}

/// Removing a course, or its whole source, while the model is being asked stops the reading: a
/// retry would send a removed course's text again. Nothing is kept of it once the course's data
/// is deleted.
#[tokio::test]
async fn removing_a_course_or_its_source_stops_its_reading() {
    for removal in ["pending", "purged", "source"] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_courses(temp.path());
        let server = with_local_model(&app).await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(answer(&good_extraction()).set_delay(Duration::from_secs(30)))
            .mount(&server)
            .await;
        let task = {
            let app = app.clone();
            tokio::spawn(async move {
                app.read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
                    .await
            })
        };
        wait_for_request(&server).await;
        if removal == "source" {
            app.remove_source(SOURCE).unwrap();
        } else {
            let options = pagelamp_app::RemoveOptions {
                reason: None,
                keep_downloaded_files: true,
                purge_now: removal == "purged",
                delete_pre_update_backup: false,
            };
            app.remove_courses(vec!["DEMO101".into()], options)
                .await
                .unwrap();
        }
        let err = tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect(removal)
            .unwrap()
            .unwrap_err();
        let kind = (err.kind, err.message);
        assert_eq!(kind.0, AppErrorKind::Cancelled, "{removal}: {}", kind.1);
        let store = Store::open(&app.db_path()).unwrap();
        let kept = store.generation("gen-1").unwrap().map(|run| run.status);
        let expected = (removal == "pending").then_some(GenerationStatus::Cancelled);
        assert_eq!(kept, expected, "{removal}");
    }
}

/// The usage rows of the runs that just ended.
fn usage_rows(app: &App) -> Vec<pagelamp_core::ai::UsageRecord> {
    let now = Utc::now();
    let (from, to) = (now - TimeDelta::days(1), now + TimeDelta::days(1));
    let store = Store::open(&app.db_path()).unwrap();
    store.ai_usage_between(from, to).unwrap()
}

/// What happens to a reading whose answer is there, before its proposal is stored (`change` runs
/// on the "validating" stage): its result, the stored run's status, how many usage rows and
/// proposals there are.
async fn changed_before_the_last_step(
    change: impl Fn(&App) + Send + Sync,
) -> (
    std::result::Result<(), AppErrorKind>,
    Option<GenerationStatus>,
    usize,
    usize,
) {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_cloud_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let changed = std::sync::atomic::AtomicBool::new(false);
    let validating = GenEvent::Stage {
        stage: GenStage::Validating,
    };
    let result = app
        .read_course_calendar(
            "DEMO101",
            "gen-1",
            ReadCalendarOptions::default(),
            |event| {
                if event == validating {
                    change(&app);
                    changed.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            },
        )
        .await;
    assert!(changed.into_inner(), "the answer never came: {result:?}");
    let store = Store::open(&app.db_path()).unwrap();
    (
        result.map(|_| ()).map_err(|err| err.kind),
        store.generation("gen-1").unwrap().map(|run| run.status),
        usage_rows(&app).len(),
        store.calendar_proposals(&course_id("101")).unwrap().len(),
    )
}

/// A source unticked after the model's answer came, but before its proposal is stored: the
/// reading ends as stopped and leaves no proposal that quotes the source, also when the change
/// came from another process (which can't stop this one's reading). The text did go out, so the
/// usage row stays. Ticking a source at that moment changes nothing.
#[tokio::test]
async fn a_source_unticked_before_the_last_step_gives_no_proposal() {
    let outline = format!("{SOURCE}/file/outline");
    let schedule = format!("{SOURCE}/file/schedule");
    let status = Some(GenerationStatus::Cancelled);
    let stopped = (Err(AppErrorKind::Cancelled), status, 1, 0);
    let ended = changed_before_the_last_step(|app| {
        app.set_calendar_sources("DEMO101", vec![], vec![outline.clone()])
            .unwrap();
    });
    assert_eq!(ended.await, stopped);

    let ended = changed_before_the_last_step(|app| {
        Store::open(&app.db_path())
            .unwrap()
            .set_calendar_sources(&course_id("101"), &[(outline.clone(), false)].into())
            .unwrap();
    });
    assert_eq!(ended.await, stopped);

    // Stopped by its own id, as from the screen.
    let ended = changed_before_the_last_step(|app| {
        app.cancel_generation("gen-1").unwrap();
    });
    assert_eq!(ended.await, stopped);

    // A source ticked, and one unticked that gave this reading nothing (no text yet).
    let ended = changed_before_the_last_step(|app| {
        Store::open(&app.db_path())
            .unwrap()
            .set_calendar_sources(
                &course_id("101"),
                &[(outline.clone(), true), (schedule.clone(), false)].into(),
            )
            .unwrap();
    });
    let kept = (Ok(()), Some(GenerationStatus::Accepted), 1, 1);
    assert_eq!(ended.await, kept);

    // The course deleted by another process: nothing is kept.
    let ended = changed_before_the_last_step(|app| {
        let store = Store::open(&app.db_path()).unwrap();
        let (id, now) = (course_id("101"), Utc::now());
        let other = pagelamp_core::removal::RemovalReason::Other;
        store.remove_course(&id, other, true, false, now).unwrap();
        store.purge_course(&id, now, false).unwrap();
    });
    let nothing = (Err(AppErrorKind::Cancelled), None, 1, 0);
    assert_eq!(ended.await, nothing);
}

/// What another process may store while this one reads (it can't stop this one's readings).
type Elsewhere = fn(&Store);

/// Another process changes DEMO101's answer to question (b).
fn answered(store: &Store, answer: MaterialSharing) {
    store
        .set_course_material_sharing(&course_id("101"), answer)
        .unwrap()
}

/// Every answer but "allowed": what it says when a cloud model would read the course.
const HELD: [(MaterialSharing, BlockReason); 3] = [
    (
        MaterialSharing::Unanswered,
        BlockReason::MaterialSharingUnanswered,
    ),
    (
        MaterialSharing::NotSure,
        BlockReason::MaterialSharingNotSure,
    ),
    (
        MaterialSharing::NotAllowed,
        BlockReason::MaterialSharingNotAllowed,
    ),
];

/// The same changes made by another process; they close DEMO101 to a cloud model only.
const LEAVES_ALLOWED: [(&str, Elsewhere); 3] = [
    ("unanswered", |store| {
        answered(store, MaterialSharing::Unanswered)
    }),
    ("not sure", |store| {
        answered(store, MaterialSharing::NotSure)
    }),
    ("not allowed", |store| {
        answered(store, MaterialSharing::NotAllowed)
    }),
];

/// What closes DEMO101 to any model.
const CLOSES_THE_COURSE: [(&str, Elsewhere); 4] = [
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
    ("hidden", |store| {
        store.set_course_hidden(&course_id("101"), true).unwrap()
    }),
    ("removed", |store| {
        let other = pagelamp_core::removal::RemovalReason::Other;
        store
            .remove_course(&course_id("101"), other, true, false, Utc::now())
            .unwrap();
    }),
];

/// The gate is asked once more before a proposal is stored, whatever closed the course and
/// whichever process did.
#[tokio::test]
async fn a_course_closed_before_the_last_step_gets_no_proposal() {
    for (name, close) in CLOSES_THE_COURSE.into_iter().chain(LEAVES_ALLOWED) {
        let ended = changed_before_the_last_step(|app| {
            close(&Store::open(&app.db_path()).unwrap());
        })
        .await;
        let status = Some(GenerationStatus::Cancelled);
        let stopped = (Err(AppErrorKind::Cancelled), status, 1, 0);
        assert_eq!(ended, stopped, "{name}");
    }
}

/// A reading with a cloud model during which `change` happens between its gate and its first
/// request: it ends as stopped, nothing is sent, and no run is in the usage ledger.
async fn sends_nothing_when_changed_before_the_first_request(
    name: &str,
    change: impl Fn(&App) + Send + Sync,
) {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_cloud_model(&app).await;
    let result = app
        .read_course_calendar(
            "DEMO101",
            "gen-1",
            ReadCalendarOptions::default(),
            |event| {
                if matches!(event, GenEvent::Started { .. }) {
                    change(&app);
                }
            },
        )
        .await;
    assert_eq!(result.unwrap_err().kind, AppErrorKind::Cancelled, "{name}");
    assert!(chats(&server).await.is_empty(), "{name}");
    assert_eq!(usage_rows(&app), [], "{name}");
}

/// Closed or stopped between the gate and the first request: nothing is sent, nothing counted.
#[tokio::test]
async fn a_course_closed_before_the_first_request_sends_nothing() {
    for (name, close) in CLOSES_THE_COURSE.into_iter().chain(LEAVES_ALLOWED) {
        sends_nothing_when_changed_before_the_first_request(name, |app| {
            close(&Store::open(&app.db_path()).unwrap());
        })
        .await;
    }
    sends_nothing_when_changed_before_the_first_request("stopped", |app| {
        app.cancel_generation("gen-1").unwrap();
    })
    .await;
}

/// A server that turns a reading away for now while another process runs `change`, then answers:
/// how the reading ended, how many requests had its text and how many usage rows there are.
async fn changed_before_a_retry(
    cloud: bool,
    change: Elsewhere,
) -> (std::result::Result<(), AppErrorKind>, usize, usize) {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = if cloud {
        with_cloud_model(&app).await
    } else {
        with_local_model(&app).await
    };
    let db = app.db_path();
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(move |_: &wiremock::Request| {
            change(&Store::open(&db).unwrap());
            ResponseTemplate::new(429).insert_header("retry-after", "0")
        })
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let result = app
        .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await;
    (
        result.map(|_| ()).map_err(|err| err.kind),
        chats(&server).await.len(),
        usage_rows(&app).len(),
    )
}

/// The provider removed and the same one added again: the same id, and only the time it was added
/// says that it isn't the one a reading started with.
fn provider_added_again(store: &Store) {
    let mut row = store.model_provider("ollama").unwrap().unwrap();
    assert!(store.delete_model_provider("ollama").unwrap());
    row.created_at += chrono::Duration::hours(1);
    store.insert_model_provider(&row).unwrap();
}

/// No retry sends the text again once the course is closed to the model, one of the materials is
/// removed or the provider is, also when another process did it. The request that went out
/// stays in the usage ledger, also when its provider is gone: it may have cost something.
#[tokio::test]
async fn a_retry_asks_the_gate_again() {
    let others: [(&str, Elsewhere); 4] = [
        ("source unticked", |store| {
            let outline = format!("{SOURCE}/file/outline");
            store
                .set_calendar_sources(&course_id("101"), &[(outline, false)].into())
                .unwrap()
        }),
        ("provider removed", |store| {
            assert!(store.delete_model_provider("ollama").unwrap());
        }),
        ("provider added again", provider_added_again),
        ("deleted", |store| {
            let (id, now) = (course_id("101"), Utc::now());
            let other = pagelamp_core::removal::RemovalReason::Other;
            store.remove_course(&id, other, true, false, now).unwrap();
            store.purge_course(&id, now, false).unwrap();
        }),
    ];
    let closes = CLOSES_THE_COURSE.into_iter().chain(LEAVES_ALLOWED);
    for (name, change) in closes.chain(others) {
        let ended = changed_before_a_retry(true, change).await;
        assert_eq!(ended, (Err(AppErrorKind::Cancelled), 1, 1), "{name}");
    }
    // Nothing changed, or an answer that is about the cloud with a model on this computer.
    assert_eq!(changed_before_a_retry(true, |_| {}).await, (Ok(()), 2, 1));
    for (name, answer) in LEAVES_ALLOWED {
        let ended = changed_before_a_retry(false, answer).await;
        assert_eq!(ended, (Ok(()), 2, 1), "{name}");
    }
}

/// Two sources unticked at the same moment, while a sync holds the database: both stay out.
#[test]
fn sources_unticked_at_the_same_time_both_stay_out() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let ids = ["syllabus/101", "file/outline"].map(|id| format!("{SOURCE}/{id}"));
    let sync = rusqlite::Connection::open(app.db_path()).unwrap();
    sync.execute_batch("BEGIN IMMEDIATE").unwrap();
    std::thread::scope(|scope| {
        let unticks = ids.clone().map(|id| {
            let app = &app;
            scope.spawn(move || app.set_calendar_sources("DEMO101", vec![], vec![id]))
        });
        // Both have read what they need by then, and wait to write.
        std::thread::sleep(Duration::from_millis(500));
        sync.execute_batch("COMMIT").unwrap();
        for untick in unticks {
            untick.join().unwrap().unwrap();
        }
    });
    let signals = Store::open(&app.db_path())
        .unwrap()
        .calendar_signals(&course_id("101"))
        .unwrap();
    assert_eq!(signals.choices, ids.map(|id| (id, false)).into());
}

/// Lecture slides that give a reading only their dated parts are in the list with the others:
/// out when unticked, and ticked again they give the same parts, not the whole text. Adding a
/// material that isn't listed adds all of it.
#[tokio::test]
async fn a_source_of_dated_parts_is_unticked_and_ticked_like_the_others() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let midterm = format!("Midterm: {} datedcanary", spoken(day(20)));
    for (id, title, text) in [
        ("file/lecture", "Lecture 1", midterm.as_str()),
        ("file/plain", "Lecture 2", "Stomata open in light."),
    ] {
        add_material(&store, "101", id, MaterialKind::File, title, text);
    }
    let lecture = format!("{SOURCE}/file/lecture");
    let state = |candidates: Vec<pagelamp_core::calendar::candidates::CalendarCandidate>| {
        candidates
            .into_iter()
            .find(|c| c.material_id == lecture)
            .map(|c| (c.reason, c.included, c.student_choice))
    };
    let ticked = Some((CandidateReason::DatedParts, true, None));
    let unticked = Some((CandidateReason::DatedParts, false, Some(false)));
    let view = app.course_calendar("DEMO101").unwrap();
    assert_eq!(view.candidates.len(), 4);
    assert_eq!(state(view.candidates), ticked);
    // The offer counts the materials that are read in full, as before.
    let offers = app.syllabus_reading_offers().unwrap();
    assert_eq!(offers[0].candidates, 3);

    let out = app
        .set_calendar_sources("DEMO101", vec![], vec![lecture.clone()])
        .unwrap();
    assert_eq!(state(out), unticked);
    let back = app
        .set_calendar_sources("DEMO101", vec![lecture.clone()], vec![])
        .unwrap();
    assert_eq!(state(back), ticked);

    let plain = format!("{SOURCE}/file/plain");
    let added = app
        .set_calendar_sources("DEMO101", vec![plain.clone(), lecture.clone()], vec![])
        .unwrap();
    let whole = Some((CandidateReason::StudentAdded, true, Some(true)));
    assert_eq!(state(added.clone()), whole);
    assert!(added.iter().any(|c| c.material_id == plain && c.included));
}

/// An AI read the dated parts of lecture slides, and they gave it the reading week: the proposal
/// has them among what was read for it, not among what had no place.
#[tokio::test]
async fn the_dated_parts_that_an_ai_quotes_were_read() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let monday = week_one_monday(day(28));
    let friday = monday + TimeDelta::days(4);
    let week = format!(
        "Reading week: {} to {} (no classes).",
        spoken(monday),
        spoken(friday)
    );
    let kind = MaterialKind::File;
    add_material(&store, "101", "file/lecture", kind, "Lecture 1", &week);
    let server = with_local_model(&app).await;
    let mut said = good_extraction();
    let mut off = claim("break", monday, &week, "c3");
    off["end_date"] = json!(friday.to_string());
    said["claims"].as_array_mut().unwrap().push(off);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&said))
        .mount(&server)
        .await;
    let options = ReadCalendarOptions::default();
    let read = app.read_course_calendar("DEMO101", "gen-1", options, |_| {});
    let read = read.await.unwrap();
    let row = store.calendar_row(read.id).unwrap().unwrap();
    assert_eq!(row.calendar.breaks.len(), 1, "{:?}", row.checks);
    let lecture = format!("{SOURCE}/file/lecture");
    let mut made_from = row.read_for_it();
    assert!(made_from.any(|text| text.material_id == lecture));
}

/// A material of dated parts that the student unticked gives its dated parts again when ticked,
/// also when the list doesn't show it at that moment (no candidate is read, so nothing goes
/// along with one), or when another choice is made with it.
#[test]
fn ticking_dated_parts_again_never_adds_the_whole_text() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let midterm = format!("Midterm: {}", spoken(day(20)));
    let (kind, title) = (MaterialKind::File, "Lecture 1");
    add_material(&store, "101", "file/lecture", kind, title, &midterm);
    let id = |name: &str| format!("{SOURCE}/{name}");
    let (lecture, outline) = (id("file/lecture"), id("file/outline"));
    let candidates = app.course_calendar("DEMO101").unwrap().candidates;
    let all: Vec<String> = candidates.into_iter().map(|c| c.material_id).collect();
    for together in [false, true] {
        app.set_calendar_sources("DEMO101", vec![], all.clone())
            .unwrap();
        let first = if together {
            vec![outline.clone(), lecture.clone()]
        } else {
            vec![lecture.clone()]
        };
        app.set_calendar_sources("DEMO101", first, vec![]).unwrap();
        let after = app
            .set_calendar_sources("DEMO101", vec![outline.clone()], vec![])
            .unwrap();
        let row = after.iter().find(|c| c.material_id == lecture).unwrap();
        let state = (row.reason, row.included, row.student_choice);
        let parts = (CandidateReason::DatedParts, true, None);
        assert_eq!(state, parts, "together: {together}");
    }
}

/// A removal kept by content (its material is gone) is taken back by ticking the copy.
#[test]
fn ticking_a_copy_takes_a_kept_removal_back() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let (outline, moved) = (
        format!("{SOURCE}/file/outline"),
        format!("{SOURCE}/file/moved"),
    );
    let syllabus = format!("{SOURCE}/syllabus/101");
    app.set_calendar_sources("DEMO101", vec![], vec![outline])
        .unwrap();
    store
        .prune_materials(&course_id("101"), std::slice::from_ref(&syllabus))
        .unwrap();
    let (kind, title) = (MaterialKind::File, "Course outline");
    add_material(&store, "101", "file/moved", kind, title, "Week 1 Basics");
    store
        .set_text_state(&moved, TextStatus::Ok, None, Some("hash of file/outline"))
        .unwrap();
    let state = || {
        let candidates = app.course_calendar("DEMO101").unwrap().candidates;
        let row = candidates.into_iter().find(|c| c.material_id == moved);
        row.map(|c| (c.included, c.student_choice))
    };
    assert_eq!(state(), Some((false, Some(false))));
    app.set_calendar_sources("DEMO101", vec![moved.clone()], vec![])
        .unwrap();
    assert_eq!(state(), Some((true, Some(true))));
    let signals = store.calendar_signals(&course_id("101")).unwrap();
    // (The old id stays out, should it come back.)
    let outline = format!("{SOURCE}/file/outline");
    assert_eq!(signals.choices, [(moved, true), (outline, false)].into());
}

/// What the student unticked can't be read back from the database: no model is asked, the
/// screens learn why, and everything shows as unticked. Ticking a material again is a fresh
/// start: only that one is read.
#[tokio::test]
async fn unreadable_source_choices_stop_ai_reading_until_chosen_again() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    rusqlite::Connection::open(app.db_path())
        .unwrap()
        .execute(
            r#"UPDATE courses SET calendar_sources = '{"outline": "no"}' WHERE id = ?1"#,
            [course_id("101")],
        )
        .unwrap();
    let unreadable = Some(BlockReason::SourceChoicesUnreadable);
    let view = app.course_calendar("DEMO101").unwrap();
    assert_eq!((view.blocked, view.sources_unreadable), (unreadable, true));
    assert!(view.candidates.iter().all(|c| !c.included));
    // The scan and the list need to say so too when something else blocks AI reading first.
    app.set_course_policy("DEMO101", AiPolicy::Prohibited, None)
        .unwrap();
    let view = app.course_calendar("DEMO101").unwrap();
    let prohibited = Some(BlockReason::CoursePolicyProhibited);
    assert_eq!((view.blocked, view.sources_unreadable), (prohibited, true));
    app.set_course_policy("DEMO101", AiPolicy::Unknown, None)
        .unwrap();
    assert!(app.syllabus_reading_offers().unwrap().is_empty());
    let estimate = app
        .estimate_generation(&EstimateRequest::CourseCalendar {
            courses: vec!["DEMO101".into()],
        })
        .unwrap();
    assert_eq!(estimate.would_block, unreadable);
    let err = app
        .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap_err();
    assert_eq!((err.kind, err.blocked), (AppErrorKind::Blocked, unreadable));
    assert!(chats(&server).await.is_empty());

    let outline = format!("{SOURCE}/file/outline");
    let candidates = app
        .set_calendar_sources("DEMO101", vec![outline.clone()], vec![])
        .unwrap();
    let read: Vec<&str> = candidates
        .iter()
        .filter(|c| c.included)
        .map(|c| c.material_id.as_str())
        .collect();
    assert_eq!(read, [outline.as_str()]);
    let view = app.course_calendar("DEMO101").unwrap();
    assert_eq!((view.blocked, view.sources_unreadable), (None, false));
    // Its answer quotes the syllabus, which wasn't sent: no proposal comes of it.
    let _ = app
        .read_course_calendar("DEMO101", "gen-2", ReadCalendarOptions::default(), |_| {})
        .await;
    let sent = chats(&server).await;
    assert_eq!(sent.len(), 1);
    // (The answer's schema has "Classes begin" in it.)
    assert!(sent[0].contains("Week 1 Basics") && !sent[0].contains("Office hours"));
}

#[tokio::test]
async fn a_batch_reads_course_by_course_and_can_be_stopped() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    // No model yet: each course says why it can't be read, its own reason first.
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let outcomes = app
        .read_course_calendars(
            vec!["DEMO101".into(), "DEMO505".into()],
            "batch-1",
            ReadCalendarOptions::default(),
            move |event| sink.lock().unwrap().push(event),
        )
        .await
        .unwrap();
    let blocked: Vec<Option<BlockReason>> = outcomes.iter().map(|o| o.blocked).collect();
    assert_eq!(
        blocked,
        [
            Some(BlockReason::NoModelChosen),
            Some(BlockReason::CourseAiTurnedOff)
        ]
    );
    let kinds: Vec<String> = events
        .lock()
        .unwrap()
        .iter()
        .map(|e| {
            serde_json::to_value(e).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .filter(|kind| kind != "gen")
        .collect();
    assert_eq!(
        kinds,
        [
            "course_started",
            "course_finished",
            "course_started",
            "course_finished"
        ]
    );
    assert!(matches!(
        &events.lock().unwrap().last(),
        Some(CalendarBatchEvent::CourseFinished { outcome }) if outcome.course_id == course_id("505")
    ));

    // With a model: a slow answer, stopped by the batch's id.
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&good_extraction()).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;
    let app2 = app.clone();
    let task = tokio::spawn(async move {
        app2.read_course_calendars(
            vec!["DEMO101".into(), "DEMO202".into()],
            "batch-2",
            ReadCalendarOptions::default(),
            |_| {},
        )
        .await
    });
    wait_for_request(&server).await;
    // The batch is one item of `activity()`, its course's run part of it.
    assert_eq!(running_generations(&app), ["batch-2"]);
    app.cancel_generation("batch-2").unwrap();
    let outcomes = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(app.activity().items.is_empty());
    assert_eq!(outcomes.len(), 1, "the rest is not read");
    assert_eq!(outcomes[0].error, Some(AppErrorKind::Cancelled));
    let store = Store::open(&app.db_path()).unwrap();
    assert_eq!(
        store.generation("batch-2-0").unwrap().unwrap().status,
        GenerationStatus::Cancelled
    );
}

/// DEMO101, 202, 303 and 404 can all be read.
fn app_with_four_outlines(dir: &Path) -> App {
    let app = app_with_courses(dir);
    let store = Store::open(&app.db_path()).unwrap();
    for external in ["202", "303", "404"] {
        let text = format!(
            "{} {} {}",
            first_class_words(),
            last_class_words(),
            "Office hours are posted on the course page every week. ".repeat(4)
        );
        let id = format!("syllabus/{external}");
        let kind = MaterialKind::Syllabus;
        add_material(&store, external, &id, kind, "Syllabus", &text);
    }
    app.set_course_hidden("DEMO303", false).unwrap();
    app.set_course_policy("DEMO404", AiPolicy::Unknown, None)
        .unwrap();
    app
}

/// A second reading of a course would send, and bill, the same text again: whichever way both
/// began, the second ends as `busy` and sends nothing.
#[tokio::test]
async fn a_course_is_read_by_one_reading_at_a_time() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_four_outlines(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&good_extraction()).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;
    let options = ReadCalendarOptions::default();
    let single = |id: &'static str| app.read_course_calendar("DEMO202", id, options, |_| {});
    let batch = {
        let app = app.clone();
        // A course named twice is read once.
        let courses = ["DEMO101", "DEMO202", "DEMO101"].map(String::from).to_vec();
        tokio::spawn(async move {
            app.read_course_calendars(courses, "batch", options, |_| {})
                .await
        })
    };
    wait_for_request(&server).await;
    // DEMO202 waits for its turn in the batch: it is taken too.
    let err = single("gen-1").await.unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Busy);
    let courses = ["DEMO202", "DEMO101"].map(String::from).to_vec();
    let second = app
        .read_course_calendars(courses, "batch-2", options, |_| {})
        .await
        .unwrap();
    let errors: Vec<_> = second.iter().map(|o| (o.error, o.not_tried)).collect();
    assert_eq!(errors, [(Some(AppErrorKind::Busy), false); 2]);
    assert_eq!(chats(&server).await.len(), 1);
    assert_eq!(running_generations(&app), ["batch"]);

    app.cancel_generation("batch").unwrap();
    let outcomes = tokio::time::timeout(Duration::from_secs(10), batch)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(outcomes.len(), 1);
    // Free again.
    reset_listing(&server).await;
    Mock::given(method("POST"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    assert!(single("gen-2").await.is_ok());
    assert!(single("gen-3").await.is_ok());
}

/// What a batch does after a failure: one that every course would meet ends it, and the others
/// are told apart from those that failed; one about a course's own text doesn't; a service that
/// stumbles twice in a row does.
#[tokio::test]
async fn a_batch_ends_at_a_failure_that_every_course_would_meet() {
    let good = || answer(&good_extraction());
    let empty = || {
        answer(&json!({
            "stated_term": {"text": null, "quote": null, "source": null},
            "claims": [], "weeks": [], "not_found": []
        }))
    };
    let failing = ResponseTemplate::new;
    let (bad, missing, slow) = (
        Some(ModelErrorKind::BadOutput),
        Some(ModelErrorKind::ModelNotFound),
        Some(ModelErrorKind::Overloaded),
    );
    let limited = || failing(429).insert_header("retry-after", "600");
    let wait = Some(ModelErrorKind::RateLimited);
    // For each course its answer, and what its outcome says; `None`: never asked.
    type Case = (Vec<ResponseTemplate>, Vec<Option<Option<ModelErrorKind>>>);
    let cases: Vec<Case> = vec![
        (
            vec![good(), failing(404)],
            vec![Some(None), Some(missing), None, None],
        ),
        (
            vec![empty(), limited()],
            vec![Some(bad), Some(wait), None, None],
        ),
        (
            vec![failing(503), good(), failing(503), failing(503)],
            vec![Some(slow), Some(None), Some(slow), Some(slow)],
        ),
        (
            vec![failing(503), failing(503)],
            vec![Some(slow), Some(slow), None, None],
        ),
    ];
    for (n, (answers, expected)) in cases.into_iter().enumerate() {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_four_outlines(temp.path());
        let server = with_local_model(&app).await;
        let answers = Arc::new(answers);
        // Told apart by course: a failing one may be asked more than once.
        let order = ["101", "202", "303", "404"];
        for (external, reply) in order.iter().zip(answers.iter()) {
            Mock::given(method("POST"))
                .and(path("/api/chat"))
                .and(wiremock::matchers::body_string_contains(format!(
                    "DEMO{external}"
                )))
                .respond_with(reply.clone())
                .mount(&server)
                .await;
        }
        let outcomes = app
            .read_course_calendars(
                order.map(|external| format!("DEMO{external}")).to_vec(),
                "batch",
                ReadCalendarOptions::default(),
                |_| {},
            )
            .await
            .unwrap();
        let ended: Vec<_> = outcomes
            .iter()
            .map(|o| (!o.not_tried).then_some(o.model_error))
            .collect();
        assert_eq!(ended, expected, "case {n}: {outcomes:?}");
        for outcome in &outcomes {
            let fine = outcome.proposal_id.is_some();
            let failed = outcome.error == Some(AppErrorKind::Model);
            assert!(fine != (failed || outcome.not_tried), "case {n}");
            assert_eq!(failed, outcome.model_error.is_some(), "case {n}");
            let asked_to_wait = outcome.model_error == wait;
            assert_eq!(outcome.retry_after_secs, asked_to_wait.then_some(600));
        }
    }
}

/// A keychain that can't be read.
struct LockedKeychain(std::sync::atomic::AtomicUsize);

impl SecretBackend for LockedKeychain {
    fn get(&self, _: &str) -> pagelamp_core::Result<Option<String>> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err(pagelamp_core::Error::Secret("locked".into()))
    }
    fn set(&self, _: &str, _: &str) -> pagelamp_core::Result<()> {
        Err(pagelamp_core::Error::Secret("locked".into()))
    }
    fn delete(&self, _: &str) -> pagelamp_core::Result<()> {
        Err(pagelamp_core::Error::Secret("locked".into()))
    }
}

/// Where the computer is in the way (the keychain is locked), the batch doesn't ask it again for
/// every course.
#[tokio::test]
async fn a_batch_ends_when_the_keychain_stays_locked() {
    let temp = tempfile::tempdir().unwrap();
    let before = app_with_four_outlines(temp.path());
    let store = Store::open(&before.db_path()).unwrap();
    store
        .insert_model_provider(&ProviderRow {
            id: "openai".into(),
            preset: "openai".into(),
            label: "OpenAI".into(),
            wire: "openai_responses".into(),
            // Never reached: the key comes first.
            base_url: "https://api.openai.com/v1".into(),
            created_at: Utc::now().trunc_subsecs(0),
            last_probe_json: None,
        })
        .unwrap();
    let backend = BackendRef::Provider {
        provider_id: "openai".into(),
    };
    let choice = ModelChoice {
        backend: backend.clone(),
        model: "gpt-5.4-mini".into(),
        effort: Effort::Lowest,
    };
    before
        .set_feature_model(AiFeature::CourseCalendar, Some(choice))
        .unwrap();
    acknowledge_cloud_note(&before, &backend).await;
    let courses = ["DEMO101", "DEMO202", "DEMO303", "DEMO404"];
    for course in courses {
        before
            .set_course_material_sharing(course, MaterialSharing::Allowed)
            .unwrap();
    }
    drop(before);
    let keychain = Arc::new(LockedKeychain(0.into()));
    let app = App::open_at_with_secrets(temp.path().join("data"), keychain.clone()).unwrap();
    let outcomes = app
        .read_course_calendars(
            courses.map(String::from).to_vec(),
            "batch",
            ReadCalendarOptions::default(),
            |_| {},
        )
        .await
        .unwrap();
    let ended: Vec<_> = outcomes.iter().map(|o| (o.error, o.not_tried)).collect();
    let failed = (Some(AppErrorKind::Internal), false);
    assert_eq!(
        ended,
        [failed, failed, (None, true), (None, true)],
        "{outcomes:?}"
    );
    assert_eq!(keychain.0.load(std::sync::atomic::Ordering::Relaxed), 2);
}

#[tokio::test]
async fn a_sync_scans_changed_outlines_into_proposals_once() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let root = temp.path().join("Courses");
    let outline = root.join("DEMO707 Field Methods/Course outline.md");
    std::fs::create_dir_all(outline.parent().unwrap()).unwrap();
    let write = |extra: &str| {
        std::fs::write(
            &outline,
            format!(
                "# DEMO707 Course Outline\n\n{}\n{}\n{extra}\n",
                first_class_words(),
                last_class_words()
            ),
        )
        .unwrap()
    };
    write("");
    let source = app.add_folder_source(&root, None, None).unwrap();
    let sync = || app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {});
    sync().await.unwrap();
    let view = app.course_calendar("DEMO707").unwrap();
    assert_eq!(view.proposals.len(), 1, "the sync scanned the outline");
    let first = view.proposals[0].id;
    assert_eq!(view.proposals[0].origin, CalendarOrigin::Scan);
    // The same materials again: nothing new, no churn.
    sync().await.unwrap();
    let view = app.course_calendar("DEMO707").unwrap();
    assert_eq!(
        view.proposals.iter().map(|p| p.id).collect::<Vec<_>>(),
        [first]
    );
    // Dismissed: not proposed again from the same text; a changed outline is.
    app.dismiss_calendar_proposal(first).unwrap();
    sync().await.unwrap();
    assert!(app.course_calendar("DEMO707").unwrap().proposals.is_empty());
    write("Office hours move to Thursdays.");
    sync().await.unwrap();
    assert_eq!(app.course_calendar("DEMO707").unwrap().proposals.len(), 1);
}

/// An AI quotes a row only up to its topic, and its week was off already: no news when another
/// topic changes, or the folder's name. It is when another week is called off.
#[tokio::test]
async fn a_week_that_was_off_when_an_ai_read_it_brings_no_proposal() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let server = with_local_model(&app).await;
    let root = temp.path().join("Courses");
    let [folder, renamed] = ["DEMO707 Field Methods", "DEMO707 Fall"].map(|name| root.join(name));
    std::fs::create_dir_all(&folder).unwrap();
    let tuesday = |week: i64| week_one_monday(day(-13)) + TimeDelta::days(7 * (week - 1) + 1);
    let start_of_row = |week: i64| format!("Week {week} ({})", spoken(tuesday(week)));
    let write = |folder: &std::path::Path, topics: [&str; 3]| {
        let rows = (2..).zip(topics);
        let rows = rows.map(|(week, topic)| format!("{}: {topic}\n", start_of_row(week)));
        let (first, last) = (first_class_words(), last_class_words());
        let rows: String = rows.collect();
        let text = format!("# Outline\n\n{first}\n{last}\n\n{rows}");
        std::fs::write(folder.join("Course outline.md"), text).unwrap()
    };
    write(&folder, ["Maps", "Soils - class cancelled", "Rivers"]);
    let source = app.add_folder_source(&root, None, None).unwrap();
    let sync = || app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {});
    sync().await.unwrap();

    let mut read = good_extraction();
    let week = |week: i64| {
        json!({"week": week, "starts_on": tuesday(week).to_string(), "kind": "teaching",
               "topic": null, "quote": start_of_row(week), "header_quote": null, "source": "c1"})
    };
    read["weeks"] = json!([week(2), week(3), week(4)]);
    read["not_found"] = json!(["breaks", "exam_period", "final_exam"]);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&read))
        .mount(&server)
        .await;
    let options = ReadCalendarOptions::default();
    let read = app
        .read_course_calendar("DEMO707", "gen-1", options, |_| {})
        .await
        .unwrap();
    app.accept_calendar_proposal(read.id, None).unwrap();
    for (topics, is_news) in [
        (["Maps", "Soils - class cancelled", "Lakes"], false),
        (["Maps", "Dunes - class cancelled", "Lakes"], false),
        (
            ["Maps - class cancelled", "Soils - class cancelled", "Lakes"],
            true,
        ),
    ] {
        if folder.exists() {
            write(&folder, topics);
            sync().await.unwrap();
            assert!(
                !app.course_calendar("DEMO707")
                    .unwrap()
                    .accepted
                    .unwrap()
                    .stale
            );
            std::fs::rename(&folder, &renamed).unwrap();
            sync().await.unwrap();
        }
        write(&renamed, topics);
        sync().await.unwrap();
        let view = app.course_calendar("DEMO707").unwrap();
        let in_force = view.accepted.unwrap();
        assert_eq!(in_force.origin, CalendarOrigin::Ai);
        assert_eq!(
            (in_force.stale, view.proposals.len()),
            (is_news, usize::from(is_news)),
            "{topics:?}"
        );
    }
}

/// A calendar accepted from the scan comes back dates-only when its course is restored (the
/// removal record keeps no labels): the scan then offers it in full again, labels and all.
#[tokio::test]
async fn a_restored_scan_calendar_is_offered_again_in_full() {
    use pagelamp_app::RemoveOptions;

    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let root = temp.path().join("Courses");
    let outline = root.join("DEMO707 Field Methods/Course outline.md");
    std::fs::create_dir_all(outline.parent().unwrap()).unwrap();
    // A reading week on the Monday-to-Friday four weeks on.
    let monday = day(28)
        - TimeDelta::days(i64::from(
            chrono::Datelike::weekday(&day(28)).num_days_from_monday(),
        ));
    let friday = monday + TimeDelta::days(4);
    std::fs::write(
        &outline,
        format!(
            "# DEMO707 Course Outline\n\n{}\n{}\nReading week: {} to {}.\n",
            first_class_words(),
            last_class_words(),
            spoken(monday),
            spoken(friday)
        ),
    )
    .unwrap();
    let source = app.add_folder_source(&root, None, None).unwrap();
    app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {})
        .await
        .unwrap();
    let view = app.course_calendar("DEMO707").unwrap();
    let proposal = &view.proposals[0];
    assert!(
        proposal.calendar.breaks.iter().any(|b| !b.label.is_empty()),
        "{:?}",
        proposal.calendar.breaks
    );
    app.accept_calendar_proposal(proposal.id, None).unwrap();

    let report = app
        .remove_courses(
            vec!["DEMO707".into()],
            RemoveOptions {
                reason: None,
                keep_downloaded_files: false,
                purge_now: true,
                delete_pre_update_backup: false,
            },
        )
        .await
        .unwrap();
    let removed = &report.removed[0];
    let outcome = app.restore_course(&removed.removed_id).await.unwrap();
    assert!(outcome.restored, "{outcome:?}");
    let view = app.course_calendar("DEMO707").unwrap();
    let accepted = view.accepted.as_ref().unwrap();
    assert!(accepted.calendar.breaks.iter().all(|b| b.label.is_empty()));
    // The scan isn't "nothing new" for it: the labelled calendar is offered again.
    let again = app.scan_course_calendar("DEMO707").unwrap();
    let again = again.expect("the scan offers the full calendar again");
    assert!(again.calendar.breaks.iter().any(|b| !b.label.is_empty()));
}

/// An outline that states the classes and numbers no week: the proposal says what to compare,
/// asks nothing, isn't accepted with others, and counts weeks as an estimate until the student
/// saves the dates.
#[test]
fn what_the_outline_doesnt_show_is_listed_and_counts_as_an_estimate() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let dates = format!("{} {}", first_class_words(), last_class_words());
    let kind = MaterialKind::File;
    add_material(&store, "202", "file/o", kind, "Course outline", &dates);
    let proposal = app.scan_course_calendar("DEMO202").unwrap().unwrap();
    let codes: Vec<NotShownCode> = proposal.not_shown.iter().map(|what| what.code).collect();
    assert_eq!(codes, [NotShownCode::WeekNumbers]);
    assert!(!proposal.passing && proposal.conflicts.is_empty());
    let refused = app.accept_passing_proposals(vec![proposal.id]).unwrap_err();
    assert_eq!(refused.kind, AppErrorKind::Invalid);

    let view = app.accept_calendar_proposal(proposal.id, None).unwrap();
    assert_eq!(view.status, CalendarStatus::Accepted);
    let confidence = || {
        let timeline = app.course_timeline("DEMO202").unwrap();
        timeline.term.anchor_confidence
    };
    assert_eq!(confidence(), Confidence::Medium);
    assert!(view.accepted.unwrap().in_doubt);
    app.set_course_dates("DEMO202", Some(plain_form())).unwrap();
    assert_eq!(confidence(), Confidence::High);
}

/// The dates form with the dates of the outlines here.
fn plain_form() -> CourseDatesInput {
    CourseDatesInput {
        first_class: Some(day(-13)),
        first_week_number: None,
        last_class: Some(day(70)),
        exams_end: None,
        final_exam_on: None,
        no_final_exam: false,
        breaks: vec![],
        second_segment: None,
    }
}

/// An app whose course DEMO202 has an outline that gives the classes and numbers no week.
fn app_with_a_bare_outline(dir: &Path) -> App {
    let app = app_with_courses(dir);
    let store = Store::open(&app.db_path()).unwrap();
    let dates = format!("{} {}", first_class_words(), last_class_words());
    let kind = MaterialKind::File;
    add_material(&store, "202", "file/o", kind, "Course outline", &dates);
    app
}

/// A full-year course whose outline gives only the first class of the first half: the card says the
/// week that accepting gives, also past the length of a half.
#[test]
fn a_proposal_for_a_full_year_course_says_the_week_accepting_gives() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    // The Tuesday 20 weeks before this week's, whatever day it is today.
    let first = monday_of(day(0)) - TimeDelta::days(20 * 7 - 1);
    store
        .upsert_course(&CourseUpsert {
            id: course_id("137"),
            source_id: SOURCE.into(),
            external_id: "137".into(),
            code: Some("DEMO137".into()),
            name: "Demo course 137".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: LmsCourseInfo {
                term_name: Some("Full Year".into()),
                ..LmsCourseInfo::default()
            },
        })
        .unwrap();
    let dates = format!("Classes begin {}.", spoken(first));
    let kind = MaterialKind::File;
    add_material(&store, "137", "file/y", kind, "Course outline", &dates);
    app.scan_course_calendar("DEMO137").unwrap().unwrap();

    let shown = app.course_calendar("DEMO137").unwrap().proposals.remove(0);
    assert_eq!(shown.resulting_week_today, Some(21), "{shown:?}");
    assert_eq!(shown.resulting_phase, CoursePhase::Teaching);
    let preview = app.preview_calendar_proposal(shown.id, None).unwrap();
    assert_eq!(preview.resulting_week_today, shown.resulting_week_today);
    assert_eq!(preview.resulting_phase, shown.resulting_phase);
    app.accept_calendar_proposal(shown.id, None).unwrap();
    let timeline = app.course_timeline("DEMO137").unwrap();
    assert_eq!(timeline.current_week, shown.resulting_week_today);
    assert_eq!(timeline.phase, shown.resulting_phase);
}

/// "These dates are right" ends the estimate without a change of the dates, once.
#[test]
fn the_dates_in_force_can_be_confirmed_as_they_are() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_bare_outline(temp.path());
    let confirm = || app.confirm_course_calendar("DEMO202");
    assert_eq!(confirm().unwrap_err().kind, AppErrorKind::NotFound);
    let proposal = app.scan_course_calendar("DEMO202").unwrap().unwrap();
    assert_eq!(confirm().unwrap_err().kind, AppErrorKind::NotFound);
    let view = app.accept_calendar_proposal(proposal.id, None).unwrap();
    let before = view.accepted.unwrap();
    assert!(before.in_doubt);
    let store = Store::open(&app.db_path()).unwrap();
    let exam = format!("Final exam: {}.", spoken(day(78)));
    let kind = MaterialKind::File;
    add_material(&store, "202", "file/e", kind, "Exam schedule", &exam);
    let adds_the_exam = app.scan_course_calendar("DEMO202").unwrap().unwrap();

    let view = confirm().unwrap();
    // (That says nothing about the final exam that a proposal adds.)
    assert_eq!(view.proposals[0].id, adds_the_exam.id);
    let after = view.accepted.unwrap();
    assert_eq!(after.calendar, before.calendar);
    assert_eq!(after.origin, CalendarOrigin::User);
    assert!(!after.in_doubt);
    let timeline = app.course_timeline("DEMO202").unwrap();
    assert_eq!(timeline.term.anchor_confidence, Confidence::High);
    // Nothing is left to confirm: the calendar in force stays the one it is.
    assert_eq!(confirm().unwrap().accepted.unwrap(), after);
}

/// What the student saves in a proposal's form is the student's own, changed or not; an answer
/// to its questions leaves open what the outline doesn't show.
#[test]
fn dates_saved_in_a_proposals_form_are_the_students_own() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_bare_outline(temp.path());
    let scan = || app.scan_course_calendar("DEMO202").unwrap().unwrap().id;
    let other = CourseDatesInput {
        last_class: Some(day(71)),
        ..plain_form()
    };
    let saved = || {
        let store = Store::open(&app.db_path()).unwrap();
        let course = store.resolve_course("DEMO202").unwrap();
        let row = store.accepted_calendar(&course.id).unwrap().unwrap();
        row.checks.saved
    };
    for dates in [plain_form(), other] {
        let view = app.accept_calendar_proposal(scan(), Some(dates.clone()));
        assert!(view.unwrap().accepted.unwrap().in_doubt);
        // (The breaks of changed dates are the student's, too.)
        assert_eq!(saved(), dates != plain_form());
        app.set_course_dates("DEMO202", None).unwrap();
        let view = app.save_proposal_dates(scan(), dates.clone()).unwrap();
        let own = view.accepted.unwrap();
        assert!(!own.in_doubt && saved());
        assert_eq!(own.calendar.segments[0].last_class, dates.last_class);
        let timeline = app.course_timeline("DEMO202").unwrap();
        assert_eq!(timeline.term.anchor_confidence, Confidence::High);
        app.set_course_dates("DEMO202", None).unwrap();
    }
}

/// The outline changes while the form of its proposal is open: what the student saves is in
/// force without a word about the old outline. The proposal accepted as it is says so.
#[test]
fn dates_saved_in_a_form_dont_need_the_words_that_are_gone() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_bare_outline(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let outline = |text: &str| {
        let kind = MaterialKind::File;
        add_material(&store, "202", "file/o", kind, "Course outline", text);
        let id = format!("{SOURCE}/file/o");
        store
            .set_text_state(&id, TextStatus::Ok, None, Some(text))
            .unwrap();
    };
    let words = format!("{} {}", first_class_words(), last_class_words());
    let other = CourseDatesInput {
        last_class: Some(day(71)),
        ..plain_form()
    };
    for saved in [None, Some(plain_form()), Some(other)] {
        outline(&words);
        let id = app.scan_course_calendar("DEMO202").unwrap().unwrap().id;
        outline("The dates will be posted here.");
        let view = match &saved {
            None => app.accept_calendar_proposal(id, None),
            Some(dates) => app.save_proposal_dates(id, dates.clone()),
        };
        let accepted = view.unwrap().accepted.unwrap();
        let old = saved.is_none();
        assert_eq!((accepted.stale, accepted.in_doubt), (old, old), "{saved:?}");
        app.set_course_dates("DEMO202", None).unwrap();
    }
}

/// Once the student took a proposal and saved the dates, a sync doesn't offer it again, nor the
/// same dates from a changed outline; the scan the student asks for still says what it finds, and
/// other dates are news.
#[tokio::test]
async fn a_sync_doesnt_offer_again_what_the_student_settled() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let root = temp.path().join("Courses");
    let outline = root.join("DEMO707 Field Methods/Course outline.md");
    std::fs::create_dir_all(outline.parent().unwrap()).unwrap();
    let dates = format!("{}\n{}", first_class_words(), last_class_words());
    let words = format!("{dates}\n\n{}", week_rows());
    std::fs::write(&outline, format!("# DEMO707 Course Outline\n\n{words}")).unwrap();
    let source = app.add_folder_source(&root, None, None).unwrap();
    let sync = || app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {});
    let proposals = || app.course_calendar("DEMO707").unwrap().proposals;
    sync().await.unwrap();
    app.accept_calendar_proposal(proposals()[0].id, None)
        .unwrap();
    app.set_course_dates("DEMO707", Some(plain_form())).unwrap();
    sync().await.unwrap();
    assert!(proposals().is_empty());
    assert!(app.scan_course_calendar("DEMO707").unwrap().is_some());
    app.dismiss_calendar_proposal(proposals()[0].id).unwrap();
    let edited = |words: &str| {
        let more = "Office hours move to Thursdays.";
        std::fs::write(
            &outline,
            format!("# DEMO707 Course Outline\n\n{words}{more}\n"),
        )
        .unwrap();
    };
    edited(&words);
    sync().await.unwrap();
    assert!(proposals().is_empty());
    let wrong = words.replace(&spoken(day(70)), &spoken(day(69)));
    edited(&wrong);
    sync().await.unwrap();
    assert_eq!(proposals().len(), 1);
    // The outline is corrected to the student's dates, or put back as it was when they accepted
    // it: what it said in between isn't offered any more.
    edited(&format!("{words}Corrected. "));
    sync().await.unwrap();
    assert!(proposals().is_empty(), "{:?}", proposals());
    edited(&wrong);
    sync().await.unwrap();
    assert_eq!(proposals().len(), 1);
    std::fs::write(&outline, format!("# DEMO707 Course Outline\n\n{words}")).unwrap();
    sync().await.unwrap();
    assert!(proposals().is_empty(), "{:?}", proposals());
    // However often the student changes their own dates, the materials stay decided about.
    for last in [71, 72, 73, 74] {
        let last_class = Some(day(last));
        let form = CourseDatesInput {
            last_class,
            ..plain_form()
        };
        app.set_course_dates("DEMO707", Some(form)).unwrap();
    }
    edited(&wrong);
    sync().await.unwrap();
    assert_eq!(proposals().len(), 1);
    std::fs::write(&outline, format!("# DEMO707 Course Outline\n\n{words}")).unwrap();
    sync().await.unwrap();
    assert!(proposals().is_empty(), "{:?}", proposals());
}

/// A holiday in the reading week (Family Day) stays beside it, whatever the student answers.
#[test]
fn a_question_can_be_answered_where_a_holiday_lies_in_the_reading_week() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_bare_outline(temp.path());
    let proposal = app.scan_course_calendar("DEMO202").unwrap().unwrap();
    let monday = week_one_monday(day(-13)) + TimeDelta::days(35);
    let a_break = |kind, days| BreakInput {
        kind,
        start: monday,
        end: monday + TimeDelta::days(days),
        numbered: false,
        label: None,
    };
    let answer = CourseDatesInput {
        breaks: vec![
            a_break(BreakKind::Holiday, 0),
            a_break(BreakKind::ReadingWeek, 4),
        ],
        ..plain_form()
    };
    let preview = app.preview_calendar_proposal(proposal.id, Some(answer.clone()));
    assert_eq!(preview.unwrap().calendar.breaks.len(), 2);
    let view = app.accept_calendar_proposal(proposal.id, Some(answer));
    let accepted = view.unwrap().accepted.unwrap().calendar;
    assert_eq!(accepted.breaks.len(), 2);
}

/// A proposal that was dismissed isn't made again because the course's folder has a new name.
#[tokio::test]
async fn a_renamed_folder_brings_no_dismissed_proposal_back() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let root = temp.path().join("Courses");
    let outline = root.join("DEMO707 Field Methods/Course outline.md");
    std::fs::create_dir_all(outline.parent().unwrap()).unwrap();
    let dates = format!("{}\n{}", first_class_words(), last_class_words());
    std::fs::write(
        &outline,
        format!("# DEMO707 Course Outline\n\n{dates}\n\n{}", week_rows()),
    )
    .unwrap();
    let source = app.add_folder_source(&root, None, None).unwrap();
    let sync = || app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {});
    let proposals = || app.course_calendar("DEMO707").unwrap().proposals;
    sync().await.unwrap();
    app.dismiss_calendar_proposal(proposals()[0].id).unwrap();

    let renamed = root.join("DEMO707 Fall");
    std::fs::rename(outline.parent().unwrap(), &renamed).unwrap();
    sync().await.unwrap();
    assert!(
        app.course_calendar("DEMO707")
            .unwrap()
            .course_id
            .ends_with("DEMO707 Fall")
    );
    assert_eq!(proposals().len(), 0);

    // New words are new material.
    let more = format!(
        "# DEMO707 Course Outline\n\n{dates}\n\n{}\nNew.",
        week_rows()
    );
    std::fs::write(renamed.join("Course outline.md"), more).unwrap();
    sync().await.unwrap();
    assert_eq!(proposals().len(), 1);
}

/// A proposal that waits stays the one it is when the course's folder gets a new name, so a card
/// that is open can still be accepted: what it quotes names the file where it is now.
#[tokio::test]
async fn a_waiting_proposal_stays_when_its_folder_is_renamed() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let root = temp.path().join("Courses");
    let outline = root.join("DEMO707 Field Methods/Course outline.md");
    std::fs::create_dir_all(outline.parent().unwrap()).unwrap();
    let dates = format!("{}\n{}", first_class_words(), last_class_words());
    let words = format!("# DEMO707 Course Outline\n\n{dates}\n\n{}", week_rows());
    std::fs::write(&outline, words).unwrap();
    let source = app.add_folder_source(&root, None, None).unwrap();
    let sync = || app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {});
    let proposals = || app.course_calendar("DEMO707").unwrap().proposals;
    sync().await.unwrap();
    let open = proposals().remove(0);
    let addresses = |proposal: &CalendarProposal| {
        let json = serde_json::to_string(proposal).unwrap();
        (
            json.matches("DEMO707%20Field%20Methods").count(),
            json.matches("DEMO707%20Fall").count(),
        )
    };
    let (quoted, none) = addresses(&open);
    assert!(quoted > 0 && none == 0, "{open:?}");

    std::fs::rename(outline.parent().unwrap(), root.join("DEMO707 Fall")).unwrap();
    // The sync that finds the new name, the one after it, and a scan the student asks for.
    for _ in 0..2 {
        sync().await.unwrap();
        let now = proposals();
        assert_eq!(now.len(), 1);
        assert_eq!(now[0].id, open.id);
        assert_eq!(addresses(&now[0]), (0, quoted));
    }
    let scanned = app.scan_course_calendar("DEMO707").unwrap().unwrap();
    assert_eq!(scanned.id, open.id);
    let view = app.accept_calendar_proposal(open.id, None).unwrap();
    assert_eq!(view.accepted.unwrap().calendar, open.calendar);
}

/// A course folder that can't be found for a while (a drive that isn't connected) withdraws no
/// proposal: the same one waits, and after the folder is back too.
#[tokio::test]
async fn a_waiting_proposal_stays_while_its_folder_cant_be_found() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let root = temp.path().join("Courses");
    let (here, away) = (root.join("DEMO707 Field Methods"), temp.path().join("Away"));
    let other = root.join("DEMO808 Demo Seminar");
    for folder in [&here, &other] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(other.join("Notes.md"), "Read the first chapter.").unwrap();
    let dates = format!("{}\n{}", first_class_words(), last_class_words());
    let words = format!("# DEMO707 Course Outline\n\n{dates}\n\n{}", week_rows());
    std::fs::write(here.join("Course outline.md"), words).unwrap();
    let source = app.add_folder_source(&root, None, None).unwrap();
    let sync = || app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {});
    sync().await.unwrap();
    // (A course that the student set nothing for goes with its folder.)
    app.set_course_ai_access("DEMO707", false).unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    let course = store.resolve_course_with("DEMO707", true).unwrap();
    let waiting = || {
        let proposals = store.calendar_proposals(&course.id).unwrap();
        proposals.iter().map(|p| p.id).collect::<Vec<_>>()
    };
    let before = waiting();
    assert_eq!(before.len(), 1);

    std::fs::rename(&here, &away).unwrap();
    sync().await.unwrap();
    let away_now = store.get_course(&course.id).unwrap().unwrap();
    assert!(away_now.folder_not_found());
    assert_eq!(waiting(), before);
    sync().await.unwrap();
    assert_eq!(waiting(), before);

    std::fs::rename(&away, &here).unwrap();
    sync().await.unwrap();
    assert_eq!(waiting(), before);
}

/// Choosing the proposal's own dates accepts it as it is, and a question can be answered although
/// the outline gives no last class for its exam period.
#[test]
fn a_question_can_be_answered_where_the_last_class_is_open() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    // The schedule's last row is 58 to 64 days ahead, by the day of the week: the exam period
    // starts more than two weeks after it, so that the row is no last class on any day.
    let (start, end) = (day(80), day(90));
    let text = format!(
        "{}\nFinal exam period: {} to {}.\nFinal exam: {}.\n{}",
        first_class_words(),
        spoken(start),
        spoken(end),
        spoken(day(83)),
        week_rows()
    );
    let other = format!("Classes begin {}.", spoken(day(-12)));
    let kind = MaterialKind::File;
    add_material(&store, "202", "file/o", kind, "Course outline", &text);
    add_material(&store, "202", "file/s", kind, "Lecture schedule", &other);
    let scan = || app.scan_course_calendar("DEMO202").unwrap().unwrap();
    let answer = |first_class: NaiveDate| CourseDatesInput {
        first_class: Some(first_class),
        first_week_number: Some(1),
        last_class: None,
        exams_end: Some(end),
        final_exam_on: None,
        no_final_exam: false,
        breaks: vec![],
        second_segment: None,
    };
    let proposal = scan();
    let first = proposal.calendar.segments[0].first_class;
    assert_eq!(proposal.calendar.segments[0].last_class, None);
    let exams = proposal.calendar.exam_period.unwrap();
    assert_eq!((exams.start, exams.end), (start, end));
    let questions = proposal.conflicts.len();
    let readings = proposal.dates.iter().map(|date| date.alternatives.len());
    assert_eq!(questions + readings.sum::<usize>(), 1, "{proposal:?}");

    let accept = |id, first_class| {
        let mut answer = answer(first_class);
        answer.final_exam_on = Some(day(83));
        let view = app.accept_calendar_proposal(id, Some(answer));
        view.unwrap().accepted.unwrap().calendar
    };
    let same = accept(proposal.id, first);
    assert_eq!(same, proposal.calendar, "with its final exam and its weeks");
    app.set_course_dates("DEMO202", None).unwrap();
    let other = if first == day(-13) {
        day(-12)
    } else {
        day(-13)
    };
    let changed = accept(scan().id, other);
    assert_eq!(changed.segments[0].first_class, other);
    assert_eq!(changed.segments[0].last_class, None);
    assert_eq!(changed.exam_period, Some(exams));
}

/// A final exam is in force until the student says another day, or that there is none: not when
/// dates are saved or accepted that say nothing about it. Where the materials give two days, a
/// proposal can't be accepted without the answer, and doesn't say which one it would put in force.
#[test]
fn a_final_exam_goes_only_when_the_student_says_so() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let outline = format!(
        "{}\n{}\nFinal exam: {}.\n{}",
        first_class_words(),
        last_class_words(),
        spoken(day(78)),
        week_rows()
    );
    let kind = MaterialKind::File;
    add_material(&store, "202", "file/o", kind, "Course outline", &outline);
    let unsaid = |calendar: &CourseCalendar| CourseDatesInput {
        final_exam_on: None,
        no_final_exam: false,
        ..CourseDatesInput::from(calendar)
    };
    let none = |calendar: &CourseCalendar| CourseDatesInput {
        no_final_exam: true,
        ..unsaid(calendar)
    };
    let on = |calendar: &CourseCalendar, exam| CourseDatesInput {
        final_exam_on: Some(exam),
        ..unsaid(calendar)
    };
    let scan = || app.scan_course_calendar("DEMO202").unwrap().unwrap();
    let save = |dates: Option<CourseDatesInput>| {
        app.set_course_dates("DEMO202", dates).unwrap();
        app.course_timeline("DEMO202").unwrap().term.final_exam_on
    };
    let accept = |id, edits| {
        let view = app.accept_calendar_proposal(id, edits)?;
        Ok::<_, AppError>(view.accepted.unwrap().calendar.final_exam_on)
    };

    let one = scan();
    assert!(!one.asks_final_exam());
    let edits = unsaid(&one.calendar);
    assert_eq!(accept(one.id, Some(edits)).unwrap(), Some(day(78)));
    let calendar = one.calendar;
    let moved = CourseDatesInput {
        last_class: Some(day(69)),
        ..unsaid(&calendar)
    };
    assert_eq!(save(Some(moved.clone())), Some(day(78)));
    assert_eq!(save(Some(on(&calendar, day(77)))), Some(day(77)));
    assert_eq!(save(Some(moved.clone())), Some(day(77)));
    assert_eq!(save(Some(none(&calendar))), None);
    assert_eq!(save(Some(moved)), None);
    // (The form of a calendar says all that this has: also that there is none.)
    assert_eq!(save(Some((&calendar).into())), Some(day(78)));
    let without = CourseCalendar {
        final_exam_on: None,
        ..calendar.clone()
    };
    assert_eq!(save(Some((&without).into())), None);

    // A proposal that adds the day waits until they say something about it.
    let id = scan().id;
    let waits = || {
        let waiting = app.course_calendar("DEMO202").unwrap().proposals;
        waiting.iter().map(|card| card.id).collect::<Vec<_>>()
    };
    let another = CourseDatesInput {
        last_class: Some(day(69)),
        ..unsaid(&calendar)
    };
    for unsaid in [unsaid(&calendar), another, unsaid(&calendar)] {
        assert_eq!(save(Some(unsaid)), None);
        assert_eq!(waits(), [id]);
    }
    assert_eq!(save(Some(none(&calendar))), None);
    assert_eq!(waits(), [0; 0]);

    let other = format!("Final exam: {}.", spoken(day(80)));
    add_material(&store, "202", "file/s", kind, "Lecture schedule", &other);
    for now in [None, Some(day(78))] {
        match now {
            Some(now) => save(Some(on(&calendar, now))),
            None => save(Some(none(&calendar))),
        };
        let id = scan().id;
        let waiting = || app.course_calendar("DEMO202").unwrap().proposals.remove(0);
        let about_exam = |changes: Vec<CalendarChange>| -> Vec<String> {
            let lines = changes
                .iter()
                .map(|change| change.code.as_str().to_string());
            lines.filter(|line| line.contains("final_exam")).collect()
        };
        let preview = |edits| app.preview_calendar_proposal(id, edits).unwrap().changes;
        assert!(waiting().asks_final_exam());
        assert!(about_exam(waiting().changes).is_empty());
        let proposed = waiting().calendar;
        for edits in [None, Some(unsaid(&proposed))] {
            assert!(about_exam(preview(edits.clone())).is_empty());
            let refused = accept(id, edits).unwrap_err();
            assert_eq!(refused.kind, AppErrorKind::Invalid);
            assert_eq!(waiting().id, id);
        }
        let in_force = app.course_calendar("DEMO202").unwrap().accepted;
        assert_eq!(in_force.unwrap().calendar.final_exam_on, now);
        let (chosen, removed) = match now {
            Some(_) => ("final_exam_moved", &["final_exam_removed"][..]),
            None => ("final_exam_added", &[][..]),
        };
        let other = Some(on(&proposed, day(80)));
        assert_eq!(about_exam(preview(other.clone())), [chosen]);
        assert_eq!(about_exam(preview(Some(none(&proposed)))), removed);
        assert_eq!(accept(id, other).unwrap(), Some(day(80)));
    }
    // Neither document gives the student's own day: it doesn't count as removed either.
    save(Some(on(&calendar, day(77))));
    let asked = scan();
    assert_eq!(asked.calendar.final_exam_on, None);
    let view = app.course_calendar("DEMO202").unwrap();
    for changes in [asked.changes, view.proposals[0].changes.clone()] {
        assert_eq!(changes, []);
    }
    let preview = app.preview_calendar_proposal(asked.id, None).unwrap();
    assert_eq!(preview.changes, []);
    save(None);
    let asked = scan();
    assert_eq!(accept(asked.id, Some(none(&asked.calendar))).unwrap(), None);
}

/// Two announcements give two days for the final exam. Until the student has chosen one, neither
/// the card nor the preview has a line about it, whatever the dates in force have.
#[test]
fn an_open_final_exam_has_no_line() {
    for (in_force, line, card_first) in [
        (None, "final_exam_added", true),
        (None, "final_exam_added", false),
        (Some(day(78)), "final_exam_moved", true),
        (Some(day(78)), "final_exam_moved", false),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_courses(temp.path());
        let store = Store::open(&app.db_path()).unwrap();
        let outline = format!(
            "{}\n{}\n{}",
            first_class_words(),
            last_class_words(),
            week_rows()
        );
        let kind = MaterialKind::File;
        add_material(&store, "202", "file/o", kind, "Course outline", &outline);
        let announce = |id: &str, text: &str, days_ago| {
            let id = format!("announcement/{id}");
            let kind = MaterialKind::Announcement;
            add_material(&store, "202", &id, kind, "News", text);
            let posted = Utc::now() - chrono::Duration::days(days_ago);
            let sql = "UPDATE materials SET published_at = ?2 WHERE id = ?1";
            let said = rusqlite::params![format!("{SOURCE}/{id}"), posted.to_rfc3339()];
            let there = rusqlite::Connection::open(app.db_path()).unwrap();
            assert_eq!(there.execute(sql, said).unwrap(), 1);
        };
        for (id, exam, days_ago) in [("a", 78, 3), ("b", 80, 2)] {
            let text = format!("Final exam: {}.", spoken(day(exam)));
            announce(id, &text, days_ago);
        }
        let about_exam = |changes: &[CalendarChange]| -> Vec<String> {
            let lines = changes.iter().map(|change| change.code.as_str());
            let lines = lines.filter(|line| line.contains("final_exam"));
            lines.map(str::to_string).collect()
        };
        let preview = |id, edits| app.preview_calendar_proposal(id, edits).unwrap().changes;
        let stored = |id| {
            let row = store.calendar_proposals(&course_id("202")).unwrap();
            let row = row.into_iter().find(|row| row.id == id).unwrap();
            row.checks.changes
        };
        let scan = || app.scan_course_calendar("DEMO202").unwrap().unwrap();
        let first = scan();
        assert!(first.asks_final_exam());
        assert_eq!(first.calendar.final_exam_on, Some(day(80)));
        let own = CourseDatesInput {
            final_exam_on: in_force,
            no_final_exam: in_force.is_none(),
            last_class: Some(day(69)),
            ..(&first.calendar).into()
        };
        if !card_first {
            app.dismiss_calendar_proposal(first.id).unwrap();
        }
        app.set_course_dates("DEMO202", Some(own)).unwrap();
        if !card_first {
            let other = format!("Final exam: {}.", spoken(day(81)));
            announce("c", &other, 1);
            assert!(about_exam(&scan().changes).is_empty(), "{in_force:?}");
        }
        let card = app.course_calendar("DEMO202").unwrap().proposals.remove(0);
        assert!(card.asks_final_exam());
        // (What is stored has the line.)
        let left_out: &[&str] = if card_first { &[] } else { &[line] };
        assert_eq!(about_exam(&stored(card.id)), left_out);
        assert!(about_exam(&card.changes).is_empty(), "{in_force:?}");
        assert!(about_exam(&preview(card.id, None)).is_empty());
        let chosen = CourseDatesInput {
            final_exam_on: Some(day(80)),
            no_final_exam: false,
            ..(&card.calendar).into()
        };
        assert_eq!(about_exam(&preview(card.id, Some(chosen))), [line]);
        // With one day there is no question, and the card says it.
        if !card_first {
            let there = rusqlite::Connection::open(app.db_path()).unwrap();
            for id in ["a", "b"] {
                let sql = "DELETE FROM materials WHERE id = ?1";
                let gone = there.execute(sql, [format!("{SOURCE}/announcement/{id}")]);
                assert_eq!(gone.unwrap(), 1);
            }
            let card = scan();
            assert!(!card.asks_final_exam());
            assert_eq!(card.calendar.final_exam_on, Some(day(81)));
            assert_eq!(about_exam(&card.changes), [line], "{in_force:?}");
            assert_eq!(about_exam(&preview(card.id, None)), [line]);
        }
    }
}

/// What an earlier version of the scan proposed is replaced once the scan finds other dates.
/// While it finds the same ones the proposal stays the one the student may be looking at, with
/// what is known about them now.
#[test]
fn a_waiting_scan_proposal_follows_the_scan() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let scan = || app.scan_course_calendar("DEMO101").unwrap().unwrap();
    let first = scan();
    assert_eq!(scan(), first);
    let store = Store::open(&app.db_path()).unwrap();
    let earlier = "UPDATE course_calendars SET checks_json = '{\"passing\":false}' WHERE id = ?1";
    store.conn().execute(earlier, [first.id]).unwrap();
    let again = scan();
    assert!(first.passing, "{first:?}");
    assert_eq!(again, first);
    assert_eq!(app.course_calendar("DEMO101").unwrap().proposals, [again]);
    let (last, other) = (day(70).to_string(), day(69).to_string());
    let earlier = "UPDATE course_calendars SET calendar_json = replace(calendar_json, ?2, ?3)
                   WHERE id = ?1";
    let changed = store.conn().execute(earlier, (first.id, last, other));
    assert_eq!(changed.unwrap(), 1);
    let again = scan();
    assert_ne!(again.id, first.id);
    assert_eq!(again.calendar, first.calendar);
}

/// A waiting scan proposal goes with its words: the outline doesn't give the dates any more, or
/// is gone itself.
#[tokio::test]
async fn a_scan_proposal_goes_with_its_words() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let root = temp.path().join("Courses");
    let course = root.join("DEMO707 Field Methods");
    std::fs::create_dir_all(&course).unwrap();
    std::fs::write(course.join("Week 3 slides.md"), "Stomata open in light.").unwrap();
    let outline = course.join("Course outline.md");
    let write = |words: &str| {
        std::fs::write(&outline, format!("# DEMO707 Course Outline\n\n{words}\n")).unwrap()
    };
    let dates = format!("{}\n{}", first_class_words(), last_class_words());
    write(&dates);
    let source = app.add_folder_source(&root, None, None).unwrap();
    let sync = || app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {});
    let proposals = || app.course_calendar("DEMO707").unwrap().proposals;
    sync().await.unwrap();
    assert_eq!(proposals().len(), 1);
    write("The dates will be posted on the course page.");
    sync().await.unwrap();
    assert!(proposals().is_empty(), "{:?}", proposals());
    write(&dates);
    sync().await.unwrap();
    assert_eq!(proposals().len(), 1);
    std::fs::remove_file(&outline).unwrap();
    sync().await.unwrap();
    assert!(proposals().is_empty(), "{:?}", proposals());
}

/// While the student's choice of materials can't be read, nothing is known about their words.
#[test]
fn a_scan_proposal_stays_while_the_source_choices_cant_be_read() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let proposal = app.scan_course_calendar("DEMO101").unwrap().unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    let damage = "UPDATE courses SET calendar_sources = '{\"outline\": \"no\"}' WHERE id = ?1";
    store.conn().execute(damage, [course_id("101")]).unwrap();
    assert_eq!(app.scan_course_calendar("DEMO101").unwrap(), None);
    let waiting = app.course_calendar("DEMO101").unwrap().proposals;
    assert_eq!(waiting, [proposal]);
}

/// The dates carried over from 0.1 stay stored as they were when the student changes theirs, so
/// an outline that gives the old ones is still news.
#[test]
fn dates_from_0_1_dont_hide_an_outline_that_gives_them() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_bare_outline(temp.path());
    let scan = || app.scan_course_calendar("DEMO202").unwrap();
    let found = scan().unwrap();
    app.accept_calendar_proposal(found.id, None).unwrap();
    assert_eq!(scan(), None);
    let store = Store::open(&app.db_path()).unwrap();
    let of_0_1 = "UPDATE course_calendars SET origin = 'legacy', fingerprint = ?2 WHERE id = ?1";
    let changed = store
        .conn()
        .execute(of_0_1, (found.id, MIGRATED_FINGERPRINT));
    assert_eq!(changed.unwrap(), 1);
    for start in [Some(day(-6)), None] {
        let end = start.map(|_| day(70));
        app.set_course_term("DEMO202", start, end).unwrap();
        let again = scan().expect("the outline's dates aren't the student's");
        assert_eq!(again.calendar, found.calendar);
        app.dismiss_calendar_proposal(again.id).unwrap();
        let forget = "DELETE FROM course_calendars WHERE id = ?1";
        store.conn().execute(forget, [again.id]).unwrap();
    }
}

/// A calendar the AI read in the same materials doesn't answer the scan's own proposal: it goes
/// on waiting when the student takes a material out and back in.
#[test]
fn an_accepted_ai_reading_leaves_the_scans_other_dates_waiting() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let scan = || app.scan_course_calendar("DEMO101").unwrap();
    let found = scan().unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    let row = store.calendar_row(found.id).unwrap().unwrap();
    let mut calendar = row.calendar.clone();
    calendar.segments[0].first_class = day(-6);
    let read = NewCalendarRow {
        course_id: row.course_id.clone(),
        origin: CalendarOrigin::Ai,
        calendar,
        dates: row.dates.clone(),
        checks: row.checks.clone(),
        manifest: row.manifest.clone(),
        fingerprint: row.fingerprint.clone(),
        provenance: None,
    };
    let read = store.insert_calendar_proposal(&read, Utc::now()).unwrap();
    app.accept_calendar_proposal(read, None).unwrap();
    let outline = vec![format!("{SOURCE}/file/outline")];
    app.set_calendar_sources("DEMO101", vec![], outline.clone())
        .unwrap();
    assert_eq!(scan().unwrap().calendar, found.calendar);
    app.set_calendar_sources("DEMO101", outline, vec![])
        .unwrap();
    assert_eq!(scan().unwrap().calendar, found.calendar);
    assert_eq!(app.course_calendar("DEMO101").unwrap().proposals.len(), 1);
    // Without one that waits, the calendar in force came from these materials: nothing new.
    let waiting = app.course_calendar("DEMO101").unwrap().proposals[0].id;
    app.dismiss_calendar_proposal(waiting).unwrap();
    assert_eq!(scan(), None);
}

/// The AI and the scan find the same dates: once one is accepted, the other has nothing to ask,
/// now or after a sync.
#[tokio::test]
async fn accepting_one_reading_settles_the_other_with_the_same_dates() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    let root = temp.path().join("Courses");
    let outline = root.join("DEMO707 Field Methods/Course outline.md");
    std::fs::create_dir_all(outline.parent().unwrap()).unwrap();
    let dates = format!(
        "{}\n{}\n\n{}",
        first_class_words(),
        last_class_words(),
        week_rows()
    );
    let filler = "Office hours are posted on the course page every week. ".repeat(4);
    std::fs::write(
        &outline,
        format!("# DEMO707 Outline\n\n{dates}\n{filler}\n"),
    )
    .unwrap();
    let source = app.add_folder_source(&root, None, None).unwrap();
    let sync = || app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {});
    let proposals = || app.course_calendar("DEMO707").unwrap().proposals;
    sync().await.unwrap();
    assert_eq!(proposals().len(), 1);
    let course = app.course_calendar("DEMO707").unwrap().course_id;
    app.set_course_material_sharing(&course, MaterialSharing::Allowed)
        .unwrap();
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let options = ReadCalendarOptions::default();
    let read = app
        .read_course_calendar("DEMO707", "gen-1", options, |_| {})
        .await
        .unwrap();
    assert_eq!(proposals().len(), 2);
    let view = app.accept_calendar_proposal(read.id, None).unwrap();
    assert!(view.proposals.is_empty(), "{:?}", view.proposals);
    sync().await.unwrap();
    assert!(proposals().is_empty());
    // So does saving the same dates by hand. The student's own "Scan" still says what it finds;
    // the next sync settles that.
    app.set_course_dates("DEMO707", Some(plain_form())).unwrap();
    assert!(app.scan_course_calendar("DEMO707").unwrap().is_some());
    assert_eq!(proposals().len(), 1);
    sync().await.unwrap();
    assert!(proposals().is_empty());
}

/// The card shows what accepting with the student's answers would do: nothing is stored, and
/// accepting them does that.
#[test]
fn a_proposal_is_previewed_with_the_student_s_answers() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_bare_outline(temp.path());
    let proposal = app.scan_course_calendar("DEMO202").unwrap().unwrap();
    let before = app.course_calendar("DEMO202").unwrap();
    let preview = |edits| app.preview_calendar_proposal(proposal.id, edits);
    let plain = preview(None).unwrap();
    assert_eq!(plain.calendar, proposal.calendar);
    assert_eq!(plain.changes, before.proposals[0].changes);
    assert_eq!(preview(Some(plain_form())).unwrap(), plain);

    let later = CourseDatesInput {
        first_class: Some(day(-6)),
        ..plain_form()
    };
    let other = preview(Some(later.clone())).unwrap();
    assert_eq!(other.calendar.segments[0].first_class, day(-6));
    let week = plain.resulting_week_today.unwrap();
    assert_eq!(other.resulting_week_today, Some(week - 1));
    let after = app.course_calendar("DEMO202").unwrap();
    assert_eq!((after.accepted, after.proposals), (None, before.proposals));
    let reversed = CourseDatesInput {
        last_class: Some(day(-20)),
        ..plain_form()
    };
    assert_eq!(
        preview(Some(reversed)).unwrap_err().kind,
        AppErrorKind::Invalid
    );

    let view = app
        .accept_calendar_proposal(proposal.id, Some(later))
        .unwrap();
    assert_eq!(view.accepted.unwrap().calendar, other.calendar);
    let timeline = app.course_timeline("DEMO202").unwrap();
    assert_eq!(
        (timeline.current_week, timeline.phase),
        (other.resulting_week_today, other.resulting_phase)
    );
    assert_eq!(preview(None).unwrap_err().kind, AppErrorKind::NotFound);
}

#[test]
fn what_a_proposal_changes_follows_the_calendar_in_force() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let proposal = app.scan_course_calendar("DEMO101").unwrap().unwrap();
    let codes = |view: &pagelamp_app::CourseCalendarView| -> Vec<String> {
        view.proposals[0]
            .changes
            .iter()
            .map(|c| c.code.as_str().to_string())
            .collect()
    };
    let view = app.course_calendar("DEMO101").unwrap();
    assert_eq!(view.proposals[0].id, proposal.id);
    assert!(codes(&view).contains(&"new_calendar".to_string()));
    // The student's own dates go in force a week later: the proposal now moves the first
    // class back.
    app.set_course_dates(
        "DEMO101",
        Some(pagelamp_app::CourseDatesInput {
            first_class: Some(day(-6)),
            first_week_number: None,
            last_class: Some(day(70)),
            exams_end: None,
            final_exam_on: None,
            no_final_exam: false,
            breaks: vec![],
            second_segment: None,
        }),
    )
    .unwrap();
    let view = app.course_calendar("DEMO101").unwrap();
    let codes = codes(&view);
    assert!(!codes.contains(&"new_calendar".to_string()), "{codes:?}");
    assert!(
        codes.contains(&"first_class_moved".to_string()),
        "{codes:?}"
    );
}

#[tokio::test]
async fn stored_proposals_are_found_by_id_only() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    assert_eq!(
        app.accept_calendar_proposal(7, None).unwrap_err().kind,
        AppErrorKind::NotFound
    );
    assert_eq!(
        app.dismiss_calendar_proposal(7).unwrap_err().kind,
        AppErrorKind::NotFound
    );
    assert!(app.accept_passing_proposals(Vec::new()).unwrap().is_empty());
    app.cancel_generation("nothing-running").unwrap();
}

/// Descriptions help the model but aren't part of the contract; `required` lists are sets.
fn contract(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .filter(|(key, _)| key.as_str() != "description")
                .map(|(key, child)| {
                    let child = if key == "required" {
                        let mut names: Vec<serde_json::Value> = child.as_array().unwrap().clone();
                        names.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
                        serde_json::Value::Array(names)
                    } else {
                        contract(child)
                    };
                    (key.clone(), child)
                })
                .collect(),
        ),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(contract).collect())
        }
        other => other.clone(),
    }
}

#[test]
fn the_model_answers_in_the_design_s_output_schema() {
    let spec = pagelamp_llm::OutputSpec::for_type::<
        pagelamp_core::calendar::extraction::CalendarExtraction,
    >("course_calendar")
    .unwrap();
    let pagelamp_llm::OutputSpec::Json { name, schema } = spec else {
        panic!("a JSON answer");
    };
    assert_eq!(name, "course_calendar");
    // docs/design/v0.3-course-calendar.md §7.4, verbatim.
    let design = json!({
      "type": "object", "additionalProperties": false,
      "required": ["stated_term", "claims", "weeks", "not_found"],
      "properties": {
        "stated_term": { "type": "object", "additionalProperties": false,
          "required": ["text", "quote", "source"],
          "properties": { "text": {"type": ["string","null"]}, "quote": {"type": ["string","null"]},
                          "source": {"type": ["string","null"]} } },
        "claims": { "type": "array", "items": { "type": "object", "additionalProperties": false,
          "required": ["kind", "date", "end_date", "label", "quote", "source"],
          "properties": {
            "kind": { "type": "string", "enum": ["first_class", "last_class", "break", "exam_period",
                                                 "final_exam", "term_start", "term_end"] },
            "date": {"type": "string"}, "end_date": {"type": ["string","null"]},
            "label": {"type": "string"}, "quote": {"type": "string"}, "source": {"type": "string"} } } },
        "weeks": { "type": "array", "items": { "type": "object", "additionalProperties": false,
          "required": ["week", "starts_on", "kind", "topic", "quote", "header_quote", "source"],
          "properties": {
            "week": {"type": "integer"}, "starts_on": {"type": ["string","null"]},
            "kind": {"type": "string", "enum": ["teaching", "break", "exam"]},
            "topic": {"type": ["string","null"]}, "quote": {"type": "string"},
            "header_quote": {"type": ["string","null"]}, "source": {"type": "string"} } } },
        "not_found": { "type": "array", "items": { "type": "string",
          "enum": ["first_class", "last_class", "breaks", "exam_period", "final_exam", "weeks"] } }
      }
    });
    assert_eq!(contract(&schema), contract(&design));
}

/// Dates copied from another course stay "copied" only until the course's own dates are saved
/// again: the dates form (saving or clearing it) and accepting a proposal end the mark and its
/// evidence line, like `set_course_term`.
#[test]
fn saving_or_accepting_a_calendar_ends_the_copied_mark() {
    use std::collections::BTreeMap;

    use pagelamp_core::term::COPIED_DATES_KEY;

    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let mark = || {
        store
            .set_setting(
                COPIED_DATES_KEY,
                &BTreeMap::from([(course_id("101"), course_id("202"))]),
            )
            .unwrap();
    };
    let marked = || {
        store
            .setting::<BTreeMap<String, String>>(COPIED_DATES_KEY)
            .unwrap()
            .unwrap_or_default()
            .contains_key(&course_id("101"))
    };
    let says_copied = |app: &App| {
        app.course_timeline("DEMO101")
            .unwrap()
            .evidence_items
            .iter()
            .any(|item| item.code == "dates_copied_from")
    };
    let form = pagelamp_app::CourseDatesInput {
        first_class: Some(day(-13)),
        first_week_number: None,
        last_class: Some(day(70)),
        exams_end: None,
        final_exam_on: None,
        no_final_exam: false,
        breaks: vec![],
        second_segment: None,
    };

    mark();
    app.set_course_dates("DEMO101", Some(form.clone())).unwrap();
    assert!(!marked());
    assert!(!says_copied(&app));

    mark();
    app.set_course_dates("DEMO101", None).unwrap();
    assert!(!marked());

    // Dates as a copy leaves them (the store's write, confirmed, marked): the line shows.
    store
        .set_course_term(&course_id("101"), Some(day(-13)), Some(day(70)))
        .unwrap();
    store
        .set_setting(
            pagelamp_core::term::CONFIRMED_DATES_KEY,
            &std::collections::BTreeSet::from([course_id("101")]),
        )
        .unwrap();
    mark();
    assert!(says_copied(&app));
    let proposal = app
        .scan_course_calendar("DEMO101")
        .unwrap()
        .expect("dates in the syllabus");
    assert!(proposal.passing, "{proposal:?}");
    app.accept_passing_proposals(vec![proposal.id]).unwrap();
    assert!(!marked());
    assert!(!says_copied(&app));
}

/// A model that the server on this computer runs in the cloud (Ollama's `remote_host`) never
/// gets the material text of a course whose sharing answer isn't "allowed": the run decides where
/// the model runs from the server's own list, right before it builds the context, and says why
/// it can't read. The same model run on this computer does read it.
#[tokio::test]
async fn a_cloud_model_through_a_local_server_never_gets_a_course_that_isnt_allowed() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let cloud = tags(json!([{ "name": "local-model", "remote_host": "https://ollama.com:443" }]));
    let server = with_local_model_listing(&app, cloud).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    for (answer, reason) in HELD {
        app.set_course_material_sharing("DEMO101", answer).unwrap();
        let err = app
            .read_course_calendar(
                "DEMO101",
                "gen-cloud",
                ReadCalendarOptions::default(),
                |_| {},
            )
            .await
            .unwrap_err();
        assert_eq!(err.blocked, Some(reason));
    }
    assert!(chats(&server).await.is_empty());

    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(tags(json!([{ "name": "local-model" }])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    app.read_course_calendar(
        "DEMO101",
        "gen-local",
        ReadCalendarOptions::default(),
        |_| {},
    )
    .await
    .unwrap();
}

/// It fails closed: when the server on this computer can't give its model list, or doesn't list
/// the chosen model, the model counts as one in the cloud.
#[tokio::test]
async fn a_model_the_local_server_cant_vouch_for_counts_as_the_cloud() {
    for list in [
        ResponseTemplate::new(404),
        ResponseTemplate::new(200).set_body_string("not a model list"),
        tags(json!([{ "name": "another-model" }])),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_courses(temp.path());
        let server = with_local_model_listing(&app, list).await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(answer(&good_extraction()))
            .mount(&server)
            .await;
        // Nobody has answered for the course yet.
        let err = app
            .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
            .await
            .unwrap_err();
        assert_eq!(err.blocked, Some(BlockReason::MaterialSharingUnanswered));
        assert!(chats(&server).await.is_empty());
    }
}

/// The note for a model that a server here may run in the cloud, accepted.
async fn acknowledge_cloud_note(app: &App, backend: &BackendRef) {
    let (facts, acknowledged) = app.model_disclosure(backend, false).unwrap();
    assert!(!acknowledged && !facts.on_device);
    app.acknowledge_model_disclosure(backend, false, facts.version)
        .unwrap();
    assert!(app.model_disclosure(backend, false).unwrap().1);
}

/// Accepting the note for a server here covers the models it runs here only: a model it runs
/// in the cloud waits for its own note, whose facts aren't "on this computer" or free.
#[tokio::test]
async fn the_local_note_doesnt_cover_a_model_the_server_runs_in_the_cloud() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let list = tags(json!([
        { "name": "local-model" },
        { "name": "big-model", "remote_host": "https://ollama.com:443" },
    ]));
    let server = with_local_model_listing(&app, list).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    app.read_course_calendar(
        "DEMO101",
        "gen-local",
        ReadCalendarOptions::default(),
        |_| {},
    )
    .await
    .unwrap();
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    app.set_feature_model(
        AiFeature::CourseCalendar,
        Some(ModelChoice {
            backend: backend.clone(),
            model: "big-model".into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
    let chats = |requests: &[wiremock::Request]| {
        requests
            .iter()
            .filter(|r| r.url.path() == "/api/chat")
            .count()
    };
    let before = chats(&server.received_requests().await.unwrap());
    let err = app
        .read_course_calendar(
            "DEMO101",
            "gen-cloud",
            ReadCalendarOptions::default(),
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::DisclosureNotAcknowledged));
    assert_eq!(chats(&server.received_requests().await.unwrap()), before);
    // The status says so too: the model routed to it needs the cloud note (the reading kept
    // the daemon's list, which marks it remote).
    let status = |app: &App| {
        app.ai_status()
            .unwrap()
            .backends
            .into_iter()
            .find(|b| b.backend == backend)
            .unwrap()
            .state
    };
    assert_eq!(status(&app), BackendState::NeedsDisclosure);
    let (facts, _) = app.model_disclosure(&backend, false).unwrap();
    assert_eq!(facts.cost, CostKind::CloudViaLocal);
    assert_eq!(facts.retention, RetentionFact::ProviderTerms);
    let (local, acknowledged) = app.model_disclosure(&backend, true).unwrap();
    assert!(acknowledged && local.on_device);
    acknowledge_cloud_note(&app, &backend).await;
    assert_eq!(status(&app), BackendState::Ready);
    let err = app
        .read_course_calendar(
            "DEMO101",
            "gen-cloud",
            ReadCalendarOptions::default(),
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::PriceUnknownNotAcknowledged));
}

/// A server here that isn't running (or doesn't answer in time) gives that error: the run
/// doesn't go on as if the model were in the cloud, and nothing is sent.
#[tokio::test]
async fn a_local_server_that_isnt_running_says_so() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    with_ollama_at(&app, &address);
    app.set_course_material_sharing("DEMO101", MaterialSharing::NotAllowed)
        .unwrap();
    let err = app
        .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.blocked, None);
    assert_eq!(err.model_error, Some(ModelErrorKind::Network));
}

/// Ollama lists a model pulled without a tag as `name:latest`: the same model.
#[tokio::test]
async fn a_model_listed_with_the_latest_tag_runs_here() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server =
        with_local_model_listing(&app, tags(json!([{ "name": "local-model:latest" }]))).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    app.set_course_material_sharing("DEMO101", MaterialSharing::NotAllowed)
        .unwrap();
    let proposal = app
        .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap();
    assert!(proposal.ai_label.unwrap().on_device);
}

/// A model list that arrives after its provider was removed isn't kept: `ai remove` takes the
/// list, and an answer still on its way doesn't write it back.
#[tokio::test]
async fn a_list_that_arrives_after_its_provider_went_isn_t_kept() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let slow = tags(json!([{ "name": "local-model" }])).set_delay(Duration::from_millis(1500));
    let server = with_local_model_listing(&app, slow).await;
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    let listing = {
        let (app, backend) = (app.clone(), backend.clone());
        tokio::spawn(async move { app.list_models(&backend).await })
    };
    while server.received_requests().await.unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    app.remove_model_provider("ollama").unwrap();
    listing.await.unwrap().unwrap();
    let kept: Option<serde_json::Value> = Store::open(&app.db_path())
        .unwrap()
        .setting("ai.listed_models")
        .unwrap();
    assert!(
        kept.as_ref()
            .is_none_or(|lists| lists.get("provider:ollama").is_none()),
        "{kept:?}"
    );
}

/// Usage lines older than 13 months go when a run is recorded and at each sync, and so do
/// proposals dismissed more than 30 days ago, with the runs that wrote them.
#[tokio::test]
async fn old_ai_records_go_at_a_run_and_at_a_sync() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    // Around 13 calendar months back: older lines go, newer ones stay.
    let thirteen_months = Utc::now()
        .checked_sub_months(chrono::Months::new(13))
        .unwrap();
    let line = |past: bool| UsageRecord {
        at: thirteen_months + TimeDelta::days(if past { -2 } else { 2 }),
        backend: "provider:ollama".into(),
        model: "local-model".into(),
        feature: AiFeature::CourseCalendar,
        input_uncached: 900,
        cache_read: 0,
        cache_write: 0,
        output: 80,
        reasoning: None,
        micro_usd: Some(0),
        cost_basis: "free_on_device".into(),
        estimated: false,
        outcome: "ok".into(),
    };
    let lines = |store: &Store| {
        store
            .ai_usage_between(
                Utc::now() - TimeDelta::days(1000),
                Utc::now() + TimeDelta::days(1),
            )
            .unwrap()
            .len()
    };
    let store = Store::open(&app.db_path()).unwrap();
    store.record_ai_usage(&line(true)).unwrap();
    store.record_ai_usage(&line(false)).unwrap();
    let proposal = app
        .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap();
    // The line just inside 13 months and the run's own.
    assert_eq!(lines(&store), 2);

    store
        .dismiss_calendar_proposal(proposal.id, Utc::now() - TimeDelta::days(40))
        .unwrap();
    store.record_ai_usage(&line(true)).unwrap();
    let root = temp.path().join("Courses");
    let course = root.join("DEMO909 Field Methods");
    std::fs::create_dir_all(&course).unwrap();
    std::fs::write(course.join("notes.md"), "# Notes\n\nSampling notes.\n").unwrap();
    let source = app.add_folder_source(&root, None, None).unwrap();
    app.sync_source(&source.id, pagelamp_app::SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert_eq!(lines(&store), 2);
    assert!(store.calendar_row(proposal.id).unwrap().is_none());
    assert!(store.generation("gen-1").unwrap().is_none());
}

/// A reading over the budget is held back, unless the student chose to go past it: then its
/// requests go out. (To an address where nothing answers, that counts as a provider's all the
/// same: a server on 127.0.0.1 is free or has no price.)
#[tokio::test]
async fn a_reading_past_the_budget_is_made_only_when_the_student_says_so() {
    let temp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    secrets.set("llm:openai", "demo-key-0000").unwrap();
    drop(app_with_courses(temp.path()));
    let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    let provider = ProviderRow {
        id: "openai".into(),
        preset: "openai".into(),
        label: "OpenAI".into(),
        wire: "openai_responses".into(),
        base_url: "https://0.0.0.0:9/v1".into(),
        created_at: Utc::now().trunc_subsecs(0),
        last_probe_json: None,
    };
    store.insert_model_provider(&provider).unwrap();
    let backend = BackendRef::Provider {
        provider_id: "openai".into(),
    };
    let choice = ModelChoice {
        backend: backend.clone(),
        model: "gpt-6-luna".into(),
        effort: Effort::Lowest,
    };
    app.set_feature_model(AiFeature::CourseCalendar, Some(choice))
        .unwrap();
    let version = app.ai_status().unwrap().backends[0].disclosure.version;
    app.acknowledge_ai_disclosure(&backend, version).unwrap();
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    app.set_monthly_budget(Some(0)).unwrap();
    for override_budget in [false, true] {
        let options = ReadCalendarOptions { override_budget };
        let result = app.read_course_calendar("DEMO101", "gen-1", options, |_| {});
        let err = result.await.unwrap_err();
        let rows = usage_rows(&app);
        if override_budget {
            assert_eq!(err.model_error, Some(ModelErrorKind::Network), "{err:?}");
            // Nothing got there, so nothing is billed.
            assert_eq!((rows.len(), rows[0].micro_usd), (1, Some(0)));
        } else {
            assert_eq!(err.blocked, Some(BlockReason::BudgetReached), "{err:?}");
            assert_eq!(rows, []);
        }
    }
}

/// A reading is in the ledger from its request on, so one that dies with the app leaves its
/// estimate there. Its end takes the same line.
#[tokio::test]
async fn a_reading_has_its_usage_line_while_it_runs() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()).set_delay(Duration::from_secs(1)))
        .mount(&server)
        .await;
    let reading = {
        let app = app.clone();
        tokio::spawn(async move {
            let options = ReadCalendarOptions::default();
            app.read_course_calendar("DEMO101", "gen-1", options, |_| {})
                .await
        })
    };
    wait_for_request(&server).await;
    let (tokens, output, estimated, outcome) = only_usage_line(&app);
    assert!(tokens > 100, "{tokens}");
    assert_eq!(
        (output, estimated, outcome.as_str()),
        (0, true, "unfinished")
    );
    reading.await.unwrap().unwrap();
    let (_, output, estimated, outcome) = only_usage_line(&app);
    assert_eq!(
        (output > 0, estimated, outcome.as_str()),
        (true, false, "ok")
    );
}

/// "Remove all AI data" stops this process's readings, and a reading still on its way keeps
/// nothing: no usage line, no run, no proposal.
#[tokio::test]
async fn removing_all_ai_data_stops_a_reading_and_keeps_nothing_of_it() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    // An answer that would take long: a stopped reading doesn't wait for it.
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()).set_delay(Duration::from_secs(10)))
        .mount(&server)
        .await;
    let read = |app: &App, id: &'static str| {
        let app = app.clone();
        tokio::spawn(async move {
            app.read_course_calendar("DEMO101", id, ReadCalendarOptions::default(), |_| {})
                .await
        })
    };
    let kept = |app: &App, id: &str| {
        let store = Store::open(&app.db_path()).unwrap();
        let usage = store
            .ai_usage_between(
                Utc::now() - TimeDelta::days(1),
                Utc::now() + TimeDelta::days(1),
            )
            .unwrap()
            .len();
        let run = store.generation(id).unwrap().is_some();
        let proposals = app.course_calendar("DEMO101").unwrap().proposals.len();
        (usage, run, proposals)
    };

    // In this process: the reading is stopped.
    let reading = read(&app, "gen-here");
    wait_for_request(&server).await;
    let removed_at = std::time::Instant::now();
    app.remove_all_ai_data().unwrap();
    let err = reading.await.unwrap().unwrap_err();
    assert!(
        removed_at.elapsed() < Duration::from_secs(5),
        "the reading wasn't stopped"
    );
    assert_eq!(err.kind, AppErrorKind::Cancelled);
    assert_eq!(kept(&app, "gen-here"), (0, false, 0));

    // From another process (another App on the same data): the reading runs to its end and
    // keeps nothing, as its provider is gone.
    let app = app_with_courses_again(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()).set_delay(Duration::from_millis(1500)))
        .mount(&server)
        .await;
    let reading = read(&app, "gen-there");
    wait_for_request(&server).await;
    let other = App::open_at_with_secrets(temp.path().join("data"), Arc::new(MemorySecrets::new()))
        .unwrap();
    other.remove_all_ai_data().unwrap();
    let err = reading.await.unwrap().unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Cancelled, "{}", err.message);
    assert_eq!(kept(&app, "gen-there"), (0, false, 0));
}

/// A reading whose provider is removed while it waits keeps nothing of the answer, also when that
/// provider is added again before the answer comes. What it used stays in the usage ledger.
#[tokio::test]
async fn a_reading_whose_provider_went_keeps_nothing() {
    for again in [false, true] {
        a_reading_while_its_provider_goes(again).await;
    }
}

async fn a_reading_while_its_provider_goes(again: bool) {
    let name = if again { "added again" } else { "removed" };
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_cloud_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()).set_delay(Duration::from_millis(1500)))
        .mount(&server)
        .await;
    let reading = {
        let app = app.clone();
        tokio::spawn(async move {
            app.read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
                .await
        })
    };
    wait_for_request(&server).await;
    let store = Store::open(&app.db_path()).unwrap();
    let mut row = store.model_provider("ollama").unwrap().unwrap();
    app.remove_model_provider("ollama").unwrap();
    if again {
        row.created_at += chrono::Duration::hours(1);
        store.insert_model_provider(&row).unwrap();
    }
    let err = reading.await.unwrap().expect_err(name);
    assert_eq!(err.kind, AppErrorKind::Cancelled, "{name}");
    assert!(err.message.contains("wasn't kept"), "{}", err.message);
    let calendar = app.course_calendar("DEMO101").unwrap();
    assert!(calendar.proposals.is_empty(), "{name}");
    assert!(store.generation("gen-1").unwrap().is_none(), "{name}");
    assert_eq!(app.usage_summary(None).unwrap().rows.len(), 1, "{name}");
}

/// The same data folder opened again (its courses are there already).
fn app_with_courses_again(dir: &Path) -> App {
    App::open_at_with_secrets(dir.join("data"), Arc::new(MemorySecrets::new())).unwrap()
}

/// A run of a model that the server on this computer runs in the cloud says so: its start, its
/// saved label and its usage row aren't "on this computer" or free (the price list doesn't know
/// such a model, so its cost is unknown).
#[tokio::test]
async fn a_cloud_model_through_a_local_server_is_labelled_and_billed_as_the_cloud() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let cloud = tags(json!([{ "name": "local-model", "remote_host": "https://ollama.com:443" }]));
    let server = with_local_model_listing(&app, cloud).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    acknowledge_cloud_note(&app, &backend).await;
    // Its price is unknown, so the run waits for the student's acknowledgement first.
    let err = app
        .read_course_calendar("DEMO101", "gen-ack", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::PriceUnknownNotAcknowledged));
    app.acknowledge_unpriced_model(&backend, "local-model")
        .unwrap();
    let (events, on_event) = collect();
    let proposal = app
        .read_course_calendar(
            "DEMO101",
            "gen-cloud",
            ReadCalendarOptions::default(),
            on_event,
        )
        .await
        .unwrap();
    let events = events.lock().unwrap();
    assert!(events.iter().any(|e| matches!(
        e,
        GenEvent::Started {
            on_device: false,
            ..
        }
    )));
    assert!(!proposal.ai_label.unwrap().on_device);
    let usage = app.usage_summary(None).unwrap();
    assert_eq!(usage.rows[0].cost_basis, CostBasis::Unpriced);
}

// ----- what a reading leaves out, and what keeps it from running (calendar design §9.6) -------

const OLLAMA_CLOUD: &str = "https://ollama.com:443";

/// The Ollama mock lists its model as one it runs in the cloud; its notes are accepted, and
/// DEMO101's materials may be shared.
async fn with_cloud_model(app: &App) -> MockServer {
    let cloud = tags(json!([{ "name": "local-model", "remote_host": OLLAMA_CLOUD }]));
    let server = with_local_model_listing(app, cloud).await;
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    acknowledge_cloud_note(app, &backend).await;
    app.acknowledge_unpriced_model(&backend, "local-model")
        .unwrap();
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    // The estimate and the view know where the model runs from this list.
    app.list_models(&backend).await.unwrap();
    server
}

/// The bodies of the chat requests `server` got.
async fn chats(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.url.path() == "/api/chat")
        .map(|r| String::from_utf8(r.body).unwrap())
        .collect()
}

/// A source the student unticked: no text, title or id of it in the request of a reading, alone
/// or in a batch, nor in what is saved about the run, and the estimate counts exactly what is
/// sent (as if the material weren't there).
#[tokio::test]
async fn an_unticked_source_never_reaches_the_model() {
    // A candidate, and lecture slides that would only give their dated chunk.
    let unticked = [
        ("file/dates", "Quokka schedule", "schedulecanary"),
        ("file/lecture", "Axolotl lecture", "lecturecanary"),
    ];
    let temp = tempfile::tempdir().unwrap();
    let without = app_with_courses(&temp.path().join("without"));
    let app = app_with_courses(&temp.path().join("unticked"));
    for (id, title, canary) in unticked {
        add_material(
            &Store::open(&app.db_path()).unwrap(),
            "101",
            id,
            MaterialKind::File,
            title,
            &format!(
                "Midterm: {} {canary}. {}",
                spoken(day(20)),
                "Bring your notes. ".repeat(60)
            ),
        );
    }
    let _server = with_local_model(&without).await;
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let request = EstimateRequest::CourseCalendar {
        courses: vec!["DEMO101".into()],
    };
    let ids = unticked.map(|(id, ..)| format!("{SOURCE}/{id}"));
    let traces = unticked
        .iter()
        .flat_map(|(_, title, canary)| [*title, *canary])
        .chain(ids.iter().map(String::as_str));

    // Ticked, it is sent: the traces below would show.
    app.read_course_calendar("DEMO101", "ticked", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap();
    let ticked = chats(&server).await.remove(0);
    for (_, title, canary) in unticked {
        assert!(ticked.contains(title) && ticked.contains(canary));
    }
    let ticked = app.estimate_generation(&request).unwrap().input_tokens;

    app.set_calendar_sources("DEMO101", vec![], ids.to_vec())
        .unwrap();
    let estimate = app.estimate_generation(&request).unwrap().input_tokens;
    assert!(estimate < ticked, "{estimate} of {ticked}");
    assert_eq!(
        estimate,
        without.estimate_generation(&request).unwrap().input_tokens
    );

    app.read_course_calendar("DEMO101", "single", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap();
    let outcomes = app
        .read_course_calendars(
            vec!["DEMO101".into()],
            "batch",
            ReadCalendarOptions::default(),
            |_| {},
        )
        .await
        .unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    let mut kept = chats(&server).await.split_off(1);
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().all(|sent| sent.contains("Office hours")));
    for id in ["single", "batch-0"] {
        let run = store.generation(id).unwrap().unwrap();
        let summary = run.summary_json.unwrap();
        assert!(summary.contains("syllabus/101"), "{summary}");
        kept.push(summary);
    }
    let row = store
        .calendar_row(outcomes[0].proposal_id.unwrap())
        .unwrap()
        .unwrap();
    kept.push(serde_json::to_string(&row.manifest).unwrap());
    for kept in kept {
        for trace in traces.clone() {
            assert!(!kept.contains(trace), "{trace} in {kept}");
        }
    }
}

/// Unticking a source while a reading runs stops that reading: a retry or a repair would send the
/// source again. Ticking one, or unticking one that was out already, doesn't. In a batch only
/// that course's reading stops; the next course is still read.
#[tokio::test]
async fn unticking_a_source_stops_the_reading_that_sends_it() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let syllabus = format!(
        "{} {} {}",
        first_class_words(),
        last_class_words(),
        "Office hours are posted on the course page every week. ".repeat(4)
    );
    add_material(
        &store,
        "202",
        "syllabus/202",
        MaterialKind::Syllabus,
        "Syllabus",
        &syllabus,
    );
    let outline = format!("{SOURCE}/file/outline");
    let schedule = format!("{SOURCE}/file/schedule");
    app.set_calendar_sources("DEMO101", vec![], vec![schedule.clone()])
        .unwrap();
    let server = with_local_model(&app).await;
    // The first answer (DEMO101's) never comes in time; the next one does.
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()).set_delay(Duration::from_secs(30)))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .with_priority(2)
        .mount(&server)
        .await;
    let task = {
        let app = app.clone();
        tokio::spawn(async move {
            app.read_course_calendars(
                vec!["DEMO101".into(), "DEMO202".into()],
                "batch",
                ReadCalendarOptions::default(),
                |_| {},
            )
            .await
        })
    };
    wait_for_request(&server).await;
    app.set_calendar_sources("DEMO101", vec![outline.clone()], vec![schedule])
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(chats(&server).await.len(), 1, "still reading DEMO101");
    assert!(!task.is_finished());

    app.set_calendar_sources("DEMO101", vec![], vec![outline])
        .unwrap();
    let outcomes = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(outcomes.len(), 2, "{outcomes:?}");
    assert_eq!(
        (outcomes[0].proposal_id, outcomes[0].error),
        (None, Some(AppErrorKind::Cancelled))
    );
    assert!(outcomes[1].proposal_id.is_some(), "{outcomes:?}");
    assert_eq!(
        store.generation("batch-0").unwrap().unwrap().status,
        GenerationStatus::Cancelled
    );
}

/// CAL-43 `no_syllabus_course_still_resolves`: a course without a syllabus, outline or schedule
/// has nothing for AI to read (nothing is sent), and its week still comes from its other dates.
#[tokio::test]
async fn no_syllabus_course_still_resolves() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    let err = app
        .read_course_calendar("DEMO202", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(
        (err.kind, err.blocked),
        (
            AppErrorKind::Blocked,
            Some(BlockReason::NoReadableMaterials)
        )
    );
    assert!(chats(&server).await.is_empty());
    let estimate = app
        .estimate_generation(&EstimateRequest::CourseCalendar {
            courses: vec!["DEMO202".into()],
        })
        .unwrap();
    assert_eq!(
        (estimate.would_block, estimate.input_tokens),
        (Some(BlockReason::NoReadableMaterials), 0)
    );
    assert!(app.scan_course_calendar("DEMO202").unwrap().is_none());
    let view = app.course_calendar("DEMO202").unwrap();
    assert_eq!(view.blocked, Some(BlockReason::NoReadableMaterials));
    assert_eq!(
        (view.status, view.candidates.len(), view.proposals.len()),
        (CalendarStatus::NoCalendar, 0, 0)
    );

    // The resolver: teaching since the term began two weeks ago.
    let timeline = app.course_timeline("DEMO202").unwrap();
    assert_eq!(timeline.phase, CoursePhase::Teaching);
    assert!(timeline.current_week.is_some());
    assert!(timeline.term.week_one_monday.is_some());
}

/// CAL-44 `calendar_gate_matrix` (the facade, which every app and the CLI call): a prohibited,
/// turned-off or hidden course is never read, by a model on this computer either (D17); a model
/// in the cloud reads only a course answered "allowed", and each other answer says why (D37).
/// Every other way to the same answer agrees: the batch, the estimate and the view.
#[tokio::test]
async fn calendar_gate_matrix() {
    for cloud in [false, true] {
        for sharing in MaterialSharing::ALL {
            let temp = tempfile::tempdir().unwrap();
            let app = app_with_courses(temp.path());
            let server = if cloud {
                with_cloud_model(&app).await
            } else {
                with_local_model(&app).await
            };
            Mock::given(method("POST"))
                .and(path("/api/chat"))
                .respond_with(answer(&good_extraction()))
                .mount(&server)
                .await;
            let held = HELD.iter().find(|(answer, _)| *answer == sharing);
            for (course, expected) in [
                ("DEMO303", Some(BlockReason::CourseHidden)),
                ("DEMO404", Some(BlockReason::CoursePolicyProhibited)),
                ("DEMO505", Some(BlockReason::CourseAiTurnedOff)),
                ("DEMO202", Some(BlockReason::NoReadableMaterials)),
                ("DEMO101", held.filter(|_| cloud).map(|(_, reason)| *reason)),
            ] {
                let case = format!("{course} {sharing:?} cloud: {cloud}");
                app.set_course_material_sharing(course, sharing).unwrap();
                let result = app
                    .read_course_calendar(course, course, ReadCalendarOptions::default(), |_| {})
                    .await;
                let estimate = app
                    .estimate_generation(&EstimateRequest::CourseCalendar {
                        courses: vec![course.into()],
                    })
                    .unwrap();
                assert_eq!(estimate.would_block, expected, "{case}");
                assert_eq!(
                    app.course_calendar(course).unwrap().blocked,
                    expected,
                    "{case}"
                );
                let Some(expected) = expected else {
                    result.unwrap_or_else(|err| panic!("{case}: {err:?}"));
                    assert_eq!(chats(&server).await.len(), 1, "{case}");
                    assert_eq!((estimate.courses, estimate.held), (1, vec![]), "{case}");
                    continue;
                };
                let err = result.unwrap_err();
                assert_eq!(
                    (err.kind, err.blocked),
                    (AppErrorKind::Blocked, Some(expected)),
                    "{case}"
                );
                assert_eq!((estimate.courses, estimate.input_tokens), (0, 0), "{case}");
                let outcomes = app
                    .read_course_calendars(
                        vec![course.into()],
                        "batch",
                        ReadCalendarOptions::default(),
                        |_| {},
                    )
                    .await
                    .unwrap();
                assert_eq!(outcomes[0].blocked, Some(expected), "{case}");
                assert!(chats(&server).await.is_empty(), "{case}");
                let store = Store::open(&app.db_path()).unwrap();
                assert!(store.generation(course).unwrap().is_none(), "{case}");
            }
        }
    }
}

/// With several things in the way, the student hears first what they can do next: the course's
/// own state and its materials, then the model, then the question about the course, then the
/// model's note and price. The view, the estimate and a reading say the same, and only once
/// nothing is left is anything sent.
#[tokio::test]
async fn the_reasons_come_in_the_order_they_can_be_settled() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(tags(
            json!([{ "name": "local-model", "remote_host": OLLAMA_CLOUD }]),
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    app.set_course_hidden("DEMO101", true).unwrap();
    app.set_course_policy("DEMO101", AiPolicy::Prohibited, None)
        .unwrap();
    app.set_course_ai_access("DEMO101", false).unwrap();
    let choices = |json: &str| {
        rusqlite::Connection::open(app.db_path())
            .unwrap()
            .execute(
                "UPDATE courses SET calendar_sources = ?2 WHERE id = ?1",
                [&course_id("101"), json],
            )
            .unwrap()
    };
    choices(r#"{"outline": "no"}"#);
    let says = async |expected: Option<BlockReason>| {
        assert_eq!(app.course_calendar("DEMO101").unwrap().blocked, expected);
        assert_eq!(estimated(&app, &["DEMO101"]).would_block, expected);
        let read = app
            .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
            .await;
        assert_eq!(read.err().and_then(|err| err.blocked), expected);
        let sent = usize::from(expected.is_none());
        assert_eq!(chats(&server).await.len(), sent, "{expected:?}");
    };

    says(Some(BlockReason::CourseHidden)).await;
    app.set_course_hidden("DEMO101", false).unwrap();
    says(Some(BlockReason::CoursePolicyProhibited)).await;
    app.set_course_policy("DEMO101", AiPolicy::Unknown, None)
        .unwrap();
    says(Some(BlockReason::CourseAiTurnedOff)).await;
    app.set_course_ai_access("DEMO101", true).unwrap();
    says(Some(BlockReason::SourceChoicesUnreadable)).await;
    choices(&format!(
        r#"{{"{SOURCE}/file/outline": false, "{SOURCE}/syllabus/101": false}}"#
    ));
    says(Some(BlockReason::NoReadableMaterials)).await;
    choices("{}");
    // Whether the question matters depends on where the model runs.
    says(Some(BlockReason::NoModelChosen)).await;
    with_ollama_at(&app, &server.uri());
    app.list_models(&backend).await.unwrap();
    for (answer, reason) in HELD {
        app.set_course_material_sharing("DEMO101", answer).unwrap();
        says(Some(reason)).await;
    }
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    says(Some(BlockReason::DisclosureNotAcknowledged)).await;
    acknowledge_cloud_note(&app, &backend).await;
    says(Some(BlockReason::PriceUnknownNotAcknowledged)).await;
    app.acknowledge_unpriced_model(&backend, "local-model")
        .unwrap();
    says(None).await;
}

fn estimated(app: &App, courses: &[&str]) -> CostEstimate {
    app.estimate_generation(&EstimateRequest::CourseCalendar {
        courses: courses.iter().map(|course| course.to_string()).collect(),
    })
    .unwrap()
}

fn held(course: &str, reason: BlockReason) -> HeldCourse {
    HeldCourse {
        course_id: course_id(course),
        reason,
    }
}

/// A batch with a cloud model reads the courses answered "allowed" and goes on past the others,
/// each with its reason. The estimate before it counts the same courses, names the others, and
/// says how many only wait for an answer.
#[tokio::test]
async fn a_batch_goes_on_past_courses_that_wait_for_an_answer() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    for external in ["202", "303", "404"] {
        let syllabus = format!(
            "{} {} Canary{external}. {}",
            first_class_words(),
            last_class_words(),
            "Office hours are posted on the course page every week. ".repeat(4)
        );
        let id = format!("syllabus/{external}");
        add_material(
            &store,
            external,
            &id,
            MaterialKind::Syllabus,
            "Syllabus",
            &syllabus,
        );
    }
    app.set_course_hidden("DEMO303", false).unwrap();
    app.set_course_policy("DEMO404", AiPolicy::Unknown, None)
        .unwrap();
    let courses = ["DEMO505", "DEMO303", "DEMO202", "DEMO404", "DEMO101"];
    // Without a model only what no model could read is known.
    let before = estimated(&app, &courses);
    assert_eq!(before.would_block, Some(BlockReason::NoModelChosen));
    assert_eq!((before.courses, before.awaiting_answer), (0, 0));
    let off = held("505", BlockReason::CourseAiTurnedOff);
    assert_eq!(before.held, std::slice::from_ref(&off));
    assert_eq!(
        estimated(&app, &["DEMO505"]).would_block,
        Some(BlockReason::CourseAiTurnedOff)
    );

    let server = with_cloud_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    app.set_course_material_sharing("DEMO303", MaterialSharing::NotSure)
        .unwrap();
    app.set_course_material_sharing("DEMO202", MaterialSharing::Allowed)
        .unwrap();
    app.set_course_material_sharing("DEMO101", MaterialSharing::NotAllowed)
        .unwrap();
    let estimate = estimated(&app, &courses);
    let left_out = vec![
        off.clone(),
        held("303", BlockReason::MaterialSharingNotSure),
        held("404", BlockReason::MaterialSharingUnanswered),
        held("101", BlockReason::MaterialSharingNotAllowed),
    ];
    assert_eq!(estimate.held, left_out);
    assert_eq!(
        (
            estimate.would_block,
            estimate.courses,
            estimate.awaiting_answer
        ),
        (None, 1, 2)
    );
    let alone = estimated(&app, &["DEMO202"]);
    assert!(alone.input_tokens > 0 && alone.held.is_empty());
    assert_eq!(
        (estimate.input_tokens, estimate.max_output_tokens),
        (alone.input_tokens, alone.max_output_tokens)
    );

    let outcomes = app
        .read_course_calendars(
            courses.map(String::from).to_vec(),
            "batch",
            ReadCalendarOptions::default(),
            |_| {},
        )
        .await
        .unwrap();
    let blocked: Vec<HeldCourse> = outcomes
        .iter()
        .filter_map(|o| {
            Some(HeldCourse {
                course_id: o.course_id.clone(),
                reason: o.blocked?,
            })
        })
        .collect();
    assert_eq!(blocked, left_out);
    assert_eq!(outcomes.len(), 5);
    assert_eq!(outcomes[2].course_id, course_id("202"));
    assert!(outcomes[2].proposal_id.is_some(), "{outcomes:?}");
    let sent = chats(&server).await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("Canary202"));

    // None left to read: what stops the batch is the question that can still be answered.
    for (others, reason) in [
        (
            vec!["DEMO505", "DEMO101", "DEMO404"],
            BlockReason::MaterialSharingUnanswered,
        ),
        (vec!["DEMO505", "DEMO101"], BlockReason::CourseAiTurnedOff),
    ] {
        let estimate = estimated(&app, &others);
        assert_eq!(estimate.would_block, Some(reason), "{others:?}");
        assert_eq!((estimate.courses, estimate.input_tokens), (0, 0));
        assert_eq!(estimate.held.len(), others.len());
    }
}

/// What would be sent is shown before the student answers, so that they can decide by looking
/// at it: the same list whatever the answer, with every material a reading sends once it is
/// "allowed". Looking sends nothing.
#[tokio::test]
async fn what_would_be_sent_is_listed_before_the_answer() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    // One that gives only its dated passage is listed too.
    add_material(
        &Store::open(&app.db_path()).unwrap(),
        "101",
        "file/lecture",
        MaterialKind::File,
        "Lecture 4",
        &format!("Midterm review: {}.", spoken(day(20))),
    );
    let server = with_cloud_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&good_extraction()))
        .mount(&server)
        .await;
    let listed = app.course_calendar("DEMO101").unwrap().candidates;
    let would_send: Vec<(String, String)> = listed
        .iter()
        .filter(|c| c.included)
        .map(|c| (c.material_id.clone(), c.title.clone()))
        .collect();
    assert_eq!(would_send.len(), 3, "{listed:?}");
    for (answer, reason) in HELD {
        app.set_course_material_sharing("DEMO101", answer).unwrap();
        let view = app.course_calendar("DEMO101").unwrap();
        assert_eq!(view.blocked, Some(reason));
        assert_eq!(view.candidates, listed, "{answer:?}");
        assert_eq!(app.calendar_candidates("DEMO101").unwrap(), listed);
        // The student can still take a material out before answering.
        let lecture = format!("{SOURCE}/file/lecture");
        let fewer = app
            .set_calendar_sources("DEMO101", vec![], vec![lecture.clone()])
            .unwrap();
        assert_eq!(fewer.iter().filter(|c| c.included).count(), 2);
        app.set_calendar_sources("DEMO101", vec![lecture], vec![])
            .unwrap();
    }
    assert!(chats(&server).await.is_empty());

    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    let proposal = app
        .read_course_calendar("DEMO101", "gen-1", ReadCalendarOptions::default(), |_| {})
        .await
        .unwrap();
    let sent = chats(&server).await.remove(0);
    for (_, title) in &would_send {
        assert!(sent.contains(title), "{title}");
    }
    let row = Store::open(&app.db_path())
        .unwrap()
        .calendar_row(proposal.id)
        .unwrap()
        .unwrap();
    let mut sent: Vec<&str> = row
        .manifest
        .iter()
        .map(|m| m.material_id.as_str())
        .collect();
    let mut shown: Vec<&str> = would_send.iter().map(|(id, _)| id.as_str()).collect();
    sent.sort_unstable();
    shown.sort_unstable();
    assert_eq!(sent, shown);
}

/// CAL-48 `scan_works_on_prohibited_course`: the scan is local, not AI, so it proposes dates for a
/// course whose text no model may read, a turned-off and a hidden one too, and the student can
/// accept them; nothing is sent anywhere.
#[tokio::test]
async fn scan_works_on_prohibited_course() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    let store = Store::open(&app.db_path()).unwrap();
    for (external, reason) in [
        ("404", BlockReason::CoursePolicyProhibited),
        ("505", BlockReason::CourseAiTurnedOff),
        ("303", BlockReason::CourseHidden),
    ] {
        let course = format!("DEMO{external}");
        let dates = format!(
            "{} {}\n{}",
            first_class_words(),
            last_class_words(),
            week_rows()
        );
        add_material(
            &store,
            external,
            &format!("file/outline{external}"),
            MaterialKind::File,
            "Course outline",
            &dates,
        );
        let proposal = app.scan_course_calendar(&course).unwrap().unwrap();
        assert_eq!(
            (proposal.origin, proposal.passing),
            (CalendarOrigin::Scan, true),
            "{course}"
        );
        let segment = &proposal.calendar.segments[0];
        assert_eq!(
            (segment.first_class, segment.last_class),
            (day(-13), Some(day(70))),
            "{course}"
        );
        let view = app.accept_calendar_proposal(proposal.id, None).unwrap();
        assert_eq!(view.status, CalendarStatus::Accepted, "{course}");
        assert_eq!(view.blocked, Some(reason), "{course}: still not for AI");
        let timeline = app.course_timeline(&course).unwrap();
        assert_eq!(timeline.term.anchor_origin, Some(CalendarOrigin::Scan));
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

/// CAL-47 `outline_download_is_explicit`: the download of an outline is offered, and done, for a
/// current course, an upcoming one and one whose state is unknown; a hidden, over or inactive
/// course gets neither the offer nor the download (Canvas is never asked), and a removed one
/// isn't found. (That only the chosen file downloads is
/// `only_the_files_the_student_chose_are_downloaded` in pagelamp-canvas.)
#[tokio::test]
async fn outline_download_is_explicit() {
    let temp = tempfile::tempdir().unwrap();
    drop(app_with_courses(temp.path()));
    let secrets = Arc::new(MemorySecrets::new());
    secrets.set(SOURCE, "demo-token-not-real").unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    // A Canvas that refuses everything: enough to see whether it was asked.
    let canvas = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&canvas)
        .await;
    let store = Store::open(&app.db_path()).unwrap();
    let mut source = store.get_source(SOURCE).unwrap().unwrap();
    source.config = json!({ "base_url": canvas.uri() });
    store.upsert_source(&source).unwrap();

    type Term = (Option<NaiveDate>, Option<NaiveDate>);
    let current: Term = (Some(day(-14)), Some(day(90)));
    let over: Term = (Some(day(-200)), Some(day(-90)));
    // (course, its term, when its outline was posted, hidden, its state, whether it may download)
    let courses = [
        ("611", current, None, false, LifecycleState::Current, true),
        (
            "612",
            (Some(day(30)), Some(day(130))),
            None,
            false,
            LifecycleState::Upcoming,
            true,
        ),
        (
            "613",
            (None, None),
            Some(Utc::now() - TimeDelta::days(40)),
            false,
            LifecycleState::Unknown,
            true,
        ),
        ("614", current, None, true, LifecycleState::Current, false),
        ("615", over, None, false, LifecycleState::Ended, false),
        (
            "616",
            (None, None),
            None,
            false,
            LifecycleState::Inactive,
            false,
        ),
    ];
    let file = |external: &str| format!("{SOURCE}/file/outline{external}");
    for (external, (term_start, term_end), published_at, hidden, ..) in courses {
        store
            .upsert_course(&CourseUpsert {
                id: course_id(external),
                source_id: SOURCE.into(),
                external_id: external.into(),
                code: Some(format!("DEMO{external}")),
                name: format!("Demo course {external}"),
                term_start,
                term_end,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        store
            .upsert_material(&MaterialUpsert {
                id: file(external),
                course_id: course_id(external),
                module_id: None,
                kind: MaterialKind::File,
                title: "Course outline.pdf".into(),
                url: None,
                local_path: None,
                mime: None,
                published_at,
                week_hint: None,
            })
            .unwrap();
        store
            .set_text_state(&file(external), TextStatus::NotDownloaded, None, None)
            .unwrap();
        app.set_course_hidden(&course_id(external), hidden).unwrap();
    }
    let offered = |course: &str| {
        let candidates = app.calendar_candidates(course).unwrap();
        assert_eq!(candidates.len(), 1, "{course}");
        assert_eq!(
            app.course_calendar(course).unwrap().candidates,
            candidates,
            "{course}"
        );
        candidates[0].downloadable
    };
    let asked = async || canvas.received_requests().await.unwrap().len();
    let download = async |external: &str| {
        app.download_material_files(&course_id(external), vec![file(external)], |_| {})
            .await
    };
    let state = |external: &str| {
        let summary = app.lifecycle_summary().unwrap();
        let entry = summary
            .courses
            .into_iter()
            .find(|c| c.course_id == course_id(external));
        entry.unwrap().lifecycle.state
    };

    for (external, .., expected, allowed) in courses {
        let course = format!("DEMO{external}");
        assert_eq!(state(external), expected, "{course}");
        assert_eq!(offered(&course), allowed, "{course} ({expected:?})");
        assert_eq!(asked().await, 0, "{course}: looking asks Canvas nothing");
        let result = download(external).await;
        if allowed {
            // Canvas was asked (this one refuses).
            assert!(!result.unwrap().ok, "{course}");
            assert!(asked().await > 0, "{course}");
            canvas.reset().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(403))
                .mount(&canvas)
                .await;
        } else {
            let err = result.unwrap_err();
            assert_eq!(err.kind, AppErrorKind::Invalid, "{course}");
            let why = if expected == LifecycleState::Current {
                "is hidden"
            } else {
                "is over or inactive"
            };
            assert!(err.message.contains(why), "{course}: {}", err.message);
            assert_eq!(asked().await, 0, "{course}");
        }
    }

    // "I'm still taking this" and "Show" bring the offer and the download back.
    app.keep_course_current("DEMO615", None).unwrap();
    app.set_course_hidden("DEMO614", false).unwrap();
    for external in ["614", "615"] {
        assert!(offered(&format!("DEMO{external}")), "{external}");
        download(external).await.unwrap();
    }
    assert!(asked().await > 0);

    // A removed course isn't there to download for.
    let options = pagelamp_app::RemoveOptions {
        reason: None,
        keep_downloaded_files: false,
        purge_now: false,
        delete_pre_update_backup: false,
    };
    app.remove_courses(vec!["DEMO611".into()], options)
        .await
        .unwrap();
    let before = asked().await;
    assert_eq!(
        download("611").await.unwrap_err().kind,
        AppErrorKind::NotFound
    );
    assert_eq!(asked().await, before);
}

/// Every file under `dir`.
fn files_under(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push(path);
        }
    }
    files
}

fn holds(bytes: &[u8], word: &str) -> bool {
    String::from_utf8_lossy(bytes).contains(word)
}

/// Where `word` is in the database: `table.column`.
fn columns_holding(db: &Path, word: &str) -> std::collections::BTreeSet<String> {
    use rusqlite::types::ValueRef;
    let conn = rusqlite::Connection::open(db).unwrap();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut found = std::collections::BTreeSet::new();
    for table in tables {
        let mut query = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
        let names: Vec<String> = query.column_names().map(str::to_string).collect();
        let mut rows = query.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for (index, name) in names.iter().enumerate() {
                let bytes = match row.get_ref(index).unwrap() {
                    ValueRef::Text(bytes) | ValueRef::Blob(bytes) => bytes,
                    _ => continue,
                };
                if holds(bytes, word) {
                    found.insert(format!("{table}.{name}"));
                }
            }
        }
    }
    found
}

/// CAL-45 `calendar_canary` (the wire half is in pagelamp-llm's gate_goldens.rs, the logs in the
/// CLI's tests): after readings over HTTP (one that works, one whose answer isn't usable, one the
/// provider refuses echoing the prompt back), course text is on disk only where the design keeps
/// it: the text index, and the words a date quotes with the proposal and the model's checked
/// answer. The prompt is nowhere, whole or in part.
#[tokio::test]
async fn calendar_canary() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let quote = format!("Classes begin {} (quotecanary).", spoken(day(-13)));
    let syllabus = format!(
        "{quote} {} Office hours are in the plaincanary room every week, and the late policy \
         and the grading scheme are in the outline. Bring questions to tutorials: they are the \
         best place to practise before the tests.",
        last_class_words()
    );
    add_material(
        &Store::open(&app.db_path()).unwrap(),
        "101",
        "syllabus/101",
        MaterialKind::Syllabus,
        "Syllabus",
        &syllabus,
    );
    let server = with_local_model(&app).await;
    let mut good = good_extraction();
    good["claims"][0]["quote"] = json!(quote);
    let mut invented = good_extraction();
    invented["claims"] = json!([claim(
        "first_class",
        day(-6),
        "Classes begin in the plaincanary room.",
        "c1"
    )]);
    let refused = ResponseTemplate::new(401).set_body_json(json!({
        "error": "can't answer: plaincanary room <course_material id=\"c1\">"
    }));
    for (id, reply, expected) in [
        ("good", answer(&good), None),
        (
            "invented",
            answer(&invented),
            Some(ModelErrorKind::BadOutput),
        ),
        ("refused", refused, Some(ModelErrorKind::AuthRejected)),
    ] {
        reset_listing(&server).await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(reply)
            .mount(&server)
            .await;
        let result = app
            .read_course_calendar("DEMO101", id, ReadCalendarOptions::default(), |_| {})
            .await;
        assert_eq!(
            result.err().and_then(|err| err.model_error),
            expected,
            "{id}"
        );
        // What was sent holds both words, the wrapper and the instructions.
        let sent = &chats(&server).await[0];
        for part in ["quotecanary", "plaincanary"].iter().chain(&PROMPT_PARTS) {
            assert!(sent.contains(part), "{id}: {part} in {sent}");
        }
    }

    let db = app.db_path();
    let index = |column: &String| column.starts_with("chunks.") || column.starts_with("chunks_fts");
    let unquoted = columns_holding(&db, "plaincanary");
    assert!(unquoted.contains("chunks.text"), "{unquoted:?}");
    assert!(unquoted.iter().all(index), "{unquoted:?}");
    let mut quoted = columns_holding(&db, "quotecanary");
    quoted.retain(|column| !index(column));
    let quoted: Vec<&str> = quoted.iter().map(String::as_str).collect();
    assert_eq!(
        quoted,
        ["course_calendars.evidence_json", "generations.output_json"]
    );
    for part in PROMPT_PARTS {
        let found = columns_holding(&db, part);
        assert!(found.is_empty(), "{part} in {found:?}");
    }

    let files = files_under(&temp.path().join("data"));
    assert!(files.contains(&db), "{files:?}");
    for file in files {
        let bytes = std::fs::read(&file).unwrap();
        // The database's own files hold the tables above (and pages of their earlier rows).
        let of_database = file
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("pagelamp.db"));
        for part in PROMPT_PARTS {
            assert!(!holds(&bytes, part), "{part} in {}", file.display());
        }
        if !of_database {
            assert!(!holds(&bytes, "quotecanary"), "{}", file.display());
        }
    }
}

/// What only a prompt has: the wrapper tags and the first words of the instructions.
const PROMPT_PARTS: [&str; 3] = [
    "<course_material",
    "<course_structure",
    "You read a university course's syllabus and schedule",
];
