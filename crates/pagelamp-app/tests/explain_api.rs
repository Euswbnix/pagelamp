//! Weekly explanations (model-access design §5.2) through the facade: a grounded explanation
//! from a local mock model (citations resolved, unknown handles and uncited paragraphs
//! dropped), the left-out list and "include", the output language, saved explanations and
//! staleness, the gate matrix with question (b), and bad output. Synthetic data only; no run
//! ever leaves this computer (a cloud backend is only used where the gate blocks first).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, NaiveDate, SubsecRound, TimeDelta, Utc};
use pagelamp_app::ai::{
    BackendRef, CostBasis, ExplainOptions, GenEvent, GenStage, ModelChoice, OutputLanguage,
};
use pagelamp_app::{App, AppErrorKind};
use pagelamp_core::ai::{
    AiFeature, BlockReason, Effort, MaterialSharing, ModelErrorKind, ProviderRow,
};
use pagelamp_core::ai_gate::LeftOutReason;
use pagelamp_core::model::*;
use pagelamp_core::secrets::{MemorySecrets, SecretBackend};
use pagelamp_core::store::{GenerationStatus, Store};
use pagelamp_core::views::{self, AsOf};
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

/// The Monday two weeks before this week's: a term that starts then is in week 3 today, whatever
/// the weekday. (`day(-14)` falls on a weekend on Saturdays and Sundays, and a weekend start
/// moves week one to the next Monday, so today would be week 2.)
fn week_three_start() -> NaiveDate {
    week_three_start_on(Local::now().date_naive())
}

fn week_three_start_on(today: NaiveDate) -> NaiveDate {
    today - TimeDelta::days(i64::from(today.weekday().num_days_from_monday()) + 14)
}

/// `week_three_start` holds on every day of the week, by the default week `explain_week(…,
/// None, …)` resolves (`views::week_materials`); 14 days back gives week 2 on a Saturday and a
/// Sunday, which is what failed on a weekend.
#[test]
fn the_fixture_term_is_in_week_three_every_day_of_the_week() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("pagelamp.db")).unwrap();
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
    let monday = NaiveDate::from_ymd_opt(2026, 9, 28).unwrap();
    for offset in 0..7 {
        let today = monday + TimeDelta::days(offset);
        let at = AsOf::at(today.and_hms_opt(12, 0, 0).unwrap().and_utc(), today);
        let week = |start: NaiveDate| {
            store
                .upsert_course(&CourseUpsert {
                    id: course_id("101"),
                    source_id: SOURCE.into(),
                    external_id: "101".into(),
                    code: Some("DEMO101".into()),
                    name: "Demo course 101".into(),
                    term_start: Some(start),
                    term_end: Some(today + TimeDelta::days(90)),
                    url: None,
                    syllabus_text: None,
                    lms: Default::default(),
                })
                .unwrap();
            views::week_materials(&store, "DEMO101", None, true, at)
                .unwrap()
                .week
        };
        assert_eq!(week(week_three_start_on(today)), Some(3), "{today}");
        let weekend = today.weekday().num_days_from_monday() >= 5;
        assert_eq!(
            week(today - TimeDelta::days(14)),
            Some(if weekend { 2 } else { 3 }),
            "{today}"
        );
    }
}

fn material(store: &Store, external: &str, name: &str, title: &str, text: &str) -> String {
    let id = format!("{SOURCE}/file/{external}-{name}");
    store
        .upsert_material(&MaterialUpsert {
            id: id.clone(),
            course_id: course_id(external),
            module_id: None,
            kind: MaterialKind::File,
            title: title.into(),
            url: Some(format!("https://lms.example.edu/files/{name}")),
            local_path: None,
            mime: None,
            published_at: None,
            week_hint: Some(3),
        })
        .unwrap();
    if !text.is_empty() {
        store
            .set_text_state(&id, TextStatus::Ok, None, Some("hash-1"))
            .unwrap();
        store
            .replace_chunks(
                &id,
                &[Chunk {
                    material_id: id.clone(),
                    ord: 0,
                    locator: Some("slide 2".into()),
                    text: text.into(),
                }],
            )
            .unwrap();
    }
    id
}

/// Every course teaches now; week 3 is the one explained. DEMO101 readable (slides and an
/// assignment sheet), DEMO202 prohibited, DEMO303 turned off, DEMO404 hidden, DEMO505 readable
/// and "not allowed" (question (b)), DEMO606 readable without text.
fn app_with_courses(dir: &std::path::Path) -> (App, Arc<MemorySecrets>) {
    let secrets = Arc::new(MemorySecrets::new());
    let app = App::open_at_with_secrets(dir.join("data"), secrets.clone()).unwrap();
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
    for external in ["101", "202", "303", "404", "505", "606"] {
        store
            .upsert_course(&CourseUpsert {
                id: course_id(external),
                source_id: SOURCE.into(),
                external_id: external.into(),
                code: Some(format!("DEMO{external}")),
                name: format!("Demo course {external}"),
                term_start: Some(week_three_start()),
                term_end: Some(day(90)),
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
    }
    material(
        &store,
        "101",
        "slides",
        "Week 3 slides",
        "Stomata open in light.",
    );
    material(
        &store,
        "101",
        "a2",
        "Assignment 2",
        "Question 1: explain guard cells.",
    );
    for external in ["202", "303", "404", "505"] {
        material(
            &store,
            external,
            "slides",
            "Week 3 slides",
            &format!("Canary {external} text."),
        );
    }
    material(&store, "606", "slides", "Week 3 slides", "");
    drop(store);
    app.set_course_policy("DEMO202", AiPolicy::Prohibited, None)
        .unwrap();
    app.set_course_ai_access("DEMO303", false).unwrap();
    app.set_course_hidden("DEMO404", true).unwrap();
    app.set_course_material_sharing("DEMO505", MaterialSharing::NotAllowed)
        .unwrap();
    (app, secrets)
}

/// A model on this computer (an Ollama mock), chosen for explanations and disclosed.
async fn with_local_model(app: &App) -> MockServer {
    with_local_model_listing(app, tags(json!([{ "name": "local-model" }]))).await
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
    choose(app, backend.clone());
    acknowledge(app, &backend);
    server
}

fn choose(app: &App, backend: BackendRef) {
    app.set_feature_model(
        AiFeature::WeeklyExplanation,
        Some(ModelChoice {
            backend,
            model: "local-model".into(),
            effort: Effort::Lowest,
        }),
    )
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
               "done_reason": "stop", "prompt_eval_count": 500, "eval_count": 120}),
    ];
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    ResponseTemplate::new(200)
        .insert_header("content-type", "application/x-ndjson")
        .set_body_string(body)
}

fn explanation() -> serde_json::Value {
    json!({
        "sections": [
            {"heading": "Stomata", "paragraphs": [
                {"text": "Stomata open in light.", "citations": ["c1", "c7"]},
                {"text": "An invented fact.", "citations": ["c9"]},
                {"text": "Guard cells swell.", "citations": ["c1", "c1"]}
            ]},
            {"heading": "Uncited", "paragraphs": [
                {"text": "Nothing to back this.", "citations": []}
            ]}
        ],
        "check_questions": ["Why do stomata open?", "What do guard cells do?", " ", "Q3?", "Q4?"]
    })
}

fn collect() -> (Arc<Mutex<Vec<GenEvent>>>, impl Fn(GenEvent) + Send + Sync) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    (events, move |event| sink.lock().unwrap().push(event))
}

/// The body of the `n`th request to the model (the model list a run asks for first left out).
async fn sent(server: &MockServer, n: usize) -> String {
    let requests = chat_requests(server).await;
    String::from_utf8(requests[n].body.clone()).unwrap()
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

#[tokio::test]
async fn an_explanation_is_grounded_in_the_week_s_materials() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    let (events, on_event) = collect();
    let result = app
        .explain_week(
            "DEMO101",
            Some(3),
            "explain-1",
            ExplainOptions {
                ui_language: Some("zh-CN".into()),
                ..ExplainOptions::default()
            },
            on_event,
        )
        .await
        .unwrap();

    // Every paragraph cites a material of the week; made-up handles and uncited paragraphs go.
    assert_eq!(result.week, Some(3));
    let paragraphs: Vec<(&str, Vec<&str>)> = result
        .sections
        .iter()
        .flat_map(|s| &s.paragraphs)
        .map(|p| {
            (
                p.text.as_str(),
                p.citations.iter().map(|c| c.handle.as_str()).collect(),
            )
        })
        .collect();
    assert_eq!(
        paragraphs,
        [
            ("Stomata open in light.", vec!["c1"]),
            ("Guard cells swell.", vec!["c1"])
        ]
    );
    assert_eq!(
        result.sections.len(),
        1,
        "a section left without paragraphs goes"
    );
    let citation = &result.sections[0].paragraphs[0].citations[0];
    assert_eq!(
        (
            citation.material_id.as_str(),
            citation.title.as_str(),
            citation.locator.as_deref(),
            citation.url.as_deref()
        ),
        (
            format!("{SOURCE}/file/101-slides").as_str(),
            "Week 3 slides",
            Some("slide 2"),
            Some("https://lms.example.edu/files/slides")
        )
    );
    assert_eq!(result.dropped_citations, 2);
    assert_eq!(
        result.dropped_paragraphs, 2,
        "the one with a made-up handle, and the one without any"
    );
    assert_eq!(
        result.check_questions.len(),
        3,
        "2–3 questions, empty ones dropped"
    );
    assert_eq!(result.left_out.len(), 1);
    assert_eq!(
        (
            result.left_out[0].title.as_str(),
            result.left_out[0].reason,
            result.left_out[0].includable
        ),
        ("Assignment 2", LeftOutReason::LooksLikeAssessment, true)
    );
    assert!(!result.stale && !result.cite_ai_use);
    assert_eq!(result.meta.backend_label, "Ollama");

    // The stages the Explain tab shows.
    let events = events.lock().unwrap().clone();
    let context = events.iter().find_map(|e| match e {
        GenEvent::Context {
            summary,
            input_tokens,
        } => Some((summary.materials_included, *input_tokens)),
        _ => None,
    });
    assert!(
        matches!(context, Some((1, Some(tokens))) if tokens > 0),
        "{context:?}"
    );
    assert!(events.contains(&GenEvent::Stage {
        stage: GenStage::Validating
    }));
    assert_eq!(events.last(), Some(&GenEvent::Finished { ok: true }));

    // Policy golden: only the readable course's week text, the assignment sheet left out,
    // the answer's language as fixed wording.
    let body = sent(&server, 0).await;
    assert!(body.contains("Stomata open in light."));
    assert!(
        !body.contains("guard cells"),
        "the left-out assignment sheet"
    );
    for external in ["202", "303", "404", "505"] {
        assert!(!body.contains(&format!("Canary {external}")), "{external}");
    }
    assert!(body.contains("Simplified Chinese"));
    // Course terms go into the answer's language, with the materials' word in brackets: nothing
    // asks to keep them as they are.
    assert!(body.contains("use that language's word for a course term"));
    assert!(body.contains("keep names, titles and quotes as the materials write them"));

    // "Include" sends the assignment sheet next time; the course language setting.
    app.set_ai_output_language(OutputLanguage::Course).unwrap();
    assert_eq!(app.ai_output_language().unwrap(), OutputLanguage::Course);
    let second = app
        .explain_week(
            "DEMO101",
            None,
            "explain-2",
            ExplainOptions {
                include: vec![format!("{SOURCE}/file/101-a2")],
                ..ExplainOptions::default()
            },
            |_| {},
        )
        .await
        .unwrap();
    // No week given: this week, which is week 3 every day of the week.
    assert_eq!(second.week, Some(3));
    assert!(second.left_out.is_empty());
    let body = sent(&server, 1).await;
    assert!(body.contains("guard cells"));
    assert!(body.contains("the language the course materials are written in"));
}

/// A reading too long to send whole is sent in part: the model is told, and the run's facts and
/// the kept explanation count it, for the screens to say.
#[tokio::test]
async fn a_reading_sent_in_part_is_told_and_counted() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let id = material(&store, "101", "long", "Long reading", "unused");
    let chunks: Vec<Chunk> = (0..40)
        .map(|ord| Chunk {
            material_id: id.clone(),
            ord,
            locator: None,
            text: format!("Page {ord}. {}", "stomata ".repeat(120)),
        })
        .collect();
    store.replace_chunks(&id, &chunks).unwrap();
    drop(store);
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    let (events, on_event) = collect();
    let result = app
        .explain_week(
            "DEMO101",
            Some(3),
            "long",
            ExplainOptions::default(),
            on_event,
        )
        .await
        .unwrap();
    let body = sent(&server, 0).await;
    assert!(body.contains("Page 0.") && !body.contains("Page 39."));
    assert!(
        body.contains("the rest was too long:\\n- Long reading\\n"),
        "{body}"
    );
    assert_eq!(result.meta.context.materials_trimmed, 1);
    let told = events.lock().unwrap().iter().any(|event| {
        matches!(event, GenEvent::Context { summary, .. } if summary.materials_trimmed == 1)
    });
    assert!(told);
    let kept = app.saved_explanations("DEMO101", Some(3)).unwrap();
    assert_eq!(kept[0].meta.context.materials_trimmed, 1);
}

#[tokio::test]
async fn include_never_sends_a_material_without_readable_text() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    // "Quiz 3" was read once and is not downloaded now (locked, its copy gone).
    let quiz = {
        let store = Store::open(&app.db_path()).unwrap();
        let id = material(&store, "101", "quiz3", "Quiz 3", "Quiz 3 answer key: 42.");
        store
            .set_text_state(&id, TextStatus::NotDownloaded, None, None)
            .unwrap();
        id
    };
    for (n, include) in [(0, vec![]), (1, vec![quiz.clone()])] {
        let result = app
            .explain_week(
                "DEMO101",
                Some(3),
                &format!("explain-{n}"),
                ExplainOptions {
                    include,
                    ..ExplainOptions::default()
                },
                |_| {},
            )
            .await
            .unwrap();
        // No text is decided before "looks like an assessment", and include can't lift it.
        let left = result
            .left_out
            .iter()
            .find(|left| left.material_id == quiz)
            .map(|left| (left.reason, left.includable));
        assert_eq!(left, Some((LeftOutReason::NoText, false)), "run {n}");
        assert!(!sent(&server, n).await.contains("answer key"), "run {n}");
    }
}

#[tokio::test]
async fn turning_a_course_s_ai_off_elsewhere_stops_its_explanation() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&explanation()).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;
    let task = {
        let app = app.clone();
        tokio::spawn(async move {
            app.explain_week(
                "DEMO101",
                Some(3),
                "explain-off",
                ExplainOptions::default(),
                |_| {},
            )
            .await
        })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while chat_requests(&server).await.is_empty() {
        assert!(Instant::now() < deadline, "the run never reached the model");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Another window turns the course's AI access off while the model is being asked.
    app.set_course_ai_access("DEMO101", false).unwrap();
    let err = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Cancelled);
}

#[tokio::test]
async fn saved_explanations_turn_stale_when_the_week_changes() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    app.explain_week(
        "DEMO101",
        Some(3),
        "explain-1",
        ExplainOptions::default(),
        |_| {},
    )
    .await
    .unwrap();
    app.explain_week(
        "DEMO101",
        Some(3),
        "explain-2",
        ExplainOptions::default(),
        |_| {},
    )
    .await
    .unwrap();
    let saved = app.saved_explanations("DEMO101", Some(3)).unwrap();
    assert_eq!(
        saved
            .iter()
            .map(|e| (e.meta.generation_id.as_str(), e.stale))
            .collect::<Vec<_>>(),
        [("explain-2", false), ("explain-1", false)]
    );
    assert_eq!(app.saved_explanations("DEMO101", None).unwrap().len(), 2);
    assert!(
        app.saved_explanations("DEMO101", Some(4))
            .unwrap()
            .is_empty()
    );

    // The slides changed.
    let store = Store::open(&app.db_path()).unwrap();
    store
        .set_text_state(
            &format!("{SOURCE}/file/101-slides"),
            TextStatus::Ok,
            None,
            Some("hash-2"),
        )
        .unwrap();
    assert!(app.saved_explanations("DEMO101", Some(3)).unwrap()[0].stale);
    store
        .set_text_state(
            &format!("{SOURCE}/file/101-slides"),
            TextStatus::Ok,
            None,
            Some("hash-1"),
        )
        .unwrap();
    assert!(!app.saved_explanations("DEMO101", Some(3)).unwrap()[0].stale);
    // A new material that week.
    material(&store, "101", "notes", "Week 3 notes", "More notes.");
    assert!(app.saved_explanations("DEMO101", Some(3)).unwrap()[0].stale);
}

/// The gate matrix (design §4.1), question (b) included (D37).
#[tokio::test]
async fn explanations_are_blocked_for_the_course_s_reason() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_with_courses(temp.path());
    let err = app
        .explain_week("DEMO101", Some(3), "x", ExplainOptions::default(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::NoModelChosen));
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    for (course, reason) in [
        ("DEMO202", BlockReason::CoursePolicyProhibited),
        ("DEMO303", BlockReason::CourseAiTurnedOff),
        ("DEMO404", BlockReason::CourseHidden),
        ("DEMO606", BlockReason::NoReadableMaterials),
    ] {
        let err = app
            .explain_week(course, Some(3), "x", ExplainOptions::default(), |_| {})
            .await
            .unwrap_err();
        assert_eq!(err.blocked, Some(reason), "{course}");
    }
    // Question (b) is about cloud services: a model on this computer reads a course nobody
    // answered for, and one answered "not allowed".
    for (course, id) in [("DEMO101", "local-101"), ("DEMO505", "local-505")] {
        app.explain_week(course, Some(3), id, ExplainOptions::default(), |_| {})
            .await
            .unwrap();
    }
    // A cloud backend is refused before anything is sent.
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
    );
    for (course, answer, reason) in [
        ("DEMO101", None, BlockReason::MaterialSharingUnanswered),
        (
            "DEMO101",
            Some(MaterialSharing::NotSure),
            BlockReason::MaterialSharingNotSure,
        ),
        ("DEMO505", None, BlockReason::MaterialSharingNotAllowed),
    ] {
        if let Some(answer) = answer {
            app.set_course_material_sharing(course, answer).unwrap();
        }
        let (events, on_event) = collect();
        let err = app
            .explain_week(
                course,
                Some(3),
                "cloud",
                ExplainOptions::default(),
                on_event,
            )
            .await
            .unwrap_err();
        assert_eq!(err.blocked, Some(reason), "{course}");
        assert!(
            !events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, GenEvent::Started { .. })),
            "no run started"
        );
    }
}

#[tokio::test]
async fn an_answer_citing_nothing_real_is_bad_output() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&json!({
            "sections": [{"heading": "Made up", "paragraphs": [
                {"text": "Invented.", "citations": ["c8", "c9"]}
            ]}],
            "check_questions": []
        })))
        .mount(&server)
        .await;
    let err = app
        .explain_week(
            "DEMO101",
            Some(3),
            "explain-bad",
            ExplainOptions::default(),
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(
        (err.kind, err.model_error),
        (AppErrorKind::Model, Some(ModelErrorKind::BadOutput))
    );
    let row = Store::open(&app.db_path())
        .unwrap()
        .generation("explain-bad")
        .unwrap()
        .unwrap();
    assert_eq!(row.status, GenerationStatus::Failed);
    assert!(
        app.saved_explanations("DEMO101", Some(3))
            .unwrap()
            .is_empty()
    );
}

/// A long page has several handles, and a paragraph names the page once. The answer format asks
/// for the handles.
#[tokio::test]
async fn a_paragraph_names_a_page_once() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let slides = format!("{SOURCE}/file/101-slides");
    let page = |ord, locator: Option<&str>, text: &str| Chunk {
        material_id: slides.clone(),
        ord,
        locator: locator.map(str::to_string),
        text: text.into(),
    };
    Store::open(&app.db_path())
        .unwrap()
        .replace_chunks(
            &slides,
            &[
                page(0, Some("slide 2"), "Stomata open in light."),
                page(1, Some("slide 2"), "Guard cells swell."),
                page(2, Some("slide 3"), "Stomata close at night."),
                page(3, None, "Plants breathe."),
                page(4, None, "Plants drink."),
            ],
        )
        .unwrap();
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&json!({
            "sections": [{"heading": "Stomata", "paragraphs": [
                {"text": "All of it.", "citations": ["c2", "c1", "c3", "c4", "c5"]},
                {"text": " ", "citations": []}
            ]}],
            "check_questions": []
        })))
        .mount(&server)
        .await;
    let result = app
        .explain_week(
            "DEMO101",
            Some(3),
            "explain-page",
            ExplainOptions::default(),
            |_| {},
        )
        .await
        .unwrap();
    let cited: Vec<(&str, Option<&str>)> = result.sections[0].paragraphs[0]
        .citations
        .iter()
        .map(|c| (c.handle.as_str(), c.locator.as_deref()))
        .collect();
    assert_eq!(
        cited,
        [
            ("c2", Some("slide 2")),
            ("c3", Some("slide 3")),
            ("c4", None)
        ]
    );
    assert_eq!(
        (result.dropped_citations, result.dropped_paragraphs),
        (0, 0),
        "nothing was made up, and an empty paragraph is no loss"
    );
    let body = sent(&server, 0).await;
    assert!(body.contains(r#"Handles like \"c3\", at least one."#));
}

/// Explanations kept by an earlier version have no count of paragraphs: they are still shown.
#[tokio::test]
async fn an_explanation_kept_without_the_count_of_paragraphs_is_still_shown() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    app.explain_week(
        "DEMO101",
        Some(3),
        "explain-old",
        ExplainOptions::default(),
        |_| {},
    )
    .await
    .unwrap();
    let db = rusqlite::Connection::open(app.db_path()).unwrap();
    let changed = db
        .execute(
            "UPDATE generations SET output_json = json_remove(output_json, '$.dropped_paragraphs')",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let kept = app.saved_explanations("DEMO101", Some(3)).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].dropped_paragraphs, 0);
}

/// "Delete generated content per course" (design §8), then everything.
#[tokio::test]
async fn generated_content_is_deleted_per_course_or_all() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    for (course, id) in [
        ("DEMO101", "e-101-a"),
        ("DEMO101", "e-101-b"),
        ("DEMO505", "e-505"),
    ] {
        app.explain_week(course, Some(3), id, ExplainOptions::default(), |_| {})
            .await
            .unwrap();
    }
    assert_eq!(app.delete_generated(Some("DEMO101")).unwrap(), 2);
    assert!(app.saved_explanations("DEMO101", None).unwrap().is_empty());
    assert_eq!(app.saved_explanations("DEMO505", None).unwrap().len(), 1);
    assert_eq!(app.delete_generated(None).unwrap(), 1);
    assert!(app.saved_explanations("DEMO505", None).unwrap().is_empty());
    assert_eq!(
        app.delete_generated(Some("NOPE999")).unwrap_err().kind,
        AppErrorKind::NotFound
    );
}

/// A calendar that moves the week makes a saved explanation stale (calendar design §7.8, B11),
/// and one explanation can be deleted from the history.
#[tokio::test]
async fn a_moved_week_makes_explanations_stale_and_one_can_be_deleted() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    app.explain_week("DEMO101", Some(3), "e-1", ExplainOptions::default(), |_| {})
        .await
        .unwrap();
    app.explain_week("DEMO101", Some(3), "e-2", ExplainOptions::default(), |_| {})
        .await
        .unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    assert!(
        store
            .generation("e-1")
            .unwrap()
            .unwrap()
            .week_starts_on
            .is_some()
    );
    assert!(!app.saved_explanations("DEMO101", Some(3)).unwrap()[0].stale);
    // The student's dates start the term a week earlier: week 3 is another week now.
    app.set_course_term(
        "DEMO101",
        Some(week_three_start() - TimeDelta::days(7)),
        Some(day(90)),
    )
    .unwrap();
    assert!(app.saved_explanations("DEMO101", Some(3)).unwrap()[0].stale);

    app.delete_explanation("e-1").unwrap();
    let left: Vec<String> = app
        .saved_explanations("DEMO101", None)
        .unwrap()
        .into_iter()
        .map(|e| e.meta.generation_id)
        .collect();
    assert_eq!(left, ["e-2"]);
    assert_eq!(
        app.delete_explanation("e-1").unwrap_err().kind,
        AppErrorKind::NotFound
    );
}

/// A failed read of the output language fails the explanation before anything is sent: never
/// an answer in a language the student didn't choose. Another version's shape is the default.
#[tokio::test]
async fn a_failed_read_of_the_output_language_sends_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    app.set_ai_output_language(OutputLanguage::Course).unwrap();
    let raw = rusqlite::Connection::open(app.db_path()).unwrap();

    raw.execute(
        "UPDATE settings SET value = CAST(value AS BLOB) WHERE key = 'ai.output_language'",
        [],
    )
    .unwrap();
    assert!(app.ai_output_language().is_err());
    let result = app
        .explain_week(
            "DEMO101",
            Some(3),
            "explain-1",
            ExplainOptions::default(),
            |_| {},
        )
        .await;
    assert!(result.is_err());
    assert!(server.received_requests().await.unwrap().is_empty());
    raw.execute(
        "UPDATE settings SET value = CAST(value AS TEXT) WHERE key = 'ai.output_language'",
        [],
    )
    .unwrap();
    assert_eq!(app.ai_output_language().unwrap(), OutputLanguage::Course);

    raw.execute(
        "UPDATE settings SET value = '\"klingon\"' WHERE key = 'ai.output_language'",
        [],
    )
    .unwrap();
    assert_eq!(app.ai_output_language().unwrap(), OutputLanguage::Ui);
}

/// Accept the note of the cloud models of Ollama here (a model it runs in the cloud needs its
/// own, apart from the server's).
fn acknowledge_cloud_note(app: &App, backend: &BackendRef) {
    let (facts, acknowledged) = app.model_disclosure(backend, false).unwrap();
    assert!(!acknowledged && !facts.on_device);
    app.acknowledge_model_disclosure(backend, false, facts.version)
        .unwrap();
}

/// Where the model runs is the run's own answer: a model that Ollama here lists as running in
/// the cloud gets no material of a course that isn't answered "allowed" (nothing is sent to
/// it), whatever an estimate would have guessed; the same course is explained once Ollama runs
/// it here.
#[tokio::test]
async fn a_cloud_model_through_a_local_server_gets_only_allowed_courses() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let cloud = tags(json!([{ "name": "local-model", "remote_host": "https://ollama.com:443" }]));
    let server = with_local_model_listing(&app, cloud).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    // Nobody answered for DEMO101; DEMO505 is answered "not allowed".
    let (events, on_event) = collect();
    for (course, reason) in [
        ("DEMO101", BlockReason::MaterialSharingUnanswered),
        ("DEMO505", BlockReason::MaterialSharingNotAllowed),
    ] {
        let err = app
            .explain_week(
                course,
                Some(3),
                "cloud",
                ExplainOptions::default(),
                &on_event,
            )
            .await
            .unwrap_err();
        assert_eq!(err.blocked, Some(reason), "{course}");
    }
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests.iter().any(|r| r.url.path() == "/api/tags"),
        "Ollama was asked"
    );
    assert!(chat_requests(&server).await.is_empty(), "nothing sent");
    assert!(
        !events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, GenEvent::Started { .. })),
        "no run started"
    );
    // Listed as running here: explained, on this computer.
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(tags(json!([{ "name": "local-model" }])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    let local = app
        .explain_week(
            "DEMO505",
            Some(3),
            "local-505",
            ExplainOptions::default(),
            |_| {},
        )
        .await
        .unwrap();
    assert!(local.meta.on_device);
}

/// A model that Ollama here runs in the cloud is the cloud for everything a run decides: its
/// own note, its unknown price, the label and the usage line.
#[tokio::test]
async fn a_cloud_model_through_a_local_server_is_labelled_and_billed_as_the_cloud() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    let cloud = tags(json!([{ "name": "local-model", "remote_host": "https://ollama.com:443" }]));
    let server = with_local_model_listing(&app, cloud).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    let explain = |id: &'static str| {
        app.explain_week("DEMO101", Some(3), id, ExplainOptions::default(), |_| {})
    };
    let err = explain("e1").await.unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::DisclosureNotAcknowledged));
    acknowledge_cloud_note(&app, &backend);
    let err = explain("e2").await.unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::PriceUnknownNotAcknowledged));
    app.acknowledge_unpriced_model(&backend, "local-model")
        .unwrap();
    assert!(
        chat_requests(&server).await.is_empty(),
        "nothing sent before both"
    );
    let (events, on_event) = collect();
    let explanation = app
        .explain_week(
            "DEMO101",
            Some(3),
            "e3",
            ExplainOptions::default(),
            on_event,
        )
        .await
        .unwrap();
    assert!(events.lock().unwrap().iter().any(|e| matches!(
        e,
        GenEvent::Started {
            on_device: false,
            ..
        }
    )));
    assert!(!explanation.meta.on_device);
    assert_eq!(explanation.meta.est_cost_micro_usd, None);
    let usage = app.usage_summary(None).unwrap();
    assert!(
        usage
            .rows
            .iter()
            .any(|r| r.cost_basis == CostBasis::Unpriced),
        "{usage:?}"
    );
}

/// The cloud explanation `with_cloud_model` sets up: Ollama here runs `local-model` in the cloud,
/// its note and unknown price accepted.
async fn with_cloud_model(app: &App) -> MockServer {
    let cloud = tags(json!([{ "name": "local-model", "remote_host": "https://ollama.com:443" }]));
    let server = with_local_model_listing(app, cloud).await;
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    acknowledge_cloud_note(app, &backend);
    app.acknowledge_unpriced_model(&backend, "local-model")
        .unwrap();
    server
}

/// Something another PageLamp process does to DEMO101 while this one's run goes on.
type Elsewhere = fn(&Store);

fn answered(store: &Store, answer: MaterialSharing) {
    store
        .set_course_material_sharing(&course_id("101"), answer)
        .unwrap();
}

fn removed(store: &Store) {
    let other = pagelamp_core::removal::RemovalReason::Other;
    store
        .remove_course(&course_id("101"), other, true, false, Utc::now())
        .unwrap();
}

/// Question (b) no longer "allowed": DEMO101 is closed to a cloud model only.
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
    ("removed", removed),
];

/// The provider removed and the same one added again: the same id, and only the time it was added
/// says that it isn't the one a run started with.
fn provider_added_again(store: &Store) {
    let mut row = store.model_provider("ollama").unwrap().unwrap();
    assert!(store.delete_model_provider("ollama").unwrap());
    row.created_at += chrono::Duration::hours(1);
    store.insert_model_provider(&row).unwrap();
}

/// What leaves nothing a run could be kept for.
const GONE: [(&str, Elsewhere); 3] = [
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

/// How an explanation ended during which another process made a change: its error, the status of
/// its row and how many requests had the week's text.
#[derive(Debug, PartialEq)]
struct Ended {
    error: Option<AppErrorKind>,
    row: Option<GenerationStatus>,
    sent: usize,
}

/// An explanation of DEMO101 (answered "allowed") during which `change` happens as its first
/// request arrives; the model gives `replies` in turn.
async fn changed_while_the_model_is_asked(
    cloud: bool,
    change: Elsewhere,
    replies: &[ResponseTemplate],
) -> (Ended, String) {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    answered(
        &Store::open(&app.db_path()).unwrap(),
        MaterialSharing::Allowed,
    );
    let server = if cloud {
        with_cloud_model(&app).await
    } else {
        with_local_model(&app).await
    };
    let (db, replies) = (app.db_path(), replies.to_vec());
    let asked = std::sync::atomic::AtomicUsize::new(0);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(move |_: &wiremock::Request| {
            let n = asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                change(&Store::open(&db).unwrap());
            }
            replies[n.min(replies.len() - 1)].clone()
        })
        .mount(&server)
        .await;
    let result = app
        .explain_week(
            "DEMO101",
            Some(3),
            "explain-1",
            ExplainOptions::default(),
            |_| {},
        )
        .await;
    let store = Store::open(&app.db_path()).unwrap();
    let row = store.generation("explain-1").unwrap();
    let kept = row.as_ref().is_some_and(|row| row.output_json.is_some());
    assert_eq!(kept, result.is_ok(), "what a stopped run wrote isn't kept");
    let ended = Ended {
        error: result.as_ref().err().map(|err| err.kind),
        row: row.map(|row| row.status),
        sent: chat_requests(&server).await.len(),
    };
    let message = result.err().map(|err| err.message).unwrap_or_default();
    // The request went out, so it is in the usage ledger, also when its provider is gone.
    assert_eq!(app.usage_summary(None).unwrap().rows.len(), 1, "{message}");
    (ended, message)
}

/// The server turns the first request away for now.
fn later() -> ResponseTemplate {
    ResponseTemplate::new(429).insert_header("retry-after", "0")
}

/// The gate is asked again before a retry and before the explanation is kept, of what is stored
/// then, whichever process changed it: a course closed to the model meanwhile gets no
/// explanation, and its text doesn't go out again.
#[tokio::test]
async fn an_explanation_stops_once_its_course_is_closed_to_the_model() {
    let good = answer(&explanation());
    let stopped = |sent| Ended {
        error: Some(AppErrorKind::Cancelled),
        row: Some(GenerationStatus::Cancelled),
        sent,
    };
    for (name, close) in CLOSES_THE_COURSE.into_iter().chain(LEAVES_ALLOWED) {
        for replies in [vec![good.clone()], vec![later(), good.clone()]] {
            let (ended, _) = changed_while_the_model_is_asked(true, close, &replies).await;
            assert_eq!(ended, stopped(1), "{name}, {} replies", replies.len());
        }
    }
    let explained = |sent| Ended {
        error: None,
        row: Some(GenerationStatus::Accepted),
        sent,
    };
    // Nothing changed; or question (b), which is about the cloud, with a model on this computer.
    let replies = [later(), good];
    let (ended, _) = changed_while_the_model_is_asked(true, |_| {}, &replies).await;
    assert_eq!(ended, explained(2));
    for (name, answer) in LEAVES_ALLOWED {
        let (ended, _) = changed_while_the_model_is_asked(false, answer, &replies).await;
        assert_eq!(ended, explained(2), "{name}");
    }
}

/// A run whose course was deleted or whose provider was removed while it ran keeps nothing,
/// however the model answers.
#[tokio::test]
async fn an_explanation_whose_course_or_provider_is_gone_keeps_nothing() {
    let unusable = answer(&json!({ "sections": [], "check_questions": [] }));
    for (name, change) in GONE {
        for (n, replies) in [
            vec![answer(&explanation())],
            vec![unusable.clone()],
            vec![ResponseTemplate::new(401)],
            vec![later(), answer(&explanation())],
        ]
        .iter()
        .enumerate()
        {
            let (ended, message) = changed_while_the_model_is_asked(true, change, replies).await;
            let nothing = Ended {
                error: Some(AppErrorKind::Cancelled),
                row: None,
                sent: 1,
            };
            assert_eq!(ended, nothing, "{name} {n}");
            let says_so = message.contains("the week was explained");
            assert_eq!(says_so, name != "deleted", "{name} {n}: {message}");
        }
    }
}

/// The course deleted here while the model writes: the run ends at once, and nothing is kept.
#[tokio::test]
async fn an_explanation_ends_at_once_when_its_course_is_deleted_here() {
    for gone in ["source", "course", "provider and source"] {
        let temp = tempfile::tempdir().unwrap();
        let (app, _) = app_with_courses(temp.path());
        let store = Store::open(&app.db_path()).unwrap();
        answered(&store, MaterialSharing::Allowed);
        let server = with_cloud_model(&app).await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(answer(&explanation()).set_delay(Duration::from_secs(30)))
            .mount(&server)
            .await;
        let task = {
            let app = app.clone();
            tokio::spawn(async move {
                let options = ExplainOptions::default();
                app.explain_week("DEMO101", Some(3), "explain-1", options, |_| {})
                    .await
            })
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while chat_requests(&server).await.is_empty() {
            assert!(Instant::now() < deadline, "the run never reached the model");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        match gone {
            "course" => {
                let options = pagelamp_app::RemoveOptions {
                    reason: None,
                    keep_downloaded_files: true,
                    purge_now: true,
                    delete_pre_update_backup: false,
                };
                app.remove_courses(vec!["DEMO101".into()], options)
                    .await
                    .unwrap();
            }
            _ => {
                if gone != "source" {
                    app.remove_model_provider("ollama").unwrap();
                }
                app.remove_source(SOURCE).unwrap();
            }
        }
        let err = tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect(gone)
            .unwrap()
            .unwrap_err();
        assert_eq!(err.kind, AppErrorKind::Cancelled, "{gone}: {err:?}");
        assert!(store.generation("explain-1").unwrap().is_none(), "{gone}");
    }
}

/// Closed or stopped between the gate and the first request: nothing is sent.
#[tokio::test]
async fn an_explanation_closed_before_its_first_request_sends_nothing() {
    for (name, close) in CLOSES_THE_COURSE
        .into_iter()
        .chain(LEAVES_ALLOWED)
        .chain(GONE)
    {
        let temp = tempfile::tempdir().unwrap();
        let (app, _) = app_with_courses(temp.path());
        let store = Store::open(&app.db_path()).unwrap();
        answered(&store, MaterialSharing::Allowed);
        let server = with_cloud_model(&app).await;
        let db = app.db_path();
        let err = app
            .explain_week(
                "DEMO101",
                Some(3),
                "explain-1",
                ExplainOptions::default(),
                |event| {
                    if matches!(event, GenEvent::Started { .. }) {
                        close(&Store::open(&db).unwrap());
                    }
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, AppErrorKind::Cancelled, "{name}");
        assert!(chat_requests(&server).await.is_empty(), "{name}");
    }
}

/// The sharing question lists exactly what a cloud model would get of the week, whatever was
/// answered so far: the materials the run selects, with the ones the student includes, and which
/// go only in part.
#[tokio::test]
async fn the_materials_an_explanation_would_send_are_known_before_anything_is() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    let long = material(&store, "101", "long", "Week 3 reading", "Chapter 1.");
    let half = |ord: u32| Chunk {
        material_id: long.clone(),
        ord,
        locator: None,
        text: format!("chapter{ord} ").repeat(15_000),
    };
    store.replace_chunks(&long, &[half(0), half(1)]).unwrap();

    let listed = |course: &str, include: &[String]| {
        app.explanation_materials(course, Some(3), include)
            .map(|materials| {
                let mut rows: Vec<(String, Option<String>, bool)> = materials
                    .into_iter()
                    .map(|m| (m.title, m.url, m.in_part))
                    .collect();
                rows.sort();
                rows
            })
            .map_err(|err| err.blocked)
    };
    let url = |name: &str| Some(format!("https://lms.example.edu/files/{name}"));
    let reading = ("Week 3 reading".to_string(), url("long"), true);
    let slides = ("Week 3 slides".to_string(), url("slides"), false);
    let sheet = ("Assignment 2".to_string(), url("a2"), false);
    let without = Ok(vec![reading.clone(), slides.clone()]);
    for answer in [
        MaterialSharing::Unanswered,
        MaterialSharing::NotSure,
        MaterialSharing::NotAllowed,
    ] {
        answered(&store, answer);
        assert_eq!(listed("DEMO101", &[]), without, "{answer:?}");
    }
    let include = [format!("{SOURCE}/file/101-a2")];
    let with = Ok(vec![sheet, reading, slides]);
    assert_eq!(listed("DEMO101", &include), with);
    for (course, reason) in [
        ("DEMO202", BlockReason::CoursePolicyProhibited),
        ("DEMO303", BlockReason::CourseAiTurnedOff),
        ("DEMO404", BlockReason::CourseHidden),
        ("DEMO606", BlockReason::NoReadableMaterials),
    ] {
        assert_eq!(listed(course, &[]), Err(Some(reason)), "{course}");
    }

    // The run then sends those and nothing else.
    answered(&store, MaterialSharing::Allowed);
    let server = with_cloud_model(&app).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&explanation()))
        .mount(&server)
        .await;
    let result = app
        .explain_week("DEMO101", Some(3), "e1", ExplainOptions::default(), |_| {})
        .await
        .unwrap();
    let context = &result.meta.context;
    assert_eq!(
        (context.materials_included, context.materials_trimmed),
        (2, 1)
    );
    let body = sent(&server, 0).await;
    assert!(body.contains("Stomata open in light.") && body.contains("chapter0"));
    assert!(!body.contains("chapter1") && !body.contains("guard cells"));
}
