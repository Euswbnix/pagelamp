//! The `pagelamp` binary end to end, with a temporary PAGELAMP_HOME and synthetic course
//! folders. Commands that would store secrets in the real OS keychain are only exercised up to
//! their input validation.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

use pagelamp_core::model::{CourseUpsert, LmsCourseInfo, SourceKind, SourceRecord};
use pagelamp_core::paths::db_path_in;
use pagelamp_core::store::Store;
use pagelamp_core::term::CONFIRMED_DATES_KEY;
use serde_json::{Value, json};

fn pagelamp(home: &Path, args: &[&str]) -> Output {
    pagelamp_with_stdin(home, args, "")
}

/// `pagelamp` with every location it could fall back to pointed into the temp dir `home`:
/// the data dir, the home directory and the AI apps' config locations (Codex, Claude
/// Desktop on Windows/Linux). Developer log settings and AppImage variables are cleared.
fn base_command(home: &Path) -> Command {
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
    command
}

fn pagelamp_with_stdin(home: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = base_command(home)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn json_out(output: &Output) -> Value {
    serde_json::from_str(&ok(output)).unwrap()
}

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn demo_courses(root: &Path) {
    write(
        root,
        "DEMO101 Intro to Demo Studies/Week 1/notes.md",
        "# Basics\nphotosynthesis converts light",
    );
    write(
        root,
        "DEMO101 Intro to Demo Studies/Week 2/cycle.txt",
        "the calvin cycle fixes carbon",
    );
    write(
        root,
        "DEMO202 Advanced Demo Studies/kinetics.md",
        "enzyme kinetics",
    );
}

#[test]
fn folder_add_sync_and_read_commands() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);

    let empty = pagelamp(&home, &["sync"]);
    assert!(ok(&empty).contains("No sources yet"));

    let added = pagelamp(
        &home,
        &[
            "folder",
            "add",
            courses.to_str().unwrap(),
            "--term-start",
            "2026-09-07",
        ],
    );
    let stdout = ok(&added);
    assert!(stdout.contains("Added Courses (folder:"), "{stdout}");
    let stderr = String::from_utf8_lossy(&added.stderr);
    assert!(
        stderr.contains("stores nothing remotely"),
        "first add shows the disclosure: {stderr}"
    );
    // The same sentence as in the app's `disclosure.full`.
    assert!(
        stderr.contains(
            "It sends a course's materials to a cloud AI service only if you set one up, say that \
             this is allowed for the course, and start the reading yourself."
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "If you turn on the weekly note for Mondays, PageLamp also writes one by itself once \
             on a Monday while it's running (when it starts, or within the hour if it's already \
             running), unless you already wrote one that day, and never over your monthly budget. \
             For it, PageLamp sends the titles and dates of your courses' materials and deadlines \
             and how much of your study plan you've done, but no text from your materials, to the \
             model you chose for weekly notes."
        ),
        "{stderr}"
    );
    // …but only once.
    let again = pagelamp(&home, &["folder", "add", courses.to_str().unwrap()]);
    ok(&again);
    assert!(!String::from_utf8_lossy(&again.stderr).contains("stores nothing remotely"));

    let synced = pagelamp(&home, &["sync"]);
    assert!(ok(&synced).contains("ok — 2 courses, 3 materials"));

    let list = json_out(&pagelamp(&home, &["--json", "courses"]));
    let codes: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["course"]["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["DEMO101", "DEMO202"]);
    assert!(ok(&pagelamp(&home, &["courses"])).contains("DEMO101 Intro to Demo Studies"));

    let hits = json_out(&pagelamp(&home, &["--json", "search", "calvin"]));
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert!(
        ok(&pagelamp(
            &home,
            &["search", "calvin", "--course", "DEMO101"]
        ))
        .contains("cycle.txt")
    );

    let status = json_out(&pagelamp(&home, &["--json", "status"]));
    assert_eq!(status["counts"]["courses"], 2);
    assert!(status["last_synced_at"].is_string());
    assert!(ok(&pagelamp(&home, &["status"])).contains("Courses: 2 (0 hidden)"));
    let sources = json_out(&pagelamp(&home, &["--json", "sources"]));
    assert_eq!(sources.as_array().unwrap().len(), 1);
}

#[test]
fn course_settings_commands() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));

    ok(&pagelamp(&home, &["course", "ai-access", "DEMO101", "off"]));
    ok(&pagelamp(
        &home,
        &[
            "course",
            "policy",
            "demo202",
            "prohibited",
            "--note",
            "syllabus §2",
        ],
    ));
    // The JSON spelling of a policy is accepted as well as the kebab-case one.
    ok(&pagelamp(
        &home,
        &["course", "policy", "DEMO101", "learning_aid"],
    ));
    ok(&pagelamp(
        &home,
        &["course", "policy", "DEMO101", "allowed-with-citation"],
    ));
    ok(&pagelamp(
        &home,
        &["course", "term", "DEMO101", "--start", "2026-09-08"],
    ));
    let list = json_out(&pagelamp(&home, &["--json", "courses"]));
    assert_eq!(list[0]["course"]["ai_policy"], "allowed_with_citation");
    assert_eq!(list[0]["ai_materials"], "turned_off");
    assert_eq!(list[0]["course"]["term_source"], "user");
    assert_eq!(list[1]["ai_materials"], "withheld_by_policy");
    assert_eq!(list[1]["course"]["ai_policy_note"], "syllabus §2");

    ok(&pagelamp(&home, &["course", "term", "DEMO101", "--clear"]));
    let hidden = json_out(&pagelamp(&home, &["--json", "course", "hide", "DEMO202"]));
    assert_eq!(hidden["saved"], true);
    let list = json_out(&pagelamp(&home, &["--json", "courses"]));
    // No course.toml and no --term-start: nothing synced to fall back to.
    assert_eq!(list[0]["course"]["term_source"], "none");
    assert_eq!(list[1]["course"]["hidden"], true);
    ok(&pagelamp(&home, &["course", "show", "DEMO202"]));

    let unknown = pagelamp(&home, &["course", "hide", "NOPE999"]);
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("error:"));
    let no_dates = pagelamp(&home, &["course", "term", "DEMO101"]);
    assert!(!no_dates.status.success());
}

#[test]
fn mcp_config_and_schema() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let code = ok(&pagelamp(&home, &["mcp-config", "claude-code"]));
    assert!(
        code.starts_with("claude mcp add --scope user --env "),
        "{code}"
    );
    assert!(code.contains("--transport stdio pagelamp -- "), "{code}");
    assert!(code.contains(home.to_str().unwrap()));

    let desktop = ok(&pagelamp(&home, &["mcp-config", "claude-desktop"]));
    let desktop: Value = serde_json::from_str(&desktop).unwrap();
    assert_eq!(desktop["mcpServers"]["pagelamp"]["args"], json!(["mcp"]));
    assert_eq!(
        desktop["mcpServers"]["pagelamp"]["env"]["PAGELAMP_HOME"],
        json!(home.to_str().unwrap())
    );
    let all = json_out(&pagelamp(&home, &["--json", "mcp-config"]));
    assert_eq!(all.as_array().unwrap().len(), 4);

    let schema = json_out(&pagelamp(&home, &["schema"]));
    assert!(schema["$defs"]["CourseSummary"].is_object());
}

#[test]
fn ical_add_rejects_bad_urls_before_touching_anything() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let output = pagelamp_with_stdin(&home, &["ical", "add"], "not a url secret-token\n");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not a valid calendar feed URL"), "{stderr}");
    assert!(
        !stderr.contains("secret-token"),
        "the secret is never echoed: {stderr}"
    );
    assert!(
        json_out(&pagelamp(&home, &["--json", "sources"]))
            .as_array()
            .unwrap()
            .is_empty()
    );
}

/// A running `pagelamp … mcp` with line-based JSON-RPC over its stdin/stdout.
struct McpSession {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start(home: &Path, args: &[&str]) -> McpSession {
        let mut child = base_command(home)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        McpSession {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn send(&mut self, message: Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).expect("every stdout line is JSON-RPC")
    }

    /// Send a request and wait for its answer.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.receive()
    }

    fn initialize(&mut self, client_name: &str) -> Value {
        let init = self.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": client_name, "version": "9.9"}}),
        );
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        init
    }

    /// Close stdin (the server exits) and return its exit status and stderr.
    fn finish(mut self) -> (std::process::ExitStatus, String) {
        drop(self.stdin.take());
        let status = self.child.wait().unwrap();
        let mut stderr = String::new();
        std::io::Read::read_to_string(&mut self.child.stderr.take().unwrap(), &mut stderr).unwrap();
        (status, stderr)
    }
}

fn tool_text(result: &Value) -> &str {
    result["result"]["content"][0]["text"].as_str().unwrap()
}

#[test]
fn mcp_speaks_json_rpc_on_stdout_only() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));

    let mut mcp = McpSession::start(&home, &["mcp"]);
    let init = mcp.initialize("cli-test");
    assert_eq!(init["result"]["serverInfo"]["name"], "pagelamp");
    let result = mcp.request(
        "tools/call",
        json!({"name": "search_materials", "arguments": {"query": "calvin"}}),
    );
    let text = tool_text(&result);
    assert!(
        text.contains("<course_material") && text.contains("«calvin»"),
        "{text}"
    );
    let (status, stderr) = mcp.finish();
    assert!(status.success());
    assert!(stderr.is_empty(), "no log noise: {stderr}");
}

#[test]
fn canvas_add_fails_cleanly_and_stores_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let bad_url = pagelamp_with_stdin(
        &home,
        &["canvas", "add", "--base-url", "ftp://lms.example.edu"],
        "demo-not-a-real-token\n",
    );
    assert!(!bad_url.status.success());
    // A local port nobody listens on: the token check fails fast, without real network use.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let base_url = format!("http://127.0.0.1:{port}");
    let output = pagelamp_with_stdin(
        &home,
        &["canvas", "add", "--base-url", &base_url],
        "demo-not-a-real-token\n",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert!(
        stderr.contains("personal use only") && stderr.contains("Approved Integrations"),
        "{stderr}"
    );
    assert!(!stderr.contains("demo-not-a-real-token"));
    assert!(
        json_out(&pagelamp(&home, &["--json", "sources"]))
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn doctor_report_and_log_files() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    let sync = ok(&pagelamp(&home, &["sync"]));
    assert!(
        sync.contains("s\n") || sync.contains(" s"),
        "elapsed time shown: {sync}"
    );

    let doctor = ok(&pagelamp(&home, &["doctor"]));
    assert!(doctor.contains("Database: ok (schema"), "{doctor}");
    assert!(doctor.contains("Source folder: ok"), "{doctor}");
    assert!(doctor.contains("Courses: 2"), "{doctor}");
    let doctor_json = json_out(&pagelamp(&home, &["--json", "doctor"]));
    assert_eq!(doctor_json["courses"], 2);
    // The CLI is its own extraction worker, and the sync above read the files through it.
    assert!(doctor.contains("Extraction worker: ok ("), "{doctor}");
    assert_eq!(doctor_json["extract_worker"]["status"], "ok");
    assert!(doctor_json["extract_worker"]["spawn_ms"].is_u64());
    assert_eq!(doctor_json["unreadable_files"], serde_json::json!([]));

    // The app log file exists, has the sync line, and no course names at info level.
    let logs = home.join("logs");
    let log_file = std::fs::read_dir(&logs)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("app-"))
        .expect("app log file");
    let log = std::fs::read_to_string(log_file).unwrap();
    assert!(log.contains("folder sync ok: 2 courses"), "{log}");
    assert!(log.contains(" pid="), "{log}");
    assert!(
        !log.contains("DEMO101") && !log.contains("photosynthesis"),
        "{log}"
    );

    // The report pseudonymises course names and goes to a file on request.
    let out = temp.path().join("report.md");
    let written = pagelamp(&home, &["report", "--out", out.to_str().unwrap()]);
    ok(&written);
    let report = std::fs::read_to_string(&out).unwrap();
    assert!(
        report.starts_with("# PageLamp diagnostic report"),
        "{report}"
    );
    assert!(report.contains("- folder: ok"), "{report}");
    assert!(report.contains("- Extraction worker: ok ("), "{report}");
    assert!(
        !report.contains("DEMO101") && !report.contains("Intro to Demo Studies"),
        "{report}"
    );
    assert!(ok(&pagelamp(&home, &["report"])).contains("## Recent log"));
}

/// The whole `logs/<prefix>*.log` text.
fn log_text(home: &Path, prefix: &str) -> String {
    std::fs::read_dir(home.join("logs"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect()
}

#[test]
fn mcp_sessions_are_logged_without_arguments_or_output() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));

    let mut mcp = McpSession::start(&home, &["-v", "mcp"]);
    // A client name with a line break right before a token: neither may reach the log.
    mcp.initialize("demo-client\n1234~AbCdEfGhIjKlMnOp");
    let found = mcp.request(
        "tools/call",
        json!({"name": "search_materials", "arguments": {"query": "calvin zebra-demo-query"}}),
    );
    let text = tool_text(&found);
    let material_id = text
        .split("id=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap()
        .to_string();
    let read = mcp.request(
        "tools/call",
        json!({"name": "read_material", "arguments": {"material_id": material_id}}),
    );
    assert!(tool_text(&read).contains("fixes carbon"));
    // An unknown course in a prompt: rmcp logs error responses, with their arguments.
    let prompt = mcp.request(
        "prompts/get",
        json!({"name": "weekly_review", "arguments": {"course": "ZEBRA-COURSE-QUERY"}}),
    );
    assert!(prompt.get("error").is_some(), "{prompt}");
    let (status, _) = mcp.finish();
    assert!(status.success());

    let log = log_text(&home, "mcp-");
    let version = env!("CARGO_PKG_VERSION");
    assert!(
        log.contains(&format!("MCP server {version} started (pid ")),
        "{log}"
    );
    assert!(
        log.contains(r#"client "demo-client <redacted-token>" "9.9", protocol "2025-06-18""#),
        "{log}"
    );
    assert!(log.contains(r#"tool "search_materials": ok"#), "{log}");
    assert!(log.contains(r#"tool "read_material": ok"#), "{log}");
    assert!(log.contains("MCP server stopped ("), "{log}");
    // rmcp logs error responses (warn) and whole results (debug): none of it is kept.
    assert!(!log.contains("rmcp"), "{log}");
    for absent in [
        "AbCdEfGh",
        "zebra-demo-query",
        "calvin",
        "fixes carbon",
        "ZEBRA-COURSE-QUERY",
        "DEMO101",
    ] {
        assert!(!log.contains(absent), "{absent} in log:\n{log}");
    }
}

/// An AI app may only ask what the server is and close the pipe again: nothing failed.
#[test]
fn mcp_probe_without_a_session_is_no_failure() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let mut mcp = McpSession::start(&home, &["mcp"]);
    let answer = mcp.request(
        "server/discover",
        json!({"_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "demo-client", "version": "9.9"},
            "io.modelcontextprotocol/clientCapabilities": {},
        }}),
    );
    assert!(answer.get("result").is_some(), "{answer}");
    let (status, stderr) = mcp.finish();
    assert!(status.success(), "{stderr}");
    assert_eq!(stderr, "");
    let log = log_text(&home, "mcp-");
    assert!(
        log.contains("MCP server stopped (client disconnected before a session)"),
        "{log}"
    );
    assert!(!log.contains("failed"), "{log}");
}

#[cfg(unix)]
#[test]
fn mcp_logs_being_terminated() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let mut mcp = McpSession::start(&home, &["mcp"]);
    mcp.initialize("demo-client");
    let killed = Command::new("kill")
        .args(["-TERM", &mcp.child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    // With stdin still open (a client that signals before closing the pipe): the process
    // must end by itself.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        if let Some(status) = mcp.child.try_wait().unwrap() {
            break status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "still running 10 s after SIGTERM"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(status.success(), "{status:?}");
    let log = log_text(&home, "mcp-");
    assert!(log.contains("MCP server stopped (terminated)"), "{log}");
    drop(mcp);
}

#[cfg(unix)]
#[test]
fn a_closed_pipe_ends_the_command_quietly_without_a_crash_record() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    // Like `pagelamp sources | head -c 0`: the reader is gone before anything is written
    // (closed right after spawning, long before the process has started up).
    let mut child = base_command(&home)
        .arg("sources")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let output = child.wait_with_output().unwrap();
    assert_ne!(output.status.code(), Some(101), "no panic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert!(!home.join("logs").join("last-crash.json").exists());
}

#[test]
fn course_term_needs_dates_or_clear_and_report_speaks_json() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let output = pagelamp(&home, &["course", "term", "DEMO101"]);
    assert_eq!(output.status.code(), Some(2), "a usage error");
    let report = json_out(&pagelamp(&home, &["--json", "report"]));
    assert!(
        report["report"]
            .as_str()
            .unwrap()
            .starts_with("# PageLamp diagnostic report")
    );
}

/// The dates line says what each source gave: the LMS names no exams, and sometimes no end.
#[test]
fn the_dates_line_names_the_source_of_each_date() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    ok(&pagelamp(&home, &["courses"]));
    let store = Store::open(&db_path_in(&home)).unwrap();
    let source = "canvas:q.utoronto.ca";
    store
        .upsert_source(&SourceRecord {
            id: source.into(),
            kind: SourceKind::Canvas,
            label: "Demo LMS".into(),
            config: json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    let date = |day: &str| Some(day.parse().unwrap());
    let courses = [
        ("1", "DEM332H5 F LEC0101 20269", date("2026-12-08")),
        ("2", "DEM240H5 F LEC0101 20269", None),
    ];
    for (id, code, end) in courses {
        store
            .upsert_course(&CourseUpsert {
                id: format!("{source}/course/{id}"),
                source_id: source.into(),
                external_id: id.into(),
                code: Some(code.into()),
                name: "Demo".into(),
                term_start: date("2026-09-08"),
                term_end: end,
                url: None,
                syllabus_text: None,
                lms: LmsCourseInfo {
                    course_start: date("2026-09-08"),
                    course_end: end,
                    ..LmsCourseInfo::default()
                },
            })
            .unwrap();
    }
    let dates = |code: &str| {
        let said = ok(&pagelamp(&home, &["course", "timeline", code]));
        let line = said.lines().find(|line| line.contains("Dates:")).unwrap();
        line.trim().to_string()
    };
    assert_eq!(
        dates("DEM332H5 F LEC0101 20269"),
        "Dates:     2026-09-08 → 2026-12-08 from the LMS course dates (medium); exams until \
         2026-12-22 (school calendar)"
    );
    assert_eq!(
        dates("DEM240H5 F LEC0101 20269"),
        "Dates:     2026-09-08 → 2026-12-08 from the LMS course dates (medium); last class from \
         the school calendar; exams until 2026-12-22 (school calendar)"
    );
    // The student's own last day, next to the LMS's first.
    let own_end = [
        "course",
        "term",
        "DEM332H5 F LEC0101 20269",
        "--end",
        "2026-12-04",
    ];
    ok(&pagelamp(&home, &own_end));
    assert_eq!(
        dates("DEM332H5 F LEC0101 20269"),
        "Dates:     2026-09-08 → 2026-12-04 from the LMS course dates (medium); last class from \
         your dates"
    );
}

/// Setting one thing doesn't take back another: the other end of the term, the policy's note.
#[test]
fn one_date_keeps_the_other_and_a_policy_keeps_its_note() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));
    let dates = || {
        let out = json_out(&pagelamp(
            &home,
            &["--json", "course", "timeline", "DEMO101"],
        ));
        let term = &out["timeline"]["term"];
        (term["student_start"].clone(), term["student_end"].clone())
    };
    let term = |args: &[&str]| pagelamp(&home, &[&["course", "term", "DEMO101"], args].concat());
    let said = ok(&term(&["--start", "2026-09-08"]));
    assert!(said.contains("2026-09-08, last day of classes not set"));
    let both = term(&["--end", "2026-12-18"]);
    assert!(
        ok(&both).contains("2026-09-08, last day of classes 2026-12-18"),
        "the date kept is said too"
    );
    assert!(
        both.stderr.is_empty(),
        "nothing to check: the student set both"
    );
    assert_eq!(dates(), ("2026-09-08".into(), "2026-12-18".into()));
    ok(&term(&["--start", "2026-09-09"]));
    assert_eq!(dates(), ("2026-09-09".into(), "2026-12-18".into()));
    // The date kept is checked against the new one.
    let wrong = term(&["--end", "2026-08-01"]);
    assert!(!wrong.status.success());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("2026-09-09"));
    assert_eq!(dates(), ("2026-09-09".into(), "2026-12-18".into()));
    ok(&term(&["--clear"]));
    assert_eq!(dates(), (Value::Null, Value::Null));
    ok(&term(&["--end", "2026-12-18"]));
    assert_eq!(dates(), (Value::Null, "2026-12-18".into()));

    // A date from 0.1 that the student never checked is confirmed with the other one: the
    // command says so.
    ok(&term(&["--start", "2026-01-05"]));
    let store = Store::open(&db_path_in(&home)).unwrap();
    let confirmed = || -> Option<Value> { store.setting(CONFIRMED_DATES_KEY).unwrap() };
    assert!(confirmed().is_some());
    store.remove_setting(CONFIRMED_DATES_KEY).unwrap();
    let kept = term(&["--end", "2026-12-18"]);
    let said = String::from_utf8_lossy(&kept.stderr).into_owned();
    assert!(
        said.contains("check the date that was kept, 2026-01-05") && said.contains("--start"),
        "{said}"
    );
    assert_eq!(dates(), ("2026-01-05".into(), "2026-12-18".into()));
    assert!(confirmed().is_some());
    assert!(
        term(&["--end", "2026-12-17"]).stderr.is_empty(),
        "said once"
    );

    let policy = |args: &[&str]| {
        ok(&pagelamp(
            &home,
            &[&["course", "policy", "DEMO101"], args].concat(),
        ))
    };
    let saved = || {
        // (From mid-January 2027 its dates make it a past course.)
        let courses = json_out(&pagelamp(&home, &["--json", "courses", "--all"]));
        let course = (courses.as_array().unwrap().iter())
            .map(|summary| &summary["course"])
            .find(|course| course["code"] == "DEMO101")
            .unwrap();
        (
            course["ai_policy"].clone(),
            course["ai_policy_note"].clone(),
        )
    };
    policy(&["prohibited", "--note", "syllabus p. 2"]);
    policy(&["learning-aid"]);
    assert_eq!(saved(), ("learning_aid".into(), "syllabus p. 2".into()));
    policy(&["learning-aid", "--note", "said in class"]);
    assert_eq!(saved(), ("learning_aid".into(), "said in class".into()));
    policy(&["learning-aid", "--note", ""]);
    assert_eq!(saved(), ("learning_aid".into(), Value::Null));

    let help = ok(&pagelamp(&home, &["course", "term", "--help"]));
    assert!(help.contains("keeps the other as you set it"), "{help}");
    let help = ok(&pagelamp(&home, &["course", "policy", "--help"]));
    assert!(help.contains("keeps the note it has"), "{help}");
    assert!(help.contains("--note \"\""), "{help}");
}

/// A course whose folder is gone is still listed, as not found, with its settings; the student
/// removes it like any other course.
#[test]
fn a_course_whose_folder_is_gone_is_listed_as_not_found() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));
    ok(&pagelamp(
        &home,
        &["course", "policy", "DEMO101", "prohibited"],
    ));
    std::fs::remove_dir_all(courses.join("DEMO101 Intro to Demo Studies")).unwrap();
    let synced = pagelamp(&home, &["sync"]);
    let said = ok(&synced) + &String::from_utf8_lossy(&synced.stderr);
    assert!(
        said.contains("Not in the course folder any more: DEMO101 Intro"),
        "{said}"
    );
    let past = ok(&pagelamp(&home, &["courses", "--past", "-v"]));
    assert!(past.contains("folder not found"), "{past}");
    assert!(past.contains("ai_policy=prohibited"), "{past}");
    assert!(!past.contains("Canvas"), "{past}");
    let timeline = ok(&pagelamp(&home, &["course", "timeline", "DEMO101"]));
    assert!(
        timeline.contains("Lifecycle: folder not found"),
        "{timeline}"
    );
    assert!(!timeline.contains("suggested for removal"), "{timeline}");

    // Kept current by the student, it is listed with its week, and still says it.
    ok(&pagelamp(&home, &["course", "keep", "DEMO101"]));
    let current = ok(&pagelamp(&home, &["courses"]));
    let line = |code: &str| current.lines().find(|l| l.contains(code)).unwrap();
    assert!(line("DEMO101").contains("[folder not found]"), "{current}");
    assert!(!line("DEMO202").contains("folder not found"), "{current}");

    ok(&pagelamp(
        &home,
        &["course", "remove", "DEMO101", "--now", "--yes"],
    ));
    ok(&pagelamp(&home, &["sync"]));
    let list = json_out(&pagelamp(&home, &["--json", "courses", "--all"]));
    assert_eq!(list.as_array().unwrap().len(), 1);
}

/// A sync can turn AI access off for a course. The course lists say so for as long as it is off
/// for that reason, and so does a restore whose sync did it.
#[test]
fn a_course_a_sync_closed_says_why_and_how_to_open_it() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));
    ok(&pagelamp(&home, &["course", "ai-access", "DEMO202", "off"]));
    write(&courses, "Archive/kinetics.md", "enzyme kinetics");
    ok(&pagelamp(&home, &["sync"]));
    let why = "files of DEMO202 Advanced Demo Studies, which your AI app wasn't allowed to read";
    let open = "`pagelamp course ai-access \"Archive\" on`";
    let said = |args: &[&str]| {
        let out = ok(&pagelamp(&home, args));
        (out.matches(why).count(), out.matches(open).count())
    };
    assert_eq!(said(&["courses"]), (1, 1));
    assert_eq!(said(&["course", "timeline", "Archive"]), (1, 1));
    assert_eq!(said(&["course", "timeline", "DEMO202"]), (0, 0));
    // With "No AI" turning it on would change nothing.
    ok(&pagelamp(
        &home,
        &["course", "policy", "Archive", "prohibited"],
    ));
    assert_eq!(said(&["courses"]), (0, 0));
    ok(&pagelamp(
        &home,
        &["course", "policy", "Archive", "unknown"],
    ));
    assert_eq!(said(&["courses"]), (1, 1));
    ok(&pagelamp(&home, &["course", "ai-access", "Archive", "on"]));
    assert_eq!(said(&["courses"]), (0, 0));

    // A restore: the sync it runs finds another such folder.
    ok(&pagelamp(
        &home,
        &["course", "remove", "DEMO101", "--now", "--yes"],
    ));
    let removed = json_out(&pagelamp(&home, &["--json", "course", "removed"]));
    let id = removed[0]["removed_id"].as_str().unwrap();
    write(&courses, "Copies/kinetics.md", "enzyme kinetics");
    let restored = ok(&pagelamp(&home, &["course", "restore", id]));
    assert!(restored.contains("Restored."), "{restored}");
    assert!(
        restored.contains("- Copies: AI access is off for this course now"),
        "{restored}"
    );
    // Its folder is gone: nothing about Canvas.
    ok(&pagelamp(
        &home,
        &["course", "remove", "DEMO101", "--now", "--yes"],
    ));
    std::fs::remove_dir_all(courses.join("DEMO101 Intro to Demo Studies")).unwrap();
    let not_there = ok(&pagelamp(&home, &["course", "restore", id]));
    assert!(not_there.contains("Not restored"), "{not_there}");
    assert!(!not_there.contains("Canvas"), "{not_there}");
}

#[test]
fn help_explains_arguments_and_removal_prints_json() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let help = ok(&pagelamp(&home, &["sync", "--help"]));
    assert!(
        help.contains("Folder and calendar sources always sync fully"),
        "{help}"
    );
    // What Canvas records is its own matter: the help says what can happen, not what does.
    assert!(
        help.contains("can count as viewing them in Canvas"),
        "{help}"
    );
    assert!(!help.contains("(counts as viewing"), "{help}");
    let help = ok(&pagelamp(&home, &["course", "term", "--help"]));
    assert!(help.contains("Last day of the term (YYYY-MM-DD)"), "{help}");

    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    let added = json_out(&pagelamp(
        &home,
        &["--json", "folder", "add", courses.to_str().unwrap()],
    ));
    let id = added["id"].as_str().unwrap();
    let removed = json_out(&pagelamp(&home, &["--json", "sources", "remove", id]));
    assert_eq!(removed["removed"], id);
    assert_eq!(removed["folders"], serde_json::json!([]));
}

#[test]
fn canvas_urls_with_a_path_are_rejected_before_any_network_use() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    for url in [
        "https://lms.example.edu/courses/1",
        "https://lms.example.edu/?login=1",
    ] {
        let output = pagelamp_with_stdin(
            &home,
            &["canvas", "add", "--base-url", url],
            "demo-not-a-real-token\n",
        );
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("Enter just the address"), "{stderr}");
    }
}

/// A course that is over, inactive or not started shows its lifecycle, never a week
/// (`courses`, `course timeline`): a site whose last file, two years ago, was "Week 12" isn't
/// in week 12 now; a course Canvas marks concluded isn't in a week although its dates say so;
/// a site named for a later term hasn't started.
#[test]
fn a_finished_course_shows_its_lifecycle_not_a_week() {
    use chrono::{Datelike, Local, TimeDelta, Utc};
    use pagelamp_core::model::{
        CourseUpsert, Event, EventKind, LmsCourseInfo, MaterialKind, MaterialUpsert, SourceKind,
        SourceRecord,
    };
    use pagelamp_core::store::Store;

    const SOURCE: &str = "canvas:lms.example.edu";
    // Session codes ("… 20271") count only on this host.
    const UOFT: &str = "canvas:q.utoronto.ca";
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let store = Store::open(&pagelamp_core::paths::db_path_in(&home)).unwrap();
    for (id, host) in [(SOURCE, "lms.example.edu"), (UOFT, "q.utoronto.ca")] {
        store
            .upsert_source(&SourceRecord {
                id: id.into(),
                kind: SourceKind::Canvas,
                label: host.into(),
                config: json!({ "base_url": format!("https://{host}") }),
                last_synced_at: None,
                last_error: None,
                last_error_kind: None,
            })
            .unwrap();
    }
    let today = Local::now().date_naive();
    // Next year's winter session: its window (January to April) is always ahead.
    // (Campus digit 7: no school calendar file holds it, so no shipped dates ever reach it.)
    let winter = format!("DEM210H7 S LEC0101 {}1", today.year() + 1);
    // (source, external id, code, Canvas's facts, a week-numbered file and its age in days)
    let courses = [
        // No dates at all, nothing for two years.
        (
            SOURCE,
            "909",
            "OLD909",
            LmsCourseInfo::default(),
            "Week 12 notes",
            700,
        ),
        // Its dates say teaching (week 3), but Canvas marks the course concluded.
        (
            SOURCE,
            "777",
            "DONE777",
            LmsCourseInfo {
                course_start: Some(today - TimeDelta::days(20)),
                course_end: Some(today + TimeDelta::days(60)),
                concluded: Some(true),
                ..LmsCourseInfo::default()
            },
            "Week 3 notes",
            3,
        ),
        // Its dates are over, but it has an event ahead (below).
        (
            SOURCE,
            "555",
            "LATE555",
            LmsCourseInfo {
                course_start: Some(today - TimeDelta::days(150)),
                course_end: Some(today - TimeDelta::days(60)),
                ..LmsCourseInfo::default()
            },
            "Week 1 notes",
            148,
        ),
        // Named for a later session, with a file left from an earlier year.
        (
            UOFT,
            "210",
            winter.as_str(),
            LmsCourseInfo::default(),
            "Week 12 review",
            200,
        ),
    ];
    for (source, external, code, lms, title, days_ago) in courses {
        let id = format!("{source}/course/{external}");
        store
            .upsert_course(&CourseUpsert {
                id: id.clone(),
                source_id: source.into(),
                external_id: external.into(),
                code: Some(code.into()),
                name: format!("{code} Demo"),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms,
            })
            .unwrap();
        store
            .upsert_material(&MaterialUpsert {
                id: format!("{source}/file/{external}"),
                course_id: id,
                module_id: None,
                kind: MaterialKind::File,
                title: title.into(),
                url: None,
                local_path: None,
                mime: None,
                published_at: Some(Utc::now() - TimeDelta::days(days_ago)),
                week_hint: pagelamp_core::timeline::parse_week_hint(title),
            })
            .unwrap();
    }
    store
        .replace_events(
            SOURCE,
            &[Event {
                id: format!("{SOURCE}/assignment/late"),
                source_id: SOURCE.into(),
                course_id: Some(format!("{SOURCE}/course/555")),
                kind: EventKind::AssignmentDue,
                title: "Deferred report".into(),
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

    let all = ok(&pagelamp(&home, &["courses", "--all"]));
    let line = |code: &str| {
        all.lines()
            .find(|line| line.contains(code))
            .unwrap_or_else(|| panic!("{code}: {all}"))
    };
    for (code, label) in [
        ("OLD909", "inactive"),
        ("DONE777", "ended"),
        ("LATE555", "finishing"),
        ("DEM210H7", "starts "),
    ] {
        assert!(line(code).contains(label), "{}", line(code));
        assert!(!line(code).contains("week"), "{}", line(code));
    }
    let listed = json_out(&pagelamp(&home, &["--json", "courses", "--all"]));
    let states: Vec<(&str, &str, &Value)> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["course"]["external_id"].as_str().unwrap(),
                c["lifecycle"]["state"].as_str().unwrap(),
                &c["timeline"]["current_week"],
            )
        })
        .collect();
    assert_eq!(
        states,
        [
            ("210", "upcoming", &Value::Null),
            ("777", "ended", &Value::Null),
            ("555", "finishing", &Value::Null),
            ("909", "inactive", &Value::Null),
        ]
    );
    let timeline = json_out(&pagelamp(
        &home,
        &["--json", "course", "timeline", "OLD909"],
    ));
    assert_eq!(timeline["timeline"]["current_week"], Value::Null);
    assert_eq!(timeline["timeline"]["default_week"], Value::Null);
    assert_eq!(timeline["lifecycle"]["suggest_removal"], true);
    // The text names the lifecycle once, and says the course is suggested for removal.
    let text = ok(&pagelamp(&home, &["course", "timeline", "OLD909"]));
    assert!(text.contains("Now:       inactive (phase"), "{text}");
    assert!(text.contains("Lifecycle: inactive ("), "{text}");
    assert!(text.contains("— suggested for removal"), "{text}");
    // Concluded while its dates still say teaching: "ended", not "ended · teaching".
    let done = ok(&pagelamp(&home, &["course", "timeline", "DONE777"]));
    assert!(done.contains("Now:       ended (phase"), "{done}");
}

/// Course weeks and lifecycle groups (calendar design §7.13): `courses` shows Current and
/// Upcoming with a count of the past courses, `--past` / `--all` the rest, `course timeline`
/// the dates used and why, `course keep` "I'm still taking this".
/// `status` says how often the app syncs by itself; `sync --auto` only changes that setting
/// (it syncs nothing, and can't be combined with a sync's own options).
#[test]
fn sync_auto_sets_the_setting_and_status_shows_it() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let status = ok(&pagelamp(&home, &["status"]));
    assert!(
        status.contains("Automatic sync: twice a day, while the PageLamp app is running."),
        "{status}"
    );
    assert_eq!(
        json_out(&pagelamp(&home, &["--json", "status"]))["auto_sync"],
        "twice_daily"
    );

    let off = ok(&pagelamp(&home, &["sync", "--auto", "off"]));
    assert_eq!(
        off.trim(),
        "Automatic sync: off (PageLamp syncs only when you start a sync)."
    );
    assert!(
        ok(&pagelamp(&home, &["status"])).contains("Automatic sync: off"),
        "stored"
    );
    assert_eq!(
        json_out(&pagelamp(&home, &["--json", "sync", "--auto", "daily"])),
        json!("daily")
    );
    let daily = ok(&pagelamp(&home, &["status"]));
    assert!(daily.contains("Automatic sync: once a day"), "{daily}");
    assert_eq!(
        json_out(&pagelamp(&home, &["--json", "status"]))["auto_sync"],
        "daily"
    );
    // It is a setting, not a sync: no sync option goes with it, and other words are refused.
    for args in [
        &["sync", "--auto", "daily", "--download-files"][..],
        &["sync", "--auto", "daily", "--source", "folder:x"],
        &["sync", "--auto", "hourly"],
        &["sync", "--if-due"],
    ] {
        assert!(!pagelamp(&home, args).status.success(), "{args:?}");
    }
}

/// A calendar feed that an older PageLamp read is named in `status`: a sync reads it anew.
#[test]
fn status_names_a_feed_an_older_version_read() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    ok(&pagelamp(&home, &["status"]));
    let store = Store::open(&db_path_in(&home)).unwrap();
    store
        .upsert_source(&SourceRecord {
            id: "ical:demo".into(),
            kind: SourceKind::Ical,
            label: "Demo feed".into(),
            config: json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    // Synced by a version that kept no record of its feed reader.
    store
        .record_sync("ical:demo", chrono::Utc::now(), None)
        .unwrap();
    drop(store);
    let status = ok(&pagelamp(&home, &["status"]));
    let lines: Vec<&str> = status.lines().collect();
    let feed = lines.iter().position(|l| l.contains("Demo feed")).unwrap();
    assert!(lines.len() > feed + 1, "{status}");
    assert_eq!(
        lines[feed + 1].trim(),
        "Read with an older version. Sync to read it again.",
        "{status}"
    );
    assert_eq!(
        json_out(&pagelamp(&home, &["--json", "status"]))["read_with_older_version"],
        json!(["ical:demo"])
    );
}

/// The next deadline in `pagelamp courses` is named by the student's own day: the one on the
/// clock PageLamp stores dates by (`AsOf`), also in a shell whose `TZ` gives other rules.
#[test]
fn the_next_deadline_is_on_the_students_own_day() {
    use chrono::{TimeDelta, Utc};
    use pagelamp_core::dates::local_to_utc;
    use pagelamp_core::model::{Event, EventKind};
    use pagelamp_core::views::AsOf;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));
    let store = pagelamp_core::Store::open(&home.join("pagelamp.db")).unwrap();
    let course = store
        .list_courses(true)
        .unwrap()
        .into_iter()
        .find(|c| c.code.as_deref() == Some("DEMO101"))
        .unwrap();
    let at = AsOf::now_local();
    let day = at.today + TimeDelta::days(5);
    for shell in [None, Some("EST5"), Some("<+14>-14"), Some("<-11>11")] {
        // Where the computer doesn't say which zone it is in, the clock is chrono's `Local`, and
        // that one follows TZ.
        if shell.is_some() && at.tz.is_none() {
            continue;
        }
        for (hour, minute) in [(0, 5), (23, 59)] {
            let time = day.and_hms_opt(hour, minute, 0).unwrap();
            let due = match at.tz {
                Some(tz) => local_to_utc(time, &tz),
                None => local_to_utc(time, &chrono::Local),
            };
            let event = Event {
                id: format!("{}/event/1", course.source_id),
                source_id: course.source_id.clone(),
                course_id: Some(course.id.clone()),
                kind: EventKind::AssignmentDue,
                title: "Essay plan".into(),
                starts_at: None,
                ends_at: None,
                due_at: due,
                url: None,
                updated_at: Utc::now(),
                course_hint: None,
            };
            store.replace_events(&course.source_id, &[event]).unwrap();
            let mut command = base_command(&home);
            if let Some(shell) = shell {
                command.env("TZ", shell);
            }
            let listed = ok(&command.args(["courses", "--all"]).output().unwrap());
            let next = format!("next: Essay plan {}", day.format("%b %-d"));
            assert!(listed.contains(&next), "{shell:?} {time}: {next}\n{listed}");
            let digest = ok(&{
                let mut command = base_command(&home);
                if let Some(shell) = shell {
                    command.env("TZ", shell);
                }
                command.args(["remind", "--digest"]).output().unwrap()
            });
            let due = format!("due {}: Essay plan", day.format("%a %m-%d"));
            assert!(digest.contains(&due), "{shell:?} {time}: {due}\n{digest}");
        }
    }
}

#[test]
fn deadlines_are_numbered_and_ticked_by_number_or_id() {
    use chrono::{TimeDelta, Utc};
    use pagelamp_core::model::{Event, EventKind};

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));
    let store = pagelamp_core::Store::open(&home.join("pagelamp.db")).unwrap();
    let course = store
        .list_courses(true)
        .unwrap()
        .into_iter()
        .find(|c| c.code.as_deref() == Some("DEMO101"))
        .unwrap();
    let event = |n: u32, kind: EventKind, title: &str, days: i64| Event {
        id: format!("{}/event/{n}", course.source_id),
        source_id: course.source_id.clone(),
        course_id: Some(course.id.clone()),
        kind,
        title: title.into(),
        starts_at: None,
        ends_at: None,
        due_at: Some(Utc::now() + TimeDelta::days(days)),
        url: None,
        updated_at: Utc::now(),
        course_hint: None,
    };
    store
        .replace_events(
            &course.source_id,
            &[
                event(1, EventKind::AssignmentDue, "Essay plan", 2),
                event(2, EventKind::ClassEvent, "Lecture 4", 3),
                event(3, EventKind::QuizDue, "Quiz 2", 4),
                Event {
                    course_id: None,
                    ..event(4, EventKind::Exam, "Eye exam", 5)
                },
            ],
        )
        .unwrap();

    let listed = ok(&pagelamp(&home, &["deadlines"]));
    assert!(
        listed.contains("1.") && listed.contains("Essay plan"),
        "{listed}"
    );
    assert!(
        listed.contains("2.") && listed.contains("Quiz 2"),
        "{listed}"
    );
    assert!(
        !listed.contains("Lecture 4"),
        "classes aren't deadlines:\n{listed}"
    );
    // The weekly digest has the same ones, and those of no course under a heading of their own.
    let digest = ok(&pagelamp(&home, &["remind", "--digest"]));
    let (of_courses, unlinked) = digest.split_once("\n  Not linked to a course\n").unwrap();
    for title in ["Essay plan", "Quiz 2"] {
        assert!(of_courses.contains(&format!(": {title}")), "{digest}");
    }
    assert!(unlinked.contains(": Eye exam"), "{digest}");
    assert!(!digest.contains("Lecture 4"), "{digest}");

    assert_eq!(
        ok(&pagelamp(&home, &["deadlines", "--done", "1"])).trim(),
        "Done: Essay plan"
    );
    let open = ok(&pagelamp(&home, &["deadlines"]));
    assert!(!open.contains("Essay plan"), "{open}");
    assert!(open.contains("1.") && open.contains("Quiz 2"), "{open}");
    let all = ok(&pagelamp(&home, &["deadlines", "--all"]));
    assert!(all.contains("Essay plan  ✓ done"), "{all}");

    // --reopen counts in the --all listing, also without --all.
    assert_eq!(
        ok(&pagelamp(&home, &["deadlines", "--reopen", "1"])).trim(),
        "Open: Essay plan"
    );
    // By the id --json gives.
    let rows = json_out(&pagelamp(&home, &["deadlines", "--json"]));
    let quiz = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["title"] == "Quiz 2")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let ticked = json_out(&pagelamp(&home, &["deadlines", "--done", &quiz, "--json"]));
    assert_eq!(ticked["done"]["by"], "student");

    let missing = pagelamp(&home, &["deadlines", "--done", "9"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no deadline 9"));
}

#[test]
fn deadlines_start_with_the_exams_ahead() {
    use chrono::{Local, TimeDelta};
    use pagelamp_core::calendar::{DatesDraft, calendar_from_dates};

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));
    let store = pagelamp_core::Store::open(&home.join("pagelamp.db")).unwrap();
    let course = store
        .list_courses(true)
        .unwrap()
        .into_iter()
        .find(|c| c.code.as_deref() == Some("DEMO101"))
        .unwrap();
    let today = Local::now().date_naive();
    let exam = today + TimeDelta::days(3);
    let calendar = calendar_from_dates(&DatesDraft {
        first_class: today - TimeDelta::days(60),
        first_week_number: 1,
        last_class: Some(today + TimeDelta::days(1)),
        exams_end: None,
        final_exam_on: Some(exam),
        breaks: Vec::new(),
        second_segment: None,
    })
    .unwrap();
    store
        .set_student_calendar(&course.id, Some(&calendar), chrono::Utc::now())
        .unwrap();

    // A run counts from its own day: the day before it started or after it ended, which differ
    // only when it crosses midnight.
    let run = |args: &[&str]| {
        let before = Local::now().date_naive();
        let out = ok(&pagelamp(&home, args));
        (out, [before, Local::now().date_naive()])
    };
    let line_on = |day: chrono::NaiveDate| {
        let when = match (exam - day).num_days() {
            1 => "tomorrow".to_string(),
            n => format!("in {n} days"),
        };
        format!(
            "Exams ahead: DEMO101 final exam {}, {when}",
            exam.format("%a %b %-d")
        )
    };
    assert_eq!(
        line_on(today),
        format!(
            "Exams ahead: DEMO101 final exam {}, in 3 days",
            exam.format("%a %b %-d")
        )
    );
    let (listed, days) = run(&["deadlines"]);
    assert!(
        days.iter().any(|day| listed.starts_with(&line_on(*day))),
        "{listed}"
    );
    assert!(listed.contains("Nothing open is due."), "{listed}");
    // Not beyond the days asked for, nor for another course.
    let (sooner, days) = run(&["deadlines", "--days", "2"]);
    let ahead = |day: &chrono::NaiveDate| (exam - *day).num_days() <= 2;
    assert!(
        days.iter()
            .any(|day| sooner.contains("Exams ahead") == ahead(day)),
        "{sooner}"
    );
    let other = ok(&pagelamp(&home, &["deadlines", "--course", "DEMO202"]));
    assert!(!other.contains("Exams ahead"), "{other}");
    let (own, days) = run(&["deadlines", "--course", "DEMO101"]);
    assert!(
        days.iter().any(|day| own.starts_with(&line_on(*day))),
        "{own}"
    );
    // --json lists the deadlines only.
    assert_eq!(
        json_out(&pagelamp(&home, &["deadlines", "--json"])),
        serde_json::json!([])
    );
}

#[test]
fn the_calendar_file_goes_to_stdout_or_to_a_file() {
    use chrono::{Local, TimeDelta};
    use pagelamp_core::calendar::{DatesDraft, calendar_from_dates};

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));
    let store = pagelamp_core::Store::open(&home.join("pagelamp.db")).unwrap();
    let course = store
        .list_courses(true)
        .unwrap()
        .into_iter()
        .find(|c| c.code.as_deref() == Some("DEMO101"))
        .unwrap();
    let today = Local::now().date_naive();
    let exam = today + TimeDelta::days(3);
    let calendar = calendar_from_dates(&DatesDraft {
        first_class: today - TimeDelta::days(60),
        first_week_number: 1,
        last_class: Some(today + TimeDelta::days(1)),
        exams_end: None,
        final_exam_on: Some(exam),
        breaks: Vec::new(),
        second_segment: None,
    })
    .unwrap();
    store
        .set_student_calendar(&course.id, Some(&calendar), chrono::Utc::now())
        .unwrap();

    let printed = pagelamp(&home, &["export", "ics"]);
    let ics = ok(&printed);
    assert!(ics.starts_with("BEGIN:VCALENDAR\r\n"), "{ics}");
    assert!(ics.ends_with("END:VCALENDAR\r\n"), "{ics}");
    assert!(ics.contains("SUMMARY:DEMO101: Final exam\r\n"), "{ics}");
    assert!(
        ics.contains(&format!("DTSTART;VALUE=DATE:{}\r\n", exam.format("%Y%m%d"))),
        "{ics}"
    );
    let told = String::from_utf8_lossy(&printed.stderr);
    assert!(
        told.contains("0 deadlines, 1 exam, 0 plan tasks."),
        "{told}"
    );

    let file = temp.path().join("PageLamp.ics");
    let written = pagelamp(
        &home,
        &[
            "export",
            "ics",
            "-o",
            file.to_str().unwrap(),
            "--lang",
            "zh-CN",
        ],
    );
    assert_eq!(ok(&written), "");
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains("SUMMARY:DEMO101: 期末考试\r\n"), "{saved}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let counted = json_out(&pagelamp(&home, &["export", "ics", "--no-exams", "--json"]));
    assert_eq!(counted["exams"], 0);
    assert!(!counted["ics"].as_str().unwrap().contains("Final exam"));
    // The language in any case.
    let lower = pagelamp(&home, &["export", "ics", "--lang", "zh-cn"]);
    assert!(ok(&lower).contains("SUMMARY:DEMO101: 期末考试\r\n"));
}

#[test]
fn courses_are_grouped_by_lifecycle_with_timeline_and_keep() {
    use chrono::{Datelike, Local, TimeDelta};

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    // DEMO101 started on the Monday two weeks ago (week 3); DEMO202 ended in 2024 (no files,
    // so nothing contradicts its dates).
    let today = Local::now().date_naive();
    let start = today - TimeDelta::days(i64::from(today.weekday().num_days_from_monday()) + 14);
    let end = start + TimeDelta::days(90);
    write(
        &courses,
        "DEMO101 Intro to Demo Studies/course.toml",
        &format!("term_start = {start}\nterm_end = {end}\n"),
    );
    for week in 1..=3 {
        write(
            &courses,
            &format!("DEMO101 Intro to Demo Studies/Week {week}/notes.md"),
            "# Notes\nsynthetic text",
        );
    }
    write(
        &courses,
        "DEMO202 Old Demo Studies/course.toml",
        "term_start = 2024-09-09\nterm_end = 2024-12-13\n",
    );
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));

    let listed = ok(&pagelamp(&home, &["courses"]));
    assert!(listed.contains("Current (1)"), "{listed}");
    assert!(listed.contains("week 3 ("), "{listed}");
    assert!(!listed.contains("DEMO202"), "{listed}");
    assert!(listed.contains("Past courses: 1"), "{listed}");

    let past = ok(&pagelamp(&home, &["courses", "--past"]));
    assert!(
        past.contains("Past (1)") && past.contains("DEMO202"),
        "{past}"
    );
    assert!(past.contains("ended"), "{past}");
    let why = ok(&pagelamp(&home, &["-v", "courses", "--past"]));
    assert!(
        why.contains("the folder's dates ended on 2024-12-13"),
        "{why}"
    );

    let all = json_out(&pagelamp(&home, &["--json", "courses", "--all"]));
    let groups: Vec<&str> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["lifecycle"]["group"].as_str().unwrap())
        .collect();
    assert_eq!(groups, ["current", "past"]);

    let timeline = ok(&pagelamp(&home, &["course", "timeline", "DEMO101"]));
    assert!(timeline.contains("from the folder's dates"), "{timeline}");
    assert!(timeline.contains("teaching"), "{timeline}");
    let timeline = json_out(&pagelamp(
        &home,
        &["--json", "course", "timeline", "DEMO101"],
    ));
    assert_eq!(timeline["timeline"]["phase"], "teaching");
    assert_eq!(timeline["timeline"]["current_week"], 3);
    assert_eq!(timeline["lifecycle"]["state"], "current");

    let kept = ok(&pagelamp(
        &home,
        &["course", "keep", "DEMO202", "--until", "2099-01-01"],
    ));
    assert!(
        kept.contains("counts as current until 2099-01-01"),
        "{kept}"
    );
    let listed = ok(&pagelamp(&home, &["courses"]));
    let line = listed.lines().find(|line| line.contains("DEMO202"));
    // Not "ended", whatever its dates say.
    assert!(
        line.is_some_and(|line| line.contains("current") && !line.contains("ended")),
        "{listed}"
    );
    let cleared = json_out(&pagelamp(
        &home,
        &["--json", "course", "keep", "DEMO202", "--clear"],
    ));
    assert_eq!(cleared["kept_current_until"], Value::Null);
    assert_eq!(cleared["lifecycle"], "ended");
    let conflict = pagelamp(
        &home,
        &[
            "course",
            "keep",
            "DEMO202",
            "--clear",
            "--until",
            "2099-01-01",
        ],
    );
    assert!(!conflict.status.success());
}

/// A refused command: it fails, prints nothing on stdout, and says why on stderr.
fn refused(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!output.status.success(), "should fail: {stderr}");
    assert!(
        output.stdout.is_empty(),
        "nothing on stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    stderr
}

/// Removing courses shows what goes, then asks (design §7.13); so does purging. A test has no
/// terminal, so without --yes nothing changes; --dry-run never asks; --yes neither shows nor
/// asks.
#[test]
fn removing_and_purging_courses_ask_first() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));
    let removed = || json_out(&pagelamp(&home, &["--json", "course", "removed"]));

    // --dry-run only shows, even with --now.
    let preview = ok(&pagelamp(
        &home,
        &["course", "remove", "DEMO101", "--now", "--dry-run"],
    ));
    assert!(preview.contains("DEMO101 — 2 materials"), "{preview}");
    assert!(preview.contains("Your folder isn't changed"), "{preview}");

    // Without --yes: the preview, then the refusal, on stderr; nothing removed.
    for args in [
        &["course", "remove", "DEMO101"][..],
        &["course", "remove", "DEMO101", "--now"],
        &["--json", "course", "remove", "DEMO101", "--now"],
    ] {
        let stderr = refused(&pagelamp(&home, args));
        assert!(
            stderr.contains("DEMO101 — 2 materials"),
            "{args:?}: {stderr}"
        );
        assert!(
            stderr.contains("run again with --yes"),
            "{args:?}: {stderr}"
        );
    }
    assert_eq!(removed(), json!([]));
    assert!(ok(&pagelamp(&home, &["courses"])).contains("DEMO101"));
    // An unknown course fails before anything is shown or asked.
    let unknown = refused(&pagelamp(&home, &["course", "remove", "NOPE999"]));
    assert!(!unknown.contains("--yes"), "{unknown}");

    // --yes: removed at once, without asking; undoable for 7 days. A name names the course the
    // preview showed (after the question the shown id is what's removed).
    let shown = json_out(&pagelamp(
        &home,
        &[
            "--json",
            "course",
            "remove",
            "Advanced Demo Studies",
            "--dry-run",
        ],
    ));
    let report = json_out(&pagelamp(
        &home,
        &[
            "--json",
            "course",
            "remove",
            "Advanced Demo Studies",
            "--yes",
        ],
    ));
    assert_eq!(
        report["removed"][0]["course_id"],
        shown["items"][0]["course_id"]
    );
    assert_eq!(report["purged_now"], false);
    let id = report["removed"][0]["removed_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(removed()[0]["state"], "pending");

    // Purging it asks too: refused without --yes, still pending.
    let stderr = refused(&pagelamp(&home, &["course", "purge", &id]));
    assert!(
        stderr.contains("DEMO202 — its local data is deleted now"),
        "{stderr}"
    );
    assert!(stderr.contains("run again with --yes"), "{stderr}");
    assert_eq!(removed()[0]["state"], "pending");
    // Nothing due (its 7 days aren't over): nothing to ask about, nothing deleted.
    assert!(ok(&pagelamp(&home, &["course", "purge"])).contains("Deleted 0 course(s)."));
    assert_eq!(removed()[0]["state"], "pending");
    // An unknown id fails before anything is asked.
    let unknown = refused(&pagelamp(
        &home,
        &["course", "purge", "folder:nope/course/X"],
    ));
    assert!(unknown.contains("There is no removed course"), "{unknown}");
    // --yes purges.
    let purged = json_out(&pagelamp(
        &home,
        &["--json", "course", "purge", &id, "--yes"],
    ));
    assert_eq!(purged["purged"], json!([id]));
    assert_eq!(removed()[0]["state"], "purged");
    // Purged, with no downloaded files left (a folder course): a purge has nothing to do, so
    // nothing is asked.
    assert!(ok(&pagelamp(&home, &["course", "purge", &id])).contains("Deleted 0 course(s)."));

    // remove --now --yes deletes at once; stdout holds only the JSON.
    let now = json_out(&pagelamp(
        &home,
        &["--json", "course", "remove", "DEMO101", "--now", "--yes"],
    ));
    assert_eq!(now["purged_now"], true);
    assert_eq!(now["removed"][0]["state"], "purged");
}

/// Text an earlier version stored may hold a link address with a parameter that gives access
/// to a file. Any command cleans the stored text first, so `search` never prints one: not
/// when the snippet starts after the address's "?", and not for a search for the value.
#[test]
fn search_never_prints_an_access_parameter() {
    use pagelamp_core::store::Store;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    demo_courses(&courses);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));
    {
        let store = Store::open(&pagelamp_core::paths::db_path_in(&home)).unwrap();
        store
            .conn()
            .execute(
                "UPDATE chunks SET text = text || ' zebrafish handout \
                 (https://lms.example.edu/courses/1/files/7/download?verifier=Ab12Cd34Zz&wrap=1) \
                 one two three four five kiwi lemon and the video \
                 https://media.example.edu/v?t=5&access_token=Ij90Kl12Xx one two three four five \
                 olive papaya'",
                [],
            )
            .unwrap();
        store.remove_setting("text.scrubbed").unwrap();
    }
    for args in [
        &["search", "zebrafish"][..],
        &["--json", "search", "zebrafish"],
        &["search", "kiwi"],
        &["search", "lemon"],
        &["search", "olive"],
        &["search", "papaya"],
        &["search", "verifier"],
        &["--json", "search", "Ab12Cd34Zz"],
        &["search", "Ij90Kl12Xx"],
    ] {
        let out = pagelamp(&home, args);
        // Without the match marks, which would hide a value they cut.
        let text: String = format!("{}{}", ok(&out), String::from_utf8_lossy(&out.stderr))
            .chars()
            .filter(|c| !matches!(c, '«' | '»'))
            .collect();
        for gone in ["Ab12Cd34Zz", "Ij90Kl12Xx", "verifier=", "access_token="] {
            assert!(!text.contains(gone), "{gone} in {args:?}: {text}");
        }
    }
    assert!(ok(&pagelamp(&home, &["search", "zebrafish"])).contains("handout"));
    assert!(ok(&pagelamp(&home, &["search", "kiwi"])).contains("lemon"));
}

/// One course's dates count the weeks of the other courses of its session, and can be copied to
/// them as their own (folder courses that name their school, so their session codes count;
/// campus digits 7 and 8, which no school calendar file holds).
#[test]
fn one_course_s_dates_serve_and_copy_to_the_others_of_its_session() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let courses = temp.path().join("Courses");
    for (folder, code, school) in [
        ("A", "DEM240H7 F LEC0101 20289", true),
        ("B", "DEM332H7 F LEC0102 20289", true),
        ("C", "DEM101H8 F LEC0101 20289", true),
        ("D", "DEMO999 20289", true),
        ("E", "DEM250H7 F LEC0101 20289", false),
        ("F", "DEM260H7 F LEC0101", true),
    ] {
        let institution = if school {
            "institution = \"uoft\"\n"
        } else {
            ""
        };
        write(
            &courses,
            &format!("{folder}/course.toml"),
            &format!("code = \"{code}\"\nname = \"Demo course {folder}\"\n{institution}"),
        );
    }
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));
    ok(&pagelamp(
        &home,
        &[
            "course",
            "term",
            "DEM240H7 F LEC0101 20289",
            "--start",
            "2028-09-05",
            "--end",
            "2028-12-05",
        ],
    ));

    // The course of the same session counts the same weeks already, and says from where.
    let timeline = ok(&pagelamp(
        &home,
        &["course", "timeline", "DEM332H7 F LEC0102 20289"],
    ));
    assert!(
        timeline.contains(
            "Dates:     2028-09-05 → 2028-12-05 from DEM240H7 F LEC0101 20289 (same session, \
             medium)"
        ),
        "{timeline}"
    );

    let listed = ok(&pagelamp(
        &home,
        &["course", "copy-dates", "DEM240H7 F LEC0101 20289"],
    ));
    assert!(
        listed.contains("Courses of session 20289 besides DEM240H7 F LEC0101 20289"),
        "{listed}"
    );
    assert!(listed.contains("  DEM332H7 F LEC0102 20289\n"), "{listed}");
    assert!(!listed.contains("DEM101H8"), "{listed}");

    let copied = ok(&pagelamp(
        &home,
        &[
            "course",
            "copy-dates",
            "DEM240H7 F LEC0101 20289",
            "DEM332H7 F LEC0102 20289",
            "DEM101H8 F LEC0101 20289",
        ],
    ));
    assert!(
        copied.contains(
            "The dates of DEM240H7 F LEC0101 20289 — Demo course A are now also the dates \
             of:\n  DEM332H7 F LEC0102 20289\n"
        ),
        "{copied}"
    );
    // A skipped course is named by its code, not its id.
    assert!(
        copied.contains("  Skipped DEM101H8 F LEC0101 20289: not a course of the same session"),
        "{copied}"
    );
    let timeline = ok(&pagelamp(
        &home,
        &["course", "timeline", "DEM332H7 F LEC0102 20289"],
    ));
    assert!(
        timeline.contains("Dates:     2028-09-05 → 2028-12-05 from your dates (high)"),
        "{timeline}"
    );
    assert!(
        timeline.contains("your dates were copied from DEM240H7 F LEC0101 20289"),
        "{timeline}"
    );

    // A code without a campus digit: what is missing is said.
    let no_campus = pagelamp(&home, &["course", "copy-dates", "DEMO999 20289"]);
    assert!(!no_campus.status.success());
    let message = String::from_utf8_lossy(&no_campus.stderr);
    assert!(message.contains("doesn't say its campus"), "{message}");
    // A session code, but a course of a school whose sessions PageLamp doesn't read (a folder
    // course that doesn't name it): that is what is said.
    let no_school = pagelamp(&home, &["course", "copy-dates", "DEM250H7 F LEC0101 20289"]);
    assert!(!no_school.status.success());
    let message = String::from_utf8_lossy(&no_school.stderr);
    assert!(
        message.contains(
            "DEM250H7 F LEC0101 20289 — Demo course E's school isn't one PageLamp reads session \
             codes for"
        ),
        "{message}"
    );
    // No session code at all.
    let no_code = pagelamp(&home, &["course", "copy-dates", "DEM260H7 F LEC0101"]);
    assert!(!no_code.status.success());
    let message = String::from_utf8_lossy(&no_code.stderr);
    assert!(
        message.contains("has no session code at the end of its code or name"),
        "{message}"
    );

    // A calendar of its own (from "Week 0", with a break and exams) is copied whole, over the
    // dates copied before.
    let store =
        pagelamp_core::store::Store::open(&pagelamp_core::paths::db_path_in(&home)).unwrap();
    let from = store
        .resolve_course_with("DEM240H7 F LEC0101 20289", true)
        .unwrap();
    let day = |m, d| chrono::NaiveDate::from_ymd_opt(2028, m, d).unwrap();
    let mut calendar =
        pagelamp_core::calendar::calendar_from_dates(&pagelamp_core::calendar::DatesDraft {
            first_class: day(9, 5),
            first_week_number: 1,
            last_class: Some(day(12, 5)),
            exams_end: Some(day(12, 20)),
            final_exam_on: None,
            breaks: vec![pagelamp_core::model::CalendarBreak {
                kind: pagelamp_core::model::BreakKind::ReadingWeek,
                span: pagelamp_core::model::DateSpan {
                    start: day(10, 30),
                    end: day(11, 3),
                },
                numbered: false,
                label: String::new(),
            }],
            second_segment: None,
        })
        .unwrap();
    calendar.segments[0].first_week_number = 0;
    store
        .set_student_calendar(&from.id, Some(&calendar), chrono::Utc::now())
        .unwrap();
    let listed = ok(&pagelamp(
        &home,
        &["course", "copy-dates", "DEM240H7 F LEC0101 20289"],
    ));
    assert!(
        listed.contains("A copy gives them its whole calendar"),
        "{listed}"
    );
    assert!(listed.contains("Name the courses to copy to"), "{listed}");
    assert!(
        listed.contains("(2028-09-05 → 2028-12-05), which would be replaced"),
        "{listed}"
    );
    let copy = ok(&pagelamp(
        &home,
        &[
            "course",
            "copy-dates",
            "DEM240H7 F LEC0101 20289",
            "DEM332H7 F LEC0102 20289",
        ],
    ));
    assert!(
        copy.contains(
            "The calendar of DEM240H7 F LEC0101 20289 — Demo course A now counts the weeks of \
             these courses too:\n  DEM332H7 F LEC0102 20289\n"
        ),
        "{copy}"
    );
    let copied = ok(&pagelamp(
        &home,
        &["course", "calendar", "DEM332H7 F LEC0102 20289"],
    ));
    for line in [
        "Classes 2028-09-05 (Tue) – 2028-12-05 (Tue), weeks from 0",
        "Break 2028-10-30 – 2028-11-03\n",
        "Exams 2028-12-06 – 2028-12-20",
    ] {
        assert!(copied.contains(line), "{copied}");
    }
    let timeline = ok(&pagelamp(
        &home,
        &["course", "timeline", "DEM332H7 F LEC0102 20289"],
    ));
    assert!(
        timeline.contains("your dates were copied from DEM240H7 F LEC0101 20289"),
        "{timeline}"
    );
    // A copy is no calendar of the course's own: it can be replaced again.
    let listed = ok(&pagelamp(
        &home,
        &["course", "copy-dates", "DEM240H7 F LEC0101 20289"],
    ));
    assert!(
        listed.contains("(2028-09-05 → 2028-12-20), which would be replaced"),
        "{listed}"
    );

    // A calendar PageLamp isn't sure about: said in the listing and before a copy, which is an
    // estimate too.
    assert!(!listed.contains("isn't sure about"), "{listed}");
    assert!(!copy.contains("isn't sure about"), "{copy}");
    store
        .conn()
        .execute(
            r#"UPDATE course_calendars SET checks_json = '{"disagrees_with_notes":true}'
               WHERE course_id = ?1 AND state = 'accepted'"#,
            [&from.id],
        )
        .unwrap();
    let doubt = "PageLamp isn't sure about DEM240H7 F LEC0101 20289 — Demo course A's calendar";
    let listed = ok(&pagelamp(
        &home,
        &["course", "copy-dates", "DEM240H7 F LEC0101 20289"],
    ));
    assert!(listed.contains(doubt), "{listed}");
    let copy_again = [
        "course",
        "copy-dates",
        "DEM240H7 F LEC0101 20289",
        "DEM332H7 F LEC0102 20289",
    ];
    let copy = ok(&pagelamp(&home, &copy_again));
    let (said, copied) = (copy.find(doubt), copy.find("now counts the weeks"));
    assert!(said.is_some() && said < copied, "{copy}");
    let json = pagelamp(&home, &[&copy_again[..], &["--json"]].concat());
    assert!(String::from_utf8_lossy(&json.stderr).contains(doubt));
    let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(report["applied"].as_array().unwrap().len(), 1);

    // One date set for a course with the copied calendar: the other is its last day of classes,
    // not the end of its exams.
    let target = "DEM332H7 F LEC0102 20289";
    let set = ok(&pagelamp(
        &home,
        &["course", "term", target, "--start", "2028-09-06"],
    ));
    assert!(set.contains("last day of classes 2028-12-05"), "{set}");
    let timeline = ok(&pagelamp(&home, &["course", "timeline", target]));
    assert!(timeline.contains("2028-09-06 → 2028-12-05"), "{timeline}");
    // A calendar of the course's own counts whatever `course term` would set: it says so.
    let own = "DEM240H7 F LEC0101 20289";
    for change in [&["--end", "2028-12-01"][..], &["--clear"]] {
        let refused = pagelamp(&home, &[&["course", "term", own], change].concat());
        assert!(!refused.status.success(), "{change:?}");
        let said = String::from_utf8_lossy(&refused.stderr).to_string();
        assert!(said.contains("Nothing was saved"), "{said}");
        assert!(
            said.contains(&format!("course calendar \"{own}\"")),
            "{said}"
        );
    }
    let calendar_now = ok(&pagelamp(&home, &["course", "calendar", own]));
    assert!(
        calendar_now.contains("Classes 2028-09-05 (Tue) – 2028-12-05 (Tue)"),
        "{calendar_now}"
    );

    // Dates that start later than the term stay in their course: the listing says so instead of
    // asking for courses, and a copy skips each of them.
    calendar.segments[0].first_week_number = 3;
    store
        .set_student_calendar(&from.id, Some(&calendar), chrono::Utc::now())
        .unwrap();
    let listed = ok(&pagelamp(&home, &["course", "copy-dates", own]));
    assert!(
        listed.contains("dates start later than the term, so they stay in that course."),
        "{listed}"
    );
    assert!(!listed.contains("Name the courses to copy to"), "{listed}");
    let copy = ok(&pagelamp(&home, &["course", "copy-dates", own, target]));
    assert!(copy.contains("No course got the dates of"), "{copy}");
    assert!(
        copy.contains(&format!(
            "Skipped {target}: the dates of the course to copy from start later than the term"
        )),
        "{copy}"
    );

    // A calendar without a first day of classes (nothing in PageLamp makes one): the listing
    // says why it can't be copied instead of asking for courses, and a copy is refused.
    calendar.segments.clear();
    store
        .set_student_calendar(&from.id, Some(&calendar), chrono::Utc::now())
        .unwrap();
    drop(store);
    let refused = ok(&pagelamp(
        &home,
        &["course", "copy-dates", "DEM240H7 F LEC0101 20289"],
    ));
    assert!(
        refused.contains("Demo course A's calendar has no first day of classes"),
        "{refused}"
    );
    assert!(
        !refused.contains("Name the courses to copy to"),
        "{refused}"
    );
    let copy = pagelamp(
        &home,
        &[
            "course",
            "copy-dates",
            "DEM240H7 F LEC0101 20289",
            "DEM332H7 F LEC0102 20289",
        ],
    );
    assert!(!copy.status.success());
    assert!(
        String::from_utf8_lossy(&copy.stderr).contains("no first day of classes"),
        "{}",
        String::from_utf8_lossy(&copy.stderr)
    );
}

/// The outline names no reading week: the proposal has the one of the university's calendar, and
/// says whose it is.
#[test]
fn a_proposal_says_which_reading_week_is_the_universitys() {
    use pagelamp_core::model::{Chunk, MaterialKind, MaterialUpsert, TextStatus};

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    ok(&pagelamp(&home, &["courses"]));
    let store = Store::open(&db_path_in(&home)).unwrap();
    let source = "canvas:q.utoronto.ca";
    let (course, code) = (format!("{source}/course/1"), "DEM332H5 F LEC0101 20269");
    store
        .upsert_source(&SourceRecord {
            id: source.into(),
            kind: SourceKind::Canvas,
            label: "Demo LMS".into(),
            config: json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    store
        .upsert_course(&CourseUpsert {
            id: course.clone(),
            source_id: source.into(),
            external_id: "1".into(),
            code: Some(code.into()),
            name: "Demo".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: LmsCourseInfo::default(),
        })
        .unwrap();
    let outline = format!("{source}/file/1");
    store
        .upsert_material(&MaterialUpsert {
            id: outline.clone(),
            course_id: course,
            module_id: None,
            kind: MaterialKind::File,
            title: "Course outline.pdf".into(),
            url: None,
            local_path: None,
            mime: None,
            published_at: None,
            week_hint: None,
        })
        .unwrap();
    store
        .set_text_state(&outline, TextStatus::Ok, None, Some("h1"))
        .unwrap();
    let words = "Classes begin Tuesday, September 8, 2026. Last day of classes: December 8, 2026.";
    let chunk = Chunk {
        material_id: outline.clone(),
        ord: 0,
        locator: None,
        text: words.into(),
    };
    store.replace_chunks(&outline, &[chunk]).unwrap();
    drop(store);

    let said = ok(&pagelamp(&home, &["course", "calendar", code, "--scan"]))
        + &ok(&pagelamp(&home, &["course", "calendar", code]));
    let mut lines = said.lines().skip_while(|line| !line.contains("2026-10-26"));
    assert!(
        lines.next().is_some_and(|line| line.contains("2026-10-30")),
        "{said}"
    );
    assert_eq!(
        lines.next().unwrap_or_default().trim(),
        "from the university's calendar; no dates for it in your materials",
        "{said}"
    );
}

/// `course calendar --accept` shows what the outline leaves open and waits for `--yes`; the
/// weeks then count as an estimate until `--confirm`.
#[test]
fn a_proposal_is_compared_with_the_outline_before_it_is_accepted() {
    use chrono::{Days, Local, NaiveDate};

    let temp = tempfile::tempdir().unwrap();
    let (home, courses) = (temp.path().join("home"), temp.path().join("Courses"));
    // Two weeks ago, on a Tuesday.
    let today = Local::now().date_naive();
    let monday = today.week(chrono::Weekday::Mon).first_day();
    let on = |week: u64| monday - Days::new(13) + Days::new(7 * week);
    let words = |date: NaiveDate| date.format("%B %-d, %Y").to_string();
    let outline = |rows: &str| {
        format!(
            "# Course outline\n\nClasses begin on {}.\nThe last class is on {}.\n\n{rows}",
            words(on(0)),
            words(on(12))
        )
    };
    let rows = (1..=13).map(|week| format!("Week {week} ({}): topic\n", words(on(week - 1))));
    let exam = on(13);
    let rows = rows.chain([format!("\nFinal exam: {}\n", words(exam))]);
    let file = |course: &str| format!("{course}/Course outline.md");
    write(
        &courses,
        &file("DEMO101 Intro to Demo Studies"),
        &outline(""),
    );
    let whole = outline(&rows.collect::<String>());
    write(&courses, &file("DEMO202 Advanced Demo Studies"), &whole);
    ok(&pagelamp(
        &home,
        &["folder", "add", courses.to_str().unwrap()],
    ));
    ok(&pagelamp(&home, &["sync"]));

    let calendar = |course: &str, more: &[&str]| {
        let args = [&["course", "calendar", course][..], more].concat();
        pagelamp(&home, &args)
    };
    let proposal = |course: &str| {
        let args = ["--json", "course", "calendar", course];
        let view = json_out(&pagelamp(&home, &args));
        view["proposals"][0]["id"].as_i64().unwrap().to_string()
    };
    let (some, all) = (proposal("DEMO101"), proposal("DEMO202"));
    let shown = ok(&calendar("DEMO101", &[]));
    let first = format!("first class {}", on(0).format("%Y-%m-%d (%a)"));
    assert!(shown.contains(&first), "{shown}");

    // The other course's number decides nothing, with or without `--yes`.
    for (course, other) in [("DEMO101", &all), ("DEMO202", &some)] {
        for more in [
            &["--accept", other][..],
            &["--accept", other, "--yes"],
            &["--dismiss", other],
        ] {
            let refused = calendar(course, more);
            assert!(!refused.status.success(), "{course} {more:?}");
            let err = String::from_utf8(refused.stderr).unwrap();
            let says = format!("Proposal #{other} isn't one that waits for {course}");
            assert!(err.contains(&says), "{err}");
        }
    }
    assert_eq!(
        (proposal("DEMO101"), proposal("DEMO202")),
        (some.clone(), all.clone())
    );
    for course in ["DEMO101", "DEMO202"] {
        assert!(ok(&calendar(course, &[])).contains("No calendar in force."));
    }

    // What the outline leaves open comes first, and nothing is accepted.
    let refused = calendar("DEMO101", &["--accept", &some]);
    assert!(!refused.status.success());
    let (out, err) = (refused.stdout, refused.stderr);
    let (out, err) = (
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    );
    assert!(
        out.contains("not shown   enough dated week numbers"),
        "{out}"
    );
    let command = format!("pagelamp course calendar DEMO101 --accept {some} --yes");
    assert!(err.contains(&command), "{err}");
    assert!(ok(&calendar("DEMO101", &[])).contains("No calendar in force."));
    assert!(!calendar("DEMO101", &["--yes"]).status.success());
    assert!(!calendar("DEMO101", &["--confirm"]).status.success());

    let estimate = "`pagelamp course calendar DEMO101 --confirm`";
    let accepted = ok(&calendar("DEMO101", &["--accept", &some, "--yes"]));
    assert!(accepted.contains(estimate), "{accepted}");
    let confirmed = ok(&calendar("DEMO101", &["--confirm"]));
    assert!(!confirmed.contains("--confirm"), "{confirmed}");
    assert!(confirmed.contains("In force: your dates"), "{confirmed}");

    // An outline that shows all of it.
    let accepted = ok(&calendar("DEMO202", &["--accept", &all]));
    assert!(!accepted.contains("--confirm"), "{accepted}");
    let in_force = |day: NaiveDate| format!("\n  Final exam {}\n", day.format("%Y-%m-%d (%a)"));
    assert!(accepted.contains(&in_force(exam)), "{accepted}");

    // The final exam on two days: nothing is accepted without the student's answer.
    let other = exam + Days::new(1);
    let syllabus = format!("# Syllabus\n\nFinal exam: {}\n", words(other));
    for course in ["DEMO303 Demo Methods", "DEMO404 Demo Theory"] {
        write(&courses, &file(course), &whole);
        write(&courses, &format!("{course}/Syllabus.md"), &syllabus);
    }
    ok(&pagelamp(&home, &["sync"]));
    let (dated, without) = (proposal("DEMO303"), proposal("DEMO404"));
    let refused = calendar("DEMO303", &["--accept", &dated, "--yes"]);
    assert!(!refused.status.success());
    let err = String::from_utf8(refused.stderr).unwrap();
    let command = format!(
        "pagelamp course calendar DEMO303 --accept {dated} --yes --final-exam <YYYY-MM-DD or none>"
    );
    assert!(err.contains(&command), "{err}");
    let out = String::from_utf8(refused.stdout).unwrap();
    assert!(
        out.contains(&format!("final exam: {exam}, or {other}")),
        "{out}"
    );
    assert!(ok(&calendar("DEMO303", &[])).contains("No calendar in force."));
    let answer = |course: &str, id: &str, day: &str| {
        calendar(course, &["--accept", id, "--yes", "--final-exam", day])
    };
    assert!(!answer("DEMO303", &dated, "tomorrow").status.success());
    let accepted = ok(&answer("DEMO303", &dated, &other.to_string()));
    assert!(accepted.contains(&in_force(other)), "{accepted}");
    let accepted = ok(&answer("DEMO404", &without, "none"));
    assert!(
        accepted.contains("In force:") && !accepted.contains("\n  Final exam "),
        "{accepted}"
    );
}
