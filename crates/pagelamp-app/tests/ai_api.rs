//! The AI facade (v0.3 M1) over temporary data dirs with in-memory secrets and local mock
//! servers. Synthetic data only; no real provider is ever called.

use std::path::Path;
use std::sync::Arc;

use chrono::{SubsecRound, Utc};
use pagelamp_app::ai::{
    AI_FEATURES, BackendProblem, BackendRef, BackendState, CostBasis, EstimateRequest,
    ExplainOptions, HeldCourse, LocalServerKind, ModelChoice, OutputLanguage, StructuredOutputTier,
};
use pagelamp_app::{App, AppErrorKind};
use pagelamp_core::ai::{
    AiFeature, BlockReason, Effort, MaterialSharing, ModelErrorKind, ProviderRow, UsageRecord,
};
use pagelamp_core::model::*;
use pagelamp_core::secrets::{MemorySecrets, SecretBackend};
use pagelamp_core::store::{GenerationRecord, GenerationStatus, Store};
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "sk-demo-not-a-real-key-canary7731";
const COURSE: &str = "folder:demo/course/DEMO101";

fn app_in(dir: &Path) -> (App, Arc<MemorySecrets>) {
    let secrets = Arc::new(MemorySecrets::new());
    let app = App::open_at_with_secrets(dir.join("data"), secrets.clone()).unwrap();
    (app, secrets)
}

/// DEMO101 with a readable week-3 material.
fn seed_course(app: &App) {
    let store = Store::open(&app.db_path()).unwrap();
    store
        .upsert_source(&SourceRecord {
            id: "folder:demo".into(),
            kind: SourceKind::Folder,
            label: "Demo".into(),
            config: json!({ "path": "/demo/courses" }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    store
        .upsert_course(&CourseUpsert {
            id: COURSE.into(),
            source_id: "folder:demo".into(),
            external_id: "DEMO101".into(),
            code: Some("DEMO101".into()),
            name: "Intro to Demo Studies".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    let material = format!("{COURSE}/material/slides");
    store
        .upsert_material(&MaterialUpsert {
            id: material.clone(),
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
        .set_text_state(&material, TextStatus::Ok, None, Some("hash"))
        .unwrap();
    store
        .replace_chunks(
            &material,
            &[Chunk {
                material_id: material.clone(),
                ord: 0,
                locator: None,
                text: "Stomata open in light. ".repeat(50),
            }],
        )
        .unwrap();
}

/// A cloud provider row for OpenAI (no network needed for estimates), with its key.
fn add_cloud_openai(app: &App, secrets: &MemorySecrets) -> BackendRef {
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
    secrets.set("llm:openai", KEY).unwrap();
    BackendRef::Provider {
        provider_id: "openai".into(),
    }
}

fn models_body() -> serde_json::Value {
    json!({"object": "list", "data": [{"id": "local-model", "object": "model"}]})
}

async fn mock_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(models_body()))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn a_provider_is_checked_then_stored_without_its_key_in_the_database() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    let server = mock_server().await;
    let record = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some(KEY))
        .await
        .unwrap();
    assert!(record.provider_id.starts_with("custom-"));
    assert_eq!(record.key_last4.as_deref(), Some("7731"));
    assert!(record.on_device, "a loopback address runs on this computer");
    assert_eq!(
        secrets
            .get(&format!("llm:{}", record.provider_id))
            .unwrap()
            .as_deref(),
        Some(KEY)
    );
    // The key is in the keychain only: not in the database or its WAL, not in reports.
    for file in ["pagelamp.db", "pagelamp.db-wal"] {
        if let Ok(bytes) = std::fs::read(app.data_dir().join(file)) {
            assert!(
                !String::from_utf8_lossy(&bytes).contains("canary7731"),
                "{file}"
            );
        }
    }
    assert!(!app.diagnostic_report().unwrap().contains("canary7731"));
    // Adding it again is refused; replacing the key works.
    let again = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some(KEY))
        .await
        .unwrap_err();
    assert_eq!(again.kind, AppErrorKind::Invalid);
    let replaced = app
        .update_model_provider_key(&record.provider_id, KEY)
        .await
        .unwrap();
    assert_eq!(replaced.key_last4.as_deref(), Some("7731"));
    // Removing it deletes the key too.
    app.remove_model_provider(&record.provider_id).unwrap();
    assert_eq!(
        secrets.get(&format!("llm:{}", record.provider_id)).unwrap(),
        None
    );
    assert!(app.ai_status().unwrap().providers.is_empty());
}

#[tokio::test]
async fn bad_addresses_coding_plans_and_rejected_keys_are_refused_and_nothing_is_saved() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401).set_body_json(
            json!({"error": {"message": "Incorrect API key provided", "code": "invalid_api_key"}}),
        ))
        .expect(1)
        .mount(&server)
        .await;
    // Before any network call:
    let http = app
        .add_model_provider("custom", Some("http://llm.example.edu/v1"), Some(KEY))
        .await
        .unwrap_err();
    assert_eq!(http.kind, AppErrorKind::Invalid);
    let plan = app
        .add_model_provider(
            "custom",
            Some("https://api.z.ai/api/coding/paas/v4"),
            Some(KEY),
        )
        .await
        .unwrap_err();
    assert_eq!(plan.kind, AppErrorKind::Blocked);
    assert_eq!(plan.blocked, Some(BlockReason::CodingPlanKey));
    assert!(plan.message.contains("Z.ai"), "{}", plan.message);
    let plan_key = app
        .add_model_provider(
            "custom",
            Some(&format!("{}/v1", server.uri())),
            Some("sk-sp-demo-not-a-real-key"),
        )
        .await
        .unwrap_err();
    assert_eq!(plan_key.blocked, Some(BlockReason::CodingPlanKey));
    let no_key = app
        .add_model_provider("custom", Some("https://llm.example.edu/v1"), None)
        .await
        .unwrap_err();
    assert_eq!(no_key.kind, AppErrorKind::Invalid);
    let unknown = app
        .add_model_provider("nope", None, None)
        .await
        .unwrap_err();
    assert_eq!(unknown.kind, AppErrorKind::NotFound);
    // The one network call: the key is rejected, nothing is stored.
    let rejected = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some(KEY))
        .await
        .unwrap_err();
    assert_eq!(rejected.kind, AppErrorKind::Model);
    assert_eq!(rejected.model_error, Some(ModelErrorKind::AuthRejected));
    assert!(app.ai_status().unwrap().providers.is_empty());
    assert!(secrets.get("llm:custom").unwrap().is_none());
    server.verify().await;
    // Unknown providers are not found without any network call.
    let missing = BackendRef::Provider {
        provider_id: "contract-test-provider".into(),
    };
    assert_eq!(
        app.list_models(&missing).await.unwrap_err().kind,
        AppErrorKind::NotFound
    );
    assert_eq!(
        app.test_model(&missing, "m").await.unwrap_err().kind,
        AppErrorKind::NotFound
    );
}

#[tokio::test]
async fn status_asks_for_the_disclosure_then_is_ready() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    let backend = add_cloud_openai(&app, &secrets);
    let status = app.ai_status().unwrap();
    let openai = &status.backends[0];
    assert_eq!(openai.state, BackendState::NeedsDisclosure);
    assert_eq!(openai.disclosure_acknowledged, None);
    assert_eq!(status.providers[0].key_last4.as_deref(), Some("7731"));
    assert_eq!(
        status.budget.monthly_micro_usd,
        Some(5_000_000),
        "D18 default"
    );
    assert_eq!(status.features.len(), AI_FEATURES.len());

    let version = openai.disclosure.version;
    let stale = app
        .acknowledge_ai_disclosure(&backend, version.wrapping_add(1))
        .unwrap_err();
    assert_eq!(stale.kind, AppErrorKind::Invalid);
    app.acknowledge_ai_disclosure(&backend, version).unwrap();
    assert_eq!(
        app.ai_status().unwrap().backends[0].state,
        BackendState::Ready
    );
    // A model routed to it needs the same note: still ready.
    app.set_feature_model(
        AiFeature::CourseCalendar,
        Some(ModelChoice {
            backend: backend.clone(),
            model: "gpt-6-luna".into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
    let routed = app.ai_status().unwrap();
    assert_eq!(routed.backends[0].state, BackendState::Ready);
    assert_eq!(routed.backends[0].cloud_disclosure, None);

    // A missing key is a setup problem.
    secrets.delete("llm:openai").unwrap();
    let status = app.ai_status().unwrap();
    assert_eq!(status.backends[0].state, BackendState::NeedsSetup);
    assert!(
        status.backends[0]
            .problems
            .contains(&BackendProblem::KeyMissing)
    );
}

/// A long week-3 material of DEMO101 that looks like an assessment: left out unless included.
fn seed_quiz(app: &App) -> String {
    let quiz = format!("{COURSE}/material/quiz");
    let store = Store::open(&app.db_path()).unwrap();
    store
        .upsert_material(&MaterialUpsert {
            id: quiz.clone(),
            course_id: COURSE.into(),
            module_id: None,
            kind: MaterialKind::File,
            title: "Quiz 3".into(),
            url: None,
            local_path: None,
            mime: None,
            published_at: None,
            week_hint: Some(3),
        })
        .unwrap();
    store
        .set_text_state(&quiz, TextStatus::Ok, None, Some("quiz-hash"))
        .unwrap();
    store
        .replace_chunks(
            &quiz,
            &[Chunk {
                material_id: quiz.clone(),
                ord: 0,
                locator: None,
                text: "Guard cells swell with water and open the pore. ".repeat(1_200),
            }],
        )
        .unwrap();
    quiz
}

/// The estimate prices the run's own prompt: its answer format and its answer-language line.
/// On a model whose structured answers may need a second, repaired call, both charges count,
/// so a budget just below the run's price (well above what a plain-text estimate came to)
/// stops the estimate and the run alike, with the same include.
#[tokio::test]
async fn the_estimate_prices_the_run_s_answer_format() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    seed_course(&app);
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    let quiz = seed_quiz(&app);
    let backend = add_cloud_openai(&app, &secrets);
    app.set_feature_model(
        AiFeature::WeeklyExplanation,
        Some(ModelChoice {
            backend: backend.clone(),
            model: "gpt-5.2-pro".into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
    let version = app.ai_status().unwrap().backends[0].disclosure.version;
    app.acknowledge_ai_disclosure(&backend, version).unwrap();
    // The course's language: the language line the estimate assumes is the run's exactly.
    app.set_ai_output_language(OutputLanguage::Course).unwrap();
    let request = EstimateRequest::WeeklyExplanation {
        course: "DEMO101".into(),
        week: Some(3),
        include: vec![quiz.clone()],
    };

    // (Two answers of this model cost more than the budget a new student starts with.)
    app.set_monthly_budget(None).unwrap();
    let estimate = app.estimate_generation(&request).unwrap();
    assert_eq!(estimate.would_block, None);
    assert!(estimate.repair_possible, "{estimate:?}");
    let upper = estimate.micro_usd_upper.unwrap();
    app.set_monthly_budget(Some(upper - 1)).unwrap();
    let over = app.estimate_generation(&request).unwrap();
    assert_eq!(over.would_block, Some(BlockReason::BudgetReached));
    let err = app
        .explain_week(
            "DEMO101",
            Some(3),
            "explain-format",
            ExplainOptions {
                include: vec![quiz],
                ..ExplainOptions::default()
            },
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::BudgetReached));
}

/// "Include it" is priced as the run sends it: an included assessment raises the estimate, and
/// when it alone takes the run over the budget, the estimate and the run both say so.
#[tokio::test]
async fn the_estimate_prices_what_include_sends() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    seed_course(&app);
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    let quiz = seed_quiz(&app);
    let backend = add_cloud_openai(&app, &secrets);
    app.set_feature_model(
        AiFeature::WeeklyExplanation,
        Some(ModelChoice {
            backend: backend.clone(),
            model: "gpt-6-luna".into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
    let version = app.ai_status().unwrap().backends[0].disclosure.version;
    app.acknowledge_ai_disclosure(&backend, version).unwrap();
    let request = |include: Vec<String>| EstimateRequest::WeeklyExplanation {
        course: "DEMO101".into(),
        week: Some(3),
        include,
    };

    let base = app.estimate_generation(&request(Vec::new())).unwrap();
    let included = app
        .estimate_generation(&request(vec![quiz.clone()]))
        .unwrap();
    assert_eq!((base.would_block, included.would_block), (None, None));
    assert!(
        included.input_tokens > base.input_tokens + 10_000,
        "{base:?} {included:?}"
    );
    let (base_usd, included_usd) = (
        base.micro_usd_upper.unwrap(),
        included.micro_usd_upper.unwrap(),
    );
    assert!(included_usd > base_usd + 1, "{base:?} {included:?}");

    // A budget the week fits in, but not with the quiz.
    app.set_monthly_budget(Some((base_usd + included_usd) / 2))
        .unwrap();
    let base = app.estimate_generation(&request(Vec::new())).unwrap();
    assert_eq!(base.would_block, None);
    let over = app
        .estimate_generation(&request(vec![quiz.clone()]))
        .unwrap();
    assert_eq!(over.would_block, Some(BlockReason::BudgetReached));
    assert_eq!(over.micro_usd_upper, Some(included_usd));
    // The run with the same include stops for the same reason, before anything is sent.
    let err = app
        .explain_week(
            "DEMO101",
            Some(3),
            "explain-include",
            ExplainOptions {
                include: vec![quiz],
                ..ExplainOptions::default()
            },
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::BudgetReached));
}

#[tokio::test]
async fn the_estimate_says_what_would_block_a_run() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    seed_course(&app);
    let request = EstimateRequest::WeeklyExplanation {
        course: "DEMO101".into(),
        week: Some(3),
        include: Vec::new(),
    };
    let block = |app: &App| app.estimate_generation(&request).unwrap().would_block;
    assert_eq!(block(&app), Some(BlockReason::NoModelChosen));

    let backend = add_cloud_openai(&app, &secrets);
    let choose = |model: &str| {
        app.set_feature_model(
            AiFeature::WeeklyExplanation,
            Some(ModelChoice {
                backend: backend.clone(),
                model: model.into(),
                effort: Effort::Lowest,
            }),
        )
        .unwrap()
    };
    choose("gpt-6-luna");
    // Nobody has said yet whether the course may be shared.
    assert_eq!(block(&app), Some(BlockReason::MaterialSharingUnanswered));
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    // Blocks after the gate keep the full estimate (the UI shows the amount).
    let pending = app.estimate_generation(&request).unwrap();
    assert_eq!(
        pending.would_block,
        Some(BlockReason::DisclosureNotAcknowledged)
    );
    assert!(pending.micro_usd_upper.is_some() && pending.input_tokens > 0);
    let version = app.ai_status().unwrap().backends[0].disclosure.version;
    app.acknowledge_ai_disclosure(&backend, version).unwrap();

    let ok = app.estimate_generation(&request).unwrap();
    assert_eq!(ok.would_block, None);
    assert!(ok.price_known && ok.micro_usd_upper.unwrap() > 0, "{ok:?}");
    assert!(ok.input_tokens > 0);

    assert_eq!((ok.courses, ok.awaiting_answer), (1, 0));
    assert!(ok.held.is_empty());

    // Question (b): only a course answered "allowed" gives its text to a cloud backend.
    app.set_course_material_sharing("DEMO101", MaterialSharing::NotAllowed)
        .unwrap();
    // The gate's blocks (question (b) among them) carry no numbers: nothing would be sent.
    let not_allowed = app.estimate_generation(&request).unwrap();
    assert_eq!(
        not_allowed.would_block,
        Some(BlockReason::MaterialSharingNotAllowed)
    );
    assert_eq!(
        (
            not_allowed.micro_usd_upper,
            not_allowed.input_tokens,
            not_allowed.price_known
        ),
        (None, 0, false)
    );
    assert_eq!(not_allowed.held[0].course_id, COURSE);
    assert_eq!(not_allowed.awaiting_answer, 0, "it is answered");
    // No answer yet, or "not sure", holds it just as much (D37), and waits for the student.
    for (answer, reason) in [
        (
            MaterialSharing::NotSure,
            BlockReason::MaterialSharingNotSure,
        ),
        (
            MaterialSharing::Unanswered,
            BlockReason::MaterialSharingUnanswered,
        ),
    ] {
        app.set_course_material_sharing("DEMO101", answer).unwrap();
        let held = app.estimate_generation(&request).unwrap();
        assert_eq!((held.would_block, held.input_tokens), (Some(reason), 0));
        assert_eq!((held.courses, held.awaiting_answer), (0, 1));
        assert_eq!(
            held.held,
            [HeldCourse {
                course_id: COURSE.into(),
                reason
            }]
        );
    }
    app.set_course_material_sharing("DEMO101", MaterialSharing::Allowed)
        .unwrap();
    assert_eq!(block(&app), None);

    // The gate's own blocks come first.
    Store::open(&app.db_path())
        .unwrap()
        .set_course_ai_access(COURSE, false)
        .unwrap();
    assert_eq!(block(&app), Some(BlockReason::CourseAiTurnedOff));
    Store::open(&app.db_path())
        .unwrap()
        .set_course_ai_access(COURSE, true)
        .unwrap();

    // Budget.
    app.set_monthly_budget(Some(1)).unwrap();
    let over = app.estimate_generation(&request).unwrap();
    assert_eq!(over.would_block, Some(BlockReason::BudgetReached));
    assert_eq!(
        over.micro_usd_upper, ok.micro_usd_upper,
        "the amount that would go over"
    );
    // The amount shown just fits, but the count behind it may be too low: the check leaves a
    // margin of a quarter of the input.
    let shown = ok.micro_usd_upper.unwrap();
    app.set_monthly_budget(Some(shown)).unwrap();
    assert_eq!(block(&app), Some(BlockReason::BudgetReached));
    app.set_monthly_budget(Some(shown + shown / 4 + 1)).unwrap();
    assert_eq!(block(&app), None);
    app.set_monthly_budget(None).unwrap();
    assert_eq!(block(&app), None, "no cap");

    // A model without a known price needs its acknowledgement.
    choose("gpt-9-unreleased");
    let unpriced = app.estimate_generation(&request).unwrap();
    assert_eq!(
        unpriced.would_block,
        Some(BlockReason::PriceUnknownNotAcknowledged)
    );
    assert!(!unpriced.price_known && unpriced.micro_usd_upper.is_none());
    assert!(unpriced.input_tokens > 0);
    app.acknowledge_unpriced_model(&backend, "gpt-9-unreleased")
        .unwrap();
    assert_eq!(block(&app), None);

    // Removing the provider forgets its routing.
    app.remove_model_provider("openai").unwrap();
    assert_eq!(block(&app), Some(BlockReason::NoModelChosen));
}

#[tokio::test]
async fn a_model_on_this_computer_still_gets_a_not_allowed_course_and_costs_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_in(temp.path());
    seed_course(&app);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"models": [
            {"name": "local-model"},
            {"name": "big-model", "remote_host": "https://ollama.com:443"},
        ]})))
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
    app.set_feature_model(
        AiFeature::WeeklyExplanation,
        Some(ModelChoice {
            backend: backend.clone(),
            model: "local-model".into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
    let version = app.ai_status().unwrap().backends[0].disclosure.version;
    app.acknowledge_ai_disclosure(&backend, version).unwrap();
    app.set_course_material_sharing("DEMO101", MaterialSharing::NotAllowed)
        .unwrap();
    app.set_monthly_budget(Some(0)).unwrap();
    let estimate = || {
        app.estimate_generation(&EstimateRequest::WeeklyExplanation {
            course: "DEMO101".into(),
            week: Some(3),
            include: Vec::new(),
        })
        .unwrap()
    };
    // Until Ollama has listed its models, nothing says this one runs here: its price is unknown.
    let unlisted = estimate();
    assert_eq!(unlisted.would_block, None, "{unlisted:?}");
    assert_eq!(unlisted.micro_usd_upper, None);
    app.list_models(&backend).await.unwrap();
    let listed = estimate();
    assert_eq!(listed.would_block, None, "{listed:?}");
    assert_eq!(listed.micro_usd_upper, Some(0));
    assert!(listed.input_tokens > 0);
    // A model it listed as one it runs in the cloud, though its name has no cloud tag.
    app.set_feature_model(
        AiFeature::WeeklyExplanation,
        Some(ModelChoice {
            backend: backend.clone(),
            model: "big-model".into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
    let remote = estimate();
    assert_eq!(
        remote.would_block,
        Some(BlockReason::MaterialSharingNotAllowed)
    );
    assert_eq!(remote.micro_usd_upper, None);
}

/// The models this release suggests are marked in a live list: on this computer the ones that
/// run here, never one of the same name that the server runs in the cloud.
#[tokio::test]
async fn suggested_models_are_marked_in_the_live_list() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_in(temp.path());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"models": [
            {"name": "qwen3.5:9b"},
            {"name": "qwen3.5:latest"},
            {"name": "gemma4:12b", "remote_host": "https://ollama.com:443"},
            {"name": "local-model"},
        ]})))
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
    let models = app
        .list_models(&BackendRef::Provider {
            provider_id: "ollama".into(),
        })
        .await
        .unwrap();
    let marks: Vec<(&str, bool)> = models
        .iter()
        .map(|m| (m.id.as_str(), !m.suggested_for.is_empty()))
        .collect();
    assert_eq!(
        marks,
        vec![
            ("gemma4:12b", false),
            ("local-model", false),
            ("qwen3.5:9b", true),
            ("qwen3.5:latest", true),
        ]
    );
    assert!(
        models
            .iter()
            .flat_map(|m| &m.suggested_for)
            .all(|feature| *feature == AiFeature::CourseCalendar)
    );
}

/// A `custom` server on this computer may take no key (many local servers don't): nothing goes
/// to the keychain, no key counts as missing, and its models count as in the cloud.
#[tokio::test]
async fn a_custom_server_here_may_take_no_key() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models_body()))
        .mount(&server)
        .await;
    let record = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some("  "))
        .await
        .unwrap();
    assert_eq!(record.key_last4, None);
    assert_eq!(
        secrets.get(&format!("llm:{}", record.provider_id)).unwrap(),
        None
    );
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|r| !r.headers.contains_key("authorization"))
    );
    let backend = BackendRef::Provider {
        provider_id: record.provider_id.clone(),
    };
    let status = app.ai_status().unwrap();
    let row = status
        .backends
        .iter()
        .find(|b| b.backend == backend)
        .unwrap();
    assert_eq!(row.state, BackendState::NeedsDisclosure);
    assert!(!row.problems.contains(&BackendProblem::KeyMissing));
    let doctor = app.doctor().unwrap();
    assert_eq!(doctor.ai.providers[0].key_present, None);
    let models = app.list_models(&backend).await.unwrap();
    assert!(models[0].runs_in_cloud && !models[0].price_known);
    // Its models count as in the cloud, so its note is the cloud one: accepted, it is ready
    // (what `ai use … --yes` does).
    app.set_feature_model(
        AiFeature::CourseCalendar,
        Some(ModelChoice {
            backend: backend.clone(),
            model: "local-model".into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
    let state = |app: &App| {
        app.ai_status()
            .unwrap()
            .backends
            .into_iter()
            .find(|b| b.backend == backend)
            .unwrap()
    };
    let row = state(&app);
    assert_eq!(row.state, BackendState::NeedsDisclosure);
    let cloud = row
        .cloud_disclosure
        .expect("a server here has a cloud note");
    assert!(!cloud.on_device);
    let (facts, acknowledged) = app.model_disclosure(&backend, false).unwrap();
    assert_eq!((facts.version, acknowledged), (cloud.version, false));
    app.acknowledge_model_disclosure(&backend, false, facts.version)
        .unwrap();
    let row = state(&app);
    assert_eq!(row.state, BackendState::Ready);
    assert_eq!(row.cloud_disclosure_acknowledged, Some(cloud.version));
    assert_eq!(row.disclosure_acknowledged, None);
    // A key can still be added later.
    let keyed = app
        .update_model_provider_key(&record.provider_id, KEY)
        .await
        .unwrap();
    assert_eq!(keyed.key_last4.as_deref(), Some("7731"));
    assert_eq!(
        app.doctor().unwrap().ai.providers[0].key_present,
        Some(true)
    );
}

#[tokio::test]
async fn models_and_a_test_come_from_the_provider() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_in(temp.path());
    let server = mock_server().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"ok\\\":true}\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                ),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(404).set_body_json(
            json!({"error": {"message": "model not found", "code": "model_not_found"}}),
        ))
        .mount(&server)
        .await;
    let record = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some(KEY))
        .await
        .unwrap();
    let backend = BackendRef::Provider {
        provider_id: record.provider_id.clone(),
    };
    let models = app.list_models(&backend).await.unwrap();
    assert_eq!(models[0].id, "local-model");
    // A server here other than Ollama or LM Studio can't say where it runs a model.
    assert!(!models[0].on_device && models[0].runs_in_cloud && !models[0].price_known);

    let good = app.test_model(&backend, "local-model").await.unwrap();
    assert!(good.ok, "{good:?}");
    assert_eq!(
        good.structured_output_tier,
        Some(StructuredOutputTier::NativeSchema)
    );
    let bad = app.test_model(&backend, "missing-model").await.unwrap();
    assert!(!bad.ok);
    assert_eq!(bad.error, Some(ModelErrorKind::ModelNotFound));
}

fn usage(backend: &str, feature: AiFeature, micro_usd: Option<u64>, basis: &str) -> UsageRecord {
    UsageRecord {
        at: Utc::now(),
        backend: backend.into(),
        model: "gpt-6-luna".into(),
        feature,
        input_uncached: 1000,
        cache_read: 200,
        cache_write: 0,
        output: 300,
        reasoning: Some(50),
        micro_usd,
        cost_basis: basis.into(),
        estimated: false,
        outcome: "ok".into(),
    }
}

#[tokio::test]
async fn usage_groups_runs_and_counts_only_priced_cost_toward_the_budget() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    add_cloud_openai(&app, &secrets);
    let store = Store::open(&app.db_path()).unwrap();
    for record in [
        usage(
            "provider:openai",
            AiFeature::WeeklyExplanation,
            Some(120),
            "priced",
        ),
        usage(
            "provider:openai",
            AiFeature::WeeklyExplanation,
            Some(80),
            "priced",
        ),
        usage("provider:mystery", AiFeature::StudyPlan, None, "unpriced"),
    ] {
        store.record_ai_usage(&record).unwrap();
    }
    let summary = app.usage_summary(None).unwrap();
    assert_eq!(summary.rows.len(), 2);
    let priced = summary
        .rows
        .iter()
        .find(|r| r.cost_basis == CostBasis::Priced)
        .unwrap();
    assert_eq!(priced.backend_label, "OpenAI");
    assert_eq!((priced.runs, priced.micro_usd), (2, Some(200)));
    assert_eq!(
        priced.input_tokens,
        2 * 1200,
        "totals include cached tokens"
    );
    let unpriced = summary
        .rows
        .iter()
        .find(|r| r.cost_basis == CostBasis::Unpriced)
        .unwrap();
    assert_eq!(unpriced.micro_usd, None);
    assert_eq!(summary.total_micro_usd, 200);
    assert_eq!(summary.budget.spent_micro_usd, 200);
}

/// A model without a listed price has a cost only where OpenRouter said what it charged. One run
/// without it (refused, stopped) doesn't hide the others', whichever came first, and the page's
/// total is what the budget counts.
#[test]
fn a_run_without_a_cost_hides_no_other_run_s() {
    let (free, unknown) = ("free_on_device", "unpriced");
    for (runs, basis, cost) in [
        (
            vec![(None, unknown), (Some(30), "priced"), (Some(12), "priced")],
            CostBasis::Priced,
            Some(42),
        ),
        (
            vec![(Some(30), "priced"), (None, unknown)],
            CostBasis::Priced,
            Some(30),
        ),
        // Not free altogether: one of them may have cost something.
        (
            vec![(Some(0), free), (None, unknown)],
            CostBasis::Unpriced,
            None,
        ),
        (vec![(Some(0), free)], CostBasis::FreeOnDevice, Some(0)),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (app, _) = app_in(temp.path());
        let store = Store::open(&app.db_path()).unwrap();
        let count = runs.len();
        for (micro_usd, basis) in runs {
            let feature = AiFeature::StudyPlan;
            let record = usage("provider:openrouter", feature, micro_usd, basis);
            store.record_ai_usage(&record).unwrap();
        }
        let summary = app.usage_summary(None).unwrap();
        assert_eq!(summary.rows.len(), 1);
        let row = &summary.rows[0];
        assert_eq!(row.runs as usize, count);
        assert_eq!((row.cost_basis, row.micro_usd), (basis, cost));
        assert_eq!(summary.total_micro_usd, cost.unwrap_or(0));
        assert_eq!(summary.budget.spent_micro_usd, summary.total_micro_usd);
    }
}

#[tokio::test]
async fn removing_all_ai_data_takes_keys_settings_and_the_backup_too() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    let backend = add_cloud_openai(&app, &secrets);
    app.set_monthly_budget(Some(42)).unwrap();
    let version = app.ai_status().unwrap().backends[0].disclosure.version;
    app.acknowledge_ai_disclosure(&backend, version).unwrap();
    Store::open(&app.db_path())
        .unwrap()
        .record_ai_usage(&usage(
            "provider:openai",
            AiFeature::StudyPlan,
            Some(5),
            "priced",
        ))
        .unwrap();
    let backup = pagelamp_core::store::backup_path(&app.db_path(), 3);
    std::fs::write(&backup, b"demo copy").unwrap();

    let report = app.remove_all_ai_data().unwrap();
    assert_eq!(
        (report.providers_removed, report.usage_rows_removed),
        (1, 1)
    );
    assert!(report.backup_removed);
    assert!(!backup.exists());
    assert_eq!(secrets.get("llm:openai").unwrap(), None);
    let status = app.ai_status().unwrap();
    assert!(status.providers.is_empty() && status.backends.is_empty());
    assert_eq!(
        status.budget.monthly_micro_usd,
        Some(5_000_000),
        "back to the default"
    );
    assert!(!app.remove_all_ai_data().unwrap().backup_removed);
}

/// What the AI wrote and the models' names don't stay in the database's files either, where
/// SQLite keeps copies of rows it moved or replaced.
#[test]
fn removing_all_ai_data_leaves_none_of_it_in_the_database_s_files() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    add_cloud_openai(&app, &secrets);
    seed_course(&app);
    let store = Store::open(&app.db_path()).unwrap();
    // Runs that replace each other, as readings do, with answers of many sizes.
    for round in 0..5 {
        for week in 0..20_u32 {
            let quote = "quotecanary ".repeat(10 + 30 * week as usize + round);
            store
                .record_generation(&GenerationRecord {
                    id: format!("gen-{week}"),
                    feature: AiFeature::CourseCalendar,
                    course_id: Some(COURSE.into()),
                    week: Some(week),
                    backend: "provider:openai".into(),
                    model: "modelcanary".into(),
                    status: GenerationStatus::Accepted,
                    created_at: Utc::now(),
                    prompt_version: 1,
                    output_json: Some(json!({ "quote": quote }).to_string()),
                    summary_json: None,
                    error_kind: None,
                    week_starts_on: None,
                })
                .unwrap();
            let record = usage("provider:openai", AiFeature::StudyPlan, Some(5), "priced");
            let model = "modelcanary".into();
            store
                .record_ai_usage(&UsageRecord { model, ..record })
                .unwrap();
        }
    }
    drop(store);
    let left = |word: &str| -> usize {
        ["pagelamp.db", "pagelamp.db-wal"]
            .iter()
            .filter_map(|file| std::fs::read(app.data_dir().join(file)).ok())
            .map(|bytes| String::from_utf8_lossy(&bytes).matches(word).count())
            .sum()
    };
    assert!(left("quotecanary") > 100 && left("modelcanary") > 100);
    assert!(left("Stomata") > 0);

    app.remove_all_ai_data().unwrap();
    assert_eq!((left("quotecanary"), left("modelcanary")), (0, 0));
    assert!(left("Stomata") > 0, "the course's own text stays");
}

/// Counts every keychain access.
#[derive(Default)]
struct Tripwire(std::sync::atomic::AtomicUsize);

impl SecretBackend for Tripwire {
    fn get(&self, _: &str) -> pagelamp_core::Result<Option<String>> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(None)
    }
    fn set(&self, _: &str, _: &str) -> pagelamp_core::Result<()> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
    fn delete(&self, _: &str) -> pagelamp_core::Result<()> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn local_work_and_keyless_providers_never_touch_the_keychain() {
    let temp = tempfile::tempdir().unwrap();
    let tripwire = Arc::new(Tripwire::default());
    let app = App::open_at_with_secrets(temp.path().join("data"), tripwire.clone()).unwrap();
    seed_course(&app);
    let store = Store::open(&app.db_path()).unwrap();
    for (id, preset, wire, url) in [
        (
            "openai",
            "openai",
            "openai_responses",
            "https://api.openai.com/v1",
        ),
        (
            "lm_studio",
            "lm_studio",
            "openai_chat",
            "http://127.0.0.1:1234/v1",
        ),
    ] {
        store
            .insert_model_provider(&ProviderRow {
                id: id.into(),
                preset: preset.into(),
                label: id.into(),
                wire: wire.into(),
                base_url: url.into(),
                created_at: Utc::now().trunc_subsecs(0),
                last_probe_json: None,
            })
            .unwrap();
    }
    let request = EstimateRequest::WeeklyExplanation {
        course: "DEMO101".into(),
        week: Some(3),
        include: Vec::new(),
    };
    // Routing, acknowledgements and estimates are local, even for a provider with a key.
    for id in ["openai", "lm_studio"] {
        let backend = BackendRef::Provider {
            provider_id: id.into(),
        };
        app.set_feature_model(
            AiFeature::WeeklyExplanation,
            Some(ModelChoice {
                backend: backend.clone(),
                model: "gpt-6-luna".into(),
                effort: Effort::Lowest,
            }),
        )
        .unwrap();
        app.acknowledge_unpriced_model(&backend, "gpt-6-luna")
            .unwrap();
        app.estimate_generation(&request).unwrap();
    }
    assert_eq!(tripwire.0.load(std::sync::atomic::Ordering::SeqCst), 0);
    // A provider without a key: its status and removal don't either.
    app.ai_status().unwrap();
    app.remove_model_provider("lm_studio").unwrap();
    assert_eq!(
        tripwire.0.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "only openai's key was read"
    );
    // Removing everything deletes only the keys that exist: openai's, before its row goes
    // and once more after (a key an update stored meanwhile goes too).
    app.remove_all_ai_data().unwrap();
    assert_eq!(tripwire.0.load(std::sync::atomic::Ordering::SeqCst), 3);
}

#[tokio::test]
async fn a_local_app_on_another_computer_is_disclosed_as_leaving_this_one() {
    use pagelamp_app::ai::{CostKind, RetentionFact, TrainingFact};
    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_in(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    for (id, url) in [
        ("here", "http://127.0.0.1:1234/v1"),
        ("there", "https://llm.example.invalid/v1"),
    ] {
        store
            .insert_model_provider(&ProviderRow {
                id: id.into(),
                preset: "lm_studio".into(),
                label: "LM Studio".into(),
                wire: "openai_chat".into(),
                base_url: url.into(),
                created_at: Utc::now().trunc_subsecs(0),
                last_probe_json: None,
            })
            .unwrap();
    }
    let status = app.ai_status().unwrap();
    let facts = |id: &str| {
        status
            .backends
            .iter()
            .find(|b| {
                b.backend
                    == BackendRef::Provider {
                        provider_id: id.into(),
                    }
            })
            .unwrap()
            .disclosure
            .clone()
    };
    let here = facts("here");
    assert!(here.on_device);
    assert_eq!(
        (here.retention, here.training, here.cost),
        (
            RetentionFact::OnDevice,
            TrainingFact::NoTraining,
            CostKind::FreeOnDevice
        )
    );
    // The gate treats it as cloud (question (b)), and so does the disclosure.
    let there = facts("there");
    assert!(!there.on_device);
    assert_eq!(
        (there.retention, there.training, there.cost),
        (
            RetentionFact::ProviderTerms,
            TrainingFact::Unknown,
            CostKind::SelfHosted
        )
    );
}

#[tokio::test]
async fn doctor_says_which_keys_are_there_and_which_local_servers_answer_but_never_more() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    // A server on this computer that accepts connections, and a port where nothing listens.
    let listening = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let open_port = listening.local_addr().unwrap().port();
    let closed_port = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    let store = Store::open(&app.db_path()).unwrap();
    for (id, preset, wire, url) in [
        (
            "openai",
            "openai",
            "openai_responses",
            "https://api.openai.com/v1".to_string(),
        ),
        (
            "anthropic",
            "anthropic",
            "anthropic_messages",
            "https://api.anthropic.com".to_string(),
        ),
        (
            "lm_studio-1",
            "lm_studio",
            "openai_chat",
            format!("http://127.0.0.1:{open_port}/v1"),
        ),
        (
            "ollama-1",
            "ollama",
            "ollama_native",
            format!("http://127.0.0.1:{closed_port}"),
        ),
    ] {
        store
            .insert_model_provider(&ProviderRow {
                id: id.into(),
                preset: preset.into(),
                label: id.into(),
                wire: wire.into(),
                base_url: url,
                created_at: Utc::now().trunc_subsecs(0),
                last_probe_json: None,
            })
            .unwrap();
    }
    secrets.set("llm:openai", KEY).unwrap();

    let doctor = app.doctor().unwrap();
    let check = |preset: &str| {
        doctor
            .ai
            .providers
            .iter()
            .find(|p| p.preset == preset)
            .unwrap()
            .clone()
    };
    let openai = check("openai");
    assert_eq!(
        (openai.key_present, openai.on_device, openai.reachable),
        (Some(true), false, None)
    );
    assert_eq!(check("anthropic").key_present, Some(false));
    let lm_studio = check("lm_studio");
    assert_eq!(
        (
            lm_studio.key_present,
            lm_studio.on_device,
            lm_studio.reachable
        ),
        (None, true, Some(true))
    );
    assert_eq!(check("ollama").reachable, Some(false));
    // Whether the usual Ollama and LM Studio ports answer depends on this computer.
    let kinds: Vec<_> = doctor
        .ai
        .local_servers
        .iter()
        .map(|s| (s.kind, s.preset.as_str(), s.provider_id.as_deref()))
        .collect();
    // No provider ids in doctor, although both servers were added.
    assert_eq!(
        kinds,
        [
            (LocalServerKind::Ollama, "ollama", None),
            (LocalServerKind::LmStudio, "lm_studio", None)
        ]
    );

    let report = app.diagnostic_report().unwrap();
    assert!(report.contains("- AI providers: "), "{report}");
    assert!(report.contains("openai (key present)"), "{report}");
    assert!(report.contains("anthropic (key MISSING)"), "{report}");
    assert!(
        report.contains("lm_studio (on this computer, running)"),
        "{report}"
    );
    for secret in ["canary7731", &open_port.to_string(), "lm_studio-1"] {
        assert!(!report.contains(secret), "{secret} in the report");
    }
    let json = serde_json::to_string(&doctor).unwrap();
    assert!(!json.contains("canary7731") && !json.contains(&format!(":{open_port}")));
    assert!(!json.contains("lm_studio-1") && !json.contains("ollama-1"));
    drop(listening);
}

#[tokio::test]
async fn a_local_server_names_its_preset_and_the_provider_already_added_for_it() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _secrets) = app_in(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    for (id, preset, wire, url) in [
        // Ollama at its usual address, written another way.
        (
            "ollama-1",
            "ollama",
            "ollama_native",
            "http://localhost:11434/",
        ),
        // LM Studio on another port: not the server at the usual one.
        (
            "lm_studio-1",
            "lm_studio",
            "openai_chat",
            "http://127.0.0.1:1235/v1",
        ),
        // Another preset at LM Studio's usual address isn't LM Studio.
        (
            "custom-1",
            "custom",
            "openai_chat",
            "http://127.0.0.1:1234/v1",
        ),
    ] {
        store
            .insert_model_provider(&ProviderRow {
                id: id.into(),
                preset: preset.into(),
                label: id.into(),
                wire: wire.into(),
                base_url: url.into(),
                created_at: Utc::now().trunc_subsecs(0),
                last_probe_json: None,
            })
            .unwrap();
    }

    // Whether the usual ports answer depends on this computer; what was added doesn't.
    let servers = app.detect_local_servers().await.unwrap();
    let found: Vec<_> = servers
        .iter()
        .map(|s| (s.kind, s.preset.as_str(), s.provider_id.as_deref()))
        .collect();
    assert_eq!(
        found,
        [
            (LocalServerKind::Ollama, "ollama", Some("ollama-1")),
            (LocalServerKind::LmStudio, "lm_studio", None)
        ]
    );
}

/// A keychain that can't be reached (no Secret Service, no default keychain).
struct NoKeychain;

impl SecretBackend for NoKeychain {
    fn get(&self, _: &str) -> pagelamp_core::Result<Option<String>> {
        Err(pagelamp_core::Error::Secret("no keychain".into()))
    }
    fn set(&self, _: &str, _: &str) -> pagelamp_core::Result<()> {
        Err(pagelamp_core::Error::Secret("no keychain".into()))
    }
    fn delete(&self, _: &str) -> pagelamp_core::Result<()> {
        Err(pagelamp_core::Error::Secret("no keychain".into()))
    }
}

/// Without a keychain, a custom server here works without a key and can be removed; a
/// provider that needs a key still stops at the keychain.
#[tokio::test]
async fn a_keyless_server_here_needs_no_keychain() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(NoKeychain)).unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models_body()))
        .mount(&server)
        .await;
    let record = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), None)
        .await
        .unwrap();
    let backend = BackendRef::Provider {
        provider_id: record.provider_id.clone(),
    };
    assert_eq!(app.ai_status().unwrap().backends.len(), 1);
    assert_eq!(
        app.list_models(&backend).await.unwrap()[0].id,
        "local-model"
    );
    app.remove_model_provider(&record.provider_id).unwrap();
    assert!(app.ai_status().unwrap().providers.is_empty());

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
    assert!(app.ai_status().is_err());
    // Its key can't be deleted: nothing is removed, so it can be tried again.
    let err = app.remove_model_provider("openai").unwrap_err();
    assert!(err.message.contains("llm:openai"), "{}", err.message);
    assert!(
        Store::open(&app.db_path())
            .unwrap()
            .model_provider("openai")
            .unwrap()
            .is_some()
    );
}

/// A keychain that keeps keys but won't delete them (locked, or access refused).
#[derive(Default)]
struct StuckKeychain(MemorySecrets);

impl SecretBackend for StuckKeychain {
    fn get(&self, id: &str) -> pagelamp_core::Result<Option<String>> {
        self.0.get(id)
    }
    fn set(&self, id: &str, secret: &str) -> pagelamp_core::Result<()> {
        self.0.set(id, secret)
    }
    fn delete(&self, _: &str) -> pagelamp_core::Result<()> {
        Err(pagelamp_core::Error::Secret("access refused".into()))
    }
}

/// A key the keychain won't delete is never left behind: removing its provider changes
/// nothing and says the key is still there; removing all AI data keeps that provider and its
/// key, names it, and takes the rest.
#[tokio::test]
async fn a_key_the_keychain_wont_delete_keeps_its_provider() {
    let temp = tempfile::tempdir().unwrap();
    let keychain = Arc::new(StuckKeychain::default());
    let app = App::open_at_with_secrets(temp.path().join("data"), keychain.clone()).unwrap();
    let server = mock_server().await;
    // A custom server here, added with a key: that key must go with it too.
    let record = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some(KEY))
        .await
        .unwrap();
    let account = format!("llm:{}", record.provider_id);
    let err = app.remove_model_provider(&record.provider_id).unwrap_err();
    assert!(err.message.contains(&account), "{}", err.message);
    assert_eq!(app.ai_status().unwrap().providers.len(), 1);
    assert_eq!(keychain.get(&account).unwrap().as_deref(), Some(KEY));

    // A second provider, keyless: removing all takes it and leaves the stuck one, named.
    let keyless = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models_body()))
        .mount(&keyless)
        .await;
    app.add_model_provider("custom", Some(&format!("{}/v1", keyless.uri())), None)
        .await
        .unwrap();
    let err = app.remove_all_ai_data().unwrap_err();
    assert!(
        err.message.contains("Removed 1 provider(s)"),
        "{}",
        err.message
    );
    assert!(
        err.message.contains(&format!("`{account}`")),
        "{}",
        err.message
    );
    let left: Vec<String> = app
        .ai_status()
        .unwrap()
        .providers
        .into_iter()
        .map(|p| p.provider_id)
        .collect();
    assert_eq!(left, vec![record.provider_id.clone()]);
    assert_eq!(keychain.get(&account).unwrap().as_deref(), Some(KEY));
}

/// A provider added without a key never uses a key that an earlier provider at the same
/// address left in the keychain, and adding it clears that entry.
#[tokio::test]
async fn an_old_key_at_the_same_address_doesn_t_come_back() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models_body()))
        .mount(&server)
        .await;
    let url = format!("{}/v1", server.uri());
    let first = app
        .add_model_provider("custom", Some(&url), Some(KEY))
        .await
        .unwrap();
    // The row goes, the key stays (as a removal that failed halfway once could leave it).
    Store::open(&app.db_path())
        .unwrap()
        .delete_model_provider(&first.provider_id)
        .unwrap();
    let account = format!("llm:{}", first.provider_id);
    assert!(secrets.get(&account).unwrap().is_some());
    let again = app
        .add_model_provider("custom", Some(&url), None)
        .await
        .unwrap();
    assert_eq!(again.provider_id, first.provider_id);
    assert_eq!(again.key_last4, None);
    assert_eq!(secrets.get(&account).unwrap(), None);
    // Even if the entry were back, it isn't read: the list goes without a key.
    secrets.set(&account, KEY).unwrap();
    let backend = BackendRef::Provider {
        provider_id: again.provider_id.clone(),
    };
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models_body()))
        .mount(&server)
        .await;
    app.list_models(&backend).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|r| !r.headers.contains_key("authorization"))
    );
    assert_eq!(app.ai_status().unwrap().providers[0].key_last4, None);
    // A key set later is used, and removing the provider deletes it.
    app.update_model_provider_key(&again.provider_id, KEY)
        .await
        .unwrap();
    assert_eq!(
        app.ai_status().unwrap().providers[0].key_last4.as_deref(),
        Some("7731")
    );
    app.remove_model_provider(&again.provider_id).unwrap();
    assert_eq!(secrets.get(&account).unwrap(), None);
}

/// The keychain entry of a custom server here added without a key, as the keychain holds it.
async fn keyless_with_an_entry(app: &App, keychain: &StuckKeychain) -> (String, String) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models_body()))
        .mount(&server)
        .await;
    let record = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), None)
        .await
        .unwrap();
    let account = format!("llm:{}", record.provider_id);
    // An entry that got there anyway (another tool, an old version): it is never read.
    keychain.0.set(&account, KEY).unwrap();
    (record.provider_id, account)
}

/// A provider added without a key is still looked for in the keychain when it goes: an entry
/// the keychain holds and won't delete stops the removal (single and all), as for any other.
#[tokio::test]
async fn removing_a_keyless_provider_still_clears_its_keychain_entry() {
    let temp = tempfile::tempdir().unwrap();
    let keychain = Arc::new(StuckKeychain::default());
    let app = App::open_at_with_secrets(temp.path().join("data"), keychain.clone()).unwrap();
    let (id, account) = keyless_with_an_entry(&app, &keychain).await;
    let err = app.remove_model_provider(&id).unwrap_err();
    assert!(err.message.contains(&account), "{}", err.message);
    assert_eq!(app.ai_status().unwrap().providers.len(), 1);
    let err = app.remove_all_ai_data().unwrap_err();
    assert!(err.message.contains(&account), "{}", err.message);
    // Kept, it stays keyless: the entry it never used still isn't read.
    let kept = app.ai_status().unwrap().providers;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].key_last4, None);
    // Once the entry is gone, it goes.
    keychain.0.delete(&account).unwrap();
    app.remove_model_provider(&id).unwrap();
    assert!(app.ai_status().unwrap().providers.is_empty());
}

/// Adding a server here without a key where the keychain provably holds an earlier key for
/// that address, and won't delete it, adds nothing and says so.
#[tokio::test]
async fn an_earlier_key_the_keychain_wont_delete_stops_a_keyless_add() {
    let temp = tempfile::tempdir().unwrap();
    let keychain = Arc::new(StuckKeychain::default());
    let app = App::open_at_with_secrets(temp.path().join("data"), keychain.clone()).unwrap();
    let server = mock_server().await;
    let url = format!("{}/v1", server.uri());
    let first = app
        .add_model_provider("custom", Some(&url), Some(KEY))
        .await
        .unwrap();
    Store::open(&app.db_path())
        .unwrap()
        .delete_model_provider(&first.provider_id)
        .unwrap();
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models_body()))
        .mount(&server)
        .await;
    let err = app
        .add_model_provider("custom", Some(&url), None)
        .await
        .unwrap_err();
    assert!(
        err.message.contains(&format!("llm:{}", first.provider_id)),
        "{}",
        err.message
    );
    assert!(app.ai_status().unwrap().providers.is_empty());
}

/// Setting a key on a keyless provider: if the keychain doesn't take it, the provider stays
/// keyless (it still works and goes without a keychain); adding a provider with a key at an
/// address once keyless leaves no stale keyless mark.
#[tokio::test]
async fn the_keyless_mark_follows_the_key() {
    let temp = tempfile::tempdir().unwrap();
    let app = App::open_at_with_secrets(temp.path().join("data"), Arc::new(NoKeychain)).unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models_body()))
        .mount(&server)
        .await;
    let record = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), None)
        .await
        .unwrap();
    assert!(
        app.update_model_provider_key(&record.provider_id, KEY)
            .await
            .is_err()
    );
    assert_eq!(app.ai_status().unwrap().providers.len(), 1);
    app.remove_model_provider(&record.provider_id).unwrap();

    let temp = tempfile::tempdir().unwrap();
    let (app, _) = app_in(temp.path());
    let keyed = mock_server().await;
    let url = format!("{}/v1", keyed.uri());
    let id = app
        .add_model_provider("custom", Some(&url), Some(KEY))
        .await
        .unwrap()
        .provider_id;
    // A stale mark for this id (a removal that stopped halfway once could leave one).
    let store = Store::open(&app.db_path()).unwrap();
    store.delete_model_provider(&id).unwrap();
    store
        .set_setting(
            "ai.keyless_providers",
            &std::collections::BTreeSet::from([id.clone()]),
        )
        .unwrap();
    app.add_model_provider("custom", Some(&url), Some(KEY))
        .await
        .unwrap();
    let marks: std::collections::BTreeSet<String> = store
        .setting("ai.keyless_providers")
        .unwrap()
        .unwrap_or_default();
    assert!(!marks.contains(&id), "{marks:?}");
    assert_eq!(
        app.ai_status().unwrap().providers[0].key_last4.as_deref(),
        Some("7731")
    );
}

/// The doctor doesn't read the keychain for a provider added without a key: no key is used,
/// whatever an entry there holds.
#[tokio::test]
async fn the_doctor_reads_no_key_of_a_keyless_provider() {
    let temp = tempfile::tempdir().unwrap();
    let keychain = Arc::new(StuckKeychain::default());
    let app = App::open_at_with_secrets(temp.path().join("data"), keychain.clone()).unwrap();
    keyless_with_an_entry(&app, &keychain).await;
    assert_eq!(app.doctor().unwrap().ai.providers[0].key_present, None);
}

/// A keychain that, on its first delete, lets another process add a provider with its key (as
/// `ai add` running next to "remove all" would).
#[derive(Default)]
struct AddsDuringRemoval {
    keys: MemorySecrets,
    db: std::sync::Mutex<Option<std::path::PathBuf>>,
    added: std::sync::atomic::AtomicBool,
}

impl SecretBackend for AddsDuringRemoval {
    fn get(&self, id: &str) -> pagelamp_core::Result<Option<String>> {
        self.keys.get(id)
    }
    fn set(&self, id: &str, secret: &str) -> pagelamp_core::Result<()> {
        self.keys.set(id, secret)
    }
    fn delete(&self, id: &str) -> pagelamp_core::Result<()> {
        if !self.added.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let db = self.db.lock().unwrap().clone().unwrap();
            self.keys.set("llm:anthropic", KEY)?;
            Store::open(&db)
                .unwrap()
                .insert_model_provider(&ProviderRow {
                    id: "anthropic".into(),
                    preset: "anthropic".into(),
                    label: "Anthropic".into(),
                    wire: "anthropic_messages".into(),
                    base_url: "https://api.anthropic.com".into(),
                    created_at: Utc::now().trunc_subsecs(0),
                    last_probe_json: None,
                })?;
        }
        self.keys.delete(id)
    }
}

/// A provider added while "remove all" runs isn't removed without its key: it stays, key and
/// all, and the removal says so.
#[tokio::test]
async fn a_provider_added_during_remove_all_stays_with_its_key() {
    let temp = tempfile::tempdir().unwrap();
    let keychain = Arc::new(AddsDuringRemoval::default());
    let app = App::open_at_with_secrets(temp.path().join("data"), keychain.clone()).unwrap();
    *keychain.db.lock().unwrap() = Some(app.db_path());
    add_cloud_openai(&app, &keychain.keys);
    let err = app.remove_all_ai_data().unwrap_err();
    assert!(
        err.message.contains("Removed 1 provider(s)"),
        "{}",
        err.message
    );
    assert!(
        err.message.contains("anthropic was added while this ran"),
        "{}",
        err.message
    );
    let left: Vec<String> = app
        .ai_status()
        .unwrap()
        .providers
        .into_iter()
        .map(|p| p.provider_id)
        .collect();
    assert_eq!(left, vec!["anthropic".to_string()]);
    assert_eq!(
        keychain.keys.get("llm:anthropic").unwrap().as_deref(),
        Some(KEY)
    );
    assert_eq!(keychain.keys.get("llm:openai").unwrap(), None);
}

/// A provider removed while its new key is being checked takes that key with it: the update
/// fails and no key is left behind.
#[tokio::test]
async fn a_key_set_while_its_provider_goes_doesn_t_stay() {
    let temp = tempfile::tempdir().unwrap();
    let (app, secrets) = app_in(temp.path());
    let server = mock_server().await;
    let record = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some(KEY))
        .await
        .unwrap();
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(models_body())
                .set_delay(std::time::Duration::from_millis(1500)),
        )
        .mount(&server)
        .await;
    let update = {
        let (app, id) = (app.clone(), record.provider_id.clone());
        tokio::spawn(async move {
            app.update_model_provider_key(&id, "sk-demo-new-key-0042")
                .await
        })
    };
    while server.received_requests().await.unwrap().is_empty() {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    app.remove_model_provider(&record.provider_id).unwrap();
    let err = update.await.unwrap().unwrap_err();
    assert_eq!(err.kind, AppErrorKind::NotFound);
    assert_eq!(
        secrets.get(&format!("llm:{}", record.provider_id)).unwrap(),
        None
    );
}

type DeleteHook = Box<dyn FnOnce(&str) + Send>;
type SetHook = Box<dyn FnOnce() + Send>;

/// A keychain that stages races: after its `n`-th delete it runs a hook (given the account it
/// deleted first), after a set another, and from `stuck` on it refuses deletes.
#[derive(Default)]
struct RaceKeychain {
    keys: MemorySecrets,
    deletes: std::sync::Mutex<Vec<String>>,
    on_delete: std::sync::Mutex<Option<(usize, DeleteHook)>>,
    on_set: std::sync::Mutex<Option<SetHook>>,
    stuck: std::sync::atomic::AtomicBool,
}

impl SecretBackend for RaceKeychain {
    fn get(&self, id: &str) -> pagelamp_core::Result<Option<String>> {
        self.keys.get(id)
    }
    fn set(&self, id: &str, secret: &str) -> pagelamp_core::Result<()> {
        self.keys.set(id, secret)?;
        let hook = self.on_set.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
        Ok(())
    }
    fn delete(&self, id: &str) -> pagelamp_core::Result<()> {
        if self.stuck.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(pagelamp_core::Error::Secret("access refused".into()));
        }
        self.keys.delete(id)?;
        let first = {
            let mut deletes = self.deletes.lock().unwrap();
            deletes.push(id.to_string());
            let due = self
                .on_delete
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|(n, _)| *n == deletes.len());
            due.then(|| deletes[0].clone())
        };
        if let Some(first) = first {
            let (_, hook) = self.on_delete.lock().unwrap().take().unwrap();
            hook(&first);
        }
        Ok(())
    }
}

/// A custom server on this computer that lists one model and takes any key.
async fn any_key_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models_body()))
        .mount(&server)
        .await;
    server
}

const NEW_KEY: &str = "sk-demo-new-key-0042";

/// An update-key that lands while "remove all" deletes keys (after the provider's key went,
/// before its row does) succeeds, and still leaves no key behind: the removal deletes each
/// removed provider's key once more after the rows are gone.
#[test]
fn a_key_set_during_remove_all_doesn_t_stay() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let keychain = Arc::new(RaceKeychain::default());
    let app = App::open_at_with_secrets(temp.path().join("data"), keychain.clone()).unwrap();
    let (_one, _two, ids) = runtime.block_on(async {
        let (one, two) = (any_key_server().await, any_key_server().await);
        let mut ids = Vec::new();
        for server in [&one, &two] {
            let record = app
                .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some(KEY))
                .await
                .unwrap();
            ids.push(record.provider_id);
        }
        (one, two, ids)
    });
    let (updater, handle) = (app.clone(), runtime.handle().clone());
    *keychain.on_delete.lock().unwrap() = Some((
        2,
        Box::new(move |first: &str| {
            let id = first.trim_start_matches("llm:").to_string();
            handle
                .block_on(updater.update_model_provider_key(&id, NEW_KEY))
                .unwrap();
        }),
    ));
    app.remove_all_ai_data().unwrap();
    for id in &ids {
        assert_eq!(keychain.keys.get(&format!("llm:{id}")).unwrap(), None);
    }
}

/// The same for one provider's removal: an update-key between its key's delete and its row's
/// leaves no key.
#[test]
fn a_key_set_during_a_removal_doesn_t_stay() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let keychain = Arc::new(RaceKeychain::default());
    let app = App::open_at_with_secrets(temp.path().join("data"), keychain.clone()).unwrap();
    let (_server, id) = runtime.block_on(async {
        let server = any_key_server().await;
        let record = app
            .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some(KEY))
            .await
            .unwrap();
        (server, record.provider_id)
    });
    let (updater, handle) = (app.clone(), runtime.handle().clone());
    *keychain.on_delete.lock().unwrap() = Some((
        1,
        Box::new(move |first: &str| {
            let id = first.trim_start_matches("llm:").to_string();
            handle
                .block_on(updater.update_model_provider_key(&id, NEW_KEY))
                .unwrap();
        }),
    ));
    app.remove_model_provider(&id).unwrap();
    assert_eq!(keychain.keys.get(&format!("llm:{id}")).unwrap(), None);
    assert!(app.ai_status().unwrap().providers.is_empty());
}

/// A store that fails after the new key is stored: the update says the key is stored and in
/// use, not just that it failed.
#[tokio::test]
async fn a_failed_update_says_the_new_key_is_in_use() {
    let temp = tempfile::tempdir().unwrap();
    let keychain = Arc::new(RaceKeychain::default());
    let app = App::open_at_with_secrets(temp.path().join("data"), keychain.clone()).unwrap();
    let server = any_key_server().await;
    let record = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some(KEY))
        .await
        .unwrap();
    let db = app.db_path();
    *keychain.on_set.lock().unwrap() = Some(Box::new(move || {
        Store::open(&db)
            .unwrap()
            .conn()
            .execute_batch("ALTER TABLE model_providers RENAME TO model_providers_away;")
            .unwrap();
    }));
    let err = app
        .update_model_provider_key(&record.provider_id, NEW_KEY)
        .await
        .unwrap_err();
    assert!(
        err.message.contains(&format!(
            "stored in the keychain under `llm:{}` and replaces the old one",
            record.provider_id
        )),
        "{}",
        err.message
    );
    assert_eq!(
        keychain
            .keys
            .get(&format!("llm:{}", record.provider_id))
            .unwrap()
            .as_deref(),
        Some(NEW_KEY)
    );
}

/// A provider removed while its new key is checked, and a keychain that then won't delete
/// that key: the update says so and where the key is, without "try again".
#[tokio::test]
async fn a_new_key_that_outlives_its_provider_is_named() {
    let temp = tempfile::tempdir().unwrap();
    let keychain = Arc::new(RaceKeychain::default());
    let app = App::open_at_with_secrets(temp.path().join("data"), keychain.clone()).unwrap();
    let server = any_key_server().await;
    let record = app
        .add_model_provider("custom", Some(&format!("{}/v1", server.uri())), Some(KEY))
        .await
        .unwrap();
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(models_body())
                .set_delay(std::time::Duration::from_millis(1500)),
        )
        .mount(&server)
        .await;
    let stuck = keychain.clone();
    *keychain.on_set.lock().unwrap() = Some(Box::new(move || {
        stuck.stuck.store(true, std::sync::atomic::Ordering::SeqCst);
    }));
    let update = {
        let (app, id) = (app.clone(), record.provider_id.clone());
        tokio::spawn(async move { app.update_model_provider_key(&id, NEW_KEY).await })
    };
    while server.received_requests().await.unwrap().is_empty() {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    app.remove_model_provider(&record.provider_id).unwrap();
    let err = update.await.unwrap().unwrap_err();
    assert!(
        err.message
            .contains("was removed while the new key was being checked"),
        "{}",
        err.message
    );
    assert!(
        err.message
            .contains(&format!("is still under `llm:{}`", record.provider_id)),
        "{}",
        err.message
    );
    assert!(!err.message.contains("try again"), "{}", err.message);
}
