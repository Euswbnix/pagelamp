//! `pagelamp ai …` and `pagelamp course sharing` end to end, with a temporary PAGELAMP_HOME,
//! synthetic course folders and a local stand-in for LM Studio on 127.0.0.1. Only key-less
//! providers are used, so nothing reads or writes the real OS keychain, and nothing leaves
//! this computer.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use chrono::{SubsecRound, Utc};
use pagelamp_app::ai::AI_FEATURES;
use pagelamp_core::ai::{AiFeature, ProviderRow};
use pagelamp_core::store::Store;
use serde_json::Value;

/// Like `tests/cli.rs`: every location `pagelamp` could fall back to points into `home`.
fn pagelamp(home: &Path, args: &[&str]) -> Output {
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
                (
                    "text/event-stream",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"ok\\\":true}\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
                        .to_string(),
                )
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    format!("http://{address}/v1")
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
    ok(&pagelamp(
        &home,
        &["course", "sharing", "DEMO101", "not-sure"],
    ));
    ok(&pagelamp(&home, &estimate));
}

/// A build that doesn't offer the ChatGPT plan (`CHATGPT_PLAN_OFFERED`): `ai codex …` refuses
/// with the facade's message before anything is printed or started (status and sign-out, which
/// clean up, still work; they aren't run here because they would look for a `codex` on PATH).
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
            "Your courses' names and term dates, the titles, dates and week numbers of their \
             modules, materials and class events (which can include some deadlines), and for \
             course calendars the text of course materials."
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
