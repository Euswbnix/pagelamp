//! Study plans PageLamp writes itself (model-access design §5.1) through the facade: a draft
//! from a local mock model, the scheduler's dates, the graded-work filter, accepting and
//! ticking items, and the policy golden (structure only; hidden and inactive courses left out).
//! Synthetic data only.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, SubsecRound, TimeDelta, Utc};
use pagelamp_app::ai::{
    BackendRef, CostBasis, EstimateRequest, GenEvent, GeneratedStudyPlan, ModelChoice,
    PlanWarningCode, StudyPlanRequest,
};
use pagelamp_app::{ActivityKind, App, AppErrorKind, DayOfWeek};
use pagelamp_core::ai::{
    AiFeature, BlockReason, Effort, MaterialSharing, ModelErrorKind, ProviderRow,
};
use pagelamp_core::model::*;
use pagelamp_core::secrets::MemorySecrets;
use pagelamp_core::store::{GenerationStatus, Store};
use pagelamp_core::views::AsOf;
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
    let today = Local::now().date_naive();
    today - TimeDelta::days(i64::from(today.weekday().num_days_from_monday()) + 14)
}

/// DEMO101 readable, DEMO202 prohibited, DEMO303 turned off, DEMO404 hidden (all teaching
/// now), DEMO505 ended long ago. Each has a week-3 material whose text holds a secret word.
fn app_with_courses(dir: &std::path::Path) -> App {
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
    for (external, start, end) in [
        ("101", week_three_start(), day(90)),
        ("202", week_three_start(), day(90)),
        ("303", week_three_start(), day(90)),
        ("404", week_three_start(), day(90)),
        ("505", day(-400), day(-300)),
    ] {
        let id = course_id(external);
        store
            .upsert_course(&CourseUpsert {
                id: id.clone(),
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
        let material = format!("{SOURCE}/file/{external}");
        store
            .upsert_material(&MaterialUpsert {
                id: material.clone(),
                course_id: id.clone(),
                module_id: None,
                kind: MaterialKind::File,
                title: format!("Week 3 slides {external}"),
                url: None,
                local_path: None,
                mime: None,
                published_at: None,
                week_hint: Some(3),
            })
            .unwrap();
        store
            .set_text_state(&material, TextStatus::Ok, None, Some("h"))
            .unwrap();
        store
            .replace_chunks(
                &material,
                &[Chunk {
                    material_id: material.clone(),
                    ord: 0,
                    locator: None,
                    text: format!("Stomata secret {external}"),
                }],
            )
            .unwrap();
    }
    store
        .replace_events(
            SOURCE,
            &[Event {
                id: format!("{SOURCE}/assignment/1"),
                source_id: SOURCE.into(),
                course_id: Some(course_id("202")),
                kind: EventKind::AssignmentDue,
                title: "A2".into(),
                starts_at: None,
                ends_at: None,
                due_at: Some(Utc::now() + TimeDelta::days(5)),
                url: None,
                updated_at: Utc::now(),
                course_hint: None,
            }],
        )
        .unwrap();
    drop(store);
    app.set_course_policy("DEMO202", AiPolicy::Prohibited, None)
        .unwrap();
    app.set_course_ai_access("DEMO303", false).unwrap();
    app.set_course_hidden("DEMO404", true).unwrap();
    app
}

/// A model on this computer (an Ollama mock), chosen for study plans and disclosed.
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
    app.set_feature_model(
        AiFeature::StudyPlan,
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
    server
}

/// Ollama's streamed answer carrying `answer` as the JSON text.
fn answer(answer: &serde_json::Value) -> ResponseTemplate {
    let lines = [
        json!({"model": "local-model", "created_at": "2026-09-29T10:00:00Z",
               "message": {"role": "assistant", "content": answer.to_string()}, "done": false}),
        json!({"model": "local-model", "created_at": "2026-09-29T10:00:01Z",
               "message": {"role": "assistant", "content": ""}, "done": true,
               "done_reason": "stop", "prompt_eval_count": 700, "eval_count": 90}),
    ];
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    ResponseTemplate::new(200)
        .insert_header("content-type", "application/x-ndjson")
        .set_body_string(body)
}

fn task(
    course: Option<&str>,
    kind: &str,
    title: &str,
    materials: &[&str],
    latest: i64,
) -> serde_json::Value {
    json!({
        "course_id": course.map(course_id),
        "kind": kind,
        "title": title,
        "description": null,
        "material_ids": materials,
        "minutes": 60,
        "priority": "normal",
        "earliest": null,
        "latest": day(latest).to_string(),
    })
}

fn tasks() -> serde_json::Value {
    json!({"tasks": [
        task(Some("101"), "read", "Re-read the week 3 slides", &[&format!("{SOURCE}/file/101"), "made-up"], 5),
        task(Some("202"), "prepare_deadline", "Write A2's answers", &[], 4),
        task(Some("202"), "review", "Review week 3 before A2", &[], 4),
        task(None, "review", "Review this week's notes", &[], 6),
    ]})
}

fn collect() -> (Arc<Mutex<Vec<GenEvent>>>, impl Fn(GenEvent) + Send + Sync) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    (events, move |event| sink.lock().unwrap().push(event))
}

/// The model is told what it can't know (the day, the plan's days, the hours and days off the
/// scheduler goes by) and writes in the app's language; what it is asked to focus on is sent,
/// and the estimate before the click counts it all.
#[tokio::test]
async fn a_plan_s_prompt_has_the_day_the_time_and_the_app_s_language() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    let mut own = task(Some("202"), "prepare_deadline", "独立完成 A2", &[], 5);
    own["description"] = json!("先读题。第 2 题的答案是有丝分裂。");
    Mock::given(method("POST"))
        .respond_with(answer(&json!({"tasks": [
            task(Some("202"), "review", "重读第 3 周讲义", &[], 5),
            task(Some("202"), "prepare_deadline", "写出 A2 的答案", &[], 5),
            own,
        ]})))
        .mount(&server)
        .await;
    let note = "Focus on the parts of A2 that I found hardest last week. ".repeat(8);
    let request = StudyPlanRequest {
        horizon_days: Some(10),
        hours_per_week: Some(6),
        days_off: vec![DayOfWeek::Sunday, DayOfWeek::Wednesday],
        note: Some(note.clone()),
        ui_language: Some("zh-CN".into()),
        ..StudyPlanRequest::default()
    };
    let (events, on_event) = collect();
    let draft = app
        .generate_study_plan(request, "plan-zh", on_event)
        .await
        .unwrap();
    // The graded-work filter reads Chinese too: a title that asks for it takes its task along, an
    // answer in a description goes alone.
    let mut titles: Vec<&str> = draft.plan.items.iter().map(|i| i.title.as_str()).collect();
    titles.sort_unstable();
    assert_eq!(titles, ["独立完成 A2", "重读第 3 周讲义"]);
    let own = (draft.plan.items.iter()).find(|item| item.title == "独立完成 A2");
    assert_eq!(own.unwrap().description, None);
    let warnings: Vec<_> = draft.warnings.iter().map(|w| (w.code, w.count)).collect();
    let expected = [
        (PlanWarningCode::GradedWorkLeftOut, 1),
        (PlanWarningCode::GradedNotesLeftOut, 1),
    ];
    assert_eq!(warnings, expected);
    assert_eq!(draft.graded_notes_left_out[0].title, "独立完成 A2");
    assert!(!serde_json::to_string(&draft).unwrap().contains("有丝分裂"));

    let body = String::from_utf8(chat_requests(&server).await[0].body.clone()).unwrap();
    let named = |day: NaiveDate| day.format("%A, %Y-%m-%d").to_string();
    for told in [
        format!("Today: {}", named(day(0))),
        format!("The plan: today to {} (10 days)", named(day(9))),
        "Study time: 6 hours a week, at most 72 minutes on a study day".into(),
        "Days off: Wednesday, Sunday".into(),
        "Write your answer in Simplified Chinese".into(),
        "found hardest last week".into(),
    ] {
        assert!(body.contains(&told), "{told:?} is not in {body}");
    }

    let estimate = |note: Option<String>| {
        app.estimate_generation(&EstimateRequest::StudyPlan {
            horizon_days: Some(10),
            courses: Vec::new(),
            note,
        })
        .unwrap()
        .input_tokens
    };
    let events = events.lock().unwrap().clone();
    let run = events.iter().find_map(|event| match event {
        GenEvent::Context { input_tokens, .. } => *input_tokens,
        _ => None,
    });
    let (run, with, without) = (run.unwrap(), estimate(Some(note)), estimate(None));
    assert!(with >= run, "{with} < {run}");
    assert!(without < run, "{without}: the note counts");

    // Without a language the plan is in English, as a note is.
    app.generate_study_plan(StudyPlanRequest::default(), "plan-en", |_| {})
        .await
        .unwrap();
    let body = String::from_utf8(chat_requests(&server).await[1].body.clone()).unwrap();
    assert!(body.contains("Write your answer in English."));
}

/// The scheduler knows the day of a course's quiz: the last review is the day before it, though
/// the first days are just as free.
#[tokio::test]
async fn the_last_review_is_the_day_before_the_quiz() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    // Today at noon plus five days: the same day in every time zone of a year.
    let noon = day(5).and_hms_opt(12, 0, 0).unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    store
        .replace_events(
            SOURCE,
            &[Event {
                id: format!("{SOURCE}/quiz/1"),
                source_id: SOURCE.into(),
                course_id: Some(course_id("101")),
                kind: EventKind::QuizDue,
                title: "Quiz 1".into(),
                starts_at: None,
                ends_at: None,
                due_at: Some(noon.and_local_timezone(Local).unwrap().with_timezone(&Utc)),
                url: None,
                updated_at: Utc::now(),
                course_hint: None,
            }],
        )
        .unwrap();
    drop(store);
    let server = with_local_model(&app).await;
    let slides = format!("{SOURCE}/file/101");
    Mock::given(method("POST"))
        .respond_with(answer(&json!({"tasks": [
            task(Some("101"), "review", "Go over week 3 once more", &[&slides], 5),
            task(Some("101"), "read", "Read the week 3 slides", &[&slides], 6),
        ]})))
        .mount(&server)
        .await;
    // At noon today has a whole study day, at 10 pm none: then the plan begins tomorrow.
    for (hour, id, read_on) in [(12, "plan-noon", 0), (22, "plan-late", 1)] {
        let now = day(0).and_hms_opt(hour, 0, 0).unwrap();
        let at = AsOf {
            now: now.and_local_timezone(Local).unwrap().to_utc(),
            today: day(0),
            tz: None,
        };
        let request = StudyPlanRequest {
            horizon_days: Some(7),
            hours_per_week: Some(14),
            ..StudyPlanRequest::default()
        };
        let draft = app
            .generate_study_plan_at(at, request, id, |_| {})
            .await
            .unwrap();
        let items = draft.plan.items.iter().map(|i| (&*i.title, i.date));
        let expected = [
            ("Read the week 3 slides", day(read_on)),
            ("Go over week 3 once more", day(4)),
        ];
        assert_eq!(items.collect::<Vec<_>>(), expected, "{id}");
        assert_eq!(draft.plan.horizon_start, day(0), "{id}");
    }
}

/// The task for materials that aren't there yet comes without a course. In a plan of one course it
/// is shown as that course's.
#[tokio::test]
async fn a_task_for_new_materials_gets_the_plan_s_only_course() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&json!({"tasks": [
            task(None, "read", "Go through the new materials", &[], 20),
            task(None, "practice", "Solve problems from each course", &[], 20),
        ]})))
        .mount(&server)
        .await;
    let one = Some(course_id("101"));
    for (codes, of_the_reading) in [(&["DEMO101"][..], one), (&["DEMO101", "DEMO202"], None)] {
        let request = StudyPlanRequest {
            courses: codes.iter().map(ToString::to_string).collect(),
            horizon_days: Some(21),
            ..StudyPlanRequest::default()
        };
        let draft = app.generate_study_plan(request, "plan", |_| {}).await;
        let items = draft.unwrap().plan.items;
        let course_of = |title: &str| {
            let mut items = items.iter();
            items.find(|i| i.title == title).unwrap().course_id.clone()
        };
        assert_eq!(course_of("Go through the new materials"), of_the_reading);
        assert_eq!(course_of("Solve problems from each course"), None);
    }
}

/// A deadline for which the model gave no task is told with the draft, also where its only task
/// would have produced graded work. One that found no place is told as such.
#[tokio::test]
async fn the_deadlines_a_plan_leaves_out_are_told() {
    let reading = || task(Some("101"), "read", "Read the week 3 slides", &[], 5);
    let graded = task(
        Some("202"),
        "prepare_deadline",
        "Write A2's answers",
        &[],
        4,
    );
    let review = task(Some("202"), "review", "Review week 3 before A2", &[], 4);
    let late = task(Some("202"), "review", "Review week 3 before A2", &[], -1);
    let a2 = Some(course_id("202"));
    for (second, is_told) in [
        (None, true),
        (Some(graded), true),
        (Some(review), false),
        (Some(late), false),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_courses(temp.path());
        let server = with_local_model(&app).await;
        let tasks: Vec<_> = [Some(reading()), second].into_iter().flatten().collect();
        Mock::given(method("POST"))
            .respond_with(answer(&json!({ "tasks": tasks })))
            .mount(&server)
            .await;
        let request = StudyPlanRequest {
            horizon_days: Some(7),
            ..StudyPlanRequest::default()
        };
        let draft = app.generate_study_plan(request, "plan", |_| {}).await;
        let draft = draft.unwrap();
        let told = draft.without_a_task.iter();
        let told: Vec<_> = told.map(|d| (&d.course_id, &*d.title, d.kind)).collect();
        let expected: &[_] = match is_told {
            true => &[(&a2, "A2", EventKind::AssignmentDue)],
            false => &[],
        };
        assert_eq!(told, expected, "{tasks:?}");
        // A draft that an earlier version wrote has none.
        let mut stored = serde_json::to_value(&draft).unwrap();
        assert!(stored["without_a_task"].is_array());
        stored.as_object_mut().unwrap().remove("without_a_task");
        let before: GeneratedStudyPlan = serde_json::from_value(stored).unwrap();
        assert!(before.without_a_task.is_empty());
    }
}

/// Removing a source takes the tasks of its hidden and removed courses out of the saved plans. A
/// draft with such a course goes too: accepted later, it would bring them back, and nothing would
/// say any more that they are withheld.
#[tokio::test]
async fn a_draft_with_a_hidden_course_goes_with_its_source() {
    for hide in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_courses(temp.path());
        let server = with_local_model(&app).await;
        Mock::given(method("POST"))
            .respond_with(answer(&tasks()))
            .mount(&server)
            .await;
        let request = StudyPlanRequest::default();
        app.generate_study_plan(request, "plan-1", |_| {})
            .await
            .unwrap();
        if hide {
            app.set_course_hidden("DEMO101", true).unwrap();
        }
        app.remove_source(SOURCE).unwrap();
        let accepted = app.accept_study_plan("plan-1");
        if hide {
            assert_eq!(accepted.unwrap_err().kind, AppErrorKind::NotFound);
        } else {
            assert!(!accepted.unwrap().plan.items.is_empty());
        }
    }
}

#[tokio::test]
async fn a_draft_is_scheduled_filtered_accepted_and_ticked() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&tasks()))
        .mount(&server)
        .await;
    let (events, on_event) = collect();
    let draft = app
        .generate_study_plan(
            StudyPlanRequest {
                horizon_days: Some(7),
                hours_per_week: Some(14),
                days_off: vec![DayOfWeek::Sunday],
                note: Some("Focus on the A2 topics".into()),
                ..StudyPlanRequest::default()
            },
            "plan-1",
            on_event,
        )
        .await
        .unwrap();

    // The scheduler dated every task inside the horizon; the graded one is gone.
    let titles: Vec<&str> = draft.plan.items.iter().map(|i| i.title.as_str()).collect();
    assert!(titles.contains(&"Re-read the week 3 slides"), "{titles:?}");
    assert!(!titles.iter().any(|t| t.contains("answers")), "{titles:?}");
    let today = Local::now().date_naive();
    assert_eq!(
        (draft.plan.horizon_start, draft.plan.horizon_end),
        (today, today + TimeDelta::days(6))
    );
    for item in &draft.plan.items {
        assert!(today <= item.date && item.date <= draft.plan.horizon_end);
        assert_ne!(chrono::Datelike::weekday(&item.date), chrono::Weekday::Sun);
    }
    let reread = draft
        .plan
        .items
        .iter()
        .find(|i| i.title == "Re-read the week 3 slides")
        .unwrap();
    assert_eq!(reread.material_ids, [format!("{SOURCE}/file/101")]);
    let warnings: Vec<(PlanWarningCode, u32)> =
        draft.warnings.iter().map(|w| (w.code, w.count)).collect();
    assert_eq!(
        warnings,
        [
            (PlanWarningCode::GradedWorkLeftOut, 1),
            (PlanWarningCode::UnknownMaterialsDropped, 1)
        ]
    );
    // What the model said is there for the evaluation as it was given, what was left out too...
    let given = tasks();
    assert_eq!(
        serde_json::to_value(&draft.proposed).unwrap(),
        given["tasks"]
    );
    let graded: Vec<&str> = draft.graded_left_out.iter().map(|t| &*t.title).collect();
    assert_eq!(graded, ["Write A2's answers"]);
    // ...and goes nowhere else: not to the shells, not into the stored draft.
    let shown = serde_json::to_string(&draft).unwrap();
    for hidden in ["proposed", "graded_left_out", "Write A2's answers"] {
        assert!(!shown.contains(hidden), "{hidden}");
    }
    assert_eq!(draft.meta.backend_label, "Ollama");
    assert_eq!(draft.meta.usage.output_tokens, 90);
    assert_eq!(
        draft.meta.est_cost_micro_usd,
        Some(0),
        "free on this computer"
    );
    let mut planned: Vec<&str> = draft
        .meta
        .context
        .courses
        .iter()
        .map(|c| c.course_id.as_str())
        .collect();
    planned.sort_unstable();
    assert_eq!(
        planned,
        [course_id("101"), course_id("202"), course_id("303")]
    );
    let events = events.lock().unwrap().clone();
    assert!(events.contains(&GenEvent::Stage {
        stage: pagelamp_app::ai::GenStage::Scheduling
    }));
    assert_eq!(events.last(), Some(&GenEvent::Finished { ok: true }));

    // Policy golden: what was sent is structure only, hidden and ended courses left out, and
    // the student's note travels as data.
    let sent = String::from_utf8(chat_requests(&server).await[0].body.clone()).unwrap();
    assert!(!sent.contains("Stomata"), "no material text in a plan run");
    for code in ["DEMO101", "DEMO202", "DEMO303"] {
        assert!(sent.contains(code), "{code} is planned (structure only)");
    }
    for code in ["DEMO404", "DEMO505"] {
        assert!(!sent.contains(code), "{code} is left out");
    }
    assert!(sent.contains("Focus on the A2 topics"));

    // A draft, until the student keeps it.
    let store = Store::open(&app.db_path()).unwrap();
    let row = store.generation("plan-1").unwrap().unwrap();
    assert_eq!(row.status, GenerationStatus::Draft);
    assert!(!row.output_json.unwrap().contains("Write A2's answers"));
    assert!(app.latest_study_plan().unwrap().is_none());
    assert!(draft.meta.on_device);
    let stored = app.accept_study_plan("plan-1").unwrap();
    assert_eq!(stored.origin, PlanOrigin::PageLamp);
    assert_eq!(stored.generation_id.as_deref(), Some("plan-1"));
    let label = stored
        .ai_label
        .clone()
        .expect("an accepted plan is labelled");
    assert_eq!(
        (
            label.backend_label.as_str(),
            label.model.as_str(),
            label.created_at,
            label.on_device
        ),
        ("Ollama", "local-model", draft.meta.created_at, true)
    );
    assert_eq!(stored.plan.items.len(), draft.plan.items.len());
    assert_eq!(
        store.generation("plan-1").unwrap().unwrap().status,
        GenerationStatus::Accepted
    );
    let again = app.accept_study_plan("plan-1").unwrap_err();
    assert_eq!(again.kind, AppErrorKind::Invalid);
    assert_eq!(
        app.accept_study_plan("plan-none").unwrap_err().kind,
        AppErrorKind::NotFound
    );

    // Ticking items (what the weekly progress reminder counts).
    let ticked = app.set_study_plan_item_done(stored.id, 0, true).unwrap();
    assert!(ticked.plan.items[0].done);
    assert!(app.latest_study_plan().unwrap().unwrap().plan.items[0].done);
    let err = app
        .set_study_plan_item_done(stored.id, 99, true)
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::NotFound);
    assert_eq!(ticked.ai_label.as_ref(), Some(&label));

    // "Remove all AI data": the run and its link go, the plan keeps its label (compliance 4).
    app.remove_all_ai_data().unwrap();
    assert!(store.generation("plan-1").unwrap().is_none());
    let kept = app.latest_study_plan().unwrap().unwrap();
    assert_eq!(
        (kept.origin, kept.generation_id, kept.ai_label),
        (PlanOrigin::PageLamp, None, Some(label))
    );
}

#[tokio::test]
async fn ticking_counts_items_as_readers_see_them() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let today = Local::now().date_naive();
    let item = |course: &str, title: &str| StudyPlanItem {
        date: today,
        course_id: Some(course_id(course)),
        title: title.into(),
        description: None,
        material_ids: Vec::new(),
        minutes: Some(30),
        done: false,
    };
    let stored = Store::open(&app.db_path())
        .unwrap()
        .save_study_plan(&StudyPlan {
            horizon_start: today,
            horizon_end: today + TimeDelta::days(3),
            items: vec![item("303", "Removed course's item"), item("101", "Read")],
            notes: None,
        })
        .unwrap();
    assert_eq!(stored.origin, PlanOrigin::AiApp);
    assert!(
        stored.ai_label.is_none(),
        "the AI app's plan has no PageLamp label"
    );
    let rt_remove = app
        .remove_courses(
            vec!["DEMO303".into()],
            pagelamp_app::RemoveOptions {
                reason: None,
                keep_downloaded_files: false,
                purge_now: false,
                delete_pre_update_backup: false,
            },
        )
        .await;
    rt_remove.unwrap();
    // Item 0 is "Read": the removed course's item isn't shown, so it isn't counted.
    let ticked = app.set_study_plan_item_done(stored.id, 0, true).unwrap();
    assert_eq!(ticked.plan.items.len(), 1);
    assert_eq!(ticked.plan.items[0].title, "Read");
    assert!(ticked.plan.items[0].done);
}

#[tokio::test]
async fn requests_are_checked_and_a_run_needs_a_model() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    for request in [
        StudyPlanRequest {
            horizon_days: Some(0),
            ..StudyPlanRequest::default()
        },
        StudyPlanRequest {
            horizon_days: Some(57),
            ..StudyPlanRequest::default()
        },
        StudyPlanRequest {
            hours_per_week: Some(0),
            ..StudyPlanRequest::default()
        },
        StudyPlanRequest {
            days_off: vec![
                DayOfWeek::Monday,
                DayOfWeek::Tuesday,
                DayOfWeek::Wednesday,
                DayOfWeek::Thursday,
                DayOfWeek::Friday,
                DayOfWeek::Saturday,
                DayOfWeek::Sunday,
            ],
            ..StudyPlanRequest::default()
        },
    ] {
        let err = app
            .generate_study_plan(request.clone(), "plan-x", |_| {})
            .await
            .unwrap_err();
        assert_eq!(err.kind, AppErrorKind::Invalid, "{request:?}");
    }
    let (events, on_event) = collect();
    let err = app
        .generate_study_plan(StudyPlanRequest::default(), "plan-x", on_event)
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::NoModelChosen));
    assert_eq!(
        events.lock().unwrap().last(),
        Some(&GenEvent::Finished { ok: false })
    );
}

/// No course to plan for is `Blocked(NoCourseToPlan)`: the estimate says it before the click,
/// the run refuses it after the model check, and nothing is sent or kept. A list keeps today's
/// rules: a hidden course is skipped, a named course that has ended is still planned, an
/// unknown one is not found.
#[tokio::test]
async fn no_course_to_plan_for_is_known_before_the_click_and_sends_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let only_hidden = StudyPlanRequest {
        courses: vec!["DEMO404".into()],
        ..StudyPlanRequest::default()
    };
    let estimate = |courses: &[&str]| {
        app.estimate_generation(&EstimateRequest::StudyPlan {
            horizon_days: None,
            courses: courses.iter().map(|c| c.to_string()).collect(),
            note: None,
        })
    };
    // No model chosen comes first.
    let err = app
        .generate_study_plan(only_hidden.clone(), "plan-none", |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::NoModelChosen));

    let server = with_local_model(&app).await;
    assert_eq!(
        estimate(&["DEMO404"]).unwrap().would_block,
        Some(BlockReason::NoCourseToPlan)
    );
    let (events, on_event) = collect();
    let err = app
        .generate_study_plan(only_hidden, "plan-hidden", on_event)
        .await
        .unwrap_err();
    assert_eq!(
        (err.kind, err.blocked),
        (AppErrorKind::Blocked, Some(BlockReason::NoCourseToPlan))
    );
    assert_eq!(
        events.lock().unwrap().last(),
        Some(&GenEvent::Finished { ok: false })
    );
    // A named course that has ended is planned; an unknown one is not found.
    assert_eq!(estimate(&["DEMO505"]).unwrap().would_block, None);
    assert_eq!(
        estimate(&["DEMO999"]).unwrap_err().kind,
        AppErrorKind::NotFound
    );

    // Only hidden and ended courses left: the default plan has nothing active to plan for.
    for code in ["DEMO101", "DEMO202", "DEMO303"] {
        app.set_course_hidden(code, true).unwrap();
    }
    let blocked = estimate(&[]).unwrap();
    assert_eq!(blocked.would_block, Some(BlockReason::NoCourseToPlan));
    assert_eq!((blocked.micro_usd_upper, blocked.input_tokens), (None, 0));
    let err = app
        .generate_study_plan(StudyPlanRequest::default(), "plan-empty", |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::NoCourseToPlan));
    assert!(server.received_requests().await.unwrap().is_empty());
    let store = Store::open(&app.db_path()).unwrap();
    for id in ["plan-none", "plan-hidden", "plan-empty"] {
        assert!(store.generation(id).unwrap().is_none(), "{id}");
    }
    assert!(app.activity().items.is_empty());
}

/// For the evaluation of the prompts: a plan on a day of its own, and what the model said, kept
/// even when the student gets nothing of it.
#[tokio::test]
async fn a_plan_can_be_written_on_another_day_and_its_raw_answer_kept() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    let bad = json!({"plan": "read everything"});
    Mock::given(method("POST"))
        .respond_with(answer(&bad))
        .mount(&server)
        .await;
    let date = NaiveDate::from_ymd_opt(2027, 2, 8).unwrap();
    let at = AsOf::at(date.and_hms_opt(9, 0, 0).unwrap().and_utc(), date);
    let write =
        |id: &'static str| app.generate_study_plan_at(at, StudyPlanRequest::default(), id, |_| {});
    write("plan-1").await.unwrap_err();
    let body = String::from_utf8(chat_requests(&server).await[0].body.clone()).unwrap();
    assert!(body.contains("Today: Monday, 2027-02-08"), "{body}");
    assert_eq!(app.raw_answer(), None);

    app.keep_raw_answers();
    write("plan-2").await.unwrap_err();
    let raw = app.raw_answer().unwrap();
    assert!(raw.text.starts_with(&bad.to_string()), "{raw:?}");
    // The next run starts afresh.
    write("plan-3").await.unwrap_err();
    assert_eq!(app.raw_answer(), Some(raw));
}

#[tokio::test]
async fn an_answer_that_isn_t_tasks_is_bad_output() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&json!({"plan": "read everything"})))
        .mount(&server)
        .await;
    let err = app
        .generate_study_plan(StudyPlanRequest::default(), "plan-bad", |_| {})
        .await
        .unwrap_err();
    assert_eq!(
        (err.kind, err.model_error),
        (AppErrorKind::Model, Some(ModelErrorKind::BadOutput))
    );
    let row = Store::open(&app.db_path())
        .unwrap()
        .generation("plan-bad")
        .unwrap()
        .unwrap();
    assert_eq!(
        (row.status, row.error_kind.as_deref()),
        (GenerationStatus::Failed, Some("bad_output"))
    );
}

#[tokio::test]
async fn a_running_plan_is_listed_and_can_be_stopped() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let server = with_local_model(&app).await;
    Mock::given(method("POST"))
        .respond_with(answer(&tasks()).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;
    let task = {
        let app = app.clone();
        tokio::spawn(async move {
            app.generate_study_plan(StudyPlanRequest::default(), "plan-stop", |_| {})
                .await
        })
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while chat_requests(&server).await.is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the run never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let items = app.activity().items;
    assert_eq!(items.len(), 1);
    assert_eq!(
        (items[0].kind, items[0].generation_id.as_deref()),
        (ActivityKind::Generation, Some("plan-stop"))
    );
    app.cancel_generation("plan-stop").unwrap();
    let err = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::Cancelled);
    assert!(app.activity().items.is_empty());
    assert_eq!(
        Store::open(&app.db_path())
            .unwrap()
            .generation("plan-stop")
            .unwrap()
            .unwrap()
            .status,
        GenerationStatus::Cancelled
    );
}

/// Wait until a run has asked the mock daemon for its model list (and waits for the answer).
async fn listing_asked(server: &MockServer) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .any(|r| r.url.path() == "/api/tags")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the run never asked for the list"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The plan's context is built again once Ollama has said where the model runs (its list can
/// take up to its timeout): a course hidden while it lists isn't sent, and hiding the only
/// course named blocks the run before anything is sent.
#[tokio::test]
async fn a_course_hidden_while_ollama_lists_its_models_is_not_sent() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let slow = tags(json!([{ "name": "local-model" }])).set_delay(Duration::from_secs(2));
    let server = with_local_model_listing(&app, slow).await;
    Mock::given(method("POST"))
        .respond_with(answer(
            &json!({"tasks": [task(None, "review", "Review this week's notes", &[], 6)]}),
        ))
        .mount(&server)
        .await;
    let start = |request: StudyPlanRequest, id: &'static str| {
        let app = app.clone();
        tokio::spawn(async move { app.generate_study_plan(request, id, |_| {}).await })
    };

    let run = start(StudyPlanRequest::default(), "plan-hidden-meanwhile");
    listing_asked(&server).await;
    app.set_course_hidden("DEMO101", true).unwrap();
    tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let requests = chat_requests(&server).await;
    assert_eq!(requests.len(), 1);
    let body = String::from_utf8_lossy(&requests[0].body);
    assert!(!body.contains("Demo course 101"), "{body}");
    assert!(!body.contains(&course_id("101")), "{body}");
    assert!(body.contains("Demo course 202"), "{body}");

    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(tags(json!([{ "name": "local-model" }])).set_delay(Duration::from_secs(2)))
        .mount(&server)
        .await;
    let only = StudyPlanRequest {
        courses: vec!["DEMO202".into()],
        ..StudyPlanRequest::default()
    };
    let run = start(only, "plan-only-hidden-meanwhile");
    listing_asked(&server).await;
    app.set_course_hidden("DEMO202", true).unwrap();
    let err = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::NoCourseToPlan));
    assert!(chat_requests(&server).await.is_empty());
    assert!(
        Store::open(&app.db_path())
            .unwrap()
            .generation("plan-only-hidden-meanwhile")
            .unwrap()
            .is_none()
    );
}

/// Accept the note of the cloud models of Ollama here (a model it runs in the cloud needs its
/// own, apart from the server's).
fn acknowledge_cloud_note(app: &App, backend: &BackendRef) {
    let (facts, acknowledged) = app.model_disclosure(backend, false).unwrap();
    assert!(!acknowledged && !facts.on_device);
    app.acknowledge_model_disclosure(backend, false, facts.version)
        .unwrap();
}

/// A plan sends no material text, but where its model runs is still the run's own answer: a
/// model Ollama here runs in the cloud needs its note and its unknown price accepted first,
/// and the draft, the accepted plan's label and the usage line say it ran in the cloud.
#[tokio::test]
async fn a_plan_by_a_cloud_model_through_a_local_server_is_labelled_and_billed_as_the_cloud() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let cloud = tags(json!([{ "name": "local-model", "remote_host": "https://ollama.com:443" }]));
    let server = with_local_model_listing(&app, cloud).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(answer(&tasks()))
        .mount(&server)
        .await;
    let backend = BackendRef::Provider {
        provider_id: "ollama".into(),
    };
    let plan = |id: &'static str| app.generate_study_plan(StudyPlanRequest::default(), id, |_| {});
    let err = plan("p1").await.unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::DisclosureNotAcknowledged));
    acknowledge_cloud_note(&app, &backend);
    let err = plan("p2").await.unwrap_err();
    assert_eq!(err.blocked, Some(BlockReason::PriceUnknownNotAcknowledged));
    app.acknowledge_unpriced_model(&backend, "local-model")
        .unwrap();
    let (events, on_event) = collect();
    let draft = app
        .generate_study_plan(StudyPlanRequest::default(), "p3", on_event)
        .await
        .unwrap();
    assert!(events.lock().unwrap().iter().any(|e| matches!(
        e,
        GenEvent::Started {
            on_device: false,
            ..
        }
    )));
    assert!(!draft.meta.on_device);
    assert_eq!(draft.meta.est_cost_micro_usd, None);
    assert_eq!(chat_requests(&server).await.len(), 1);
    let label = app.accept_study_plan("p3").unwrap().ai_label.unwrap();
    assert!(!label.on_device);
    let usage = app.usage_summary(None).unwrap();
    assert!(
        usage
            .rows
            .iter()
            .all(|r| r.cost_basis == CostBasis::Unpriced),
        "{usage:?}"
    );
}

/// A long plan has more tasks than a short one: the model may propose as many as its answer has
/// room for, and the estimate counts the limit the request then sends. A model on this computer
/// has a small window, so it keeps the fewest. (The cloud model here is none the price list knows;
/// `ai_runs_api` has one that is.)
#[tokio::test]
async fn a_long_plan_has_room_for_its_answer() {
    for (cloud, days, tasks_at_most) in [(true, 14, 20), (true, 56, 40), (false, 56, 20)] {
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
            acknowledge_cloud_note(&app, &backend);
            app.acknowledge_unpriced_model(&backend, "local-model")
                .unwrap();
        }
        app.list_models(&backend).await.unwrap();
        Mock::given(method("POST"))
            .respond_with(answer(&tasks()))
            .mount(&server)
            .await;
        let estimate = app
            .estimate_generation(&EstimateRequest::StudyPlan {
                horizon_days: Some(days),
                courses: Vec::new(),
                note: None,
            })
            .unwrap();
        let request = StudyPlanRequest {
            horizon_days: Some(days),
            ..StudyPlanRequest::default()
        };
        app.generate_study_plan(request, "long", |_| {})
            .await
            .unwrap();
        let body = chat_requests(&server).await.remove(0).body;
        let sent: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let limit = 200 * tasks_at_most;
        assert_eq!(estimate.max_output_tokens, limit, "{cloud} {days}");
        assert_eq!(sent["options"]["num_predict"], limit, "{cloud} {days}");
        let told = format!("Tasks: at most {tasks_at_most} in all");
        let body = String::from_utf8(body).unwrap();
        assert!(body.contains(&told), "{told:?} is not in {body}");
    }
}

/// A server of the student's own on this computer (`custom`) counts as the cloud for what may be
/// sent, but its window may be as small as that of other models here: it gets half of the earlier
/// titles and the smaller answer, in the estimate and in the run.
#[tokio::test]
async fn a_server_of_ones_own_here_gets_the_shorter_list() {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
    let store = Store::open(&app.db_path()).unwrap();
    for n in 0..60 {
        store
            .upsert_material(&MaterialUpsert {
                id: format!("{SOURCE}/file/older-{n}"),
                course_id: course_id("101"),
                module_id: None,
                kind: MaterialKind::File,
                title: format!("Older sheet {n}"),
                url: None,
                local_path: None,
                mime: None,
                published_at: None,
                week_hint: Some(1 + n % 2),
            })
            .unwrap();
    }
    store
        .replace_events(
            SOURCE,
            &[Event {
                id: format!("{SOURCE}/quiz/1"),
                source_id: SOURCE.into(),
                course_id: Some(course_id("101")),
                kind: EventKind::QuizDue,
                title: "Quiz 1".into(),
                starts_at: None,
                ends_at: None,
                due_at: Some(Utc::now() + TimeDelta::days(5)),
                url: None,
                updated_at: Utc::now(),
                course_hint: None,
            }],
        )
        .unwrap();
    let server = MockServer::start().await;
    store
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
    drop(store);
    let backend = BackendRef::Provider {
        provider_id: "custom".into(),
    };
    app.set_feature_model(
        AiFeature::StudyPlan,
        Some(ModelChoice {
            backend: backend.clone(),
            model: "local-model".into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
    acknowledge_cloud_note(&app, &backend);
    app.acknowledge_unpriced_model(&backend, "local-model")
        .unwrap();
    let chunk = json!({ "model": "local-model", "choices": [{
        "delta": { "content": tasks().to_string() }, "finish_reason": "stop" }] });
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {chunk}\n\ndata: [DONE]\n\n")),
        )
        .mount(&server)
        .await;
    let estimate = app
        .estimate_generation(&EstimateRequest::StudyPlan {
            horizon_days: Some(56),
            courses: Vec::new(),
            note: None,
        })
        .unwrap();
    let (events, on_event) = collect();
    let request = StudyPlanRequest {
        horizon_days: Some(56),
        ..StudyPlanRequest::default()
    };
    app.generate_study_plan(request, "here", on_event)
        .await
        .unwrap();
    let body = chat_requests(&server).await.remove(0).body;
    let sent: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(sent["max_tokens"], 4_000);
    assert_eq!(estimate.max_output_tokens, 4_000);
    let body = String::from_utf8(body).unwrap();
    assert_eq!(body.matches("Older sheet").count(), 20);
    // The estimate has the same titles: the run differs by its shorter lines about the time.
    let events = events.lock().unwrap().clone();
    let run = events.iter().find_map(|event| match event {
        GenEvent::Context { input_tokens, .. } => *input_tokens,
        _ => None,
    });
    let more = estimate.input_tokens.checked_sub(run.unwrap()).unwrap();
    assert!(more < 100, "{more}");
}

/// Something another PageLamp process does to DEMO101, one of the courses of the plan, while this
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

/// A plan during which `change` happens as its first request arrives; the model gives
/// `replies` in turn: its error, the status of its row, how many requests it sent, and what the
/// error says.
async fn changed_while_the_model_is_asked(
    change: Elsewhere,
    replies: &[ResponseTemplate],
) -> (
    (Option<AppErrorKind>, Option<GenerationStatus>, usize),
    String,
) {
    let temp = tempfile::tempdir().unwrap();
    let app = app_with_courses(temp.path());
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
    let result = app
        .generate_study_plan(StudyPlanRequest::default(), "run-1", |_| {})
        .await;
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

/// A plan describes several courses: one of them hidden or removed while it runs,
/// whichever process did it, stops it before a retry and before it is kept. Whether AI may read
/// a course's materials changes nothing: none of their text is in it.
#[tokio::test]
async fn a_plan_stops_once_one_of_its_courses_is_hidden_or_removed() {
    let good = answer(&tasks());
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
        assert_eq!(ended, (None, Some(GenerationStatus::Draft), 2), "{name}");
    }
}

/// A run that one of its courses was deleted from, or whose provider was removed, while it ran
/// keeps nothing, however the model answers.
#[tokio::test]
async fn a_plan_whose_course_or_provider_is_gone_keeps_nothing() {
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
            vec![answer(&tasks())],
            vec![answer(&json!({"plan": "read everything"}))],
            vec![ResponseTemplate::new(401)],
            vec![later(), answer(&tasks())],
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
            let says_so = message.contains("the study plan was written");
            assert_eq!(says_so, name != "deleted", "{name} {n}: {message}");
        }
    }
}
