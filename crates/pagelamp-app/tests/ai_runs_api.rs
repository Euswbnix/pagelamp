//! What an explanation, a study plan and a weekly note share as runs of a model, through the
//! facade: the monthly budget, with and without the student's "go over it this time", how long an
//! answer may be, and one that was cut off. (The syllabus reading's are in `course_calendar_api`.) Synthetic data
//! only; no run ever leaves this computer.

use std::sync::Arc;

use chrono::{Datelike, Local, SubsecRound, TimeDelta, Utc};
use pagelamp_app::ai::{
    BackendRef, EstimateRequest, ExplainOptions, GenEvent, ModelChoice, StudyPlanRequest,
    WeeklyNoteOptions,
};
use pagelamp_app::{App, AppError, AppErrorKind};
use pagelamp_core::ai::{
    AiFeature, BlockReason, Effort, MaterialSharing, ModelErrorKind, ProviderRow, UsageRecord,
};
use pagelamp_core::model::*;
use pagelamp_core::secrets::{MemorySecrets, SecretBackend};
use pagelamp_core::store::{GenerationStatus, Store};
use serde_json::json;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

const SOURCE: &str = "folder:demo";
const COURSE: &str = "folder:demo/course/DEMO101";

const FEATURES: [AiFeature; 3] = [
    AiFeature::WeeklyExplanation,
    AiFeature::StudyPlan,
    AiFeature::WeeklyNote,
];

/// DEMO101, in its third week, with the slides of that week; its text may be sent anywhere.
fn app_with_a_course(dir: &std::path::Path) -> App {
    let secrets = Arc::new(MemorySecrets::new());
    for provider in ["openai", "openrouter"] {
        let key = format!("llm:{provider}");
        secrets.set(&key, "demo-key-0000").unwrap();
    }
    let app = App::open_at_with_secrets(dir.join("data"), secrets).unwrap();
    let store = store(&app);
    store
        .upsert_source(&SourceRecord {
            id: SOURCE.into(),
            kind: SourceKind::Folder,
            label: "Demo".into(),
            config: json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    let today = Local::now().date_naive();
    let monday = today - TimeDelta::days(i64::from(today.weekday().num_days_from_monday()));
    store
        .upsert_course(&CourseUpsert {
            id: COURSE.into(),
            source_id: SOURCE.into(),
            external_id: "DEMO101".into(),
            code: Some("DEMO101".into()),
            name: "Demo course".into(),
            term_start: Some(monday - TimeDelta::days(14)),
            term_end: Some(monday + TimeDelta::days(90)),
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    let slides = "folder:demo/material/slides";
    store
        .upsert_material(&MaterialUpsert {
            id: slides.into(),
            course_id: COURSE.into(),
            module_id: None,
            kind: MaterialKind::File,
            title: "Week 3 slides".into(),
            url: None,
            local_path: None,
            mime: None,
            published_at: None,
            week_hint: Some(3),
        })
        .unwrap();
    store
        .set_text_state(slides, TextStatus::Ok, None, Some("hash"))
        .unwrap();
    let chunk = Chunk {
        material_id: slides.into(),
        ord: 0,
        locator: Some("slide 2".into()),
        text: "Stomata open in light.".into(),
    };
    store.replace_chunks(slides, &[chunk]).unwrap();
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    app
}

fn store(app: &App) -> Store {
    Store::open(&app.db_path()).unwrap()
}

/// A provider set up as a student does it: added, chosen for the three features, its note read.
fn with_model(app: &App, preset: &str, label: &str, wire: &str, base_url: &str, model: &str) {
    store(app)
        .insert_model_provider(&ProviderRow {
            id: preset.into(),
            preset: preset.into(),
            label: label.into(),
            wire: wire.into(),
            base_url: base_url.into(),
            created_at: Utc::now().trunc_subsecs(0),
            last_probe_json: None,
        })
        .unwrap();
    let backend = BackendRef::Provider {
        provider_id: preset.into(),
    };
    for feature in FEATURES {
        let choice = ModelChoice {
            backend: backend.clone(),
            model: model.into(),
            effort: Effort::Lowest,
        };
        app.set_feature_model(feature, Some(choice)).unwrap();
    }
    let version = app.ai_status().unwrap().backends[0].disclosure.version;
    app.acknowledge_ai_disclosure(&backend, version).unwrap();
}

/// How a run of `feature` fails.
async fn failure(
    app: &App,
    feature: AiFeature,
    override_budget: bool,
    on_event: impl Fn(GenEvent) + Send + Sync,
) -> AppError {
    let failed = match feature {
        AiFeature::WeeklyExplanation => {
            let options = ExplainOptions {
                override_budget,
                ..ExplainOptions::default()
            };
            app.explain_week("DEMO101", Some(3), "run-1", options, on_event)
                .await
                .err()
        }
        AiFeature::StudyPlan => {
            let request = StudyPlanRequest {
                override_budget,
                ..StudyPlanRequest::default()
            };
            app.generate_study_plan(request, "run-1", on_event)
                .await
                .err()
        }
        AiFeature::WeeklyNote => {
            let options = WeeklyNoteOptions {
                override_budget,
                ..WeeklyNoteOptions::default()
            };
            app.write_weekly_note("run-1", options, on_event)
                .await
                .err()
        }
        AiFeature::CourseCalendar => unreachable!("see course_calendar_api"),
    };
    failed.expect("the run fails")
}

fn usage_rows(app: &App) -> Vec<UsageRecord> {
    let day = TimeDelta::days(1);
    store(app)
        .ai_usage_between(Utc::now() - day, Utc::now() + day)
        .unwrap()
}

/// How the stored run ended, and why; `None`: there is none.
fn ending(app: &App) -> Option<(GenerationStatus, Option<String>)> {
    let run = store(app).generation("run-1").unwrap()?;
    assert_eq!(run.output_json, None);
    Some((run.status, run.error_kind))
}

/// A run over the budget is held back, also when another run took what was left of it just before
/// the first request: nothing is sent, no run is kept, and the words are the same. With "go over
/// it this time" the request goes out. (To an address where nothing answers, that counts as a
/// provider's all the same: a server on 127.0.0.1 is free or has no price.)
#[tokio::test]
async fn a_run_past_the_budget_is_made_only_when_the_student_says_so() {
    for feature in FEATURES {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_a_course(temp.path());
        let nowhere = "https://0.0.0.0:9/v1";
        with_model(
            &app,
            "openai",
            "OpenAI",
            "openai_responses",
            nowhere,
            "gpt-6-luna",
        );

        app.set_monthly_budget(Some(0)).unwrap();
        let before = failure(&app, feature, false, |_| {}).await;
        app.set_monthly_budget(Some(5_000_000)).unwrap();
        let taken = |event: GenEvent| {
            if let GenEvent::Started { .. } = event {
                app.set_monthly_budget(Some(0)).unwrap();
            }
        };
        let meanwhile = failure(&app, feature, false, taken).await;
        for held in [&before, &meanwhile] {
            let reason = Some(BlockReason::BudgetReached);
            assert_eq!(held.blocked, reason, "{feature:?}: {held:?}");
            assert_eq!(held.message, before.message, "{feature:?}");
        }
        assert_eq!(usage_rows(&app), [], "{feature:?}");
        assert_eq!(ending(&app), None, "{feature:?}");

        let sent = failure(&app, feature, true, |_| {}).await;
        assert_eq!(sent.model_error, Some(ModelErrorKind::Network), "{sent:?}");
        // Nothing got there, so nothing is billed.
        let rows = usage_rows(&app);
        assert_eq!((rows.len(), rows[0].micro_usd), (1, Some(0)), "{feature:?}");
        assert_eq!(rows[0].feature, feature);
        let failed = (GenerationStatus::Failed, Some("network".to_string()));
        assert_eq!(ending(&app), Some(failed), "{feature:?}");
    }
}

/// How long an answer may be depends on what is known of the model. The estimate counts the number
/// that the request then sends.
/// - A model on this computer: 6,000 tokens for an explanation and 4,000 for a plan, since the
///   memory it takes grows with them.
/// - A cloud model the price list doesn't know may refuse more than it can write: 6,000 for an
///   explanation, 200 a task for a plan.
/// - A cloud model in the price list: 12,000 for an explanation, and 4,000 more for a plan, to think
///   in, or the most it can write where that is less.
#[tokio::test]
async fn an_answer_gets_the_room_its_model_is_known_to_have() {
    let here = (
        "ollama",
        "ollama_native",
        "local-model",
        "/options/num_predict",
    );
    let unknown = (
        "openai",
        "openai_responses",
        "gpt-9-unknown",
        "/max_output_tokens",
    );
    let listed = (
        "openai",
        "openai_responses",
        "gpt-6-luna",
        "/max_output_tokens",
    );
    // The price list knows that these write 8,192 and 4,096 tokens at most.
    let shorter = (
        "openrouter",
        "openai_chat",
        "cohere/command-a",
        "/max_tokens",
    );
    let shortest = (
        "openrouter",
        "openai_chat",
        "openai/gpt-4o-2024-05-13",
        "/max_tokens",
    );
    // A plan of two weeks, one of eight, an explanation, a note.
    for ((preset, wire, model, field), limits) in [
        (here, [4_000, 4_000, 6_000, 3_000]),
        (unknown, [4_000, 8_000, 6_000, 3_000]),
        (listed, [8_000, 12_000, 12_000, 3_000]),
        (shorter, [8_000, 8_192, 8_192, 3_000]),
        (shortest, [4_096, 4_096, 4_096, 3_000]),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_a_course(temp.path());
        let server = MockServer::start().await;
        let models = json!({ "models": [{ "name": "local-model" }] });
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(models))
            .mount(&server)
            .await;
        let refused = ResponseTemplate::new(401);
        Mock::given(method("POST"))
            .respond_with(refused)
            .mount(&server)
            .await;
        with_model(&app, preset, preset, wire, &server.uri(), model);
        let backend = BackendRef::Provider {
            provider_id: preset.into(),
        };
        // (A cloud model behind a server on this computer has a disclosure of its own.)
        let runs_here = preset == "ollama";
        let (facts, _) = app.model_disclosure(&backend, runs_here).unwrap();
        app.acknowledge_model_disclosure(&backend, runs_here, facts.version)
            .unwrap();
        app.acknowledge_unpriced_model(&backend, model).unwrap();
        let plan = |days| EstimateRequest::StudyPlan {
            horizon_days: Some(days),
            courses: Vec::new(),
            note: None,
        };
        let explanation = EstimateRequest::WeeklyExplanation {
            course: "DEMO101".into(),
            week: Some(3),
            include: Vec::new(),
        };
        let runs = [plan(14), plan(56), explanation, EstimateRequest::WeeklyNote];
        for (n, (run, limit)) in runs.iter().zip(limits).enumerate() {
            let estimate = app.estimate_generation(run).unwrap();
            assert_eq!(estimate.max_output_tokens, limit, "{model}: {run:?}");
            let refused = match run {
                EstimateRequest::StudyPlan { horizon_days, .. } => {
                    let request = StudyPlanRequest {
                        horizon_days: *horizon_days,
                        ..StudyPlanRequest::default()
                    };
                    (app.generate_study_plan(request, "run-1", |_| {}).await).unwrap_err()
                }
                EstimateRequest::WeeklyExplanation { .. } => {
                    failure(&app, AiFeature::WeeklyExplanation, false, |_| {}).await
                }
                _ => failure(&app, AiFeature::WeeklyNote, false, |_| {}).await,
            };
            let requests = server.received_requests().await.unwrap();
            let asked: Vec<_> = (requests.iter())
                .filter(|request| request.method.as_str() == "POST")
                .collect();
            assert_eq!(asked.len(), n + 1, "{model}: {run:?}: {refused:?}");
            let sent: serde_json::Value = serde_json::from_slice(&asked[n].body).unwrap();
            assert_eq!(sent.pointer(field), Some(&json!(limit)), "{model}: {run:?}");
        }
    }
}

/// The budget has room for the longer answer too: what a run of a listed model may cost at most is
/// counted with the limit it is sent, before the click and before the request.
#[tokio::test]
async fn the_budget_counts_the_longer_answer() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_a_course(temp.path());
    let nowhere = "https://0.0.0.0:9/v1";
    with_model(
        &app,
        "openai",
        "OpenAI",
        "openai_responses",
        nowhere,
        "gpt-6-luna",
    );
    let request = EstimateRequest::WeeklyExplanation {
        course: "DEMO101".into(),
        week: Some(3),
        include: Vec::new(),
    };
    let estimate = app.estimate_generation(&request).unwrap();
    assert_eq!(estimate.max_output_tokens, 12_000);
    let upper = estimate.micro_usd_upper.unwrap();
    let price = pagelamp_llm::catalog::lookup("openai", "gpt-6-luna").unwrap();
    let answer = price.prices(estimate.input_tokens).output * 12_000 / 1_000_000;
    assert!(upper > answer, "{upper} {answer}");
    // Enough for an answer of half the length, not for this one.
    app.set_monthly_budget(Some(upper - answer / 4)).unwrap();
    let held = app.estimate_generation(&request).unwrap().would_block;
    assert_eq!(held, Some(BlockReason::BudgetReached));
    let run = failure(&app, AiFeature::WeeklyExplanation, false, |_| {}).await;
    assert_eq!(run.blocked, Some(BlockReason::BudgetReached));
    assert_eq!(usage_rows(&app), []);
}

/// An answer cut off at the output limit says so, not that it cited nothing or had the wrong
/// form, and what it used is counted.
#[tokio::test]
async fn an_answer_that_was_cut_off_says_so() {
    for feature in FEATURES {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_a_course(temp.path());
        let server = MockServer::start().await;
        let models = json!({ "models": [{ "name": "local-model" }] });
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(models))
            .mount(&server)
            .await;
        let lines = [
            json!({"model": "local-model", "done": false,
                   "message": {"role": "assistant", "content": "{\"sections\": [{\"heading\": \"St"}}),
            json!({"model": "local-model", "done": true, "done_reason": "length",
                   "message": {"role": "assistant", "content": ""},
                   "prompt_eval_count": 900, "eval_count": 6000}),
        ];
        let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
        let cut_off = ResponseTemplate::new(200)
            .insert_header("content-type", "application/x-ndjson")
            .set_body_string(body);
        Mock::given(method("POST"))
            .respond_with(cut_off)
            .expect(1) // not sent back for a repair
            .mount(&server)
            .await;
        with_model(
            &app,
            "ollama",
            "Ollama",
            "ollama_native",
            &server.uri(),
            "local-model",
        );

        let err = failure(&app, feature, false, |_| {}).await;
        assert_eq!(
            (err.kind, err.model_error),
            (AppErrorKind::Model, Some(ModelErrorKind::CutOff)),
            "{feature:?}: {err:?}"
        );
        let failed = (GenerationStatus::Failed, Some("cut_off".to_string()));
        assert_eq!(ending(&app), Some(failed), "{feature:?}");
        let rows = usage_rows(&app);
        let row = &rows[0];
        assert_eq!(
            (rows.len(), row.input_uncached, row.output, &*row.outcome),
            (1, 900, 6000, "cut_off"),
            "{feature:?}"
        );
    }
}
