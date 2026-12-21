//! IPC contract, Rust half: replays every call the UI makes (recorded by
//! `src/api/tauri.contract.test.ts` into `fixtures/ipc-calls.json`) against the real commands,
//! backed by a real `App` in a temp data dir with in-memory secrets.
//!
//! A call passes when the command ran: it either succeeded or returned a facade `AppError`
//! (`{ kind, message }` — e.g. `not_found` for the made-up course ids). Anything else, such as
//! Tauri's "missing required key" or "command not found" strings, means the UI and the Rust
//! side disagree about the contract.

use std::path::Path;
use std::sync::Arc;

use pagelamp_app::App;
use pagelamp_app::trash::FileTrash;
use pagelamp_core::secrets::MemorySecrets;
use pagelamp_desktop_lib::background::Background;
use pagelamp_desktop_lib::{Backend, with_commands};
use serde_json::Value;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{INVOKE_KEY, get_ipc_response, mock_builder, mock_context, noop_assets};
use tauri::webview::InvokeRequest;

/// Where the app's own page is served from, the only origin the ACL lets call app commands:
/// Tauri serves it from `http://tauri.localhost` on Windows and `tauri://localhost` elsewhere.
const APP_ORIGIN: &str = if cfg!(windows) {
    "http://tauri.localhost"
} else {
    "tauri://localhost"
};

/// Commands with real side effects on the machine running the tests.
/// (The updater ones would reach the network, install would restart the app, the local server
/// check connects to ports on this computer, and the Codex ones download it or start `codex`,
/// including one the student may have installed.)
const SKIPPED: &[&str] = &[
    "reveal_data_dir",
    "reveal_logs_dir",
    "updates_check",
    "updates_install",
    "detect_local_servers",
    "codex_status",
    "install_codex",
    "codex_login",
    "codex_logout",
    // Turns the login item and the tray on or off: this computer's real ones, never from a test.
    // (background_status and set_tray_labels are replayed: with no autostart plugin and no tray
    // here, they only read and store.)
    "set_reminder_settings",
    // Opens this computer's save dialog and waits for it.
    "export_calendar_ics",
    // Real notifications on this computer.
    "show_reminders",
    "show_reminders_on_notice",
    // This computer's system settings.
    "open_notification_settings",
];

/// The removal commands' Trash here: moves nothing, so a changed fixture can never reach this
/// computer's real Trash.
struct NoTrash;

impl FileTrash for NoTrash {
    fn trash(&self, _path: &Path) -> Result<(), String> {
        Err("the contract test's Trash moves nothing".into())
    }
}

#[test]
fn every_ui_call_reaches_its_command() {
    let data_dir = tempfile::tempdir().expect("temp dir");
    let facade = App::open_at_with_secrets(
        data_dir.path().to_path_buf(),
        Arc::new(MemorySecrets::new()),
    )
    .expect("open App in a temp dir");
    facade.set_trash(Arc::new(NoTrash));
    let app = with_commands(mock_builder())
        .manage(Backend::from_app(facade))
        .manage(Background::new(false))
        .build(mock_context(noop_assets()))
        .expect("build mock app");
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .expect("mock webview");

    let calls: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/ipc-calls.json")).expect("fixture JSON");
    assert!(calls.len() > 20, "the fixture should cover every command");

    for call in calls {
        let cmd = call["cmd"].as_str().expect("cmd").to_string();
        if SKIPPED.contains(&cmd.as_str()) {
            continue;
        }
        let response = get_ipc_response(
            &webview,
            InvokeRequest {
                cmd: cmd.clone(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: APP_ORIGIN.parse().expect("url"),
                body: InvokeBody::Json(call["args"].clone()),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.to_string(),
            },
        );
        if let Err(error) = response {
            let is_app_error = error.get("kind").and_then(Value::as_str).is_some()
                && error.get("message").and_then(Value::as_str).is_some();
            assert!(is_app_error, "`{cmd}` did not reach the facade: {error}");
        }
    }
}

/// `first_page_load` answers from the page loads the window counted: "first" for the launch,
/// once, and never for a page loaded after it.
#[test]
fn first_page_load_is_true_for_the_launch_only() {
    use pagelamp_desktop_lib::window::PageLoads;
    use tauri::Manager;
    use tauri::webview::PageLoadEvent;

    let ask = |reloaded: bool| -> bool {
        let data_dir = tempfile::tempdir().expect("temp dir");
        let facade = App::open_at_with_secrets(
            data_dir.path().to_path_buf(),
            Arc::new(MemorySecrets::new()),
        )
        .expect("open App in a temp dir");
        let app = with_commands(mock_builder())
            .manage(Backend::from_app(facade))
            .build(mock_context(noop_assets()))
            .expect("build mock app");
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("mock webview");
        let url: tauri::Url = APP_ORIGIN.parse().expect("url");
        let loads = app.state::<PageLoads>();
        loads.event(PageLoadEvent::Started, &url);
        if reloaded {
            loads.event(PageLoadEvent::Started, &url);
        }
        let mut answers = Vec::new();
        for _ in 0..2 {
            let body = get_ipc_response(
                &webview,
                InvokeRequest {
                    cmd: "first_page_load".into(),
                    callback: CallbackFn(0),
                    error: CallbackFn(1),
                    url: url.clone(),
                    body: InvokeBody::Json(serde_json::json!({})),
                    headers: Default::default(),
                    invoke_key: INVOKE_KEY.to_string(),
                },
            )
            .expect("first_page_load");
            answers.push(body.deserialize::<bool>().expect("a boolean"));
        }
        // Whatever the first answer, a second ask is never "first".
        assert!(!answers[1]);
        answers[0]
    };
    assert!(ask(false));
    assert!(!ask(true));
}

/// The log's line for an automatic start is made from what the page sent: every start in the
/// fixture comes back with its kind and its number in it. A name the page spelt otherwise
/// than the command reads it would be taken for "not sent" without any error.
#[test]
fn an_automatic_start_is_logged_with_what_the_page_sent() {
    let data_dir = tempfile::tempdir().expect("temp dir");
    let facade = App::open_at_with_secrets(
        data_dir.path().to_path_buf(),
        Arc::new(MemorySecrets::new()),
    )
    .expect("open App in a temp dir");
    let app = with_commands(mock_builder())
        .manage(Backend::from_app(facade))
        .build(mock_context(noop_assets()))
        .expect("build mock app");
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .expect("mock webview");

    let calls: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/ipc-calls.json")).expect("fixture JSON");
    let starts: Vec<&Value> = calls
        .iter()
        .filter(|call| call["cmd"] == "log_auto_sync_start")
        .collect();
    let mut kinds = Vec::new();
    for call in &starts {
        let args = &call["args"];
        let line = get_ipc_response(
            &webview,
            InvokeRequest {
                cmd: "log_auto_sync_start".into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: APP_ORIGIN.parse().expect("url"),
                body: InvokeBody::Json(args.clone()),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.to_string(),
            },
        )
        .expect("log_auto_sync_start")
        .deserialize::<String>()
        .expect("the line");
        if args["trigger"] == "unattended" {
            assert_eq!(line, "automatic sync: unattended");
            continue;
        }
        assert_eq!(args["trigger"], "attended");
        let kind = args["notedBy"].as_str().expect("the fixture names a kind");
        let ms = args["notedMsAgo"]
            .as_u64()
            .expect("the fixture gives a number");
        assert_eq!(
            line,
            format!("automatic sync: attended, the student noted by {kind} {ms} ms before")
        );
        kinds.push(kind.to_string());
    }
    kinds.sort();
    assert_eq!(
        kinds,
        [
            "click",
            "key",
            "launch",
            "press",
            "press_before_focus",
            "setting",
            "try_again",
            "whats_new"
        ],
        "the fixture should hold one attended start of every kind"
    );
    assert_eq!(starts.len(), kinds.len() + 1, "and one unattended start");
}
