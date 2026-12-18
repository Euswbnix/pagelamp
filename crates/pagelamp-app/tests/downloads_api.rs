//! The download folder through the facade: what a sync moves to the Trash (a mock: the real one
//! is never touched here), and what stays for the student when a course comes back. Synthetic
//! data only, from a Canvas server of the test's own.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use pagelamp_app::trash::FileTrash;
use pagelamp_app::{App, RemoveOptions, SourceSyncResult, SyncRequest};
use pagelamp_core::downloads::{self, Download};
use pagelamp_core::model::{SourceKind, SourceRecord};
use pagelamp_core::secrets::{MemorySecrets, SecretBackend};
use pagelamp_core::store::Store;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const V1: &str = "2026-09-20T10:00:00Z";
const V2: &str = "2026-10-20T10:00:00Z";

/// A Trash that remembers what it took (path → text), or refuses.
#[derive(Default)]
struct MockTrash {
    took: Mutex<BTreeMap<PathBuf, String>>,
    fail: AtomicBool,
}

impl FileTrash for MockTrash {
    fn trash(&self, path: &Path) -> Result<(), String> {
        if self.fail.load(Ordering::SeqCst) {
            return Err("couldn't be moved to the Trash".into());
        }
        let text = std::fs::read_to_string(path).map_err(|err| err.to_string())?;
        std::fs::remove_file(path).map_err(|err| err.to_string())?;
        self.took.lock().unwrap().insert(path.to_path_buf(), text);
        Ok(())
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    canvas: MockServer,
    app: App,
    source: String,
    trash: Arc<MockTrash>,
}

impl Fixture {
    async fn new() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let canvas = MockServer::start().await;
        let source = pagelamp_canvas::source_id(&canvas.uri());
        let secrets = Arc::new(MemorySecrets::new());
        secrets.set(&source, "demo-token-not-real").unwrap();
        let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
        let trash = Arc::new(MockTrash::default());
        app.set_trash(trash.clone());
        Store::open(&app.db_path())
            .unwrap()
            .upsert_source(&SourceRecord {
                id: source.clone(),
                kind: SourceKind::Canvas,
                label: "Demo LMS".into(),
                config: json!({ "base_url": canvas.uri() }),
                last_synced_at: None,
                last_error: None,
                last_error_kind: None,
            })
            .unwrap();
        Fixture {
            _temp: temp,
            canvas,
            app,
            source,
            trash,
        }
    }

    /// Canvas from now on: one course whose Files list is `files` (id, name, date, text).
    async fn serve(&self, files: &[(u64, &str, &str, &str)]) {
        self.canvas.reset().await;
        let listed: Vec<Value> = files
            .iter()
            .map(|(id, name, updated_at, _)| {
                json!({"id": id, "display_name": name, "size": 20, "updated_at": updated_at,
                       "content-type": "text/plain",
                       "url": format!("{}/files/{id}/download", self.canvas.uri())})
            })
            .collect();
        for (address, body) in [
            ("/api/v1/users/self", json!({"id": 1, "name": "Demo"})),
            (
                "/api/v1/courses",
                json!([{"id": 101, "name": "Intro to Demo Studies", "course_code": "DEMO101"}]),
            ),
            (
                "/api/v1/courses/101/tabs",
                json!([{"id": "modules"}, {"id": "files"}]),
            ),
            ("/api/v1/courses/101/files", Value::Array(listed)),
        ] {
            Mock::given(method("GET"))
                .and(path(address))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .with_priority(1)
                .mount(&self.canvas)
                .await;
        }
        for (id, _, _, text) in files {
            Mock::given(method("GET"))
                .and(path(format!("/files/{id}/download")))
                .respond_with(ResponseTemplate::new(200).set_body_string(*text))
                .with_priority(1)
                .mount(&self.canvas)
                .await;
        }
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .with_priority(10)
            .mount(&self.canvas)
            .await;
    }

    async fn download(&self) -> SourceSyncResult {
        let result = self
            .app
            .download_course_files("DEMO101", |_| {})
            .await
            .unwrap();
        assert!(result.ok, "{:?}", result.error);
        result
    }

    async fn sync(&self) {
        let result = self
            .app
            .sync_source(&self.source, SyncRequest::default(), |_| {})
            .await
            .unwrap();
        assert!(result.ok, "{:?}", result.error);
    }

    fn folder(&self) -> PathBuf {
        self.app.data_dir().join("files/DEMO101-101")
    }

    fn on_disk(&self) -> BTreeMap<String, String> {
        std::fs::read_dir(self.folder())
            .unwrap()
            .map(|entry| entry.unwrap())
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().to_string(),
                    std::fs::read_to_string(entry.path()).unwrap(),
                )
            })
            .collect()
    }

    /// Whether nothing is recorded of DEMO101's downloads.
    fn nothing_recorded(&self) -> bool {
        let store = Store::open(&self.app.db_path()).unwrap();
        let key = downloads::key(&format!("{}/course/101", self.source));
        store.setting::<Value>(&key).unwrap().is_none()
    }
}

fn texts(files: &[(&str, &str)]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
}

const SLIDES: (u64, &str, &str, &str) = (501, "slides.txt", V1, "chlorophyll slides");
const NOTES: (u64, &str, &str, &str) = (502, "notes.txt", V1, "stomata notes");

#[tokio::test]
async fn only_an_unchanged_copy_goes_to_the_trash_when_canvas_renames_its_file() {
    let f = Fixture::new().await;
    f.serve(&[SLIDES, NOTES]).await;
    f.sync().await;
    f.download().await;
    std::fs::write(f.folder().join("502-notes.txt"), "stomata + handwritten").unwrap();
    std::fs::write(f.folder().join("my notes.txt"), "exam tips").unwrap();
    f.serve(&[
        (501, "Week 3.txt", V2, "chlorophyll revised"),
        (502, "Week 4.txt", V2, "stomata revised"),
    ])
    .await;
    // A sync that downloads nothing moves nothing.
    let before = f.on_disk();
    f.sync().await;
    assert_eq!(f.on_disk(), before);
    assert!(f.trash.took.lock().unwrap().is_empty());

    let result = f.download().await;
    assert_eq!(
        *f.trash.took.lock().unwrap(),
        BTreeMap::from([(
            f.folder().join("501-slides.txt"),
            "chlorophyll slides".to_string()
        )])
    );
    assert_eq!(
        f.on_disk(),
        texts(&[
            ("501-Week 3.txt", "chlorophyll revised"),
            ("502-Week 4.txt", "stomata revised"),
            ("502-notes.txt", "stomata + handwritten"),
            ("my notes.txt", "exam tips"),
        ])
    );
    assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    assert!(result.warnings[0].contains("502-notes.txt"));
}

#[tokio::test]
async fn an_old_copy_the_trash_does_not_take_stays() {
    let f = Fixture::new().await;
    f.serve(&[SLIDES, NOTES]).await;
    f.sync().await;
    f.download().await;
    f.trash.fail.store(true, Ordering::SeqCst);
    // One has another name now, the other keeps its name.
    f.serve(&[
        (501, "Week 3.txt", V2, "chlorophyll revised"),
        (502, "notes.txt", V2, "stomata revised"),
    ])
    .await;
    let result = f.download().await;
    let all = texts(&[
        ("501-slides.txt", "chlorophyll slides"),
        ("501-Week 3.txt", "chlorophyll revised"),
        ("502-notes (my copy).txt", "stomata notes"),
        ("502-notes.txt", "stomata revised"),
    ]);
    assert_eq!(f.on_disk(), all);
    // A file that got a new name is explained.
    assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    assert!(result.warnings[0].contains("502-notes (my copy).txt"));
    f.sync().await;
    assert_eq!(f.on_disk(), all);
}

/// A purged course's files can still be on disk: the student kept them, or the Trash didn't
/// take them. Bringing the course back syncs it, with no row that names them.
#[tokio::test]
async fn a_restored_courses_files_are_still_there() {
    for keep_files in [true, false] {
        let f = Fixture::new().await;
        f.serve(&[SLIDES, NOTES]).await;
        f.sync().await;
        f.download().await;
        std::fs::write(f.folder().join("501-slides.txt"), "slides + handwritten").unwrap();
        let before = f.on_disk();
        f.trash.fail.store(true, Ordering::SeqCst);
        let report = f
            .app
            .remove_courses(
                vec!["DEMO101".into()],
                RemoveOptions {
                    reason: None,
                    keep_downloaded_files: keep_files,
                    purge_now: true,
                    delete_pre_update_backup: false,
                },
            )
            .await
            .unwrap();
        assert!(f.nothing_recorded(), "the record goes with the course");
        let id = &report.removed[0].removed_id;
        assert!(f.app.restore_course(id).await.unwrap().restored);
        // (The whole folder may have another name by now: the files are what counts.)
        let files = f.app.data_dir().join("files");
        let left: Vec<String> = std::fs::read_dir(&files)
            .unwrap()
            .flat_map(|dir| std::fs::read_dir(dir.unwrap().path()).unwrap())
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        for text in before.values() {
            assert!(left.contains(text), "keep_files {keep_files}: {left:?}");
        }
    }
}

#[tokio::test]
async fn the_record_of_downloads_goes_with_the_source() {
    let f = Fixture::new().await;
    f.serve(&[SLIDES]).await;
    f.sync().await;
    assert!(f.nothing_recorded(), "a plain sync downloads nothing");
    f.download().await;
    assert!(!f.nothing_recorded());
    // Another source whose id starts the same keeps its own.
    let other = format!("{}0/course/101", f.source);
    let store = Store::open(&f.app.db_path()).unwrap();
    let download = Download {
        sha256: "00".into(),
        path: "/demo/501-slides.txt".into(),
        folder: None,
        name: None,
    };
    downloads::record(&store, &other, "m", &download).unwrap();
    f.app.remove_source(&f.source).unwrap();
    assert!(f.nothing_recorded());
    assert_eq!(downloads::read(&store, &other).unwrap().len(), 1);
}
