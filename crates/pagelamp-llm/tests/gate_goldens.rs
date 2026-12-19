//! Per-wire golden test of the gate (design §4.4, M1 DoD 2): the HTTP request body each wire
//! actually sends never contains text of a course that isn't `readable`, for an explanation
//! context, a syllabus reading's context and a structure-only plan context; nor text of a
//! readable course whose sharing the student hasn't answered "allowed"; nor, in a syllabus
//! reading, anything of a material the student removed. Synthetic DEMO courses with canary words.

use pagelamp_core::ai::{BlockReason, Destination, Effort, MaterialSharing};
use pagelamp_core::ai_gate::{
    ContextBudget, GateError, GatedContext, PlanScope, assemble, calendar_context, plan_context,
    week_context,
};
use pagelamp_core::calendar::extraction::CalendarExtraction;
use pagelamp_core::dates::{add_days, monday_of};
use pagelamp_core::model::*;
use pagelamp_core::store::Store;
use pagelamp_core::views::AsOf;
use pagelamp_llm::profile::{ApiKey, preset};
use pagelamp_llm::{GenerateRequest, HttpDriver, OutputSpec, check_base_url};

const SOURCE: &str = "folder:demo";

/// A course with week-3 slides, a course outline and lecture slides with a date on them, each
/// with `canary` text.
fn course(store: &Store, code: &str, canary: &str) -> String {
    let id = format!("{SOURCE}/course/{code}");
    store
        .upsert_course(&CourseUpsert {
            id: id.clone(),
            source_id: SOURCE.into(),
            external_id: code.into(),
            code: Some(code.into()),
            name: format!("{code} Demo Studies"),
            // Teaching now: a plan's default scope is the active courses (calendar design §8.1).
            // Week 3 today whatever the weekday: the Monday two weeks before this week's (14 days
            // back would be a weekend on Saturdays and Sundays, which moves week one on).
            term_start: Some(add_days(monday_of(AsOf::now_local().today), -14)),
            term_end: (0..90).try_fold(AsOf::now_local().today, |d, _| d.succ_opt()),
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    for (name, title, week, text) in [
        ("slides", "Week 3 slides", Some(3), "Stomata open in light."),
        (
            "outline",
            "Course outline",
            None,
            "Classes begin September 8, 2026.",
        ),
        (
            "removed",
            "Week 5 Quokka slides",
            Some(5),
            "Reading week: October 26-30, 2026. removedcanary",
        ),
    ] {
        let material = format!("{id}/material/{name}");
        store
            .upsert_material(&MaterialUpsert {
                id: material.clone(),
                course_id: id.clone(),
                module_id: None,
                kind: MaterialKind::File,
                title: title.into(),
                url: None,
                local_path: None,
                mime: None,
                published_at: "2026-09-21T12:00:00Z".parse().ok(),
                week_hint: week,
            })
            .unwrap();
        store
            .set_text_state(&material, TextStatus::Ok, None, Some(&material))
            .unwrap();
        store
            .replace_chunks(
                &material,
                &[Chunk {
                    material_id: material.clone(),
                    ord: 0,
                    locator: None,
                    text: format!("{text} {canary}"),
                }],
            )
            .unwrap();
    }
    id
}

fn store() -> Store {
    let store = Store::open_in_memory().unwrap();
    store
        .upsert_source(&SourceRecord {
            id: SOURCE.into(),
            kind: SourceKind::Folder,
            label: "Demo courses".into(),
            config: serde_json::json!({ "path": "/demo/courses" }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    course(&store, "DEMO101", "readablecanary");
    let withheld = course(&store, "DEMO303", "withheldcanary");
    store
        .set_course_policy(&withheld, AiPolicy::Prohibited, None)
        .unwrap();
    let off = course(&store, "DEMO202", "turnedoffcanary");
    store.set_course_ai_access(&off, false).unwrap();
    let hidden = course(&store, "DEMO404", "hiddencanary");
    store.set_course_hidden(&hidden, true).unwrap();
    for course in store.list_courses(true).unwrap() {
        store
            .set_course_material_sharing(&course.id, MaterialSharing::Allowed)
            .unwrap();
    }
    // Readable, but nobody has answered yet whether it may be shared.
    course(&store, "DEMO505", "unansweredcanary");
    store
}

/// The student removed DEMO101's dated slides from the materials a reading uses.
fn remove_slides(store: &Store) {
    let id = format!("{SOURCE}/course/DEMO101");
    let choices = [(format!("{id}/material/removed"), false)].into();
    store.set_calendar_sources(&id, &choices).unwrap();
}

/// A syllabus reading's context for `code`, as the facade builds it: with the choices stored for
/// the course.
fn reading(store: &Store, code: &str) -> Result<GatedContext, GateError> {
    let signals = store
        .calendar_signals(&format!("{SOURCE}/course/{code}"))
        .unwrap();
    calendar_context(
        store,
        code,
        AsOf::now_local(),
        Destination::Cloud,
        ContextBudget { max_chars: 60_000 },
        &signals,
    )
}

/// What no request may carry of the other courses: text of one that isn't readable or isn't
/// allowed, and anything of the hidden one, its name included.
fn check_other_courses(wire: &str, body: &str) {
    for trace in [
        "withheldcanary",
        "turnedoffcanary",
        "unansweredcanary",
        "hiddencanary",
        "DEMO404",
    ] {
        assert!(!body.contains(trace), "{wire}: {trace} in {body}");
    }
}

/// What a syllabus reading's request must and must not carry: the outline's text, wrapped as
/// data; nothing of another course; with `removed`, nothing of the slides the student removed.
fn check_reading(wire: &str, body: &str, removed: bool) {
    assert!(body.contains("<course_material id="), "{wire}: {body}");
    assert!(body.contains("Classes begin September 8"), "{wire}: {body}");
    assert!(body.contains("readablecanary"), "{wire}: {body}");
    check_other_courses(wire, body);
    for trace in ["removedcanary", "Reading week", "Quokka"] {
        assert_eq!(body.contains(trace), !removed, "{wire}: {trace} in {body}");
    }
}

/// The body each preset's wire would send for `prompt`, asking for `output`.
fn bodies(
    prompt: &pagelamp_core::ai_gate::RenderedPrompt,
    output: &OutputSpec,
) -> Vec<(String, String)> {
    [
        ("openai", "https://api.openai.com/v1", "gpt-6-luna"),
        ("anthropic", "https://api.anthropic.com", "claude-sonnet-5"),
        (
            "openrouter",
            "https://openrouter.ai/api/v1",
            "openai/gpt-6-luna",
        ),
        ("ollama", "http://127.0.0.1:11434", "qwen3.5:9b"),
    ]
    .into_iter()
    .map(|(id, base, model)| {
        let profile = preset(id)
            .unwrap()
            .with_base_url(check_base_url(base).unwrap());
        let driver = HttpDriver::new(profile, Some(ApiKey::new("sk-demo-not-a-real-key"))).unwrap();
        let body = driver.request_body(&GenerateRequest {
            model: model.into(),
            prompt: prompt.clone(),
            output: output.clone(),
            effort: Effort::Lowest,
            max_output_tokens: 1000,
        });
        (id.to_string(), body.to_string())
    })
    .collect()
}

#[test]
fn no_wire_ever_sends_text_of_a_course_that_is_not_readable() {
    let store = store();
    let at = AsOf::now_local();
    let week = week_context(
        &store,
        "DEMO101",
        Some(3),
        at,
        Destination::Cloud,
        ContextBudget { max_chars: 100_000 },
    )
    .unwrap();
    let text = OutputSpec::Text;
    for (wire, body) in bodies(&assemble("Explain the week.", &week, None), &text) {
        assert!(body.contains("readablecanary"), "{wire}: {body}");
        check_other_courses(&wire, &body);
    }
    let plan = plan_context(&store, &PlanScope::default(), at).unwrap();
    for (wire, body) in bodies(&assemble("Plan the week.", &plan, None), &text) {
        assert!(!body.contains("readablecanary"), "{wire}: {body}");
        check_other_courses(&wire, &body);
        // Structure is there: the withheld course's material titles, not its text.
        assert!(body.contains("DEMO303 Demo Studies"), "{wire}");
    }
}

/// CAL-45 `calendar_wire_golden` (the HTTP wires; Codex's stdin is below): a syllabus reading's
/// request carries its own course's text only, as data, and nothing of a material the student
/// removed; a course that isn't `readable`, or not answered "allowed", gives no request at all.
#[test]
fn calendar_wire_golden() {
    let store = store();
    let output = OutputSpec::for_type::<CalendarExtraction>("course_calendar").unwrap();
    for removed in [false, true] {
        if removed {
            remove_slides(&store);
        }
        let context = reading(&store, "DEMO101").unwrap();
        let prompt = assemble("Read the syllabus.", &context, None);
        for (wire, body) in bodies(&prompt, &output) {
            check_reading(&wire, &body, removed);
        }
    }
    for (code, expected) in [
        ("DEMO202", BlockReason::CourseAiTurnedOff),
        ("DEMO303", BlockReason::CoursePolicyProhibited),
        ("DEMO404", BlockReason::CourseHidden),
        ("DEMO505", BlockReason::MaterialSharingUnanswered),
    ] {
        match reading(&store, code) {
            Err(GateError::Blocked(reason)) => assert_eq!(reason, expected, "{code}"),
            other => panic!("{code}: {other:?}"),
        }
    }
}

/// The same for the ChatGPT plan (M2 DoD 1; CAL-45 for the syllabus reading): what `codex exec`
/// gets on stdin (the only place the prompt goes), through the test-only fake Codex that records
/// its stdin.
#[tokio::test]
async fn codex_stdin_never_carries_text_of_a_course_that_is_not_readable() {
    use pagelamp_llm::CancellationToken;
    use pagelamp_llm::codex::{CodexHome, Exec, ExecRequest};

    let temp = tempfile::tempdir().unwrap();
    let home = CodexHome::new(temp.path().join("codex-home"));
    std::fs::create_dir_all(home.dir()).unwrap();
    let answer = serde_json::json!({"type": "item.completed", "item": {"id": "m1", "type": "agent_message", "text": "ok"}});
    std::fs::write(
        home.dir().join("fake-codex.json"),
        serde_json::json!({ "exec": { "stdout": [answer.to_string()] } }).to_string(),
    )
    .unwrap();
    let exec = Exec {
        binary: env!("CARGO_BIN_EXE_fake-codex").into(),
        home,
        runs_dir: temp.path().join("ai-runs"),
    };
    let store = store();
    let at = AsOf::now_local();
    let week = week_context(
        &store,
        "DEMO101",
        Some(3),
        at,
        Destination::Cloud,
        ContextBudget { max_chars: 100_000 },
    )
    .unwrap();
    let plan = plan_context(&store, &PlanScope::default(), at).unwrap();
    let calendar = reading(&store, "DEMO101").unwrap();
    remove_slides(&store);
    let without_slides = reading(&store, "DEMO101").unwrap();
    for (run, prompt) in [
        ("week", assemble("Explain the week.", &week, None)),
        ("plan", assemble("Plan.", &plan, None)),
        ("calendar", assemble("Read the syllabus.", &calendar, None)),
        (
            "calendar-without-slides",
            assemble("Read the syllabus.", &without_slides, None),
        ),
    ] {
        let request = ExecRequest {
            prompt: &prompt,
            model: "gpt-6-luna",
            effort: Effort::Lowest,
            output_schema: None,
            run_id: run,
            may_send: None,
        };
        exec.run_with_fallback(&request, None, &CancellationToken::new())
            .await
            .unwrap();
    }
    let observed =
        std::fs::read_to_string(exec.home.dir().join("fake-codex-observed.jsonl")).unwrap();
    let stdins: Vec<String> = observed
        .lines()
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["stdin"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(stdins.len(), 4);
    assert!(stdins[0].contains("readablecanary"), "{}", stdins[0]);
    assert!(
        !stdins[1].contains("readablecanary"),
        "structure only: {}",
        stdins[1]
    );
    check_reading("codex", &stdins[2], false);
    check_reading("codex", &stdins[3], true);
    for stdin in &stdins {
        check_other_courses("codex", stdin);
    }
}
