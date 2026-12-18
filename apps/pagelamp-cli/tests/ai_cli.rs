//! `pagelamp ai …` and `pagelamp course sharing` end to end, with a temporary PAGELAMP_HOME,
//! synthetic course folders and a local stand-in for LM Studio on 127.0.0.1. Only key-less
//! providers are used, so nothing reads or writes the real OS keychain, and nothing leaves
//! this computer.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use chrono::{SubsecRound, Utc};
use pagelamp_app::App;
use pagelamp_app::ai::{AI_FEATURES, BackendRef, CodexSource, ModelChoice};
use pagelamp_core::ai::{AiFeature, Effort, ProviderRow};
use pagelamp_core::secrets::MemorySecrets;
use pagelamp_core::store::Store;
use serde_json::Value;

/// Like `tests/cli.rs`: every location `pagelamp` could fall back to points into `home`.
fn pagelamp(home: &Path, args: &[&str]) -> Output {
    pagelamp_with(home, &[], args)
}

/// `pagelamp` with `PATH` set to `path` when given.
fn pagelamp_with_path(home: &Path, args: &[&str], path: Option<&Path>) -> Output {
    let env: Vec<(&str, &Path)> = path.map(|path| ("PATH", path)).into_iter().collect();
    pagelamp_with(home, &env, args)
}

/// `pagelamp` with more environment variables.
fn pagelamp_with(home: &Path, env: &[(&str, &Path)], args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pagelamp"));
    command.env("PAGELAMP_HOME", home);
    for var in [
        "HOME",
        "USERPROFILE",
        "CODEX_HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
    ] {
        command.env(var, home);
    }
    for var in ["RUST_LOG", "PAGELAMP_LOG", "APPIMAGE", "APPDIR"] {
        command.env_remove(var);
    }
    command.envs(env.iter().copied());
    // Piped stdin: `ai use` can't ask, so it needs --yes.
    let child = command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        stdout(output),
        stderr(output)
    );
    stdout(output)
}

fn failed(output: &Output) -> String {
    assert!(!output.status.success(), "stdout: {}", stdout(output));
    stderr(output)
}

fn json_out(output: &Output) -> Value {
    serde_json::from_str(&ok(output)).unwrap()
}

/// DEMO101 with a week-1 note, synced from a folder.
fn synced_demo_course(home: &Path, root: &Path) {
    let file = root.join("DEMO101 Intro to Demo Studies/Week 1/notes.md");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "# Basics\nphotosynthesis converts light").unwrap();
    ok(&pagelamp(
        home,
        &[
            "folder",
            "add",
            root.to_str().unwrap(),
            "--term-start",
            "2026-09-07",
        ],
    ));
    ok(&pagelamp(home, &["sync"]));
}

/// The same course with a syllabus that says when classes run.
fn synced_demo_course_with_syllabus(home: &Path, root: &Path) {
    let syllabus = root.join("DEMO101 Intro to Demo Studies/Syllabus.md");
    std::fs::create_dir_all(syllabus.parent().unwrap()).unwrap();
    std::fs::write(
        &syllabus,
        "# Syllabus\n\nClasses begin September 8, 2026. The last day of classes is December \
         8, 2026.\n",
    )
    .unwrap();
    synced_demo_course(home, root);
}

/// A stand-in for LM Studio: lists one model and answers every chat request with `{"ok":true}`.
fn local_model_server() -> String {
    local_model_server_answering(Some(r#"{"ok":true}"#)).0
}

/// `local_model_server` with another answer, or none: then it refuses every chat request with an
/// error that repeats it. Also the bodies of the chat requests it got.
fn local_model_server_answering(answer: Option<&str>) -> (String, Arc<Mutex<Vec<String>>>) {
    let refuses = answer.is_none();
    let delta = serde_json::json!({
        "choices": [{ "delta": { "content": answer }, "finish_reason": "stop" }]
    });
    let chat = format!("data: {delta}\n\ndata: [DONE]\n\n");
    let chats = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&chats);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).is_err() {
                continue;
            }
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            let mut status = "200 OK";
            let (content_type, reply) = if request_line.starts_with("GET /v1/api/tags") {
                // As Ollama lists them: one model here, one it runs in the cloud.
                (
                    "application/json",
                    r#"{"models":[{"name":"local-model"},{"name":"big-model","remote_host":"https://ollama.com:443"}]}"#
                        .to_string(),
                )
            } else if request_line.starts_with("GET /v1/models") {
                (
                    "application/json",
                    r#"{"object":"list","data":[{"id":"local-model","object":"model"}]}"#
                        .to_string(),
                )
            } else {
                let body = String::from_utf8_lossy(&body).into_owned();
                seen.lock().unwrap().push(body.clone());
                if refuses {
                    status = "401 Unauthorized";
                    let error = serde_json::json!({ "error": { "message": body } });
                    ("application/json", error.to_string())
                } else {
                    ("text/event-stream", chat.clone())
                }
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    (format!("http://{address}/v1"), chats)
}

#[test]
fn status_presets_budget_and_usage_without_a_provider() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let status = ok(&pagelamp(&home, &["ai"]));
    assert!(status.contains("No model providers yet"), "{status}");
    assert!(
        status.contains("course-calendar     no model chosen"),
        "{status}"
    );
    assert!(
        status.contains("Budget: ≈ $0.00 of $5.00 this month."),
        "{status}"
    );
    let presets = ok(&pagelamp(&home, &["ai", "presets"]));
    assert!(
        presets.contains("openai") && presets.contains("ollama") && presets.contains("custom"),
        "{presets}"
    );

    let set = ok(&pagelamp(&home, &["ai", "budget", "2.50"]));
    assert!(set.contains("of $2.50"), "{set}");
    let budget = json_out(&pagelamp(&home, &["--json", "ai", "budget"]));
    assert_eq!(budget["monthly_micro_usd"], 2_500_000);
    ok(&pagelamp(&home, &["ai", "budget", "off"]));
    assert!(ok(&pagelamp(&home, &["ai", "budget"])).contains("Budget: none"));
    assert!(failed(&pagelamp(&home, &["ai", "budget", "five"])).contains("US dollars"));

    assert!(
        ok(&pagelamp(&home, &["ai", "usage", "--month", "2026-08"]))
            .contains("No AI use in 2026-08.")
    );
    let estimate = ["ai", "estimate", "--feature", "course-calendar"];
    assert!(failed(&pagelamp(&home, &estimate)).contains("Choose at least one course."));
    let mut one = estimate.to_vec();
    one.extend(["--course", "DEMO101"]);
    let blocked = failed(&pagelamp(&home, &one));
    assert!(blocked.contains("blocked: no_model_chosen"), "{blocked}");
    assert!(failed(&pagelamp(&home, &["ai", "add", "nope"])).contains("unknown provider type"));
    // Nothing to remove without a provider; --all asks first (and can't, when piped).
    assert!(failed(&pagelamp(&home, &["ai", "remove", "openai"])).contains("no model provider"));
    assert!(failed(&pagelamp(&home, &["ai", "remove", "--all"])).contains("--yes"));
    let removed = json_out(&pagelamp(
        &home,
        &["--json", "ai", "remove", "--all", "--yes"],
    ));
    assert_eq!(removed["providers_removed"], 0);
}

#[test]
fn a_local_server_is_added_tested_chosen_and_removed() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    synced_demo_course_with_syllabus(&home, &temp.path().join("Courses"));
    let url = local_model_server();

    let added = json_out(&pagelamp(
        &home,
        &["--json", "ai", "add", "lm_studio", "--base-url", &url],
    ));
    let id = added["provider_id"].as_str().unwrap().to_string();
    assert!(id.starts_with("lm_studio-"), "{added}");
    assert_eq!(added["on_device"], true);
    let models = ok(&pagelamp(&home, &["ai", "models", &id]));
    assert!(models.contains("local-model  on this computer"), "{models}");
    let test = ok(&pagelamp(&home, &["ai", "test", &id, "local-model"]));
    assert!(test.starts_with("OK: answered in"), "{test}");

    // The disclosure comes first, and nothing is saved without consent.
    let asked = pagelamp(&home, &["ai", "use", "course-calendar", &id, "local-model"]);
    let shown = failed(&asked);
    assert!(
        shown.contains("runs on this computer: nothing leaves it"),
        "{shown}"
    );
    assert!(shown.contains("Generative AI can be wrong"), "{shown}");
    assert!(ok(&pagelamp(&home, &["ai"])).contains("course-calendar     no model chosen"));
    let missing = failed(&pagelamp(
        &home,
        &[
            "ai",
            "use",
            "course-calendar",
            &id,
            "no-such-model",
            "--yes",
        ],
    ));
    assert!(
        missing.contains("doesn't list 'no-such-model'"),
        "{missing}"
    );
    ok(&pagelamp(
        &home,
        &["ai", "use", "course-calendar", &id, "local-model", "--yes"],
    ));
    let status = ok(&pagelamp(&home, &["ai"]));
    assert!(status.contains("on this computer · ready"), "{status}");
    assert!(
        status.contains(&format!(
            "course-calendar     local-model on {id} (effort lowest)"
        )),
        "{status}"
    );

    // Free on this computer, even for a course whose materials may not go to a cloud service.
    let estimate = [
        "ai",
        "estimate",
        "--feature",
        "course-calendar",
        "--course",
        "DEMO101",
    ];
    assert!(ok(&pagelamp(&home, &estimate)).starts_with("Free ("));
    let sharing = pagelamp(&home, &["course", "sharing", "DEMO101", "not-allowed"]);
    assert!(stderr(&sharing).contains("won't send this course's material text"));
    ok(&sharing);
    assert!(ok(&pagelamp(&home, &estimate)).starts_with("Free ("));

    ok(&pagelamp(&home, &["ai", "use", "course-calendar", "off"]));
    assert!(failed(&pagelamp(&home, &estimate)).contains("blocked: no_model_chosen"));
    assert!(ok(&pagelamp(&home, &["ai", "remove", &id])).contains("Removed"));
    assert!(ok(&pagelamp(&home, &["ai"])).contains("No model providers yet"));
}

#[test]
fn a_not_allowed_course_is_blocked_for_a_cloud_model_from_the_cli() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    synced_demo_course_with_syllabus(&home, &temp.path().join("Courses"));
    // A key-less server that isn't this computer: a cloud model as far as question (b) goes.
    // Written directly, so no request is ever made to it.
    Store::open(&home.join("pagelamp.db"))
        .unwrap()
        .insert_model_provider(&ProviderRow {
            id: "school-llm".into(),
            preset: "lm_studio".into(),
            label: "School LLM".into(),
            wire: "openai_chat".into(),
            base_url: "https://llm.example.invalid/v1".into(),
            created_at: Utc::now().trunc_subsecs(0),
            last_probe_json: None,
        })
        .unwrap();
    let chosen = pagelamp(
        &home,
        &[
            "ai",
            "use",
            "course-calendar",
            "school-llm",
            "demo-model",
            "--yes",
            "--no-check",
        ],
    );
    ok(&chosen);
    assert!(stderr(&chosen).contains("It goes to LM Studio under your account"));
    assert!(stderr(&chosen).contains("Costs, if any, are set by whoever runs this server"));
    assert!(stderr(&chosen).contains("If PageLamp doesn't know this model's price"));
    assert!(stderr(&chosen).contains("it doesn't count toward your monthly budget"));

    let estimate = [
        "ai",
        "estimate",
        "--feature",
        "course-calendar",
        "--course",
        "DEMO101",
    ];
    assert!(ok(&pagelamp(&home, &estimate)).starts_with("Price unknown ("));
    ok(&pagelamp(
        &home,
        &["course", "sharing", "DEMO101", "not_allowed"],
    ));
    let blocked = failed(&pagelamp(&home, &estimate));
    assert!(
        blocked.contains("blocked: material_sharing_not_allowed"),
        "{blocked}"
    );
    let mut json = vec!["--json"];
    json.extend(estimate);
    let output = pagelamp(&home, &json);
    failed(&output);
    let body: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(body["would_block"], "material_sharing_not_allowed");
    assert_eq!(body["input_tokens"], 0, "nothing would be sent");
    // `explain` itself is refused before anything is sent (M3 DoD 1, the CLI entry point).
    ok(&pagelamp(
        &home,
        &[
            "ai",
            "use",
            "weekly-explanation",
            "school-llm",
            "demo-model",
            "--yes",
            "--no-check",
        ],
    ));
    let refused = failed(&pagelamp(&home, &["explain", "DEMO101", "--week", "1"]));
    assert!(
        refused.contains("blocked: material_sharing_not_allowed"),
        "{refused}"
    );
    ok(&pagelamp(
        &home,
        &["course", "sharing", "DEMO101", "not-sure"],
    ));
    ok(&pagelamp(&home, &estimate));
}

#[test]
fn remind_is_quiet_until_something_is_due_and_plan_and_note_need_a_model() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    synced_demo_course(&home, &temp.path().join("Courses"));
    // Nothing due (the digest's Monday reminder may be, so ask on a fresh week only when it
    // isn't): `--digest` always prints the digest.
    let digest = ok(&pagelamp(&home, &["remind", "--digest"]));
    assert!(digest.contains("This week"), "{digest}");
    assert!(digest.contains("DEMO101"), "{digest}");
    let output = pagelamp(&home, &["--json", "remind", "--digest"]);
    ok(&output);
    let body = json_out(&output);
    assert!(
        body["due"].is_array() && body["digest"]["courses"].is_array(),
        "{body}"
    );
    // Shown reminders don't come back.
    let again = pagelamp(&home, &["--json", "remind"]);
    ok(&again);
    assert_eq!(json_out(&again)["due"], serde_json::json!([]));

    let plan = failed(&pagelamp(&home, &["plan"]));
    assert!(plan.contains("blocked: no_model_chosen"), "{plan}");
    assert!(
        ok(&pagelamp(&home, &["explain", "DEMO101", "--saved"])).contains("No saved explanations.")
    );
    let note = failed(&pagelamp(&home, &["note"]));
    assert!(note.contains("blocked: no_model_chosen"), "{note}");
    assert!(ok(&pagelamp(&home, &["note", "--saved"])).contains("No saved weekly notes."));
}

/// PageLamp runs the ChatGPT and Claude plans only when the student starts the run (plan
/// D27): with no terminal (cron, a script; a spawned test has none), the model commands refuse
/// them first, before any other check. A Codex on PATH that leaves a mark if anything starts it guards that
/// nothing was run. An API key or a local model is not refused.
#[test]
fn plan_runs_without_a_terminal_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    synced_demo_course(&home, &temp.path().join("Courses"));
    let choice = |backend| ModelChoice {
        backend,
        model: "plan-model".into(),
        effort: Effort::Lowest,
    };
    let mut routing = BTreeMap::from([
        (AiFeature::StudyPlan, choice(BackendRef::Codex)),
        (AiFeature::WeeklyExplanation, choice(BackendRef::ClaudeCode)),
        (AiFeature::WeeklyNote, choice(BackendRef::Codex)),
        (AiFeature::CourseCalendar, choice(BackendRef::ClaudeCode)),
    ]);
    let store = Store::open(&home.join("pagelamp.db")).unwrap();
    store.set_setting("ai.routing", &routing).unwrap();
    // The student's own Codex on PATH, its disclosure read: the refusal is what stops the run.
    store
        .set_setting("ai.codex_source", &CodexSource::System)
        .unwrap();
    let app = App::open_at_with_secrets(home.clone(), Arc::new(MemorySecrets::new())).unwrap();
    // The ChatGPT plan's build switch is off: acknowledging needs it on (in this process only;
    // the spawned CLI refuses before it would matter).
    app.set_chatgpt_plan_offered_for_tests(true);
    let version = app
        .ai_status()
        .unwrap()
        .backends
        .iter()
        .find(|b| b.backend == BackendRef::Codex)
        .unwrap()
        .disclosure
        .version;
    app.acknowledge_ai_disclosure(&BackendRef::Codex, version)
        .unwrap();
    let bin = temp.path().join("bin");
    let path = cfg!(unix).then_some(bin.as_path());
    std::fs::create_dir_all(&bin).unwrap();
    let mark = temp.path().join("codex-ran");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let codex = bin.join("codex");
        // Shell builtins only: PATH is just `bin`, so `touch` would never be found.
        std::fs::write(
            &codex,
            format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 1\n", mark.display()),
        )
        .unwrap();
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    for args in [
        &["plan"][..],
        &["explain", "DEMO101"],
        &["note"],
        &["course", "calendar", "DEMO101", "--read"],
        &["--json", "note"],
    ] {
        let err = failed(&pagelamp_with_path(&home, args, path));
        assert!(
            err.contains("refused: unattended_plan_run"),
            "{args:?}: {err}"
        );
        assert!(
            err.contains(
                "PageLamp runs the ChatGPT and Claude plans only when you start the run yourself."
            ),
            "{args:?}: {err}"
        );
        assert!(
            err.contains(
                "For scheduled runs (cron), choose an API key or a model on this computer"
            ),
            "{args:?}: {err}"
        );
    }
    assert!(!mark.exists(), "no Codex was started");
    // What runs no model is unaffected.
    assert!(
        ok(&pagelamp_with_path(&home, &["note", "--saved"], path))
            .contains("No saved weekly notes.")
    );

    // An API key or a local model may run on a schedule (here the provider doesn't exist, so
    // the run fails later, for that reason).
    routing.insert(
        AiFeature::WeeklyNote,
        choice(BackendRef::Provider {
            provider_id: "lm_studio".into(),
        }),
    );
    store.set_setting("ai.routing", &routing).unwrap();
    let err = failed(&pagelamp_with_path(&home, &["note"], path));
    assert!(!err.contains("unattended_plan_run"), "{err}");
}

/// A build that doesn't offer the ChatGPT plan (`CHATGPT_PLAN_OFFERED`): `ai codex …` refuses
/// with the facade's message before anything is printed or started (status and sign-out still
/// work: see the next test).
#[test]
fn codex_commands_refuse_when_the_plan_is_not_offered() {
    if pagelamp_app::ai::CHATGPT_PLAN_OFFERED {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    for args in [
        &["ai", "codex", "install"][..],
        &["ai", "codex", "login"],
        &["ai", "codex", "use", "system"],
        &["ai", "codex", "cap", "5"],
        &["ai", "use", "study-plan", "codex", "gpt-6-luna", "--yes"],
    ] {
        let output = pagelamp(&home, args);
        let err = failed(&output);
        assert!(
            err.contains("The ChatGPT plan isn't available in this version of PageLamp"),
            "{args:?}: {err}"
        );
        assert!(
            stdout(&output).is_empty(),
            "{args:?}: nothing printed first"
        );
        assert!(!err.contains("Downloading"), "{args:?}: {err}");
    }
}

/// With the plan not offered, `ai codex status` says so and starts nothing: neither a Codex on
/// PATH nor a managed one runs, and no Codex sign-in folder appears. Signing out is clean-up:
/// with no sign-in folder nothing starts; with one, the Codex "Remove all AI data" would use
/// signs out, and nothing else runs.
#[cfg(unix)]
#[test]
fn codex_status_starts_nothing_when_the_plan_is_not_offered() {
    use std::os::unix::fs::PermissionsExt;
    if pagelamp_app::ai::CHATGPT_PLAN_OFFERED {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let bin = temp.path().join("bin");
    let mark = temp.path().join("codex-ran");
    // Codexes that note every start, with shell builtins only (PATH is just `bin`).
    let fake = |dir: &Path, who: &str| {
        std::fs::create_dir_all(dir).unwrap();
        let codex = dir.join("codex");
        std::fs::write(
            &codex,
            format!("#!/bin/sh\necho \"{who} $*\" >> '{}'\n", mark.display()),
        )
        .unwrap();
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    fake(&bin, "path");
    let started = || std::fs::read_to_string(&mark).unwrap_or_default();
    let run = |args: &[&str]| pagelamp_with_path(&home, args, Some(&bin));

    let text = ok(&run(&["ai", "codex", "status"]));
    assert_eq!(
        text.trim(),
        "The ChatGPT plan isn't available in this version of PageLamp."
    );
    let status = json_out(&run(&["--json", "ai", "codex", "status"]));
    assert_eq!(status["chatgpt_plan_offered"], false);
    assert_eq!(status["system_codex"], Value::Null);
    assert_eq!(status["login"]["state"], "signed_out");
    assert_eq!(started(), "", "no Codex was started");
    assert!(!home.join("codex-home").exists());

    // A managed Codex as well: status still starts nothing, and with no sign-in folder neither
    // does sign-out.
    fake(
        &home.join("runtimes").join("codex").join("0.1.0"),
        "managed",
    );
    ok(&run(&["ai", "codex", "status"]));
    ok(&run(&["ai", "codex", "logout"]));
    assert_eq!(started(), "");
    assert!(!home.join("codex-home").exists());

    // A sign-in folder left by an earlier build: the managed Codex signs out, and only that.
    std::fs::create_dir_all(home.join("codex-home")).unwrap();
    let text = ok(&run(&["ai", "codex", "logout"]));
    assert!(text.contains("isn't available"), "{text}");
    assert_eq!(started(), "managed logout\n");
}

/// A home with no course and a model on this computer (never asked: nothing listens there)
/// chosen for `feature`.
fn home_with_local_model(feature: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    ok(&pagelamp(&home, &["ai"]));
    Store::open(&home.join("pagelamp.db"))
        .unwrap()
        .insert_model_provider(&ProviderRow {
            id: "local-llm".into(),
            preset: "lm_studio".into(),
            label: "Local LLM".into(),
            wire: "openai_chat".into(),
            base_url: "http://127.0.0.1:9/v1".into(),
            created_at: Utc::now().trunc_subsecs(0),
            last_probe_json: None,
        })
        .unwrap();
    ok(&pagelamp(
        &home,
        &[
            "ai",
            "use",
            feature,
            "local-llm",
            "local-model",
            "--yes",
            "--no-check",
        ],
    ));
    (temp, home)
}

/// A week with nothing to write about: `ai estimate --feature weekly-note` and `note` both say
/// so with the facade's code (exit 1), before anything is sent. The model is on this computer
/// and is never asked.
#[test]
fn nothing_to_write_about_is_said_before_the_note_runs() {
    let (_temp, home) = home_with_local_model("weekly-note");
    for args in [
        &["ai", "estimate", "--feature", "weekly-note"][..],
        &["note"],
    ] {
        let output = pagelamp(&home, args);
        let err = failed(&output);
        assert!(
            err.contains("blocked: nothing_to_write — there is nothing to write about this week"),
            "{args:?}: {err}"
        );
        assert!(stdout(&output).is_empty(), "{args:?}: no estimate line");
    }
}

/// No course to plan for: `ai estimate --feature study-plan` and `plan` both say so with the
/// facade's code (exit 1), before anything is sent.
#[test]
fn no_course_to_plan_for_is_said_before_the_plan_runs() {
    let (_temp, home) = home_with_local_model("study-plan");
    for args in [
        &["ai", "estimate", "--feature", "study-plan"][..],
        &["plan"],
    ] {
        let output = pagelamp(&home, args);
        let err = failed(&output);
        assert!(
            err.contains("blocked: no_course_to_plan — there is no active course to plan for"),
            "{args:?}: {err}"
        );
        assert!(
            err.contains("hidden courses are skipped") && err.contains("course show <course>"),
            "{args:?}: {err}"
        );
        assert!(stdout(&output).is_empty(), "{args:?}: no estimate line");
    }
}

/// Choosing a model that Ollama on this computer runs in the cloud says so before anything is
/// saved: not "nothing leaves it", and its price is unknown, so that is asked about too. A model
/// Ollama runs here keeps the on-this-computer line.
#[test]
fn a_cloud_model_behind_a_local_server_is_disclosed_as_such() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    synced_demo_course(&home, &temp.path().join("Courses"));
    let url = local_model_server();
    let added = json_out(&pagelamp(
        &home,
        &["--json", "ai", "add", "ollama", "--base-url", &url],
    ));
    let id = added["provider_id"].as_str().unwrap().to_string();

    let shown = failed(&pagelamp(
        &home,
        &["ai", "use", "course-calendar", &id, "big-model"],
    ));
    assert!(!shown.contains("nothing leaves it"), "{shown}");
    // What this build sends, and nothing it doesn't do.
    assert!(
        shown.contains(
            "Your courses' names, term dates and current weeks, the titles, dates and week \
             numbers of their modules, materials, class events and deadlines, and for \
             explanations and course calendars the text of course materials."
        ),
        "{shown}"
    );
    assert!(
        shown.contains(
            "A study plan or a weekly note covers several courses, also those AI may not read \
             (which it says; their titles and dates go, never their text), and sends PageLamp's \
             ids, which include your Canvas site's address or your folder and file names. A study \
             plan also sends what you type with --note; a weekly note, how much of your study \
             plan you've done and what it has for today."
        ),
        "{shown}"
    );
    assert!(
        shown.contains("PageLamp can't confirm that this model does"),
        "{shown}"
    );
    assert!(
        shown.contains(
            "The material text of courses you answered not-allowed for is never sent to it."
        ),
        "{shown}"
    );
    assert!(shown.contains("price"), "{shown}");
    // Without asking the server, an Ollama model can't be confirmed either.
    let unchecked = failed(&pagelamp(
        &home,
        &[
            "ai",
            "use",
            "course-calendar",
            &id,
            "local-model",
            "--no-check",
        ],
    ));
    assert!(
        unchecked.contains("PageLamp can't confirm that this model does"),
        "{unchecked}"
    );
    // Unchecked, PageLamp doesn't know where it runs: the promise holds for the cloud case.
    assert!(
        unchecked.contains(
            "If it runs this model in the cloud, the material text of courses you answered \
             not-allowed for is never sent to it."
        ),
        "{unchecked}"
    );

    let shown = failed(&pagelamp(
        &home,
        &["ai", "use", "course-calendar", &id, "local-model"],
    ));
    assert!(
        shown.contains("runs on this computer: nothing leaves it"),
        "{shown}"
    );

    // Accepting the local model's note doesn't cover a model the server runs in the cloud.
    ok(&pagelamp(
        &home,
        &["ai", "use", "course-calendar", &id, "local-model", "--yes"],
    ));
    let next = failed(&pagelamp(
        &home,
        &["ai", "use", "course-calendar", &id, "big-model"],
    ));
    assert!(
        next.contains("PageLamp can't confirm that this model does"),
        "{next}"
    );
    ok(&pagelamp(
        &home,
        &["ai", "use", "course-calendar", &id, "big-model", "--yes"],
    ));
    // Each note is asked about once: both are accepted now.
    let again = pagelamp(&home, &["ai", "use", "course-calendar", &id, "local-model"]);
    ok(&again);
    assert!(
        !stderr(&again).contains("nothing leaves it"),
        "{}",
        stderr(&again)
    );
}

/// A syllabus reading that sent a course's materials to a model in the cloud and then failed
/// still gives the one-time sharing reminder, before its error.
#[test]
fn a_failed_cloud_reading_reminds_before_its_error() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    synced_demo_course_with_syllabus(&home, &temp.path().join("Courses"));
    let url = local_model_server();
    let added = json_out(&pagelamp(
        &home,
        &["--json", "ai", "add", "ollama", "--base-url", &url],
    ));
    let id = added["provider_id"].as_str().unwrap().to_string();
    ok(&pagelamp(
        &home,
        &["ai", "use", "course-calendar", &id, "big-model", "--yes"],
    ));
    // The stand-in answers a chat in a format Ollama doesn't use: the reading fails.
    let read = pagelamp(&home, &["course", "calendar", "DEMO101", "--read"]);
    let message = failed(&read);
    let reminder = message
        .find("went to a cloud AI service, or was on its way")
        .unwrap_or_else(|| panic!("{message}"));
    let error = message
        .find("error: ")
        .unwrap_or_else(|| panic!("{message}"));
    assert!(reminder < error, "{message}");
}

/// So does an explanation: one that sent a course's materials to a model in the cloud and then
/// failed gives the reminder before its error.
#[test]
fn a_failed_cloud_explanation_reminds_before_its_error() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join("Courses");
    let notes = root.join("DEMO101 Intro to Demo Studies/Week 1 notes.md");
    std::fs::create_dir_all(notes.parent().unwrap()).unwrap();
    std::fs::write(
        &notes,
        "# Week 1\n\nDemo studies begin with the idea of a placeholder.\n",
    )
    .unwrap();
    synced_demo_course(&home, &root);
    let url = local_model_server();
    let added = json_out(&pagelamp(
        &home,
        &["--json", "ai", "add", "ollama", "--base-url", &url],
    ));
    let id = added["provider_id"].as_str().unwrap().to_string();
    ok(&pagelamp(
        &home,
        &["ai", "use", "weekly-explanation", &id, "big-model", "--yes"],
    ));
    // The stand-in answers a chat in a format Ollama doesn't use: the explanation fails.
    let explain = pagelamp(&home, &["explain", "DEMO101"]);
    let message = failed(&explain);
    let reminder = message
        .find("was on its way when the explanation stopped")
        .unwrap_or_else(|| panic!("{message}"));
    let error = message
        .find("error: ")
        .unwrap_or_else(|| panic!("{message}"));
    assert!(reminder < error, "{message}");
}

/// DEMO101 with a syllabus that states its dates, and DEMO202 with slides only.
fn synced_syllabus_courses(home: &Path, root: &Path, syllabus: &str) {
    for (file, text) in [
        ("DEMO101 Intro to Demo Studies/Syllabus.md", syllabus),
        ("DEMO202 Demo Methods/Week 1/slides.md", "Sampling methods."),
    ] {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
    }
    ok(&pagelamp(home, &["folder", "add", root.to_str().unwrap()]));
    ok(&pagelamp(home, &["sync"]));
}

/// CAL-44 from the command line: `course calendar --read` says why a course can't be read and
/// sends nothing: a prohibited, turned-off or hidden course whichever model is chosen (one on this
/// computer too, D17), a "not allowed" one with a model in the cloud, a course with nothing to
/// read. Once it is allowed, the same command reads it.
#[test]
fn blocked_calendar_readings_say_why_and_send_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    synced_syllabus_courses(
        &home,
        &temp.path().join("Courses"),
        "# Syllabus\n\nClasses begin September 8, 2026. The last day of classes is December 8, \
         2026.\n",
    );
    let read = |course: &str| pagelamp(&home, &["course", "calendar", course, "--read"]);
    let blocked = |course: &str, reason: &str| {
        let message = failed(&read(course));
        assert!(
            message.contains(&format!("error: blocked: {reason} — ")),
            "{course}, {reason}: {message}"
        );
        let shown = json_out(&pagelamp(&home, &["--json", "course", "calendar", course]));
        assert_eq!(shown["blocked"], reason, "{course}");
        let proposals = shown["proposals"].as_array().unwrap();
        assert!(proposals.iter().all(|p| p["origin"] == "scan"), "{course}");
    };
    blocked("DEMO101", "no_model_chosen");

    let (url, chats) = local_model_server_answering(Some(r#"{"ok":true}"#));
    let added = json_out(&pagelamp(
        &home,
        &["--json", "ai", "add", "ollama", "--base-url", &url],
    ));
    let id = added["provider_id"].as_str().unwrap().to_string();
    let course = |args: &[&str]| {
        let mut command = vec!["course"];
        command.extend(args);
        ok(&pagelamp(&home, &command));
    };
    for model in ["local-model", "big-model"] {
        ok(&pagelamp(
            &home,
            &["ai", "use", "course-calendar", &id, model, "--yes"],
        ));
        course(&["policy", "DEMO101", "prohibited"]);
        blocked("DEMO101", "course_policy_prohibited");
        course(&["policy", "DEMO101", "unknown"]);
        course(&["ai-access", "DEMO101", "off"]);
        blocked("DEMO101", "course_ai_turned_off");
        course(&["ai-access", "DEMO101", "on"]);
        course(&["hide", "DEMO101"]);
        blocked("DEMO101", "course_hidden");
        course(&["show", "DEMO101"]);
        blocked("DEMO202", "no_readable_materials");
    }
    // `big-model` runs in the cloud.
    course(&["sharing", "DEMO101", "not-allowed"]);
    blocked("DEMO101", "material_sharing_not_allowed");
    assert!(chats.lock().unwrap().is_empty());

    // "Not sure" goes ahead (the stand-in's answer is no use, so the reading fails).
    course(&["sharing", "DEMO101", "not-sure"]);
    let message = failed(&read("DEMO101"));
    assert!(!message.contains("blocked"), "{message}");
    assert!(
        message.contains("went to a cloud AI service, or was on its way"),
        "{message}"
    );
    let sent = chats.lock().unwrap();
    assert!(
        !sent.is_empty()
            && sent
                .iter()
                .all(|s| s.contains("The last day of classes is"))
    );
}

/// `course calendar` lists every material a reading uses: those it reads, and lecture notes of
/// which AI gets only the passages with dates. Notes without any aren't in the list.
#[test]
fn the_calendar_lists_every_material_a_reading_uses() {
    let temp = tempfile::tempdir().unwrap();
    let (home, root) = (temp.path().join("home"), temp.path().join("Courses"));
    for (file, text) in [
        ("Lecture 1.md", "# Lecture 1\n\nMidterm: October 14.\n"),
        ("Lecture 2.md", "# Lecture 2\n\nSampling methods.\n"),
    ] {
        let file = root.join("DEMO101 Intro to Demo Studies/Week 1").join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
    }
    synced_syllabus_courses(
        &home,
        &root,
        "# Syllabus\n\nOffice hours are on Tuesdays.\n",
    );
    let shown = ok(&pagelamp(&home, &["course", "calendar", "DEMO101"]));
    let listed: Vec<&str> = shown
        .lines()
        .skip_while(|line| *line != "Materials a reading uses:")
        .skip(1)
        .take_while(|line| line.starts_with("  ["))
        .collect();
    assert_eq!(
        listed,
        [
            "  [read] Syllabus.md",
            "  [only its passages with dates, by AI] Lecture 1.md"
        ],
        "{shown}"
    );
}

/// Source choices that can't be read: the list and the scan say so, also when AI reading is
/// blocked for another reason (or not set up at all).
#[test]
fn unreadable_source_choices_are_said_with_the_list_and_the_scan() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let syllabus = "# Syllabus\n\nClasses begin September 8, 2026.\n";
    synced_syllabus_courses(&home, &temp.path().join("Courses"), syllabus);
    let said = "can't read which of this course's materials you left out";
    let show = || ok(&pagelamp(&home, &["course", "calendar", "DEMO101"]));
    assert!(!show().contains(said));
    Store::open(&home.join("pagelamp.db"))
        .unwrap()
        .conn()
        .execute("UPDATE courses SET calendar_sources = 'no list'", [])
        .unwrap();
    let shown = show();
    assert!(shown.contains(said), "{shown}");
    assert!(shown.contains("not now (no_model_chosen)"), "{shown}");
    let scan = ["course", "calendar", "DEMO101", "--scan"];
    let scanned = ok(&pagelamp(&home, &scan));
    assert!(scanned.contains("The scan had nothing to read."));
    assert!(scanned.contains(said) && !scanned.contains("nothing new"));
}

/// The canary check of the model-access design §4.4 for a reading over HTTP, with the real
/// command at its most talkative: no course text and no part of the prompt in its logs, its
/// temporary folder or any other file of the data folder but the database (what the database may
/// hold is `calendar_canary` in pagelamp-app).
#[test]
fn a_syllabus_reading_leaves_no_course_text_in_files_or_logs() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    // Dates follow today: without term dates, a reading only takes dates near it.
    let first_class = chrono::Local::now().date_naive() - chrono::TimeDelta::days(13);
    let quote = format!(
        "Classes begin {} (quotecanary).",
        first_class.format("%B %-d, %Y")
    );
    synced_syllabus_courses(
        &home,
        &temp.path().join("Courses"),
        &format!("# Syllabus\n\n{quote}\n\nOffice hours are in the plaincanary room.\n"),
    );
    let extraction = serde_json::json!({
        "stated_term": { "text": null, "quote": null, "source": null },
        "claims": [{ "kind": "first_class", "date": first_class.to_string(), "end_date": null,
                     "label": "", "quote": quote, "source": "c1" }],
        "weeks": [],
        "not_found": ["last_class"]
    });
    let scratch = temp.path().join("tmp");
    std::fs::create_dir_all(&scratch).unwrap();
    let env = [
        ("PAGELAMP_LOG", Path::new("trace")),
        ("TMPDIR", &scratch),
        ("TEMP", &scratch),
        ("TMP", &scratch),
    ];
    let canaries = [
        "quotecanary",
        "plaincanary",
        "<course_material",
        "You read a university course's syllabus",
    ];
    let answer = extraction.to_string();
    // One reading that works, then one the server refuses, repeating what it was sent.
    for answer in [Some(answer.as_str()), None] {
        let (url, chats) = local_model_server_answering(answer);
        let added = json_out(&pagelamp(
            &home,
            &["--json", "ai", "add", "lm_studio", "--base-url", &url],
        ));
        let id = added["provider_id"].as_str().unwrap().to_string();
        ok(&pagelamp(
            &home,
            &["ai", "use", "course-calendar", &id, "local-model", "--yes"],
        ));
        let read = pagelamp_with(&home, &env, &["course", "calendar", "DEMO101", "--read"]);
        if answer.is_some() {
            let shown = ok(&read);
            assert!(shown.contains("read by AI") && shown.contains("quotecanary"));
            assert!(!shown.contains("plaincanary"), "{shown}");
            for canary in canaries {
                assert!(!stderr(&read).contains(canary), "{}", stderr(&read));
            }
        } else {
            failed(&read);
        }
        let sent = chats.lock().unwrap().join("\n");
        for canary in canaries {
            assert!(sent.contains(canary), "{canary} in {sent}");
        }
    }

    let mut texts = Vec::new();
    let mut folders = vec![home.clone(), scratch];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                folders.push(path);
            } else if !name.starts_with("pagelamp.db") {
                let bytes = std::fs::read(&path).unwrap();
                texts.push((name, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
    }
    // The refused run is in the log, so its text would be too.
    assert!(
        texts
            .iter()
            .any(|(name, text)| name.ends_with(".log") && text.contains("model call failed")),
        "{texts:?}"
    );
    for (name, text) in texts {
        for canary in canaries {
            assert!(!text.contains(canary), "{canary} in {name}: {text}");
        }
    }
}

/// A custom server on this computer: added without a key, its models count as in the cloud,
/// so `ai use … --yes` accepts the cloud note, and `ai status` then says it is ready.
#[test]
fn a_custom_server_here_is_ready_once_its_note_is_accepted() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let url = local_model_server();
    let added = json_out(&pagelamp(
        &home,
        &["--json", "ai", "add", "custom", "--base-url", &url],
    ));
    let id = added["provider_id"].as_str().unwrap().to_string();
    let line = |status: &str| {
        status
            .lines()
            .find(|line| line.trim_start().starts_with(id.as_str()))
            .unwrap_or_else(|| panic!("{status}"))
            .to_string()
    };
    assert!(line(&ok(&pagelamp(&home, &["ai"]))).contains("not accepted yet"));
    let shown = failed(&pagelamp(
        &home,
        &["ai", "use", "course-calendar", &id, "local-model"],
    ));
    assert!(
        shown.contains("can't confirm that this model does"),
        "{shown}"
    );
    ok(&pagelamp(
        &home,
        &["ai", "use", "course-calendar", &id, "local-model", "--yes"],
    ));
    let ready = line(&ok(&pagelamp(&home, &["ai"])));
    assert!(ready.contains("ready"), "{ready}");
}

/// Unchecked, an Ollama model may turn out to run here or in the cloud: `ai use --no-check`
/// shows both notes and accepts both, so a reading passes wherever the daemon then puts it.
#[test]
fn an_unchecked_ollama_model_gets_both_notes() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let url = local_model_server();
    let added = json_out(&pagelamp(
        &home,
        &["--json", "ai", "add", "ollama", "--base-url", &url],
    ));
    let id = added["provider_id"].as_str().unwrap().to_string();
    let chosen = pagelamp(
        &home,
        &[
            "ai",
            "use",
            "course-calendar",
            &id,
            "local-model",
            "--no-check",
            "--yes",
        ],
    );
    ok(&chosen);
    let shown = stderr(&chosen);
    assert!(
        shown.contains("Both notes below are accepted now"),
        "{shown}"
    );
    assert!(
        shown.contains("runs on this computer: nothing leaves it"),
        "{shown}"
    );
    assert!(
        shown.contains("can't confirm that this model does"),
        "{shown}"
    );
    let status = ok(&pagelamp(&home, &["ai"]));
    assert!(
        status.contains("accepted for models on this computer and in the cloud"),
        "{status}"
    );
    // Checked now, the model runs here: nothing more to accept.
    let checked = pagelamp(&home, &["ai", "use", "course-calendar", &id, "local-model"]);
    ok(&checked);
    assert!(
        !stderr(&checked).contains("What PageLamp sends"),
        "{}",
        stderr(&checked)
    );
}

/// A feature this build doesn't run (`AI_FEATURES`): `ai use` and `ai estimate` say so before
/// anything is shown, asked or saved, and neither the status nor the help offers it. `off` works
/// for every feature, so a choice an earlier version stored can be cleared.
#[test]
fn features_this_build_does_not_run_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let url = local_model_server();
    let added = json_out(&pagelamp(
        &home,
        &["--json", "ai", "add", "lm_studio", "--base-url", &url],
    ));
    let id = added["provider_id"].as_str().unwrap().to_string();
    let here: Vec<String> = AI_FEATURES
        .iter()
        .map(|feature| feature.as_str().replace('_', "-"))
        .collect();
    let status = ok(&pagelamp(&home, &["ai"]));
    let use_help = ok(&pagelamp(&home, &["ai", "use", "--help"]));
    let estimate_help = ok(&pagelamp(&home, &["ai", "estimate", "--help"]));
    for name in &here {
        for text in [&status, &use_help, &estimate_help] {
            assert!(text.contains(name.as_str()), "{name}: {text}");
        }
    }
    for feature in AiFeature::ALL {
        if AI_FEATURES.contains(&feature) {
            continue;
        }
        let name = feature.as_str().replace('_', "-");
        for text in [&status, &use_help, &estimate_help] {
            assert!(!text.contains(&name), "{name}: {text}");
        }
        // What is missing is a model for it: the student's AI app makes study plans already.
        let what = match feature {
            AiFeature::StudyPlan => "study plans",
            AiFeature::WeeklyExplanation => "weekly explanations",
            AiFeature::WeeklyNote => "weekly notes",
            AiFeature::CourseCalendar => "syllabus reading",
        };
        let refusal = format!(
            "this version of PageLamp doesn't use a model for {what} yet. AI features here: {}.",
            here.join(", ")
        );
        for args in [
            &["ai", "use", &name, &id, "local-model", "--yes"][..],
            &["ai", "use", &name, &id],
            &["ai", "estimate", "--feature", &name],
        ] {
            let output = pagelamp(&home, args);
            let err = failed(&output);
            assert!(err.contains(&refusal), "{args:?}: {err}");
            assert!(!err.contains("What PageLamp sends"), "{args:?}: {err}");
            assert!(stdout(&output).is_empty(), "{args:?}");
        }
        ok(&pagelamp(&home, &["ai", "use", &name, "off"]));
    }
    assert!(
        ok(&pagelamp(&home, &["ai"])).contains("not accepted yet"),
        "no note was accepted on the way"
    );
}

/// A syllabus reading has no week: without an outline or a schedule to read, it says that, not
/// that a week has no readable materials (the course's week 1 has some).
#[test]
fn a_reading_without_an_outline_does_not_speak_of_a_week() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    synced_demo_course(&home, &temp.path().join("Courses"));
    let url = local_model_server();
    let added = json_out(&pagelamp(
        &home,
        &["--json", "ai", "add", "lm_studio", "--base-url", &url],
    ));
    let id = added["provider_id"].as_str().unwrap().to_string();
    ok(&pagelamp(
        &home,
        &["ai", "use", "course-calendar", &id, "local-model", "--yes"],
    ));
    for args in [
        &["course", "calendar", "DEMO101", "--read"][..],
        &[
            "ai",
            "estimate",
            "--feature",
            "course-calendar",
            "--course",
            "DEMO101",
        ],
    ] {
        let blocked = failed(&pagelamp(&home, args));
        assert!(
            blocked.contains(
                "blocked: no_readable_materials — there is no readable outline or schedule"
            ),
            "{args:?}: {blocked}"
        );
        assert!(!blocked.contains("week"), "{args:?}: {blocked}");
    }
}
