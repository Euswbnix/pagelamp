//! Removing courses in two stages (docs/design/v0.3-course-calendar.md §8.3–§8.5): the preview,
//! stage 1 and undo, the purge with the Trash (a mock: the real one is never touched here),
//! restoring, forgetting, and what a sync does with removed courses. Synthetic data only.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{Duration, Utc};
use pagelamp_app::trash::FileTrash;
use pagelamp_app::{
    App, AppErrorKind, FolderOutcome, LostAfterPurge, RemovalReason, RemoveOptions, SourceRemoval,
    SyncRequest, TombstoneState,
};
use pagelamp_core::model::*;
use pagelamp_core::paths;
use pagelamp_core::removal::REWRITE_DUE_KEY;
use pagelamp_core::secrets::{MemorySecrets, SecretBackend};
use pagelamp_core::store::{REMEMBERED_FILES_KEY, Store};
use serde_json::json;

const CANVAS: &str = "canvas:lms.example.edu";

/// A Trash that moves into a folder of its own, and can be made to fail.
#[derive(Default)]
struct MockTrash {
    moved: Mutex<Vec<PathBuf>>,
    fail: AtomicBool,
    bin: PathBuf,
}

impl FileTrash for MockTrash {
    fn trash(&self, path: &Path) -> Result<(), String> {
        if self.fail.load(Ordering::SeqCst) {
            return Err("couldn't be moved to the Trash".into());
        }
        let target = self
            .bin
            .join(format!("{}", self.moved.lock().unwrap().len()));
        std::fs::rename(path, &target).map_err(|e| e.to_string())?;
        self.moved.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }
}

struct Fixture {
    temp: tempfile::TempDir,
    app: App,
    secrets: Arc<MemorySecrets>,
    trash: Arc<MockTrash>,
    folder_source: String,
    /// The Canvas course's download folder.
    downloads: PathBuf,
}

fn options() -> RemoveOptions {
    RemoveOptions {
        reason: None,
        keep_downloaded_files: false,
        purge_now: false,
        delete_pre_update_backup: false,
    }
}

/// A folder source with DEMO101 and DEMO202, and a Canvas course DEMO303 with one downloaded
/// file and a deadline.
async fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let app = App::open_at_with_secrets(temp.path().join("data"), secrets.clone()).unwrap();
    let bin = temp.path().join("trash-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let trash = Arc::new(MockTrash {
        bin,
        ..MockTrash::default()
    });
    app.set_trash(trash.clone());

    let courses = temp.path().join("Courses");
    for (dir, text) in [
        ("DEMO101 Intro", "Photosynthesis basics"),
        ("DEMO202 Methods", "Field sampling notes"),
    ] {
        std::fs::create_dir_all(courses.join(dir)).unwrap();
        std::fs::write(courses.join(dir).join("notes.txt"), text).unwrap();
    }
    let source = app.add_folder_source(&courses, None, None).unwrap();
    app.sync_source(&source.id, SyncRequest::default(), |_| {})
        .await
        .unwrap();

    let store = Store::open(&app.db_path()).unwrap();
    store
        .upsert_source(&SourceRecord {
            id: CANVAS.into(),
            kind: SourceKind::Canvas,
            label: "Demo LMS".into(),
            config: json!({ "base_url": "https://lms.example.edu" }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    let course_id = format!("{CANVAS}/course/303");
    store
        .upsert_course(&CourseUpsert {
            id: course_id.clone(),
            source_id: CANVAS.into(),
            external_id: "303".into(),
            code: Some("DEMO303".into()),
            name: "Demo Seminar".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    let downloads = pagelamp_canvas::course_files_dir(
        &paths::files_dir_in(app.data_dir()),
        Some("DEMO303"),
        "303",
    );
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::write(downloads.join("slides.txt"), "chlorophyll slides").unwrap();
    let material = format!("{CANVAS}/file/901");
    store
        .upsert_material(&MaterialUpsert {
            id: material.clone(),
            course_id: course_id.clone(),
            module_id: None,
            kind: MaterialKind::File,
            title: "slides.txt".into(),
            url: None,
            local_path: Some(downloads.join("slides.txt").to_string_lossy().into_owned()),
            mime: None,
            published_at: None,
            week_hint: None,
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
                text: "chlorophyll slides".into(),
            }],
        )
        .unwrap();
    store
        .replace_events(
            CANVAS,
            &[Event {
                id: format!("{CANVAS}/assignment/1"),
                source_id: CANVAS.into(),
                course_id: Some(course_id),
                kind: EventKind::AssignmentDue,
                title: "Essay".into(),
                starts_at: None,
                ends_at: None,
                due_at: Some(Utc::now() + Duration::days(3)),
                url: None,
                updated_at: Utc::now(),
                course_hint: None,
            }],
        )
        .unwrap();
    Fixture {
        temp,
        app,
        secrets,
        trash,
        folder_source: source.id,
        downloads,
    }
}

fn codes(app: &App) -> Vec<String> {
    app.list_courses()
        .unwrap()
        .into_iter()
        .filter_map(|s| s.course.code)
        .collect()
}

#[tokio::test]
async fn the_preview_says_what_goes_and_what_stays() {
    let f = fixture().await;
    let preview = f
        .app
        .removal_preview(vec!["DEMO101".into(), "DEMO303".into()])
        .unwrap();
    let folder = &preview.items[0];
    assert!(folder.own_folder_untouched);
    assert_eq!(folder.materials, 1);
    assert!(
        folder.lost_after_purge.is_empty(),
        "read again from the folder"
    );
    let canvas = &preview.items[1];
    assert_eq!((canvas.downloaded_files, canvas.downloaded_bytes), (1, 18));
    assert_eq!(canvas.deadlines, 1);
    assert!(
        canvas
            .lost_after_purge
            .contains(&LostAfterPurge::RedownloadCountsAsViewing)
    );
    assert!(!canvas.custom_settings);
    assert!(
        preview.backup.is_none(),
        "a fresh data dir has no pre-update backup"
    );
}

#[tokio::test]
async fn stage_one_hides_at_once_and_undo_puts_everything_back() {
    let f = fixture().await;
    f.app
        .set_course_policy("DEMO101", AiPolicy::Prohibited, None)
        .unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO101".into()], options())
        .await
        .unwrap();
    let removed = &report.removed[0];
    assert_eq!(removed.state, TombstoneState::Pending);
    assert_eq!(removed.purge_in_days, Some(7));
    assert_eq!(removed.reason, RemovalReason::Other);
    assert!(!report.purged_now);
    assert!(!codes(&f.app).contains(&"DEMO101".to_string()));
    assert_eq!(
        f.app.course_overview("DEMO101").unwrap_err().kind,
        AppErrorKind::NotFound
    );
    assert_eq!(f.app.removed_courses().unwrap().len(), 1);
    // Removing it again: it isn't a course any more.
    let err = f
        .app
        .remove_courses(vec!["DEMO101".into()], options())
        .await
        .unwrap_err();
    assert_eq!(err.kind, AppErrorKind::NotFound);
    // A sync leaves it out, and keeps it until its purge.
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert!(!codes(&f.app).contains(&"DEMO101".to_string()));
    // Undo: back as it was, settings included.
    let outcome = f.app.restore_course(&removed.removed_id).await.unwrap();
    assert!(outcome.restored);
    assert!(codes(&f.app).contains(&"DEMO101".to_string()));
    let course = f.app.course_overview("DEMO101").unwrap().course;
    assert_eq!(course.ai_policy, AiPolicy::Prohibited);
    assert!(!course.hidden);
    assert!(f.app.removed_courses().unwrap().is_empty());
}

#[tokio::test]
async fn purging_deletes_the_data_and_moves_downloads_to_the_trash() {
    use pagelamp_core::coverage::{self, CourseCoverage, CoverageArea, CoverageReason, NotRead};

    let f = fixture().await;
    // What a sync noted about the course (the title of a page it didn't read).
    let course_id = {
        let store = Store::open(&f.app.db_path()).unwrap();
        let id = store.resolve_course_with("DEMO303", true).unwrap().id;
        let mut record = CourseCoverage::new(Utc::now());
        record.note(NotRead::new(
            CoverageArea::Pages,
            CoverageReason::WouldMarkViewed,
            Some("Read me first"),
            Some("https://lms.example.edu/courses/303/modules/items/3"),
        ));
        coverage::write(&store, &id, &record).unwrap();
        id
    };
    let report = f
        .app
        .remove_courses(
            vec!["DEMO303".into()],
            RemoveOptions {
                purge_now: true,
                ..options()
            },
        )
        .await
        .unwrap();
    assert!(report.purged_now);
    let removed = &report.removed[0];
    assert_eq!(removed.state, TombstoneState::Purged);
    assert!(!removed.files_pending);
    let store = Store::open(&f.app.db_path()).unwrap();
    assert!(store.get_course(&removed.course_id).unwrap().is_none());
    assert!(store.search("chlorophyll", None, 5).unwrap().is_empty());
    // The record of what was and wasn't read of it goes too.
    assert_eq!(removed.course_id, course_id);
    assert_eq!(coverage::read(&store, &course_id).unwrap(), None);
    let events = store
        .list_events(
            chrono::DateTime::<Utc>::MIN_UTC,
            chrono::DateTime::<Utc>::MAX_UTC,
            None,
        )
        .unwrap();
    assert!(
        events.iter().all(|e| e.source_id != CANVAS),
        "its deadline is gone"
    );
    assert_eq!(
        *f.trash.moved.lock().unwrap(),
        std::slice::from_ref(&f.downloads)
    );
    assert!(!f.downloads.exists());
    // Folder courses' files are never touched.
    assert!(
        f.temp
            .path()
            .join("Courses/DEMO101 Intro/notes.txt")
            .exists()
    );
    // Only a purged course can be forgotten.
    f.app.forget_removed_course(&removed.removed_id).unwrap();
    assert!(f.app.removed_courses().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_trash_keeps_the_files_until_the_student_decides() {
    let f = fixture().await;
    f.trash.fail.store(true, Ordering::SeqCst);
    let report = f
        .app
        .remove_courses(
            vec!["DEMO303".into()],
            RemoveOptions {
                purge_now: true,
                ..options()
            },
        )
        .await
        .unwrap();
    let id = report.removed[0].removed_id.clone();
    assert!(report.removed[0].files_pending);
    assert!(
        f.downloads.join("slides.txt").exists(),
        "never deleted without asking"
    );
    // Tried again at a sync's start (still failing): kept.
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert!(f.app.removed_courses().unwrap()[0].files_pending);
    let again = f
        .app
        .purge_removed_courses(Some(vec![id.clone()]), false)
        .await
        .unwrap();
    assert_eq!(again.files_pending, std::slice::from_ref(&id));
    // "Delete permanently".
    let done = f
        .app
        .purge_removed_courses(Some(vec![id]), true)
        .await
        .unwrap();
    assert!(done.files_pending.is_empty());
    assert!(!f.downloads.exists());
    assert!(!f.app.removed_courses().unwrap()[0].files_pending);
}

#[tokio::test]
async fn a_due_purge_runs_when_a_sync_starts_and_forgetting_needs_a_purge() {
    let f = fixture().await;
    let report = f
        .app
        .remove_courses(vec!["DEMO202".into()], options())
        .await
        .unwrap();
    let id = report.removed[0].removed_id.clone();
    assert_eq!(
        f.app.forget_removed_course(&id).unwrap_err().kind,
        AppErrorKind::Invalid
    );
    // Seven days later.
    Store::open(&f.app.db_path())
        .unwrap()
        .conn()
        .execute(
            "UPDATE course_tombstones SET purge_after = ?1",
            [(Utc::now() - Duration::hours(1)).to_rfc3339()],
        )
        .unwrap();
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    let removed = &f.app.removed_courses().unwrap()[0];
    assert_eq!(removed.state, TombstoneState::Purged);
    // The folder is still there, the course isn't read again.
    assert!(
        f.temp
            .path()
            .join("Courses/DEMO202 Methods/notes.txt")
            .exists()
    );
    assert!(!codes(&f.app).contains(&"DEMO202".to_string()));
    // Restoring a purged folder course reads it again.
    let outcome = f.app.restore_course(&id).await.unwrap();
    assert!(outcome.restored, "{outcome:?}");
    assert!(codes(&f.app).contains(&"DEMO202".to_string()));
    assert!(f.app.removed_courses().unwrap().is_empty());
}

#[tokio::test]
async fn a_removed_course_leaves_the_study_plan_until_it_comes_back() {
    let f = fixture().await;
    let item = |course: &str, title: &str| StudyPlanItem {
        date: Utc::now().date_naive(),
        course_id: Some(format!("{CANVAS}/course/{course}")),
        title: title.into(),
        description: None,
        material_ids: Vec::new(),
        minutes: Some(30),
        done: false,
    };
    Store::open(&f.app.db_path())
        .unwrap()
        .save_study_plan(&StudyPlan {
            horizon_start: Utc::now().date_naive(),
            horizon_end: Utc::now().date_naive() + Duration::days(7),
            items: vec![
                item("303", "Read the seminar slides"),
                item("999", "Other course"),
            ],
            notes: None,
        })
        .unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO303".into()], options())
        .await
        .unwrap();
    let titles = |app: &App| -> Vec<String> {
        app.latest_study_plan()
            .unwrap()
            .unwrap()
            .plan
            .items
            .into_iter()
            .map(|i| i.title)
            .collect()
    };
    assert_eq!(titles(&f.app), ["Other course"]);
    f.app
        .restore_course(&report.removed[0].removed_id)
        .await
        .unwrap();
    assert_eq!(titles(&f.app).len(), 2);
}

/// A Canvas course removed and purged, on a source at `base_url`, with its token stored.
async fn purged_canvas_course(temp: &Path, base_url: &str, restricted: bool) -> (App, String) {
    let secrets = Arc::new(MemorySecrets::new());
    let app = App::open_at_with_secrets(temp.join("data"), secrets.clone()).unwrap();
    app.set_trash(Arc::new(MockTrash {
        bin: temp.to_path_buf(),
        ..MockTrash::default()
    }));
    secrets.set(CANVAS, "demo-token-not-real").unwrap();
    let store = Store::open(&app.db_path()).unwrap();
    store
        .upsert_source(&SourceRecord {
            id: CANVAS.into(),
            kind: SourceKind::Canvas,
            label: "Demo LMS".into(),
            config: json!({ "base_url": base_url }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    let course_id = format!("{CANVAS}/course/404");
    store
        .upsert_course(&CourseUpsert {
            id: course_id.clone(),
            source_id: CANVAS.into(),
            external_id: "404".into(),
            code: Some("DEMO404".into()),
            name: "Demo Archive".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    if restricted {
        store
            .set_course_access_restricted(&course_id, true)
            .unwrap();
    }
    let report = app
        .remove_courses(
            vec!["DEMO404".into()],
            RemoveOptions {
                purge_now: true,
                ..options()
            },
        )
        .await
        .unwrap();
    (app, report.removed[0].removed_id.clone())
}

/// A Canvas that lists no course at all.
async fn empty_canvas() -> wiremock::MockServer {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};
    let server = wiremock::MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/users/self"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 1, "name": "Demo"})))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .with_priority(10)
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn a_restore_that_cant_bring_the_course_back_says_why() {
    // Canvas no longer lists it.
    let temp = tempfile::tempdir().unwrap();
    let canvas = empty_canvas().await;
    let (app, id) = purged_canvas_course(temp.path(), &canvas.uri(), false).await;
    let outcome = app.restore_course(&id).await.unwrap();
    assert_eq!(
        (outcome.restored, outcome.failure),
        (false, Some(pagelamp_app::RestoreFailure::NotListed))
    );
    let removed = &app.removed_courses().unwrap()[0];
    assert_eq!(removed.state, TombstoneState::Purged, "back to purged");

    // Also where it was restricted by date when it was removed: Canvas's list says what holds now.
    let temp = tempfile::tempdir().unwrap();
    let (app, id) = purged_canvas_course(temp.path(), &canvas.uri(), true).await;
    let outcome = app.restore_course(&id).await.unwrap();
    assert_eq!(
        outcome.failure,
        Some(pagelamp_app::RestoreFailure::NotListed)
    );

    // Canvas can't be reached.
    let closed = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    let temp = tempfile::tempdir().unwrap();
    let (app, id) =
        purged_canvas_course(temp.path(), &format!("http://127.0.0.1:{closed}"), true).await;
    let outcome = app.restore_course(&id).await.unwrap();
    assert_eq!(outcome.failure, Some(pagelamp_app::RestoreFailure::Offline));
}

/// A Canvas course on `source` with one downloaded file in its `<CODE>-<id>` folder.
fn add_canvas_course(app: &App, source: &str, external_id: &str, code: &str) -> PathBuf {
    let store = Store::open(&app.db_path()).unwrap();
    if store.get_source(source).unwrap().is_none() {
        store
            .upsert_source(&SourceRecord {
                id: source.into(),
                kind: SourceKind::Canvas,
                label: "Another LMS".into(),
                config: json!({ "base_url": "https://lms2.example.edu" }),
                last_synced_at: None,
                last_error: None,
                last_error_kind: None,
            })
            .unwrap();
    }
    let course_id = format!("{source}/course/{external_id}");
    store
        .upsert_course(&CourseUpsert {
            id: course_id.clone(),
            source_id: source.into(),
            external_id: external_id.into(),
            code: Some(code.into()),
            name: format!("Demo {code}"),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    let dir = pagelamp_canvas::course_files_dir(
        &paths::files_dir_in(app.data_dir()),
        Some(code),
        external_id,
    );
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("notes.txt"), "demo notes").unwrap();
    store
        .upsert_material(&MaterialUpsert {
            id: format!("{source}/file/{external_id}1"),
            course_id,
            module_id: None,
            kind: MaterialKind::File,
            title: "notes.txt".into(),
            url: None,
            local_path: Some(dir.join("notes.txt").to_string_lossy().into_owned()),
            mime: None,
            published_at: None,
            week_hint: None,
        })
        .unwrap();
    dir
}

/// A folder under `files/` the course had under an older code, with a file in it.
fn old_code_dir(app: &App, code: &str, external_id: &str) -> PathBuf {
    let dir = pagelamp_canvas::course_files_dir(
        &paths::files_dir_in(app.data_dir()),
        Some(code),
        external_id,
    );
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("old.txt"), "old slides").unwrap();
    dir
}

fn purge_now() -> RemoveOptions {
    RemoveOptions {
        purge_now: true,
        ..options()
    }
}

fn moved(trash: &MockTrash) -> Vec<PathBuf> {
    let mut moved = trash.moved.lock().unwrap().clone();
    moved.sort();
    moved
}

#[tokio::test]
async fn only_the_course_s_own_download_folders_go_to_the_trash() {
    let f = fixture().await;
    let files = paths::files_dir_in(f.app.data_dir());
    // Another Canvas course's folder is kept; the course's folder from an older code goes.
    let other = add_canvas_course(&f.app, CANVAS, "505", "DEMO505");
    let old = old_code_dir(&f.app, "OLD303", "303");
    // A local path that climbs out of files/ never names a folder to move.
    Store::open(&f.app.db_path())
        .unwrap()
        .upsert_material(&MaterialUpsert {
            id: format!("{CANVAS}/file/902"),
            course_id: format!("{CANVAS}/course/303"),
            module_id: None,
            kind: MaterialKind::File,
            title: "stray.txt".into(),
            url: None,
            local_path: Some(
                files
                    .join("..")
                    .join("stray.txt")
                    .to_string_lossy()
                    .into_owned(),
            ),
            mime: None,
            published_at: None,
            week_hint: None,
        })
        .unwrap();
    // A symbolic link named like the course's folder is never followed, nor trashed: it only
    // gets out of the way of a later sync.
    #[cfg(unix)]
    let outside = {
        let outside = f.temp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "the student's own file").unwrap();
        std::os::unix::fs::symlink(&outside, files.join("LINK303-303")).unwrap();
        outside
    };

    f.app
        .remove_courses(vec!["DEMO303".into()], purge_now())
        .await
        .unwrap();
    let mut expected = vec![f.downloads.clone(), old];
    expected.sort();
    assert_eq!(moved(&f.trash), expected);
    assert!(other.join("notes.txt").exists());
    assert!(f.app.data_dir().exists() && files.exists());
    #[cfg(unix)]
    {
        assert!(outside.join("keep.txt").exists());
        assert!(files.join("LINK303-303").symlink_metadata().is_err());
        assert!(files.join("LINK303-303 (kept)").join("keep.txt").exists());
    }
}

#[tokio::test]
async fn the_older_code_sweep_is_skipped_when_two_sources_share_a_canvas_id() {
    let f = fixture().await;
    let twin = add_canvas_course(&f.app, "canvas:lms2.example.edu", "303", "DEMO909");
    let old = old_code_dir(&f.app, "OLD303", "303");
    f.app
        .remove_courses(vec!["DEMO303".into()], purge_now())
        .await
        .unwrap();
    // Which course "OLD303-303" was is unknown: only the course's own folder goes.
    assert_eq!(moved(&f.trash), std::slice::from_ref(&f.downloads));
    assert!(twin.join("notes.txt").exists());
    assert!(old.join("old.txt").exists());
}

/// Files that wait for the Trash go there with their own source, never with another one that has a
/// course of the same Canvas id.
#[tokio::test]
async fn another_source_s_removal_leaves_files_that_wait_for_the_trash() {
    let f = fixture().await;
    f.trash.fail.store(true, Ordering::SeqCst);
    f.app
        .remove_courses(vec!["DEMO303".into()], purge_now())
        .await
        .unwrap();
    let old = old_code_dir(&f.app, "OLD303", "303");
    let twin = add_canvas_course(&f.app, "canvas:lms2.example.edu", "303", "DEMO909");
    f.trash.fail.store(false, Ordering::SeqCst);
    let removal = f.app.remove_source("canvas:lms2.example.edu").unwrap();
    assert_eq!(moved(&f.trash), std::slice::from_ref(&twin));
    // (The other source's own folder isn't this one's to name.)
    assert_eq!(
        outcomes(&removal),
        [
            ("DEMO909-303", FolderOutcome::InTrash),
            ("OLD303-303", FolderOutcome::Shared)
        ]
    );
    assert!(f.downloads.join("slides.txt").exists());
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(
        outcomes(&removal),
        [
            ("DEMO303-303", FolderOutcome::InTrash),
            ("OLD303-303", FolderOutcome::InTrash)
        ]
    );
    assert!(!f.downloads.exists() && !old.exists());
}

/// The same for a course: what another source's removed course left for the Trash, or the student
/// put back there, isn't this one's, though the Canvas id is the same. Also not when the student
/// has this one's files deleted for good.
#[tokio::test]
async fn a_purge_leaves_another_source_s_removed_course_its_folder() {
    for put_back in [false, true] {
        let f = fixture().await;
        let twin = add_canvas_course(&f.app, SECOND, "303", "DEMO909");
        let [first, second] = [CANVAS, SECOND].map(|source| format!("{source}/course/303"));
        f.trash.fail.store(!put_back, Ordering::SeqCst);
        f.app
            .remove_courses(vec![first.clone()], purge_now())
            .await
            .unwrap();
        if put_back {
            assert!(!f.downloads.exists());
            std::fs::create_dir(&f.downloads).unwrap();
            std::fs::write(f.downloads.join("slides.txt"), "put back").unwrap();
        }
        f.trash.fail.store(true, Ordering::SeqCst);
        let preview = f.app.removal_preview(vec![second.clone()]).unwrap();
        assert_eq!(preview.items[0].downloaded_files, 1, "{put_back}");
        f.app
            .remove_courses(vec![second.clone()], purge_now())
            .await
            .unwrap();
        let report = f
            .app
            .purge_removed_courses(Some(vec![second]), true)
            .await
            .unwrap();
        assert!(report.files_pending.is_empty());
        assert!(!twin.exists());
        assert!(f.downloads.join("slides.txt").exists(), "{put_back}");
        // Its own course's next purge still takes what waits, but not what was put back.
        f.trash.fail.store(false, Ordering::SeqCst);
        f.app
            .purge_removed_courses(Some(vec![first]), false)
            .await
            .unwrap();
        assert_eq!(f.downloads.exists(), put_back);
    }
}

/// Each folder a source's removal names, and what happened to it.
fn outcomes(removal: &SourceRemoval) -> Vec<(&str, FolderOutcome)> {
    removal
        .folders
        .iter()
        .map(|folder| (folder.name.as_str(), folder.outcome))
        .collect()
}

/// A Trash that records the course's tombstone as each move starts (what a quit would leave),
/// and whether `activity()` sees the purge (it holds `sync.lock`).
struct ObservingTrash {
    app: App,
    db: PathBuf,
    course_id: String,
    seen: Mutex<Vec<(TombstoneState, bool)>>,
    busy: Mutex<Vec<bool>>,
}

impl FileTrash for ObservingTrash {
    fn trash(&self, path: &Path) -> Result<(), String> {
        let tombstone = Store::open(&self.db)
            .unwrap()
            .tombstone(&self.course_id)
            .unwrap()
            .unwrap();
        self.seen
            .lock()
            .unwrap()
            .push((tombstone.state, tombstone.files_pending));
        let activity = self.app.activity();
        self.busy
            .lock()
            .unwrap()
            .push(!activity.items.is_empty() || activity.other_process_syncing);
        std::fs::remove_dir_all(path).map_err(|e| e.to_string())
    }
}

#[tokio::test]
async fn the_purge_marks_the_files_pending_until_every_folder_is_handled() {
    let f = fixture().await;
    let observer = Arc::new(ObservingTrash {
        app: f.app.clone(),
        db: f.app.db_path(),
        course_id: format!("{CANVAS}/course/303"),
        seen: Mutex::new(Vec::new()),
        busy: Mutex::new(Vec::new()),
    });
    f.app.set_trash(observer.clone());
    let report = f
        .app
        .remove_courses(vec!["DEMO303".into()], purge_now())
        .await
        .unwrap();
    // Purged and pending in one step: a quit during the move leaves it to be retried.
    assert_eq!(
        *observer.seen.lock().unwrap(),
        [(TombstoneState::Purged, true)]
    );
    // A running purge holds back "Install and restart" (through sync.lock).
    assert_eq!(*observer.busy.lock().unwrap(), [true]);
    assert!(f.app.activity().items.is_empty());
    assert!(!report.removed[0].files_pending, "cleared once moved");
    assert!(!f.downloads.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_permanent_delete_stays_pending_instead_of_failing() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture().await;
    f.trash.fail.store(true, Ordering::SeqCst);
    let report = f
        .app
        .remove_courses(vec!["DEMO303".into()], purge_now())
        .await
        .unwrap();
    let id = report.removed[0].removed_id.clone();
    // files/ can't be changed: the course's folder can't go.
    let files = paths::files_dir_in(f.app.data_dir());
    std::fs::set_permissions(&files, std::fs::Permissions::from_mode(0o555)).unwrap();
    let result = f
        .app
        .purge_removed_courses(Some(vec![id.clone()]), true)
        .await;
    std::fs::set_permissions(&files, std::fs::Permissions::from_mode(0o755)).unwrap();
    let report = result.unwrap();
    assert_eq!(report.files_pending, std::slice::from_ref(&id));
    let removed = &f.app.removed_courses().unwrap()[0];
    assert!(removed.files_pending, "offered again");
    assert_eq!(
        f.app.forget_removed_course(&id).unwrap_err().kind,
        AppErrorKind::Invalid,
        "not forgotten while its files wait"
    );
    let done = f
        .app
        .purge_removed_courses(Some(vec![id.clone()]), true)
        .await
        .unwrap();
    assert!(done.files_pending.is_empty());
    assert_eq!(done.deleted_permanently, std::slice::from_ref(&id));
    assert!(!f.downloads.exists());
    f.app.forget_removed_course(&id).unwrap();
}

#[tokio::test]
async fn files_the_student_deleted_meanwhile_no_longer_wait() {
    let f = fixture().await;
    f.trash.fail.store(true, Ordering::SeqCst);
    let report = f
        .app
        .remove_courses(vec!["DEMO303".into()], purge_now())
        .await
        .unwrap();
    assert!(report.removed[0].files_pending);
    std::fs::remove_dir_all(&f.downloads).unwrap();
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert!(!f.app.removed_courses().unwrap()[0].files_pending);
}

#[tokio::test]
async fn an_interrupted_restore_is_settled_at_the_next_sync_or_launch() {
    let f = fixture().await;
    let report = f
        .app
        .remove_courses(vec!["DEMO202".into()], purge_now())
        .await
        .unwrap();
    let removed = report.removed[0].clone();
    let restoring = || {
        Store::open(&f.app.db_path())
            .unwrap()
            .set_tombstone_state(&removed.removed_id, TombstoneState::Restoring)
            .unwrap()
    };
    let state = |app: &App| app.removed_courses().unwrap()[0].state;

    // A quit left it `restoring` without its course: a purge leaves it alone...
    restoring();
    let purge = f
        .app
        .purge_removed_courses(Some(vec![removed.removed_id.clone()]), false)
        .await
        .unwrap();
    assert!(purge.purged.is_empty() && purge.files_pending.is_empty());
    assert_eq!(state(&f.app), TombstoneState::Restoring);
    // ...and the next sync puts it back to purged before reading the folder.
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert_eq!(state(&f.app), TombstoneState::Purged);
    assert!(!codes(&f.app).contains(&"DEMO202".to_string()));

    // So does the next launch.
    restoring();
    let reopened = App::open_at_with_secrets(
        f.app.data_dir().to_path_buf(),
        Arc::new(MemorySecrets::new()),
    )
    .unwrap();
    assert_eq!(state(&reopened), TombstoneState::Purged);

    // The sync had brought the course back before the quit: the restore is finished.
    restoring();
    Store::open(&f.app.db_path())
        .unwrap()
        .upsert_course(&CourseUpsert {
            id: removed.course_id.clone(),
            source_id: removed.source_id.clone(),
            external_id: removed.external_id.clone(),
            code: removed.code.clone(),
            name: removed.name.clone(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert!(f.app.removed_courses().unwrap().is_empty());
    assert!(codes(&f.app).contains(&"DEMO202".to_string()));
}

#[tokio::test]
async fn the_pre_update_backup_goes_with_the_purge_not_before() {
    let f = fixture().await;
    let backup = |n: u32| PathBuf::from(format!("{}.v{n}.bak", f.app.db_path().display()));
    std::fs::write(backup(3), "old database").unwrap();
    let with_backup = |purge_now: bool| RemoveOptions {
        purge_now,
        delete_pre_update_backup: true,
        ..options()
    };

    // Stage 1 keeps it, and an undo keeps it too.
    let report = f
        .app
        .remove_courses(vec!["DEMO101".into()], with_backup(false))
        .await
        .unwrap();
    assert!(!report.backup_deleted && !report.backup_failed);
    assert!(backup(3).exists());
    f.app
        .restore_course(&report.removed[0].removed_id)
        .await
        .unwrap();
    assert!(backup(3).exists());

    // The due purge at a sync's start deletes it.
    f.app
        .remove_courses(vec!["DEMO101".into()], with_backup(false))
        .await
        .unwrap();
    Store::open(&f.app.db_path())
        .unwrap()
        .conn()
        .execute(
            "UPDATE course_tombstones SET purge_after = ?1",
            [(Utc::now() - Duration::hours(1)).to_rfc3339()],
        )
        .unwrap();
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert!(!backup(3).exists());

    // "Delete now" deletes it at once; a failure is reported, and the course is removed anyway.
    std::fs::write(backup(3), "old database").unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO202".into()], with_backup(true))
        .await
        .unwrap();
    assert!(report.backup_deleted && !backup(3).exists());
    std::fs::create_dir_all(backup(2)).unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO303".into()], with_backup(true))
        .await
        .unwrap();
    assert!(report.backup_failed && !report.backup_deleted);
    assert_eq!(report.removed[0].state, TombstoneState::Purged);
}

#[tokio::test]
async fn a_renamed_folder_doesn_t_take_a_pending_removal_with_it() {
    let f = fixture().await;
    let report = f
        .app
        .remove_courses(vec!["DEMO101".into()], options())
        .await
        .unwrap();
    let removed = report.removed[0].clone();
    let courses = f.temp.path().join("Courses");
    std::fs::rename(
        courses.join("DEMO101 Intro"),
        courses.join("DEMO101 Intro (old)"),
    )
    .unwrap();
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    let store = Store::open(&f.app.db_path()).unwrap();
    assert!(store.get_course(&removed.course_id).unwrap().is_some());
    let outcome = f.app.restore_course(&removed.removed_id).await.unwrap();
    assert!(outcome.restored);
}

#[tokio::test]
async fn a_restore_is_listed_as_a_sync_of_its_source_while_it_runs() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};
    let server = wiremock::MockServer::start().await;
    let slow = std::time::Duration::from_millis(1500);
    Mock::given(method("GET"))
        .and(path("/api/v1/users/self"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": 1, "name": "Demo"}))
                .set_delay(slow),
        )
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .with_priority(10)
        .mount(&server)
        .await;
    let temp = tempfile::tempdir().unwrap();
    let (app, id) = purged_canvas_course(temp.path(), &server.uri(), false).await;
    assert!(app.activity().items.is_empty());
    let restoring = {
        let app = app.clone();
        tokio::spawn(async move { app.restore_course(&id).await })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let item = loop {
        if let Some(item) = app.activity().items.into_iter().next() {
            break item;
        }
        assert!(std::time::Instant::now() < deadline, "never listed");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(
        (item.kind, item.source_id.as_deref()),
        (pagelamp_app::ActivityKind::Sync, Some(CANVAS))
    );
    assert!(!app.activity().other_process_syncing, "this app's own sync");
    restoring.await.unwrap().unwrap();
    assert!(app.activity().items.is_empty());
}

/// The dates records kept in settings go with a course's data and with its source: a purged
/// course leaves the confirmed list and every copy it was part of (from or to), and removing a
/// source does the same for all its courses. Other courses' entries stay. So it is with the
/// courses of both "Not now" and with the count of calendar proposals.
#[tokio::test]
async fn a_purge_and_a_removed_source_take_their_courses_dates_records() {
    use std::collections::{BTreeMap, BTreeSet};

    use pagelamp_core::term::{CONFIRMED_DATES_KEY, COPIED_DATES_KEY};

    let f = fixture().await;
    let store = Store::open(&f.app.db_path()).unwrap();
    let canvas = store.resolve_course_with("DEMO303", true).unwrap().id;
    let folder = store.resolve_course_with("DEMO101", true).unwrap().id;
    let other = "canvas:other.example.edu/course/9".to_string();
    store
        .set_setting(
            CONFIRMED_DATES_KEY,
            &BTreeSet::from([canvas.clone(), folder.clone(), other.clone()]),
        )
        .unwrap();
    store
        .set_setting(
            COPIED_DATES_KEY,
            &BTreeMap::from([
                (canvas.clone(), other.clone()),
                (other.clone(), canvas.clone()),
                (folder.clone(), other.clone()),
            ]),
        )
        .unwrap();
    let confirmed = || {
        store
            .setting::<BTreeSet<String>>(CONFIRMED_DATES_KEY)
            .unwrap()
            .unwrap_or_default()
    };
    let copied = || {
        store
            .setting::<BTreeMap<String, String>>(COPIED_DATES_KEY)
            .unwrap()
            .unwrap_or_default()
    };

    set_course_id_settings(&store, &[&canvas, &folder, &other]);
    let value = |key: &str| store.setting::<serde_json::Value>(key).unwrap();
    let expect_left = |ids: &[&str]| {
        for key in NOT_NOW_KEYS {
            let expected = json!({ "until": "2027-01-15", "courses": ids });
            assert_eq!(value(key), Some(expected), "{key}");
        }
        let counts: BTreeMap<&str, u32> = ids.iter().map(|id| (*id, 2)).collect();
        let expected = json!({ "date": "2027-01-01", "counts": counts });
        assert_eq!(value(PROPOSAL_COUNTS_KEY), Some(expected));
    };
    expect_left(&[&canvas, &folder, &other]);

    f.app
        .remove_courses(vec!["DEMO303".into()], purge_now())
        .await
        .unwrap();
    assert_eq!(confirmed(), BTreeSet::from([folder.clone(), other.clone()]));
    assert_eq!(copied(), BTreeMap::from([(folder.clone(), other.clone())]));
    expect_left(&[&folder, &other]);

    f.app.remove_source(&f.folder_source).unwrap();
    assert_eq!(confirmed(), BTreeSet::from([other.clone()]));
    assert!(copied().is_empty());
    expect_left(&[&other]);
}

const NOT_NOW_KEYS: [&str; 2] = ["lifecycle.banner_snoozed", "calendar.offers_snoozed"];
const PROPOSAL_COUNTS_KEY: &str = "calendar.app_proposals";

/// "Not now" on the finished courses and on the reading offers, and an AI app's proposals, for
/// the courses with these ids.
fn set_course_id_settings(store: &Store, ids: &[&str]) {
    for key in NOT_NOW_KEYS {
        let snooze = json!({ "until": "2027-01-15", "courses": ids });
        store.set_setting(key, &snooze).unwrap();
    }
    let counts: std::collections::BTreeMap<&str, u32> = ids.iter().map(|id| (*id, 2)).collect();
    let day = json!({ "date": "2027-01-01", "counts": counts });
    store.set_setting(PROPOSAL_COUNTS_KEY, &day).unwrap();
}

/// A course its source no longer lists goes from those records too, and a record that names no
/// other course goes as a whole.
#[tokio::test]
async fn pruned_courses_leave_not_now_and_the_count_of_proposals() {
    let f = fixture().await;
    let store = Store::open(&f.app.db_path()).unwrap();
    let canvas = store.resolve_course_with("DEMO303", true).unwrap().id;
    set_course_id_settings(&store, &[&canvas]);
    let there = || {
        let keys = NOT_NOW_KEYS.iter().chain([&PROPOSAL_COUNTS_KEY]);
        keys.filter(|key| store.setting::<serde_json::Value>(key).unwrap().is_some())
            .count()
    };
    store
        .prune_courses(CANVAS, std::slice::from_ref(&canvas))
        .unwrap();
    assert_eq!(there(), 3);
    store.prune_courses(CANVAS, &[]).unwrap();
    assert_eq!(there(), 0);
}

/// Dates the student confirmed come back confirmed when a purged course is restored: the purge
/// takes the course out of the confirmed list, and the removal record keeps the mark.
#[tokio::test]
async fn a_restored_course_s_dates_come_back_confirmed() {
    let f = fixture().await;
    let start = Utc::now().date_naive() - Duration::days(20);
    let end = start + Duration::days(90);
    f.app
        .set_course_term("DEMO101", Some(start), Some(end))
        .unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO101".into()], purge_now())
        .await
        .unwrap();
    assert_eq!(report.removed[0].state, TombstoneState::Purged);
    let outcome = f
        .app
        .restore_course(&report.removed[0].removed_id)
        .await
        .unwrap();
    assert!(outcome.restored);
    let term = f.app.course_timeline("DEMO101").unwrap().term;
    assert_eq!(
        (term.student_start, term.student_end),
        (Some(start), Some(end))
    );
    assert!(term.student_dates_confirmed);
}

/// A folder course whose folder is gone, and for which nothing was set, goes at the next sync, and
/// its entries in the dates records go with it. The source's other courses keep theirs: one still
/// there, and one removed but not yet deleted (an undo needs its entries), as do other sources'
/// courses.
#[tokio::test]
async fn a_folder_course_that_goes_leaves_the_dates_records() {
    use std::collections::{BTreeMap, BTreeSet};

    use pagelamp_core::term::{CONFIRMED_DATES_KEY, COPIED_DATES_KEY};

    let f = fixture().await;
    // A third course of the folder source, removed and waiting for its purge.
    let courses = f.temp.path().join("Courses");
    std::fs::create_dir_all(courses.join("DEMO505 Extra")).unwrap();
    std::fs::write(
        courses.join("DEMO505 Extra").join("notes.txt"),
        "Soil samples",
    )
    .unwrap();
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO505".into()], options())
        .await
        .unwrap();
    assert_eq!(report.removed[0].state, TombstoneState::Pending);
    let store = Store::open(&f.app.db_path()).unwrap();
    let old = store.resolve_course_with("DEMO101", true).unwrap().id;
    let live = store.resolve_course_with("DEMO202", true).unwrap().id;
    let pending = report.removed[0].course_id.clone();
    let canvas = store.resolve_course_with("DEMO303", true).unwrap().id;
    let other = "canvas:other.example.edu/course/9".to_string();
    store
        .set_setting(
            CONFIRMED_DATES_KEY,
            &BTreeSet::from([old.clone(), live.clone(), pending.clone(), canvas.clone()]),
        )
        .unwrap();
    store
        .set_setting(
            COPIED_DATES_KEY,
            &BTreeMap::from([
                (old.clone(), canvas.clone()),
                (canvas.clone(), old.clone()),
                (live.clone(), pending.clone()),
                (pending.clone(), live.clone()),
                (other.clone(), canvas.clone()),
            ]),
        )
        .unwrap();
    std::fs::remove_dir_all(courses.join("DEMO101 Intro")).unwrap();
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert!(store.get_course(&old).unwrap().is_none());
    assert!(store.get_course(&pending).unwrap().is_some());
    assert_eq!(
        store
            .setting::<BTreeSet<String>>(CONFIRMED_DATES_KEY)
            .unwrap()
            .unwrap_or_default(),
        BTreeSet::from([live.clone(), pending.clone(), canvas.clone()])
    );
    assert_eq!(
        store
            .setting::<BTreeMap<String, String>>(COPIED_DATES_KEY)
            .unwrap()
            .unwrap_or_default(),
        BTreeMap::from([
            (live.clone(), pending.clone()),
            (pending, live),
            (other, canvas)
        ])
    );
}

/// The dialog offers the pre-update backup only while the copy is there: not after an earlier
/// removal deleted it, though the record of the update stays.
#[tokio::test]
async fn a_deleted_backup_is_not_offered_again() {
    let f = fixture().await;
    let backup = PathBuf::from(format!("{}.v3.bak", f.app.db_path().display()));
    std::fs::write(&backup, "old database").unwrap();
    Store::open(&f.app.db_path())
        .unwrap()
        .set_setting(
            pagelamp_core::store::LAST_MIGRATION_BACKUP,
            &MigrationBackupRecord {
                from_version: 3,
                to_version: 4,
                outcome: MigrationBackupOutcome::Ok,
                at: Utc::now() - Duration::days(20),
            },
        )
        .unwrap();
    let offered = || {
        f.app
            .removal_preview(vec!["DEMO202".into()])
            .unwrap()
            .backup
    };
    let info = offered().expect("offered while it is there");
    assert_eq!((info.age_days, info.delete_by_default), (20, true));

    let report = f
        .app
        .remove_courses(
            vec!["DEMO101".into()],
            RemoveOptions {
                purge_now: true,
                delete_pre_update_backup: true,
                ..options()
            },
        )
        .await
        .unwrap();
    assert!(report.backup_deleted && !backup.exists());
    assert!(offered().is_none());

    // Asked for again (a dialog opened before): already gone is no failure.
    let report = f
        .app
        .remove_courses(
            vec!["DEMO202".into()],
            RemoveOptions {
                purge_now: true,
                delete_pre_update_backup: true,
                ..options()
            },
        )
        .await
        .unwrap();
    assert!(!report.backup_deleted && !report.backup_failed);
}

/// DEMO808 on a Canvas that lists it, with one downloaded file: the fixture, the server, the
/// source's id and the course's download folder.
async fn listed_canvas_course() -> (Fixture, wiremock::MockServer, String, PathBuf) {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};
    let canvas = empty_canvas().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/courses"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": 808, "name": "Demo DEMO808", "course_code": "DEMO808", "workflow_state": "available"}
        ])))
        .with_priority(1)
        .mount(&canvas)
        .await;
    // With its Files tab, so the sync knows every file that Canvas lists.
    Mock::given(method("GET"))
        .and(path("/api/v1/courses/808/tabs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "home"}, {"id": "modules"}, {"id": "files"}
        ])))
        .with_priority(1)
        .mount(&canvas)
        .await;
    // A source's id is its address, so the course comes back under the id it had.
    let source = pagelamp_canvas::source_id(&canvas.uri());
    let f = fixture().await;
    let dir = add_canvas_course(&f.app, &source, "808", "DEMO808");
    Store::open(&f.app.db_path())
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
    f.secrets.set(&source, "demo-token-not-real").unwrap();
    (f, canvas, source, dir)
}

/// "Keep downloaded files" with "Delete now".
fn keep_now() -> RemoveOptions {
    RemoveOptions {
        keep_downloaded_files: true,
        ..purge_now()
    }
}

/// `notes.txt` in the folder `dir`'s files were set aside in: `<name> (kept)`.
fn kept(dir: &Path, name: &str) -> String {
    let folder = dir.file_name().unwrap().to_string_lossy();
    let aside = dir.with_file_name(format!("{folder} {name}"));
    std::fs::read_to_string(aside.join("notes.txt")).unwrap()
}

/// Every pending removal's 7 days are over.
fn make_due(app: &App) {
    Store::open(&app.db_path())
        .unwrap()
        .conn()
        .execute(
            "UPDATE course_tombstones SET purge_after = ?1 WHERE state = 'pending'",
            [(Utc::now() - Duration::hours(1)).to_rfc3339()],
        )
        .unwrap();
}

/// A quit came after the restore's sync, before the restore was finished: "Restore again" only
/// finishes it. The files in the folder are the course's again and stay where they are.
#[tokio::test]
async fn a_restore_whose_course_is_back_is_only_finished() {
    let (f, _canvas, source, dir) = listed_canvas_course().await;
    let report = f
        .app
        .remove_courses(vec!["DEMO808".into()], purge_now())
        .await
        .unwrap();
    let id = &report.removed[0].removed_id;
    assert!(f.app.restore_course(id).await.unwrap().restored);
    // The record as the quit left it: removed again, in the state of a running restore.
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("notes.txt"), "downloaded again").unwrap();
    let store = Store::open(&f.app.db_path()).unwrap();
    store
        .conn()
        .execute(
            "INSERT INTO course_tombstones
                (course_id, source_id, external_id, name, reason, state, removed_at, settings_json)
             VALUES (?1, ?2, '808', 'Demo DEMO808', 'other', 'restoring', ?3, '{}')",
            [id.as_str(), source.as_str(), &Utc::now().to_rfc3339()],
        )
        .unwrap();
    let outcome = f.app.restore_course(id).await.unwrap();
    assert!(outcome.restored && !outcome.files_kept, "{outcome:?}");
    assert!(dir.join("notes.txt").exists());
    assert!(f.app.removed_courses().unwrap().is_empty());
}

/// Kept files never go: not to the Trash, and not for good when the course comes back and its
/// folder is in use again.
#[tokio::test]
async fn kept_files_survive_the_course_coming_back() {
    let (f, _canvas, _, dir) = listed_canvas_course().await;
    let report = f
        .app
        .remove_courses(vec!["DEMO808".into()], keep_now())
        .await
        .unwrap();
    let removed = &report.removed[0];
    assert!(removed.keep_files && !removed.files_pending);
    assert!(moved(&f.trash).is_empty());
    assert_eq!(kept(&dir, "(kept)"), "demo notes");
    assert!(!dir.exists(), "the sync's own folder is free");

    let outcome = f.app.restore_course(&removed.removed_id).await.unwrap();
    assert!(outcome.restored, "{outcome:?}");
    assert_eq!(kept(&dir, "(kept)"), "demo notes");

    // Kept a second time: beside the first, never over it.
    let download = |text: &str| {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), text).unwrap();
    };
    download("second copy");
    f.app
        .remove_courses(vec!["DEMO808".into()], keep_now())
        .await
        .unwrap();
    assert_eq!(kept(&dir, "2 (kept)"), "second copy");
    assert_eq!(kept(&dir, "(kept)"), "demo notes");

    // Removed once more, its files not kept: only the new ones go.
    let outcome = f.app.restore_course(&removed.removed_id).await.unwrap();
    assert!(outcome.restored, "{outcome:?}");
    download("third copy");
    f.app
        .remove_courses(vec!["DEMO808".into()], purge_now())
        .await
        .unwrap();
    assert_eq!(moved(&f.trash), std::slice::from_ref(&dir));
    assert_eq!(kept(&dir, "(kept)"), "demo notes");
    assert_eq!(kept(&dir, "2 (kept)"), "second copy");
}

/// What the student puts into the folder of a purged course whose files they kept is kept as
/// well, also when the Trash fails and "Delete permanently" is asked for.
#[tokio::test]
async fn a_course_that_keeps_its_files_keeps_later_ones_too() {
    let (f, _canvas, _, dir) = listed_canvas_course().await;
    let report = f
        .app
        .remove_courses(vec!["DEMO808".into()], keep_now())
        .await
        .unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("notes.txt"), "put here later").unwrap();
    for trash_fails in [false, true] {
        f.trash.fail.store(trash_fails, Ordering::SeqCst);
        let id = report.removed[0].removed_id.clone();
        let purge = f
            .app
            .purge_removed_courses(Some(vec![id]), true)
            .await
            .unwrap();
        assert!(purge.deleted_permanently.is_empty() && purge.files_pending.is_empty());
        assert!(moved(&f.trash).is_empty());
        assert_eq!(kept(&dir, "2 (kept)"), "put here later");
    }
}

/// The same after the 7 days, for a course forgotten and synced again.
#[tokio::test]
async fn kept_files_survive_forgetting_the_course_and_a_sync() {
    let (f, _canvas, source, dir) = listed_canvas_course().await;
    let sync = || f.app.sync_source(&source, SyncRequest::default(), |_| {});
    let report = f
        .app
        .remove_courses(
            vec!["DEMO808".into()],
            RemoveOptions {
                purge_now: false,
                ..keep_now()
            },
        )
        .await
        .unwrap();
    let id = &report.removed[0].removed_id;
    assert!(dir.join("notes.txt").exists(), "nothing moves for 7 days");
    make_due(&f.app);
    sync().await.unwrap();
    assert_eq!(kept(&dir, "(kept)"), "demo notes");

    f.app.forget_removed_course(id).unwrap();
    sync().await.unwrap();
    assert!(codes(&f.app).contains(&"DEMO808".to_string()));
    assert_eq!(kept(&dir, "(kept)"), "demo notes");
}

/// While the folder can't be renamed, no sync reads the course: it stays removed, can't be
/// forgotten, and an undo finds the files where they were. Once it can be, the purge goes on.
#[cfg(unix)]
#[tokio::test]
async fn a_sync_never_reaches_kept_files_that_wait() {
    use std::os::unix::fs::PermissionsExt;
    let (f, canvas, source, dir) = listed_canvas_course().await;
    let files = paths::files_dir_in(f.app.data_dir());
    // `files/` itself is locked: no rename in it, but a sync could write to the folder.
    let mode = |mode| std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode));
    let sync = || f.app.sync_source(&source, SyncRequest::default(), |_| {});
    let remove = || {
        f.app.remove_courses(
            vec!["DEMO808".into()],
            RemoveOptions {
                purge_now: false,
                ..keep_now()
            },
        )
    };
    let id = remove().await.unwrap().removed[0].removed_id.clone();
    make_due(&f.app);
    mode(0o555).unwrap();
    sync().await.unwrap();
    let asked = canvas.received_requests().await.unwrap();
    let asked: Vec<_> = asked.iter().map(|request| request.url.path()).collect();
    assert!(asked.contains(&"/api/v1/courses"), "{asked:?}");
    assert!(asked.iter().all(|path| !path.contains("/808")), "{asked:?}");
    let removed = f.app.removed_courses().unwrap();
    assert_eq!(removed[0].state, TombstoneState::Pending);
    assert_eq!(
        f.app.forget_removed_course(&id).unwrap_err().kind,
        AppErrorKind::Invalid
    );
    let notes = || std::fs::read_to_string(dir.join("notes.txt")).unwrap();
    assert_eq!(notes(), "demo notes");
    assert!(f.app.restore_course(&id).await.unwrap().restored);
    assert_eq!(notes(), "demo notes");

    // Removed again: the first sync after the folder is free finishes it.
    remove().await.unwrap();
    make_due(&f.app);
    sync().await.unwrap();
    assert_eq!(notes(), "demo notes");
    mode(0o755).unwrap();
    sync().await.unwrap();
    assert_eq!(
        f.app.removed_courses().unwrap()[0].state,
        TombstoneState::Purged
    );
    assert_eq!(kept(&dir, "(kept)"), "demo notes");
}

/// Removing the source takes its downloads to the Trash, but never the kept ones: neither those
/// of a purged course nor those of one that still waits for its purge.
#[tokio::test]
async fn removing_the_source_leaves_kept_files() {
    let f = fixture().await;
    let waiting = add_canvas_course(&f.app, CANVAS, "404", "DEMO404");
    let other = add_canvas_course(&f.app, CANVAS, "505", "DEMO505");
    f.app
        .remove_courses(vec!["DEMO303".into()], keep_now())
        .await
        .unwrap();
    f.app
        .remove_courses(
            vec!["DEMO404".into()],
            RemoveOptions {
                purge_now: false,
                ..keep_now()
            },
        )
        .await
        .unwrap();
    let preview = f.app.source_removal_preview(CANVAS).unwrap();
    assert_eq!(preview.downloaded_files, 1, "only what goes to the Trash");
    let removal = f.app.remove_source(CANVAS).unwrap();
    let purged = f.downloads.with_file_name("DEMO303-303 (kept)");
    assert!(purged.join("slides.txt").exists());
    assert_eq!(kept(&waiting, "(kept)"), "demo notes");
    assert!(!waiting.exists());
    assert_eq!(moved(&f.trash), [other]);
    // (What an earlier purge kept was said then.)
    assert_eq!(
        outcomes(&removal),
        [
            ("DEMO404-404", FolderOutcome::Kept),
            ("DEMO505-505", FolderOutcome::InTrash)
        ]
    );
    assert!(f.app.removed_courses().unwrap().is_empty());
}

/// Files still waiting for the Trash go with the source too, as nothing would try again after:
/// to the Trash, or else they are kept.
#[tokio::test]
async fn files_that_wait_for_the_trash_go_with_the_source() {
    for trash_works in [true, false] {
        let f = fixture().await;
        f.trash.fail.store(true, Ordering::SeqCst);
        let report = f
            .app
            .remove_courses(vec!["DEMO303".into()], purge_now())
            .await
            .unwrap();
        assert!(report.removed[0].files_pending && f.downloads.exists());
        f.trash.fail.store(!trash_works, Ordering::SeqCst);
        let removal = f.app.remove_source(CANVAS).unwrap();
        assert!(!f.downloads.exists());
        let aside = f.downloads.with_file_name("DEMO303-303 (kept)");
        let (outcome, gone) = match trash_works {
            true => (FolderOutcome::InTrash, vec![f.downloads.clone()]),
            false => (FolderOutcome::Kept, Vec::new()),
        };
        assert_eq!(outcomes(&removal), [("DEMO303-303", outcome)]);
        assert_eq!(moved(&f.trash), gone);
        assert_eq!(aside.join("slides.txt").exists(), !trash_works);
    }
}

/// What a student may have in a folder of downloads: a note, a download with remarks in it, the
/// copy a sync set aside for that, and a folder of their own.
fn own_files(dir: &Path) -> [(PathBuf, &'static str); 4] {
    let files = [
        (dir.join("my note.txt"), "my own note"),
        (
            dir.join("slides.txt"),
            "chlorophyll slides, with my remarks",
        ),
        (dir.join("slides (my copy).txt"), "my earlier remarks"),
        (dir.join("week 3/summary.txt"), "my summary"),
    ];
    for (file, text) in &files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    files
}

/// Nothing is deleted for good with a source: its folders go to the Trash with all that is in
/// them, and the question before says how much that is.
#[tokio::test]
async fn a_source_s_folders_go_to_the_trash_with_the_student_s_own_files() {
    let f = fixture().await;
    let files = own_files(&f.downloads);
    let preview = f.app.source_removal_preview(CANVAS).unwrap();
    let size: usize = files.iter().map(|(_, text)| text.len()).sum();
    assert_eq!(
        (preview.downloaded_files, preview.downloaded_bytes),
        (4, size as u64)
    );
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(
        outcomes(&removal),
        [("DEMO303-303", FolderOutcome::InTrash)]
    );
    assert_eq!(removal.folders[0].path, None);
    assert!(!f.downloads.exists());
    for (file, text) in files {
        let file = f
            .trash
            .bin
            .join("0")
            .join(file.strip_prefix(&f.downloads).unwrap());
        assert_eq!(std::fs::read_to_string(file).unwrap(), text);
    }
    // A folder source has no downloads.
    let preview = f.app.source_removal_preview(&f.folder_source).unwrap();
    assert_eq!(preview, Default::default());
    assert!(
        f.app
            .remove_source(&f.folder_source)
            .unwrap()
            .folders
            .is_empty()
    );
    assert_eq!(
        f.app.source_removal_preview(CANVAS).unwrap_err().kind,
        AppErrorKind::NotFound
    );
}

/// A folder the Trash refuses is kept, and the result says where. The same source added again
/// never takes it over: not its next removal, nor what that one's question counts.
#[tokio::test]
async fn a_source_s_folder_the_trash_refuses_is_kept_for_good() {
    let f = fixture().await;
    let files = own_files(&f.downloads);
    let aside = f.downloads.with_file_name("DEMO303-303 (kept)");
    f.trash.fail.store(true, Ordering::SeqCst);
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(outcomes(&removal), [("DEMO303-303", FolderOutcome::Kept)]);
    assert_eq!(removal.folders[0].path, Some(aside.display().to_string()));
    let untouched = || {
        for (file, text) in &files {
            let file = aside.join(file.strip_prefix(&f.downloads).unwrap());
            assert_eq!(std::fs::read_to_string(file).unwrap(), *text);
        }
    };
    assert!(!f.downloads.exists());
    untouched();

    for trash_works in [true, false] {
        f.trash.fail.store(!trash_works, Ordering::SeqCst);
        assert_eq!(
            add_canvas_course(&f.app, CANVAS, "303", "DEMO303"),
            f.downloads
        );
        assert_eq!(
            f.app
                .source_removal_preview(CANVAS)
                .unwrap()
                .downloaded_files,
            1
        );
        let removal = f.app.remove_source(CANVAS).unwrap();
        let second = f.downloads.with_file_name("DEMO303-303 2 (kept)");
        let (outcome, path) = match trash_works {
            true => (FolderOutcome::InTrash, None),
            false => (FolderOutcome::Kept, Some(second.display().to_string())),
        };
        assert_eq!(outcomes(&removal), [("DEMO303-303", outcome)]);
        assert_eq!(removal.folders[0].path, path);
        untouched();
    }
}

/// Neither the Trash nor another name works (a file in it is open on Windows; the folder above
/// can't be written here): the source goes all the same, and the result names the folder. Also
/// one whose files the student chose to keep.
#[cfg(unix)]
#[tokio::test]
async fn a_source_s_folder_that_cant_be_moved_is_named() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture().await;
    let waiting = add_canvas_course(&f.app, CANVAS, "404", "DEMO404");
    let later = RemoveOptions {
        purge_now: false,
        ..keep_now()
    };
    f.app
        .remove_courses(vec!["DEMO404".into()], later)
        .await
        .unwrap();
    f.trash.fail.store(true, Ordering::SeqCst);
    let files = paths::files_dir_in(f.app.data_dir());
    let mode = |mode| std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode));
    mode(0o555).unwrap();
    let removal = f.app.remove_source(CANVAS);
    mode(0o755).unwrap();
    let removal = removal.unwrap();
    assert_eq!(
        outcomes(&removal),
        [
            ("DEMO303-303", FolderOutcome::NotMoved),
            ("DEMO404-404", FolderOutcome::NotMoved)
        ]
    );
    for (folder, dir) in removal.folders.iter().zip([&f.downloads, &waiting]) {
        assert_eq!(folder.path, Some(dir.display().to_string()));
        assert!(dir.is_dir());
    }
    assert!(f.downloads.join("slides.txt").exists() && waiting.join("notes.txt").exists());
    assert!(f.app.list_sources().unwrap().iter().all(|s| s.id != CANVAS));
}

/// The folder of downloads can't be read at all (it is on a disk that isn't connected, say): the
/// source goes all the same, and the result names the place.
#[cfg(unix)]
#[tokio::test]
async fn a_source_goes_when_its_downloads_cant_be_read() {
    let f = fixture().await;
    let files = paths::files_dir_in(f.app.data_dir());
    let disk = f.temp.path().join("disk");
    std::fs::rename(&files, &disk).unwrap();
    std::os::unix::fs::symlink(f.temp.path().join("not connected"), &files).unwrap();
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(outcomes(&removal), [("files", FolderOutcome::Unreadable)]);
    assert_eq!(removal.folders[0].path, Some(files.display().to_string()));
    assert!(disk.join("DEMO303-303/slides.txt").exists());
}

/// A download folder the student replaced with a link (to another disk): the link is renamed,
/// and a sync of the course that came back doesn't reach through it.
#[cfg(unix)]
#[tokio::test]
async fn a_linked_folder_is_kept_too() {
    let (f, _canvas, _, dir) = listed_canvas_course().await;
    let elsewhere = f.temp.path().join("another disk");
    std::fs::rename(&dir, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO808".into()], keep_now())
        .await
        .unwrap();
    let id = &report.removed[0].removed_id;
    assert!(f.app.restore_course(id).await.unwrap().restored);
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("notes.txt")).unwrap(),
        "demo notes"
    );
    assert_eq!(kept(&dir, "(kept)"), "demo notes");
}

/// Files that can't be set aside: the course stays pending with everything it has, and says so.
#[cfg(unix)]
#[tokio::test]
async fn a_course_waits_when_its_kept_files_cant_be_set_aside() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture().await;
    let files = paths::files_dir_in(f.app.data_dir());
    let mode = |mode| std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode));
    mode(0o555).unwrap();
    let report = f
        .app
        .remove_courses(
            vec!["DEMO303".into(), "DEMO101".into()],
            RemoveOptions {
                purge_now: true,
                keep_downloaded_files: true,
                ..options()
            },
        )
        .await
        .unwrap();
    let again = f
        .app
        .purge_removed_courses(Some(vec![format!("{CANVAS}/course/303")]), false)
        .await
        .unwrap();
    mode(0o755).unwrap();
    assert_eq!(report.removed[0].state, TombstoneState::Pending);
    assert_eq!(report.not_set_aside, [format!("{CANVAS}/course/303")]);
    assert!(report.failed.is_empty());
    assert!(again.purged.is_empty() && again.files_pending.is_empty());
    assert_eq!(again.not_set_aside, report.not_set_aside);
    let state = |code: &str| {
        let removed = f.app.removed_courses().unwrap();
        removed
            .iter()
            .find(|r| r.code.as_deref() == Some(code))
            .unwrap()
            .state
    };
    // The other course is purged all the same.
    assert_eq!(state("DEMO303"), TombstoneState::Pending);
    assert_eq!(state("DEMO101"), TombstoneState::Purged);
    assert!(f.downloads.join("slides.txt").exists());
    let id = format!("{CANVAS}/course/303");
    f.app
        .purge_removed_courses(Some(vec![id]), false)
        .await
        .unwrap();
    assert_eq!(state("DEMO303"), TombstoneState::Purged);
}

/// A statement the database refuses, as on a full disk.
fn refuse(app: &App, statement: &str) {
    Store::open(&app.db_path())
        .unwrap()
        .conn()
        .execute_batch(&format!(
            "CREATE TRIGGER refused BEFORE {statement}
             BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END"
        ))
        .unwrap();
}

fn accept_again(app: &App) {
    let store = Store::open(&app.db_path()).unwrap();
    store.conn().execute_batch("DROP TRIGGER refused").unwrap();
}

/// The database can't delete one course's data: the courses are removed all the same, the others
/// are purged, and the one that isn't can be undone with its files where they were.
#[tokio::test]
async fn a_purge_the_database_refuses_gives_the_kept_files_back() {
    let f = fixture().await;
    let canvas_id = format!("{CANVAS}/course/303");
    refuse(
        &f.app,
        &format!("DELETE ON courses WHEN OLD.id = '{canvas_id}'"),
    );
    let report = f
        .app
        .remove_courses(vec!["DEMO303".into(), "DEMO101".into()], keep_now())
        .await
        .unwrap();
    assert_eq!(report.failed, std::slice::from_ref(&canvas_id));
    assert!(report.not_set_aside.is_empty());
    assert_eq!(report.removed[0].state, TombstoneState::Pending);
    assert_eq!(report.removed[1].state, TombstoneState::Purged);
    assert!(f.downloads.join("slides.txt").exists());
    let again = f
        .app
        .purge_removed_courses(Some(vec![canvas_id.clone()]), false)
        .await
        .unwrap();
    assert_eq!(again.failed, std::slice::from_ref(&canvas_id));

    assert!(f.app.restore_course(&canvas_id).await.unwrap().restored);
    assert!(f.downloads.join("slides.txt").exists());
    assert!(codes(&f.app).contains(&"DEMO303".to_string()));
}

/// The same for a source the database can't delete: its folders have their names again, and the
/// error says what is in the Trash already.
#[tokio::test]
async fn a_source_the_database_keeps_gives_the_kept_files_back() {
    for trash_works in [true, false] {
        let f = fixture().await;
        f.trash.fail.store(!trash_works, Ordering::SeqCst);
        let waiting = add_canvas_course(&f.app, CANVAS, "404", "DEMO404");
        let report = f
            .app
            .remove_courses(
                vec!["DEMO404".into()],
                RemoveOptions {
                    purge_now: false,
                    ..keep_now()
                },
            )
            .await
            .unwrap();
        refuse(&f.app, "DELETE ON sources");
        let err = f.app.remove_source(CANVAS).unwrap_err();
        assert_eq!(
            std::fs::read_to_string(waiting.join("notes.txt")).unwrap(),
            "demo notes"
        );
        assert_eq!(f.downloads.join("slides.txt").exists(), !trash_works);
        let left: Vec<String> = err.folders.iter().map(ToString::to_string).collect();
        let gone = ["DEMO303-303: in the Trash"];
        assert_eq!(left, gone[..usize::from(trash_works)]);
        assert_eq!(
            err.to_string(),
            [vec![err.message.clone()], left].concat().join("\n")
        );
        accept_again(&f.app);
        let id = &report.removed[0].removed_id;
        assert!(f.app.restore_course(id).await.unwrap().restored);
    }
}

/// Files that wait for the Trash are out of the way before the course is synced back, whose folder
/// a later removal takes: in the Trash now, or kept, or else nothing changes.
#[tokio::test]
async fn a_restore_clears_the_waiting_files_away_first() {
    for trash_works in [true, false] {
        let (f, _canvas, _, dir) = listed_canvas_course().await;
        f.trash.fail.store(true, Ordering::SeqCst);
        let report = f
            .app
            .remove_courses(vec!["DEMO808".into()], purge_now())
            .await
            .unwrap();
        assert!(report.removed[0].files_pending);
        f.trash.fail.store(!trash_works, Ordering::SeqCst);
        let id = &report.removed[0].removed_id;
        let outcome = f.app.restore_course(id).await.unwrap();
        assert!(outcome.restored, "{outcome:?}");
        assert_eq!(outcome.files_kept, !trash_works);
        if trash_works {
            assert_eq!(moved(&f.trash), [dir]);
        } else {
            assert_eq!(kept(&dir, "(kept)"), "demo notes");
        }
        assert!(f.app.removed_courses().unwrap().is_empty());
    }
}

/// Files the student put back from the Trash are kept, whatever makes the course's folder a
/// sync's again: a restore, forgetting the course, or its source removed and added again.
#[tokio::test]
async fn files_put_back_from_the_trash_are_kept() {
    for way in ["restore", "forget", "source"] {
        let (f, _canvas, source, dir) = listed_canvas_course().await;
        let report = f
            .app
            .remove_courses(vec!["DEMO808".into()], purge_now())
            .await
            .unwrap();
        assert_eq!(moved(&f.trash), std::slice::from_ref(&dir));
        std::fs::rename(f.trash.bin.join("0"), &dir).unwrap();
        let id = &report.removed[0].removed_id;
        match way {
            "restore" => {
                let outcome = f.app.restore_course(id).await.unwrap();
                assert!(outcome.restored && outcome.files_kept);
            }
            "forget" => {
                f.app.forget_removed_course(id).unwrap();
                f.app
                    .sync_source(&source, SyncRequest::default(), |_| {})
                    .await
                    .unwrap();
                assert!(codes(&f.app).contains(&"DEMO808".to_string()));
            }
            _ => {
                let removal = f.app.remove_source(&source).unwrap();
                assert_eq!(outcomes(&removal), [("DEMO808-808", FolderOutcome::Kept)]);
            }
        }
        assert_eq!(kept(&dir, "(kept)"), "demo notes", "{way}");
        assert!(!dir.exists(), "{way}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn files_put_back_that_cant_be_kept_hold_the_course_back() {
    use std::os::unix::fs::PermissionsExt;
    let (f, _canvas, source, dir) = listed_canvas_course().await;
    let report = f
        .app
        .remove_courses(vec!["DEMO808".into()], purge_now())
        .await
        .unwrap();
    std::fs::rename(f.trash.bin.join("0"), &dir).unwrap();
    let id = &report.removed[0].removed_id;
    let files = paths::files_dir_in(f.app.data_dir());
    let mode = |mode| std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode));
    mode(0o555).unwrap();
    let restored = f.app.restore_course(id).await.unwrap();
    let forgotten = f.app.forget_removed_course(id);
    let listed = f.app.removed_courses().unwrap().len();
    let removal = f.app.remove_source(&source).unwrap();
    mode(0o755).unwrap();
    assert_eq!(
        (restored.restored, restored.failure),
        (false, Some(pagelamp_app::RestoreFailure::FilesNotMoved))
    );
    assert_eq!(forgotten.unwrap_err().kind, AppErrorKind::Invalid);
    assert_eq!(listed, 1);
    // The source goes all the same, and says where they are.
    assert_eq!(
        outcomes(&removal),
        [("DEMO808-808", FolderOutcome::NotMoved)]
    );
    assert!(dir.join("notes.txt").exists());
}

/// Files to keep that couldn't be set aside after the purge (the student gave their folder its old
/// name back, and one is open) are still to be kept: neither a restore nor the source's removal
/// moves them to the Trash.
#[cfg(unix)]
#[tokio::test]
async fn files_to_keep_that_wait_are_kept_later() {
    use std::os::unix::fs::PermissionsExt;
    for restore in [true, false] {
        let (f, _canvas, source, dir) = listed_canvas_course().await;
        let report = f
            .app
            .remove_courses(vec!["DEMO808".into()], keep_now())
            .await
            .unwrap();
        let id = report.removed[0].removed_id.clone();
        std::fs::rename(dir.with_file_name("DEMO808-808 (kept)"), &dir).unwrap();
        let files = paths::files_dir_in(f.app.data_dir());
        let mode = |mode| std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode));
        mode(0o555).unwrap();
        let report = f
            .app
            .purge_removed_courses(Some(vec![id.clone()]), false)
            .await;
        mode(0o755).unwrap();
        assert_eq!(report.unwrap().files_pending, std::slice::from_ref(&id));
        if restore {
            let outcome = f.app.restore_course(&id).await.unwrap();
            assert!(outcome.restored && outcome.files_kept, "{outcome:?}");
        } else {
            assert_eq!(
                f.app
                    .source_removal_preview(&source)
                    .unwrap()
                    .downloaded_files,
                0
            );
            let removal = f.app.remove_source(&source).unwrap();
            assert_eq!(outcomes(&removal), [("DEMO808-808", FolderOutcome::Kept)]);
        }
        assert!(moved(&f.trash).is_empty());
        assert_eq!(kept(&dir, "(kept)"), "demo notes");
    }
}

/// Files wait for the Trash, and the student moves their folder to another disk and links it:
/// the next purge leaves no link behind that a sync would reach through.
#[cfg(unix)]
#[tokio::test]
async fn a_waiting_folder_that_became_a_link_is_set_aside() {
    let (f, _canvas, _, dir) = listed_canvas_course().await;
    f.trash.fail.store(true, Ordering::SeqCst);
    let report = f
        .app
        .remove_courses(vec!["DEMO808".into()], purge_now())
        .await
        .unwrap();
    let id = report.removed[0].removed_id.clone();
    let elsewhere = f.temp.path().join("another disk");
    std::fs::rename(&dir, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
    let report = f.app.purge_removed_courses(None, false).await.unwrap();
    assert!(report.files_pending.is_empty());
    assert!(dir.symlink_metadata().is_err());
    assert!(f.app.restore_course(&id).await.unwrap().restored);
    assert!(elsewhere.join("notes.txt").exists());
}

/// "Delete now" that can't be done yet is done by the next sync, not only after the 7 days, and
/// can be undone until then.
#[cfg(unix)]
#[tokio::test]
async fn a_delete_now_that_failed_is_tried_again_at_the_next_sync() {
    use std::os::unix::fs::PermissionsExt;
    for later in [false, true] {
        let f = fixture().await;
        let files = paths::files_dir_in(f.app.data_dir());
        let mode = |mode| std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode));
        mode(0o555).unwrap();
        let options = RemoveOptions {
            purge_now: !later,
            ..keep_now()
        };
        let report = f
            .app
            .remove_courses(vec!["DEMO303".into()], options)
            .await
            .unwrap();
        let id = report.removed[0].removed_id.clone();
        if later {
            assert_eq!(report.removed[0].purge_in_days, Some(7));
            f.app
                .purge_removed_courses(Some(vec![id]), false)
                .await
                .unwrap();
        }
        mode(0o755).unwrap();
        let removed = || f.app.removed_courses().unwrap().remove(0);
        assert_eq!(removed().state, TombstoneState::Pending);
        assert_eq!(removed().purge_in_days, Some(0));
        f.app
            .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
            .await
            .unwrap();
        assert_eq!(removed().state, TombstoneState::Purged);
    }
}

/// The whole folder of downloads is a link to a disk that isn't connected: that isn't "no
/// files".
#[cfg(unix)]
#[tokio::test]
async fn a_purge_waits_for_a_disk_that_isnt_connected() {
    let f = fixture().await;
    let files = paths::files_dir_in(f.app.data_dir());
    let disk = f.temp.path().join("disk");
    std::fs::rename(&files, &disk).unwrap();
    let away = f.temp.path().join("disk, not connected");
    std::os::unix::fs::symlink(&disk, &files).unwrap();
    std::fs::rename(&disk, &away).unwrap();
    let id = format!("{CANVAS}/course/303");
    let report = f
        .app
        .remove_courses(vec!["DEMO303".into()], purge_now())
        .await
        .unwrap();
    assert_eq!(report.failed, std::slice::from_ref(&id));
    assert_eq!(report.removed[0].state, TombstoneState::Pending);

    // The same for files that wait for the Trash: the mark stays, and it isn't the data that
    // is said to wait.
    std::fs::rename(&away, &disk).unwrap();
    f.trash.fail.store(true, Ordering::SeqCst);
    let purge = || f.app.purge_removed_courses(Some(vec![id.clone()]), false);
    assert_eq!(
        purge().await.unwrap().files_pending,
        std::slice::from_ref(&id)
    );
    std::fs::rename(&disk, &away).unwrap();
    let report = purge().await.unwrap();
    assert!(report.failed.is_empty());
    assert_eq!(report.files_pending, std::slice::from_ref(&id));
    assert!(f.app.removed_courses().unwrap()[0].files_pending);
}

#[cfg(unix)]
#[tokio::test]
async fn a_restore_whose_way_isnt_clear_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let (f, _canvas, _, dir) = listed_canvas_course().await;
    f.trash.fail.store(true, Ordering::SeqCst);
    let report = f
        .app
        .remove_courses(vec!["DEMO808".into()], purge_now())
        .await
        .unwrap();
    let id = &report.removed[0].removed_id;
    let files = paths::files_dir_in(f.app.data_dir());
    let mode = |mode| std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode));
    mode(0o555).unwrap();
    let outcome = f.app.restore_course(id).await.unwrap();
    mode(0o755).unwrap();
    assert_eq!(
        (outcome.restored, outcome.failure),
        (false, Some(pagelamp_app::RestoreFailure::FilesNotMoved))
    );
    let removed = f.app.removed_courses().unwrap();
    assert_eq!(removed[0].state, TombstoneState::Purged);
    assert!(removed[0].files_pending);
    assert!(dir.join("notes.txt").exists());
}

/// An undo that can't give the kept folder its name back says so instead of bringing back a
/// course without its files; the next try does both.
#[cfg(unix)]
#[tokio::test]
async fn an_undo_waits_until_the_files_are_back() {
    use pagelamp_core::removal::SetAside;
    use std::os::unix::fs::PermissionsExt;
    let f = fixture().await;
    let keep = RemoveOptions {
        purge_now: false,
        ..keep_now()
    };
    let report = f
        .app
        .remove_courses(vec!["DEMO303".into()], keep)
        .await
        .unwrap();
    let id = &report.removed[0].removed_id;
    // As a quit in the middle of the purge leaves it.
    let to = "DEMO303-303 (kept)".to_string();
    std::fs::rename(&f.downloads, f.downloads.with_file_name(&to)).unwrap();
    let from = "DEMO303-303".to_string();
    Store::open(&f.app.db_path())
        .unwrap()
        .record_set_aside(id, &[SetAside { from, to }])
        .unwrap();
    let files = paths::files_dir_in(f.app.data_dir());
    let mode = |mode| std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode));
    mode(0o555).unwrap();
    let outcome = f.app.restore_course(id).await.unwrap();
    mode(0o755).unwrap();
    assert_eq!(
        (outcome.restored, outcome.failure),
        (false, Some(pagelamp_app::RestoreFailure::FilesNotMoved))
    );
    assert_eq!(f.app.removed_courses().unwrap().len(), 1);
    assert!(f.app.restore_course(id).await.unwrap().restored);
    assert!(f.downloads.join("slides.txt").exists());
}

/// The course's code changed only in its case since the files were downloaded. Where the disk
/// takes both spellings for one folder, it is one folder here too.
#[tokio::test]
async fn a_code_whose_case_changed_doesn_t_hold_the_purge_up() {
    let (f, _canvas, _, dir) = listed_canvas_course().await;
    let old = dir.with_file_name("demo808-808");
    std::fs::rename(&dir, &old).unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO808".into()], keep_now())
        .await
        .unwrap();
    assert_eq!(report.removed[0].state, TombstoneState::Purged);
    assert_eq!(kept(&old, "(kept)"), "demo notes");
    assert!(!old.exists() && !dir.exists());
}

/// The download folder is open to the student: the preview counts what is in it, not what the
/// course still lists. Otherwise the folder would go to the Trash without a word about it.
#[tokio::test]
async fn the_preview_counts_every_file_in_the_folder() {
    let f = fixture().await;
    let counted = || {
        let preview = f.app.removal_preview(vec!["DEMO303".into()]).unwrap();
        let item = &preview.items[0];
        (item.downloaded_files, item.downloaded_bytes)
    };
    assert_eq!(counted(), (1, 18));
    // What a course's only downloaded file leaves behind when Canvas no longer lists it.
    let store = Store::open(&f.app.db_path()).unwrap();
    store
        .conn()
        .execute("DELETE FROM materials WHERE local_path IS NOT NULL", [])
        .unwrap();
    assert_eq!(counted(), (1, 18), "a withdrawn copy");
    let write = |name: &str, text: &str| {
        let file = f.downloads.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    write("901-slides (my copy).txt", "with my notes");
    write("week 3/summary.txt", "my own");
    write(".DS_Store", "the Finder's");
    let old = old_code_dir(&f.app, "OLD303", "303");
    let all = (4, 18 + 13 + 6 + 10);
    assert_eq!(counted(), all);

    // All of that is what "Keep downloaded files" keeps, and what goes to the Trash otherwise.
    let keep = f.app.remove_courses(vec!["DEMO303".into()], keep_now());
    let id = keep.await.unwrap().removed[0].removed_id.clone();
    assert!(moved(&f.trash).is_empty());
    let aside = f.downloads.with_file_name("DEMO303-303 (kept)");
    for name in [
        "slides.txt",
        "901-slides (my copy).txt",
        "week 3/summary.txt",
    ] {
        assert!(aside.join(name).exists(), "{name}");
    }
    assert!(old.with_file_name("OLD303-303 (kept)").exists());
    f.app.forget_removed_course(&id).unwrap();
    assert!(aside.join("week 3/summary.txt").exists());
}

/// A link in the download folder goes to the Trash as a link, and isn't among the files that are
/// copied for the student: what it points to isn't counted, copied or moved, be it a file or a
/// folder somewhere else or the download folder itself.
#[cfg(unix)]
#[tokio::test]
async fn links_in_a_download_folder_are_never_followed() {
    use std::os::unix::fs::symlink;
    let f = fixture().await;
    let outside = f.temp.path().join("my other notes");
    std::fs::create_dir_all(&outside).unwrap();
    for name in ["one.txt", "two.txt"] {
        std::fs::write(outside.join(name), "my own").unwrap();
    }
    symlink(&outside, f.downloads.join("other notes")).unwrap();
    symlink(&f.downloads, f.downloads.join("again")).unwrap();
    symlink(outside.join("one.txt"), f.downloads.join("one.txt")).unwrap();
    let preview = f.app.source_removal_preview(CANVAS).unwrap();
    assert_eq!(preview.downloaded_files, 4, "slides.txt and the links");

    // Copied, as another source's course uses the folder.
    add_canvas_course(&f.app, SECOND, "303", "DEMO303");
    f.app
        .remove_courses(vec![format!("{CANVAS}/course/303")], keep_later())
        .await
        .unwrap();
    f.app.remove_source(CANVAS).unwrap();
    let copy = f.downloads.with_file_name("DEMO303-303 (kept)");
    let copied: Vec<_> = std::fs::read_dir(&copy)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(copied, ["slides.txt"]);

    f.app.remove_source(SECOND).unwrap();
    assert!(!f.downloads.exists());
    assert!(outside.join("one.txt").exists() && outside.join("two.txt").exists());
}

/// A folder that stays, because another source's course uses it, isn't counted as going: the
/// previews name it, and so does the result.
#[tokio::test]
async fn the_preview_leaves_a_shared_folder_out() {
    let f = fixture().await;
    add_canvas_course(&f.app, "canvas:lms2.example.edu", "303", "DEMO303");
    let id = format!("{CANVAS}/course/303");
    let preview = f.app.removal_preview(vec![id.clone()]).unwrap();
    assert_eq!(preview.items[0].downloaded_files, 0);
    assert_eq!(preview.items[0].shared_folders, ["DEMO303-303"]);
    let preview = f.app.source_removal_preview(CANVAS).unwrap();
    assert_eq!((preview.downloaded_files, preview.downloaded_bytes), (0, 0));
    assert_eq!(preview.shared_folders, ["DEMO303-303"]);

    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(outcomes(&removal), [("DEMO303-303", FolderOutcome::Shared)]);
    assert_eq!(
        removal.folders[0].path,
        Some(f.downloads.display().to_string())
    );
    assert!(moved(&f.trash).is_empty());
    assert!(f.downloads.join("slides.txt").exists());

    // The same for the course alone.
    let f = fixture().await;
    add_canvas_course(&f.app, "canvas:lms2.example.edu", "303", "DEMO303");
    f.app.remove_courses(vec![id], purge_now()).await.unwrap();
    assert!(moved(&f.trash).is_empty());
    assert!(f.downloads.join("slides.txt").exists());
}

/// One Canvas under two addresses: both sources have the course, and one folder for it. Whoever
/// removes both, at once or one after the other, is told about the folder and can keep it:
/// nothing would be left that uses it.
#[tokio::test]
async fn removing_a_course_from_both_its_sources_takes_their_shared_folder() {
    for at_once in [true, false] {
        let f = fixture().await;
        add_canvas_course(&f.app, "canvas:lms2.example.edu", "303", "DEMO303");
        let first = format!("{CANVAS}/course/303");
        let second = "canvas:lms2.example.edu/course/303".to_string();
        let counted = |ids: Vec<String>| -> Vec<(u32, usize)> {
            let preview = f.app.removal_preview(ids).unwrap();
            let count =
                |i: &pagelamp_app::RemovalPreviewItem| (i.downloaded_files, i.shared_folders.len());
            preview.items.iter().map(count).collect()
        };
        if at_once {
            // Once, not for each of them.
            let both = vec![first, second];
            assert_eq!(counted(both.clone()), [(2, 0), (0, 0)]);
            f.app.remove_courses(both, purge_now()).await.unwrap();
        } else {
            assert_eq!(counted(vec![second.clone()]), [(0, 1)]);
            f.app
                .remove_courses(vec![first.clone()], options())
                .await
                .unwrap();
            assert_eq!(counted(vec![second.clone()]), [(2, 0)]);
            f.app.remove_courses(vec![second], options()).await.unwrap();
            f.app
                .purge_removed_courses(Some(vec![first]), false)
                .await
                .unwrap();
            assert!(
                moved(&f.trash).is_empty(),
                "the other one can still be undone"
            );
            make_due(&f.app);
            f.app.purge_removed_courses(None, false).await.unwrap();
        }
        assert_eq!(moved(&f.trash), std::slice::from_ref(&f.downloads));
    }
}

/// A removed course that keeps its files still shares the folder: the other course's question
/// doesn't say they go.
#[tokio::test]
async fn a_removed_course_that_keeps_its_files_shares_the_folder() {
    let f = fixture().await;
    add_canvas_course(&f.app, "canvas:lms2.example.edu", "303", "DEMO303");
    let later = RemoveOptions {
        purge_now: false,
        ..keep_now()
    };
    let second = vec!["canvas:lms2.example.edu/course/303".to_string()];
    f.app
        .remove_courses(vec![format!("{CANVAS}/course/303")], later)
        .await
        .unwrap();
    let preview = f.app.removal_preview(second.clone()).unwrap();
    assert_eq!(preview.items[0].downloaded_files, 0);
    assert_eq!(preview.items[0].shared_folders, ["DEMO303-303"]);
    f.app.remove_courses(second, purge_now()).await.unwrap();
    assert!(moved(&f.trash).is_empty());
}

/// Two sources of one school have the same course and one folder for it: the course that goes
/// takes copies of its files, and the folder stays with the other, until that source goes too.
#[tokio::test]
async fn kept_files_in_a_shared_folder_are_copied() {
    let f = fixture().await;
    let shared = add_canvas_course(&f.app, "canvas:lms2.example.edu", "303", "DEMO303");
    assert_eq!(shared, f.downloads);
    // Which of the two these were for, nothing says.
    let files = own_files(&shared);
    let id = format!("{CANVAS}/course/303");
    f.app
        .remove_courses(vec![id.clone()], keep_now())
        .await
        .unwrap();
    let copy = shared.with_file_name("DEMO303-303 (kept)");
    let complete = |dir: &Path| {
        for (file, text) in &files {
            let file = dir.join(file.strip_prefix(&shared).unwrap());
            assert_eq!(std::fs::read_to_string(file).unwrap(), *text);
        }
    };
    complete(&copy);
    assert!(!copy.join("notes.txt").exists(), "the other course's");
    complete(&shared);
    f.app.remove_source("canvas:lms2.example.edu").unwrap();
    assert!(!shared.exists());
    complete(&copy);
}

/// A linked download folder of a course whose files aren't kept: nothing behind the link goes,
/// neither now nor when the course is synced again, and the preview doesn't say it does.
#[cfg(unix)]
#[tokio::test]
async fn files_behind_a_link_stay_where_they_are() {
    let (f, _canvas, _, dir) = listed_canvas_course().await;
    let counted = || {
        let item = &f.app.removal_preview(vec!["DEMO808".into()]).unwrap().items[0];
        // (The sync that brings the course back notes them as not downloaded either way.)
        assert!(
            item.lost_after_purge
                .contains(&LostAfterPurge::RedownloadCountsAsViewing)
        );
        item.downloaded_files
    };
    assert_eq!(counted(), 1);
    let elsewhere = f.temp.path().join("another disk");
    std::fs::rename(&dir, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
    assert_eq!(counted(), 0);
    let report = f
        .app
        .remove_courses(vec!["DEMO808".into()], purge_now())
        .await
        .unwrap();
    assert!(moved(&f.trash).is_empty() && !report.removed[0].files_pending);
    let id = &report.removed[0].removed_id;
    assert!(f.app.restore_course(id).await.unwrap().restored);
    assert!(elsewhere.join("notes.txt").exists());
}

/// The backup is deleted as soon as it can be, also after a failure, and says so meanwhile. One
/// that a later update makes is the way back from that update: it stays.
#[tokio::test]
async fn a_backup_that_cant_be_deleted_is_tried_again() {
    let f = fixture().await;
    let backup = |n: u32| PathBuf::from(format!("{}.v{n}.bak", f.app.db_path().display()));
    // A folder of that name can't be deleted as a file.
    std::fs::create_dir_all(backup(2)).unwrap();
    let sync = || {
        f.app
            .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
    };
    let waits = || f.app.status().unwrap().backup_deletion_failed;
    let options = RemoveOptions {
        delete_pre_update_backup: true,
        ..purge_now()
    };
    let report = f
        .app
        .remove_courses(vec!["DEMO101".into()], options)
        .await
        .unwrap();
    assert!(report.backup_failed && waits());
    // Not once it is gone by other means.
    let aside = f.temp.path().join("aside");
    std::fs::rename(backup(2), &aside).unwrap();
    assert!(!waits());
    std::fs::rename(&aside, backup(2)).unwrap();
    // The removal itself is done with, and even forgotten: the backup isn't.
    f.app
        .forget_removed_course(&report.removed[0].removed_id)
        .unwrap();
    let result = sync().await.unwrap();
    assert!(result.ok && waits());
    assert!(
        result.warnings.iter().any(|w| w.contains("backup")),
        "{:?}",
        result.warnings
    );

    std::fs::remove_dir(backup(2)).unwrap();
    std::fs::write(backup(2), "from before the removal").unwrap();
    let an_hour = std::time::Duration::from_secs(3600);
    let made_at = |path: &Path, at: std::time::SystemTime| {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(at).unwrap();
    };
    made_at(&backup(2), std::time::SystemTime::now() - an_hour);
    std::fs::write(backup(3), "from a later update").unwrap();
    made_at(&backup(3), std::time::SystemTime::now() + an_hour);
    let result = sync().await.unwrap();
    assert!(!result.warnings.iter().any(|w| w.contains("backup")));
    assert!(!waits());
    assert!(!backup(2).exists() && backup(3).exists());
    // Done: it isn't looked for again.
    made_at(&backup(3), std::time::SystemTime::now() - an_hour);
    sync().await.unwrap();
    assert!(backup(3).exists());
}

/// Deleted rows leave their text in the file, and its words in the search index. After a source is
/// removed neither has anything of it: one of several, and the last one.
#[tokio::test]
async fn a_removed_source_leaves_none_of_its_text_in_the_database() {
    let f = fixture().await;
    // The WAL stays a file of its own while another program (an AI app's server) has the
    // database open.
    let other = Store::open_read_only(&f.app.db_path()).unwrap();
    let store = Store::open(&f.app.db_path()).unwrap();
    let mut canvas = store.get_source(CANVAS).unwrap().unwrap();
    canvas.config["account_name"] = json!("Demo Student");
    store.upsert_source(&canvas).unwrap();
    // The id of a folder's course holds the folder's name.
    let courses = store.list_courses(true).unwrap();
    let ids: Vec<&str> = courses.iter().map(|course| course.id.as_str()).collect();
    set_course_id_settings(&store, &ids);
    drop(store);
    let left = |words: &[&str]| -> Vec<String> {
        let mut bytes = std::fs::read(f.app.db_path()).unwrap();
        bytes.extend(std::fs::read(format!("{}-wal", f.app.db_path().display())).unwrap());
        let text = String::from_utf8_lossy(&bytes).to_lowercase();
        let left = words.iter().filter(|word| text.contains(**word));
        left.map(|word| word.to_string()).collect()
    };
    let of_canvas = [
        "chlorophyll",
        "slides.txt",
        "demo seminar",
        "demo student",
        "essay",
    ];
    // (The index has the stem of the word.)
    let of_folder = [
        "photosynthesi",
        "field sampling",
        "methods",
        "notes.txt",
        &f.folder_source,
    ];
    assert_eq!(left(&of_canvas), of_canvas);
    assert_eq!(left(&of_folder), of_folder);

    f.app.remove_source(CANVAS).unwrap();
    assert_eq!(left(&of_canvas), Vec::<String>::new());
    assert_eq!(left(&of_folder), of_folder);
    assert_eq!(other.search("sampling", None, 5).unwrap().len(), 1);

    f.app.remove_source(&f.folder_source).unwrap();
    assert_eq!(left(&of_folder), Vec::<String>::new());
}

/// While syncs add and change rows, SQLite moves others and leaves older copies of them inside the
/// pages: overwriting what is deleted doesn't reach those. Neither a removed source nor a removed
/// course leaves any, and what stays is found as before.
#[tokio::test]
async fn nothing_that_syncs_left_behind_outlives_a_removal() {
    let temp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    // Each course has a word of its own in its texts and file names.
    let folders = [
        ("First", [("Stays", "marmoset"), ("Purged", "capybara")]),
        ("Second", [("Gone", "axolotl"), ("Gone too", "pangolin")]),
    ];
    let mut sources = Vec::new();
    for (folder, courses) in folders {
        let folder = temp.path().join(folder);
        for (course, _) in courses {
            std::fs::create_dir_all(folder.join(course)).unwrap();
        }
        let source = app.add_folder_source(&folder, None, None).unwrap();
        sources.push((source.id, folder, courses));
    }
    for round in 0..4 {
        for (id, folder, courses) in &sources {
            for (course, word) in courses {
                for file in 0..15 {
                    let text = format!("{word} {round} {file} ").repeat(20 + 7 * file);
                    let name = format!("{word}-{round}-{file}.txt");
                    std::fs::write(folder.join(course).join(name), text).unwrap();
                }
            }
            app.sync_source(id, SyncRequest::default(), |_| {})
                .await
                .unwrap();
        }
    }
    let left = |word: &str| {
        let mut bytes = std::fs::read(app.db_path()).unwrap();
        let wal = format!("{}-wal", app.db_path().display());
        bytes.extend(std::fs::read(wal).unwrap_or_default());
        let text = String::from_utf8_lossy(&bytes).to_lowercase();
        text.matches(word).count()
    };
    for (_, _, courses) in &sources {
        for (_, word) in courses {
            assert!(left(word) > 100, "{word}");
        }
    }
    let store = Store::open(&app.db_path()).unwrap();
    // (Without the scores: what was deleted no longer counts in them.)
    let found = |word: &str| {
        let hits = store.search(word, None, 20).unwrap();
        let hits = hits
            .into_iter()
            .map(|h| (h.material_id, h.chunk_ord, h.snippet));
        hits.collect::<Vec<_>>()
    };
    let before = found("marmoset");
    assert_eq!(before.len(), 20);

    app.remove_source(&sources[1].0).unwrap();
    assert_eq!((left("axolotl"), left("pangolin")), (0, 0));
    assert_eq!(store.list_courses(true).unwrap().len(), 2);
    assert_eq!(found("marmoset"), before);

    assert!(left("capybara") > 100);
    let courses = app.list_courses().unwrap();
    let purged = courses.iter().find(|c| c.course.name == "Purged").unwrap();
    let options = RemoveOptions {
        purge_now: true,
        ..options()
    };
    app.remove_courses(vec![purged.course.id.clone()], options)
        .await
        .unwrap();
    assert_eq!(left("capybara"), 0);
    assert_eq!(found("marmoset"), before);
    assert!(left("marmoset") > 100);
}

/// A rewrite of the database file that a quit prevented is done by the next sync; without a source
/// there is none, so then by the next launch.
#[tokio::test]
async fn a_rewrite_that_was_held_up_is_made_up_for() {
    let f = fixture().await;
    let store = Store::open(&f.app.db_path()).unwrap();
    let due = || store.setting::<bool>(REWRITE_DUE_KEY).unwrap();
    f.app.remove_source(CANVAS).unwrap();
    assert_eq!(due(), None);
    // As a quit between the two steps leaves it.
    store.set_setting(REWRITE_DUE_KEY, &true).unwrap();
    let launch = || {
        let data = f.app.data_dir().to_path_buf();
        App::open_at_with_secrets(data, f.secrets.clone()).unwrap()
    };
    launch();
    assert_eq!(due(), Some(true), "the launch doesn't wait for it");
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert_eq!(due(), None);

    f.app.remove_source(&f.folder_source).unwrap();
    store.set_setting(REWRITE_DUE_KEY, &true).unwrap();
    launch();
    assert_eq!(due(), None);
}

/// Nor is one given up that failed: here another program is writing.
#[tokio::test]
async fn a_rewrite_that_failed_stays_due() {
    let f = fixture().await;
    let store = Store::open(&f.app.db_path()).unwrap();
    store.set_setting(REWRITE_DUE_KEY, &true).unwrap();
    let other = Store::open(&f.app.db_path()).unwrap();
    other
        .in_transaction(|_| {
            store.checkpoint_after_purge();
            Ok(())
        })
        .unwrap();
    let due = || store.setting::<bool>(REWRITE_DUE_KEY).unwrap();
    let intact = || {
        assert_eq!(codes(&f.app), ["DEMO101", "DEMO202", "DEMO303"]);
        assert_eq!(store.search("chlorophyll", None, 5).unwrap().len(), 1);
        assert_eq!(store.search("sampling", None, 5).unwrap().len(), 1);
    };
    assert_eq!(due(), Some(true));
    intact();
    store.checkpoint_after_purge();
    assert_eq!(due(), None);
    intact();
}

/// A source that goes takes the data of its removed courses with it, and the backup one of them
/// asked to delete then, though another source stays.
#[tokio::test]
async fn removing_the_source_deletes_the_backup_its_removal_asked_for() {
    let f = fixture().await;
    let backup = PathBuf::from(format!("{}.v3.bak", f.app.db_path().display()));
    std::fs::write(&backup, "old database").unwrap();
    let removal = |delete: bool| RemoveOptions {
        delete_pre_update_backup: delete,
        ..options()
    };
    let folder = vec!["DEMO101".into()];
    f.app.remove_courses(folder, removal(true)).await.unwrap();
    let canvas = vec!["DEMO303".into()];
    f.app.remove_courses(canvas, removal(false)).await.unwrap();
    f.app.remove_source(CANVAS).unwrap();
    assert!(backup.exists(), "asked for with another source's course");
    add_canvas_course(&f.app, CANVAS, "404", "DEMO404");
    let canvas = vec!["DEMO404".into()];
    f.app.remove_courses(canvas, removal(true)).await.unwrap();
    f.app.remove_source(CANVAS).unwrap();
    assert!(!backup.exists());
}

/// A calendar feed's events that were linked to the course stay when it goes, so the preview
/// doesn't count them.
#[tokio::test]
async fn the_preview_counts_the_course_s_own_deadlines() {
    let f = fixture().await;
    let store = Store::open(&f.app.db_path()).unwrap();
    let feed = "ical:demo";
    store
        .upsert_source(&SourceRecord {
            id: feed.into(),
            kind: SourceKind::Ical,
            label: "Demo feed".into(),
            config: json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    let event = |course_id: String, n: u32| Event {
        id: format!("{feed}/{n}"),
        source_id: feed.into(),
        course_id: Some(course_id),
        kind: EventKind::AssignmentDue,
        title: "Essay (feed)".into(),
        starts_at: None,
        ends_at: None,
        due_at: Some(Utc::now() + Duration::days(3)),
        url: None,
        updated_at: Utc::now(),
        course_hint: None,
    };
    let folder_course = store
        .list_all_courses()
        .unwrap()
        .into_iter()
        .find(|c| c.code.as_deref() == Some("DEMO101"))
        .unwrap()
        .id;
    let linked = [
        event(format!("{CANVAS}/course/303"), 1),
        event(folder_course, 2),
    ];
    store.replace_events(feed, &linked).unwrap();
    let courses = vec!["DEMO303".into(), "DEMO101".into()];
    let preview = f.app.removal_preview(courses).unwrap();
    assert_eq!(preview.items[0].deadlines, 1);
    assert_eq!(preview.items[1].deadlines, 0);
}

/// The folder of downloads can't be read: that isn't "no files". The course keeps everything.
#[cfg(unix)]
#[tokio::test]
async fn a_purge_waits_when_the_folder_of_downloads_cant_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture().await;
    let files = paths::files_dir_in(f.app.data_dir());
    let mode = |mode| std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode));
    // It can be entered, but not listed.
    mode(0o311).unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO303".into()], purge_now())
        .await
        .unwrap();
    mode(0o755).unwrap();
    assert_eq!(report.failed, [format!("{CANVAS}/course/303")]);
    assert_eq!(report.removed[0].state, TombstoneState::Pending);
    assert!(f.downloads.join("slides.txt").exists());
}

/// A folder under `files/` for DEMO303's older code whose kept name is too long for any disk, so it
/// can't be renamed.
fn unrenamable_dir(app: &App) -> PathBuf {
    let name = format!("{}-303", "OLD".repeat(83));
    let dir = paths::files_dir_in(app.data_dir()).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("notes.txt"), "older notes").unwrap();
    dir
}

fn keep_later() -> RemoveOptions {
    RemoveOptions {
        purge_now: false,
        ..keep_now()
    }
}

const SECOND: &str = "canvas:lms2.example.edu";

/// The source of a removed course goes before its 7 days are over. The files the student keeps
/// are kept folder by folder: one that can't be renamed doesn't keep the others from it.
#[tokio::test]
async fn kept_folders_are_set_aside_one_by_one_with_the_source() {
    for purged in [false, true] {
        let f = fixture().await;
        f.app
            .remove_courses(
                vec!["DEMO303".into()],
                if purged { keep_now() } else { keep_later() },
            )
            .await
            .unwrap();
        // (After the purge: what the student put there since.)
        std::fs::create_dir_all(&f.downloads).unwrap();
        std::fs::write(f.downloads.join("mine.txt"), "my own").unwrap();
        let long = unrenamable_dir(&f.app);
        let long_name = long.file_name().unwrap().to_str().unwrap();
        // The database refuses first: everything is where it was again.
        refuse(&f.app, "DELETE ON sources");
        let err = f.app.remove_source(CANVAS).unwrap_err();
        assert!(err.folders.is_empty(), "{:?}", err.folders);
        assert!(f.downloads.join("mine.txt").exists() && long.exists());
        accept_again(&f.app);

        let removal = f.app.remove_source(CANVAS).unwrap();
        assert_eq!(
            outcomes(&removal),
            [
                ("DEMO303-303", FolderOutcome::Kept),
                (long_name, FolderOutcome::NotMoved)
            ]
        );
        let aside = PathBuf::from(removal.folders[0].path.as_ref().unwrap());
        assert!(aside.join("mine.txt").exists() && !f.downloads.exists());
        assert_eq!(removal.folders[1].path, Some(long.display().to_string()));
        assert!(moved(&f.trash).is_empty());
    }
}

/// The kept files of a removed course are in a folder that another source uses too: the question
/// and the result name it, as it stays, next to the copy.
#[tokio::test]
async fn kept_files_in_a_shared_folder_are_named_with_the_source() {
    let f = fixture().await;
    add_canvas_course(&f.app, SECOND, "303", "DEMO303");
    f.app
        .remove_courses(vec![format!("{CANVAS}/course/303")], keep_later())
        .await
        .unwrap();
    let preview = f.app.source_removal_preview(CANVAS).unwrap();
    assert_eq!(preview.downloaded_files, 0);
    assert_eq!(preview.shared_folders, ["DEMO303-303"]);
    let copy = f.downloads.with_file_name("DEMO303-303 (kept)");
    refuse(&f.app, "DELETE ON sources");
    f.app.remove_source(CANVAS).unwrap_err();
    assert!(!copy.exists(), "the course can still be undone");
    accept_again(&f.app);
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(
        outcomes(&removal),
        [
            ("DEMO303-303", FolderOutcome::Shared),
            ("DEMO303-303 (kept)", FolderOutcome::Kept)
        ]
    );
    assert!(copy.join("slides.txt").exists() && f.downloads.join("slides.txt").exists());
}

/// The copy of those files can't be made: the source goes all the same, and the result says so, as
/// nothing remembers the choice after that.
#[cfg(unix)]
#[tokio::test]
async fn kept_files_that_cant_be_copied_are_named_with_the_source() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture().await;
    add_canvas_course(&f.app, SECOND, "303", "DEMO303");
    f.app
        .remove_courses(vec![format!("{CANVAS}/course/303")], keep_later())
        .await
        .unwrap();
    let mine = f.downloads.join("mine.txt");
    std::fs::write(&mine, "my own").unwrap();
    std::fs::set_permissions(&mine, std::fs::Permissions::from_mode(0o000)).unwrap();
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(
        outcomes(&removal),
        [("DEMO303-303", FolderOutcome::NotCopied)]
    );
    assert_eq!(
        removal.folders[0].path,
        Some(f.downloads.display().to_string())
    );
    assert!(mine.exists() && f.downloads.join("slides.txt").exists());
    let copy = f.downloads.with_file_name("DEMO303-303 (kept)");
    assert!(!copy.exists(), "no half of a copy");
}

/// An earlier removal of the source had renamed the folder, and it couldn't have its name back since
/// (its disk was away): this removal settles that first, so the folder goes to the Trash.
#[tokio::test]
async fn a_folder_an_interrupted_removal_renamed_goes_to_the_trash() {
    use pagelamp_core::removal::SetAside;
    let f = fixture().await;
    let to = "DEMO303-303 (kept)".to_string();
    std::fs::rename(&f.downloads, f.downloads.with_file_name(&to)).unwrap();
    let from = "DEMO303-303".to_string();
    Store::open(&f.app.db_path())
        .unwrap()
        .record_set_aside(CANVAS, &[SetAside { from, to }])
        .unwrap();
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(
        outcomes(&removal),
        [("DEMO303-303", FolderOutcome::InTrash)]
    );
    assert_eq!(moved(&f.trash), std::slice::from_ref(&f.downloads));
}

/// A folder source has no downloads: one in `files/` that has the name its course would have
/// there is the student's, and is neither counted nor touched.
#[tokio::test]
async fn a_folder_source_takes_nothing_from_the_downloads() {
    let f = fixture().await;
    let mine = f
        .downloads
        .with_file_name("DEMO101-DEMO101 Intro")
        .join("mine.txt");
    std::fs::create_dir(mine.parent().unwrap()).unwrap();
    std::fs::write(&mine, "my own").unwrap();
    assert_eq!(
        f.app.source_removal_preview(&f.folder_source).unwrap(),
        Default::default()
    );
    let removal = f.app.remove_source(&f.folder_source).unwrap();
    assert_eq!(removal, Default::default());
    assert!(mine.exists() && moved(&f.trash).is_empty());
    assert!(f.temp.path().join("Courses/DEMO101 Intro").exists());
}

/// A purge that a quit stopped had renamed a folder already (a link too, whatever the student
/// chose). When the source goes before the purge goes on, the result names it. If the source can't
/// go, the folder gets its name back.
#[tokio::test]
async fn a_folder_an_interrupted_purge_renamed_is_named_with_the_source() {
    use pagelamp_core::removal::SetAside;
    for keep in [true, false] {
        let f = fixture().await;
        f.app
            .remove_courses(
                vec!["DEMO303".into()],
                if keep { keep_later() } else { options() },
            )
            .await
            .unwrap();
        let to = "DEMO303-303 (kept)".to_string();
        let aside = f.downloads.with_file_name(&to);
        let quit = || {
            std::fs::rename(&f.downloads, &aside).unwrap();
            let rename = SetAside {
                from: "DEMO303-303".into(),
                to: to.clone(),
            };
            let store = Store::open(&f.app.db_path()).unwrap();
            let id = format!("{CANVAS}/course/303");
            store.record_set_aside(&id, &[rename]).unwrap();
        };
        quit();
        refuse(&f.app, "DELETE ON sources");
        let err = f.app.remove_source(CANVAS).unwrap_err();
        assert!(err.folders.is_empty(), "{:?}", err.folders);
        assert!(f.downloads.join("slides.txt").exists());
        accept_again(&f.app);
        quit();
        let removal = f.app.remove_source(CANVAS).unwrap();
        assert_eq!(outcomes(&removal), [("DEMO303-303", FolderOutcome::Kept)]);
        assert_eq!(removal.folders[0].path, Some(aside.display().to_string()));
        assert!(aside.join("slides.txt").exists());
    }
}

/// A folder that a removed course of another source left for the Trash stays that one's: its
/// source's next purge moves it, and this source's removal doesn't keep it.
#[tokio::test]
async fn a_folder_another_source_s_course_left_for_the_trash_isn_t_kept() {
    let f = fixture().await;
    add_canvas_course(&f.app, SECOND, "303", "DEMO303");
    f.app
        .remove_courses(vec![format!("{CANVAS}/course/303")], purge_now())
        .await
        .unwrap();
    f.trash.fail.store(true, Ordering::SeqCst);
    let second = format!("{SECOND}/course/303");
    let report = f
        .app
        .remove_courses(vec![second.clone()], purge_now())
        .await
        .unwrap();
    assert!(report.removed[0].files_pending);
    let old = old_code_dir(&f.app, "OLD303", "303");
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert!(removal.folders.is_empty(), "{:?}", removal.folders);
    assert!(f.downloads.exists() && old.exists());
    f.trash.fail.store(false, Ordering::SeqCst);
    f.app
        .purge_removed_courses(Some(vec![second]), false)
        .await
        .unwrap();
    assert_eq!(moved(&f.trash), [f.downloads.clone(), old]);
}

/// One that waits for nothing any more holds no folder: files the student put back from the Trash
/// are kept with whichever source goes first, so that no sync finds them.
#[tokio::test]
async fn files_put_back_are_kept_though_both_sources_had_the_course() {
    let f = fixture().await;
    add_canvas_course(&f.app, SECOND, "303", "DEMO303");
    let both = [CANVAS, SECOND].map(|source| format!("{source}/course/303"));
    f.app
        .remove_courses(both.to_vec(), purge_now())
        .await
        .unwrap();
    assert_eq!(moved(&f.trash), std::slice::from_ref(&f.downloads));
    std::fs::create_dir(&f.downloads).unwrap();
    std::fs::write(f.downloads.join("mine.txt"), "put back").unwrap();
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(outcomes(&removal), [("DEMO303-303", FolderOutcome::Kept)]);
    assert!(!f.downloads.exists());
}

/// The same while the other source's course still waits for the Trash under another code: the
/// folder the files were put back into has this course's name, not that one's.
#[tokio::test]
async fn files_put_back_are_kept_though_another_source_s_files_wait() {
    let f = fixture().await;
    let twin = add_canvas_course(&f.app, SECOND, "303", "DEMO909");
    f.app
        .remove_courses(vec![format!("{CANVAS}/course/303")], purge_now())
        .await
        .unwrap();
    f.trash.fail.store(true, Ordering::SeqCst);
    f.app
        .remove_courses(vec![format!("{SECOND}/course/303")], purge_now())
        .await
        .unwrap();
    std::fs::create_dir(&f.downloads).unwrap();
    std::fs::write(f.downloads.join("mine.txt"), "put back").unwrap();
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(outcomes(&removal), [("DEMO303-303", FolderOutcome::Kept)]);
    assert!(!f.downloads.exists() && twin.exists());
}

/// The same, where only courses of this source use the folder: it goes to the Trash with them,
/// and the copy stays.
#[tokio::test]
async fn a_folder_of_two_courses_of_the_source_is_named_once() {
    let f = fixture().await;
    let other = add_canvas_course(&f.app, CANVAS, "404", "DEMO404");
    std::fs::remove_dir_all(&other).unwrap();
    Store::open(&f.app.db_path())
        .unwrap()
        .conn()
        .execute(
            "UPDATE materials SET local_path = ?1 WHERE course_id = ?2",
            [
                f.downloads.join("notes.txt").to_str().unwrap(),
                &format!("{CANVAS}/course/404"),
            ],
        )
        .unwrap();
    f.app
        .remove_courses(vec!["DEMO303".into()], keep_later())
        .await
        .unwrap();
    let preview = f.app.source_removal_preview(CANVAS).unwrap();
    assert_eq!(preview.downloaded_files, 1);
    assert!(preview.shared_folders.is_empty());
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(
        outcomes(&removal),
        [
            ("DEMO303-303", FolderOutcome::InTrash),
            ("DEMO303-303 (kept)", FolderOutcome::Kept)
        ]
    );
    assert_eq!(moved(&f.trash), std::slice::from_ref(&f.downloads));
}

/// Another source's course with the same Canvas id was removed, and nothing of it is left: a
/// folder under an older code is this source's.
#[tokio::test]
async fn a_purged_course_of_another_source_holds_no_older_folder() {
    let f = fixture().await;
    let gone = add_canvas_course(&f.app, SECOND, "303", "DEMO909");
    f.app
        .remove_courses(vec![format!("{SECOND}/course/303")], purge_now())
        .await
        .unwrap();
    let old = old_code_dir(&f.app, "OLD303", "303");
    let preview = f.app.source_removal_preview(CANVAS).unwrap();
    assert_eq!(preview.downloaded_files, 2);
    assert!(preview.shared_folders.is_empty());
    let removal = f.app.remove_source(CANVAS).unwrap();
    assert_eq!(
        outcomes(&removal),
        [
            ("DEMO303-303", FolderOutcome::InTrash),
            ("OLD303-303", FolderOutcome::InTrash)
        ]
    );
    assert_eq!(moved(&f.trash), [f.downloads.clone(), gone, old]);
}

/// A folder that stays because a removed course of another source may still be undone goes to the
/// Trash with that one, when its 7 days are over.
#[tokio::test]
async fn a_folder_that_stayed_for_a_removed_course_goes_with_it() {
    for with_source in [true, false] {
        let f = fixture().await;
        add_canvas_course(&f.app, SECOND, "303", "DEMO303");
        let first = format!("{CANVAS}/course/303");
        f.app.remove_courses(vec![first], options()).await.unwrap();
        if with_source {
            let preview = f.app.source_removal_preview(SECOND).unwrap();
            assert_eq!(preview.shared_folders, ["DEMO303-303"]);
            let removal = f.app.remove_source(SECOND).unwrap();
            assert_eq!(outcomes(&removal), [("DEMO303-303", FolderOutcome::Shared)]);
        } else {
            f.app
                .remove_courses(vec![format!("{SECOND}/course/303")], options())
                .await
                .unwrap();
        }
        assert!(moved(&f.trash).is_empty() && f.downloads.exists());
        make_due(&f.app);
        f.app.purge_removed_courses(None, false).await.unwrap();
        assert_eq!(moved(&f.trash), std::slice::from_ref(&f.downloads));
    }
}

/// A removal of a source that a quit stopped had renamed a folder, whose name can't be given back
/// now: it isn't forgotten, and the next try of the removal names it.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_an_earlier_try_renamed_is_named() {
    use pagelamp_core::removal::SetAside;
    use std::os::unix::fs::PermissionsExt;
    let f = fixture().await;
    let to = "DEMO303-303 (kept)".to_string();
    let aside = f.downloads.with_file_name(&to);
    std::fs::rename(&f.downloads, &aside).unwrap();
    let from = "DEMO303-303".to_string();
    let store = Store::open(&f.app.db_path()).unwrap();
    store
        .record_set_aside(CANVAS, &[SetAside { from, to }])
        .unwrap();
    // Files of a course whose folder can't be renamed either.
    let other = add_canvas_course(&f.app, CANVAS, "404", "DEMO404");
    f.trash.fail.store(true, Ordering::SeqCst);
    let files = paths::files_dir_in(f.app.data_dir());
    let mode = |mode| std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode));
    refuse(&f.app, "DELETE ON sources");
    mode(0o555).unwrap();
    let refused = f.app.remove_source(CANVAS);
    mode(0o755).unwrap();
    let err = refused.unwrap_err();
    let left: Vec<&str> = err.folders.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(left, ["DEMO303-303"], "it still isn't where it was");
    assert_eq!(store.set_aside_record(CANVAS).unwrap().len(), 1);

    accept_again(&f.app);
    mode(0o555).unwrap();
    let removal = f.app.remove_source(CANVAS);
    mode(0o755).unwrap();
    let removal = removal.unwrap();
    assert_eq!(
        outcomes(&removal),
        [
            ("DEMO303-303", FolderOutcome::Kept),
            ("DEMO404-404", FolderOutcome::NotMoved)
        ]
    );
    assert_eq!(removal.folders[0].path, Some(aside.display().to_string()));
    assert!(aside.join("slides.txt").exists() && other.exists());
}

/// A sync has made a renamed folder again before it could get its name back: the earlier one stays
/// known, and the removal of the source names both.
#[tokio::test]
async fn a_renamed_folder_whose_name_is_taken_again_isn_t_forgotten() {
    use pagelamp_core::removal::SetAside;
    let f = fixture().await;
    let to = "DEMO303-303 (kept)".to_string();
    let aside = f.downloads.with_file_name(&to);
    std::fs::rename(&f.downloads, &aside).unwrap();
    let from = "DEMO303-303".to_string();
    let store = Store::open(&f.app.db_path()).unwrap();
    store
        .record_set_aside(CANVAS, &[SetAside { from, to }])
        .unwrap();
    std::fs::create_dir(&f.downloads).unwrap();
    std::fs::write(f.downloads.join("slides.txt"), "the new version").unwrap();
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    let text = |dir: &Path| std::fs::read_to_string(dir.join("slides.txt")).unwrap();
    assert_eq!(text(&f.downloads), "the new version");
    assert_eq!(text(&aside), "chlorophyll slides");
    assert_eq!(store.set_aside_record(CANVAS).unwrap().len(), 1);

    // The database refuses: the later folder has its name again, not the earlier one.
    f.trash.fail.store(true, Ordering::SeqCst);
    refuse(&f.app, "DELETE ON sources");
    f.app.remove_source(CANVAS).unwrap_err();
    assert_eq!(text(&f.downloads), "the new version");
    assert_eq!(text(&aside), "chlorophyll slides");
    accept_again(&f.app);

    let removal = f.app.remove_source(CANVAS).unwrap();
    let second = f.downloads.with_file_name("DEMO303-303 2 (kept)");
    let paths: Vec<_> = removal.folders.iter().map(|f| f.path.clone()).collect();
    let shown = |dir: &Path| Some(dir.display().to_string());
    assert_eq!(paths, [shown(&aside), shown(&second)]);
    assert_eq!(text(&second), "the new version");
}

/// The folder of downloads is on a disk that isn't connected at the first sync after a quit in the
/// middle of a removal: the renamed folder stays known, and gets its name back later.
#[cfg(unix)]
#[tokio::test]
async fn a_renamed_folder_on_a_disk_that_is_away_isn_t_forgotten() {
    use pagelamp_core::removal::SetAside;
    let f = fixture().await;
    let rename = || {
        let to = "DEMO303-303 (kept)".to_string();
        std::fs::rename(&f.downloads, f.downloads.with_file_name(&to)).unwrap();
        let from = "DEMO303-303".to_string();
        [SetAside { from, to }]
    };
    let files = paths::files_dir_in(f.app.data_dir());
    let disk = f.temp.path().join("disk");
    let store = Store::open(&f.app.db_path()).unwrap();
    store.record_set_aside(CANVAS, &rename()).unwrap();
    std::fs::rename(&files, &disk).unwrap();
    std::os::unix::fs::symlink(f.temp.path().join("away"), &files).unwrap();
    let sync = || {
        f.app
            .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
    };
    sync().await.unwrap();
    assert_eq!(store.set_aside_record(CANVAS).unwrap().len(), 1);
    std::fs::remove_file(&files).unwrap();
    std::os::unix::fs::symlink(&disk, &files).unwrap();
    sync().await.unwrap();
    assert!(f.downloads.join("slides.txt").exists());
    assert!(store.set_aside_record(CANVAS).unwrap().is_empty());

    // An undo waits for the disk too.
    let report = f
        .app
        .remove_courses(vec!["DEMO303".into()], keep_later())
        .await
        .unwrap();
    let id = &report.removed[0].removed_id;
    store.record_set_aside(id, &rename()).unwrap();
    std::fs::remove_file(&files).unwrap();
    std::os::unix::fs::symlink(f.temp.path().join("away"), &files).unwrap();
    let outcome = f.app.restore_course(id).await.unwrap();
    assert_eq!(
        outcome.failure,
        Some(pagelamp_app::RestoreFailure::FilesNotMoved)
    );
    std::fs::remove_file(&files).unwrap();
    std::os::unix::fs::symlink(&disk, &files).unwrap();
    assert!(f.app.restore_course(id).await.unwrap().restored);
    assert!(f.downloads.join("slides.txt").exists());
}

/// A calendar feed with one event of DEMO101, on `f`'s app: the feed's source.
async fn demo_feed(f: &Fixture, server: &wiremock::MockServer) -> String {
    feed_of(f, server, &["Problem Set 1 [DEMO101 F LEC0101]"]).await
}

/// A calendar feed with these events, on `f`'s app: the feed's source.
async fn feed_of(f: &Fixture, server: &wiremock::MockServer, events: &[&str]) -> String {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};
    let events: String = (1..)
        .zip(events)
        .map(|(n, summary)| {
            format!(
                "BEGIN:VEVENT\r\nUID:ps{n}\r\nDTSTART:20300930T035900Z\r\n\
                 DTEND:20300930T035900Z\r\nSUMMARY:{summary}\r\nEND:VEVENT\r\n"
            )
        })
        .collect();
    let feed = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Demo//EN\r\n{events}END:VCALENDAR\r\n"
    );
    Mock::given(method("GET"))
        .and(path("/feed.ics"))
        .respond_with(ResponseTemplate::new(200).set_body_string(feed))
        .mount(server)
        .await;
    let url = format!("{}/feed.ics", server.uri());
    f.app.add_ical_source(&url, None).await.unwrap().id
}

/// A feed read while the course was removed leaves its deadlines without a course. Both ways back
/// link them again, without another sync.
#[tokio::test]
async fn a_course_that_comes_back_has_its_feed_s_deadlines() {
    for options in [options(), purge_now()] {
        let server = wiremock::MockServer::start().await;
        let f = fixture().await;
        let feed = demo_feed(&f, &server).await;
        let sync = || f.app.sync_source(&feed, SyncRequest::default(), |_| {});
        let deadlines = || {
            let listed = f.app.list_deadlines(Some("DEMO101"), 365 * 10, 0).unwrap();
            listed.len()
        };
        assert!(sync().await.unwrap().ok);
        assert_eq!(deadlines(), 1);
        let later = !options.purge_now;
        let report = f.app.remove_courses(vec!["DEMO101".into()], options);
        let id = report.await.unwrap().removed[0].removed_id.clone();
        assert!(sync().await.unwrap().ok);
        assert!(f.app.restore_course(&id).await.unwrap().restored);
        assert_eq!(deadlines(), 1, "undone: {later}");
    }
}

/// A folder is often called by the short code where the feed has the full one. Once the course is
/// removed, a feed read again doesn't bring its deadlines back, and those of other courses stay:
/// one that has the full code, and one whose code only starts the same.
#[tokio::test]
async fn a_removed_course_s_deadlines_stay_away_when_the_feed_has_a_longer_code() {
    for options in [options(), purge_now()] {
        let server = wiremock::MockServer::start().await;
        let f = fixture().await;
        let other = f.temp.path().join("Courses/DEMO202H5 Methods, part 2");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("notes.txt"), "Sorting samples").unwrap();
        let events = [
            "A [DEMO101H1 F LEC0101]",
            "B [DEMO101Y1 F LEC0101]",
            "C [DEMO1011 F LEC0101]",
            "D [DEMO202H1 F LEC0101]",
            "E [DEMO202H5 F LEC0101]",
            "F [DEMO404H1 F LEC0101]",
        ];
        let feed = feed_of(&f, &server, &events).await;
        let sync = async || {
            for source in [&f.folder_source, &feed] {
                let sync = f.app.sync_source(source, SyncRequest::default(), |_| {});
                assert!(sync.await.unwrap().ok);
            }
        };
        let listed = || {
            let deadlines = f.app.list_deadlines(None, 365 * 10, 0).unwrap();
            let mut titles: Vec<String> = deadlines.into_iter().map(|d| d.event.title).collect();
            titles.retain(|title| title.len() == 1);
            titles.sort();
            titles.concat()
        };
        sync().await;
        assert_eq!(listed(), "ABCDEF");
        let codes = vec!["DEMO101".into(), "DEMO202".into()];
        let removed = f.app.remove_courses(codes, options).await.unwrap().removed;
        sync().await;
        // DEMO202H5 is still there, next to the removed DEMO202.
        assert_eq!(listed(), "CEF");
        if f.app.removed_courses().unwrap()[0].state == TombstoneState::Purged {
            for course in &removed {
                f.app.forget_removed_course(&course.removed_id).unwrap();
            }
            assert_eq!(listed(), "ABCDEF");
        }
    }
}

/// Another folder with the same code had the deadlines meanwhile: they go back to the course they
/// belonged to, as the next read of the feed would do.
#[tokio::test]
async fn a_course_that_comes_back_takes_its_deadlines_from_one_with_its_code() {
    for options in [options(), purge_now()] {
        let server = wiremock::MockServer::start().await;
        let f = fixture().await;
        let twin = f.temp.path().join("Courses/DEMO101 Winter");
        std::fs::create_dir(&twin).unwrap();
        std::fs::write(twin.join("notes.txt"), "Respiration").unwrap();
        let feed = demo_feed(&f, &server).await;
        for source in [&f.folder_source, &feed] {
            let sync = f.app.sync_source(source, SyncRequest::default(), |_| {});
            assert!(sync.await.unwrap().ok);
        }
        let courses = f.app.list_courses().unwrap();
        let twins = courses.iter().map(|c| &c.course);
        let twins: Vec<String> = twins
            .filter(|c| c.code.as_deref() == Some("DEMO101"))
            .map(|c| c.id.clone())
            .collect();
        assert_eq!(twins.len(), 2);
        let deadlines = |id: &String| f.app.list_deadlines(Some(id), 365 * 10, 0).unwrap().len();
        let (with, without): (Vec<String>, Vec<String>) =
            twins.into_iter().partition(|id| deadlines(id) == 1);
        let report = f.app.remove_courses(with.clone(), options);
        let id = report.await.unwrap().removed[0].removed_id.clone();
        let sync = f.app.sync_source(&feed, SyncRequest::default(), |_| {});
        assert!(sync.await.unwrap().ok);
        assert_eq!(deadlines(&without[0]), 1);
        assert!(f.app.restore_course(&id).await.unwrap().restored);
        assert_eq!((deadlines(&with[0]), deadlines(&without[0])), (1, 0));
    }
}

/// Between a restore's sync and its end, or after a quit there, the course has its text again but
/// not yet the student's settings: nothing of it is found or read until it has them.
#[tokio::test]
async fn a_course_being_restored_is_not_searched_before_it_has_its_settings() {
    use pagelamp_core::views;
    for (policy, found) in [(AiPolicy::Prohibited, 0), (AiPolicy::Unknown, 1)] {
        let f = fixture().await;
        f.app.set_course_policy("DEMO101", policy, None).unwrap();
        let report = f.app.remove_courses(vec!["DEMO101".into()], purge_now());
        let id = report.await.unwrap().removed[0].removed_id.clone();
        let store = Store::open(&f.app.db_path()).unwrap();
        // The sync of a restore, and then a quit.
        store
            .set_tombstone_state(&id, TombstoneState::Restoring)
            .unwrap();
        let courses = f.temp.path().join("Courses");
        let extractor = pagelamp_core::ingest::Extractor::default();
        pagelamp_local::sync_folder(
            &store,
            &f.folder_source,
            &courses,
            None,
            &extractor,
            &|_| {},
        )
        .unwrap();
        let material = store.list_materials(&id).unwrap()[0].id.clone();
        let hits = || {
            let hits = views::search_for_ai(&store, "photosynthesis", None, 5).unwrap();
            (
                hits.hits.len(),
                store.search("photosynthesis", None, 5).unwrap().len(),
            )
        };
        let read = || views::read_material(&store, &material, 0, 1000);
        assert_eq!(hits(), (0, 0));
        assert!(matches!(
            read().unwrap_err(),
            pagelamp_core::Error::NotFound(_)
        ));
        assert!(f.app.restore_course(&id).await.unwrap().restored);
        assert_eq!(hits(), (found, 1));
        assert_eq!(read().unwrap().chunks.len(), found);
    }
}

/// Once Canvas has left a course out of its list, or restricts it, a sync can't bring it back. A
/// folder's course comes back from the folder.
#[tokio::test]
async fn the_preview_says_which_course_cant_be_synced_again() {
    let f = fixture().await;
    let cannot_sync = || {
        let courses = vec!["DEMO101".into(), "DEMO303".into()];
        let preview = f.app.removal_preview(courses).unwrap();
        preview.items.iter().for_each(|item| {
            let whole = item.lost_after_purge.contains(&LostAfterPurge::WholeCourse);
            assert_eq!(whole, item.cannot_sync_again);
        });
        [0, 1].map(|n| preview.items[n].cannot_sync_again)
    };
    let store = Store::open(&f.app.db_path()).unwrap();
    assert_eq!(cannot_sync(), [false, false]);
    for source in [CANVAS, &f.folder_source] {
        store.mark_enrollment_active(source, &[]).unwrap();
    }
    assert_eq!(cannot_sync(), [false, true]);
    let id = format!("{CANVAS}/course/303");
    store
        .mark_enrollment_active(CANVAS, std::slice::from_ref(&id))
        .unwrap();
    assert_eq!(cannot_sync(), [false, false]);
    store.set_course_access_restricted(&id, true).unwrap();
    assert_eq!(cannot_sync(), [false, true]);
}

/// Canvas still lists the course, but restricts it since it was removed: that is why it doesn't
/// come back.
#[tokio::test]
async fn a_restore_says_that_canvas_restricts_the_course_by_now() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};
    let canvas = empty_canvas().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/courses"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([{"id": 404, "access_restricted_by_date": true}])),
        )
        .with_priority(1)
        .mount(&canvas)
        .await;
    // (Canvas's course ids start with the source's, which is its address.)
    let source = pagelamp_canvas::source_id(&canvas.uri());
    let f = fixture().await;
    add_canvas_course(&f.app, &source, "404", "DEMO404");
    let store = Store::open(&f.app.db_path()).unwrap();
    let mut record = store.get_source(&source).unwrap().unwrap();
    record.config = json!({ "base_url": canvas.uri() });
    store.upsert_source(&record).unwrap();
    f.secrets.set(&source, "demo-token-not-real").unwrap();
    let report = f.app.remove_courses(vec!["DEMO404".into()], purge_now());
    let id = report.await.unwrap().removed[0].removed_id.clone();
    let outcome = f.app.restore_course(&id).await.unwrap();
    assert_eq!(
        (outcome.restored, outcome.failure),
        (false, Some(pagelamp_app::RestoreFailure::AccessRestricted))
    );
    assert_eq!(
        f.app.removed_courses().unwrap()[0].state,
        TombstoneState::Purged
    );
}

/// A folder that can't be read whole is named, for its course. Its files go all the same, and no
/// other course waits for it.
#[cfg(unix)]
#[tokio::test]
async fn the_preview_names_a_folder_it_cant_count() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture().await;
    let other = add_canvas_course(&f.app, CANVAS, "404", "DEMO404");
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let locked = f.downloads.join("week 3");
    std::fs::create_dir(&locked).unwrap();
    std::fs::write(locked.join("mine.txt"), "my own").unwrap();
    mode(&locked, 0o000);
    let both = || vec!["DEMO303".to_string(), "DEMO404".to_string()];
    let counted = |courses: Vec<String>| {
        let preview = f.app.removal_preview(courses).unwrap();
        let items = preview.items.into_iter();
        items
            .map(|item| (item.downloaded_files, item.uncounted_folders))
            .collect::<Vec<_>>()
    };
    let name = vec!["DEMO303-303".to_string()];
    assert_eq!(counted(both()), [(1, name.clone()), (1, vec![])]);
    let preview = f.app.source_removal_preview(CANVAS).unwrap();
    assert_eq!(
        (preview.downloaded_files, preview.uncounted_folders),
        (2, name)
    );

    // The folder of all downloads: each Canvas course says so, and a folder's course has none.
    let files = paths::files_dir_in(f.app.data_dir());
    mode(&files, 0o311);
    let all = [both(), vec!["DEMO101".into()]].concat();
    let unread = (0, vec!["files".to_string()]);
    assert_eq!(counted(all), [unread.clone(), unread, (0, vec![])]);
    mode(&files, 0o755);

    let report = f.app.remove_courses(both(), purge_now()).await.unwrap();
    assert!(report.failed.is_empty() && report.removed.iter().all(|r| !r.files_pending));
    assert_eq!(moved(&f.trash), [f.downloads.clone(), other]);
    // (So that the test's folder can be deleted.)
    for n in 0..2 {
        let locked = f.trash.bin.join(format!("{n}/week 3"));
        if locked.exists() {
            mode(&locked, 0o755);
        }
    }
}

/// `files/` itself is a course folder source. Its path there can be spelled in another way: on
/// Windows always, and wherever `files/` is reached through a link.
async fn downloads_as_course_folders(f: &Fixture) {
    let files = paths::files_dir_in(f.app.data_dir());
    let source = f.app.add_folder_source(&files, None, None).unwrap();
    let sync = f
        .app
        .sync_source(&source.id, SyncRequest::default(), |_| {});
    assert!(sync.await.unwrap().ok);
}

/// The folder of the Canvas course, with its file at `file` there, is named as shared by both
/// questions, and stays when the course is removed or its source is.
async fn assert_downloads_shared(file: &str, prepare: impl Fn(&Fixture)) {
    for with_source in [false, true] {
        let f = fixture().await;
        prepare(&f);
        downloads_as_course_folders(&f).await;
        let id = format!("{CANVAS}/course/303");
        let preview = f.app.removal_preview(vec![id.clone()]).unwrap();
        assert_eq!(preview.items[0].shared_folders, ["DEMO303-303"]);
        assert_eq!(preview.items[0].downloaded_files, 0);
        let preview = f.app.source_removal_preview(CANVAS).unwrap();
        assert_eq!(preview.shared_folders, ["DEMO303-303"]);
        if with_source {
            let removal = f.app.remove_source(CANVAS).unwrap();
            assert_eq!(outcomes(&removal), [("DEMO303-303", FolderOutcome::Shared)]);
        } else {
            let report = f.app.remove_courses(vec![id], purge_now()).await.unwrap();
            assert_eq!(report.removed[0].state, TombstoneState::Purged);
        }
        assert!(f.downloads.join(file).exists(), "{with_source}");
        assert!(moved(&f.trash).is_empty());
    }
}

/// Both courses of the folder go together, in whatever order, at once or after the 7 days: the
/// folder source's takes no folder along, and the question says so.
#[tokio::test]
async fn a_folder_source_s_course_removed_too_leaves_the_folder() {
    for (at_once, canvas_first) in [(true, true), (true, false), (false, true), (false, false)] {
        let f = fixture().await;
        downloads_as_course_folders(&f).await;
        let canvas = format!("{CANVAS}/course/303");
        let courses = f.app.list_courses().unwrap();
        let folder = courses.iter().map(|c| &c.course.id);
        let folder: Vec<&String> = folder.filter(|id| id.contains("DEMO303-303")).collect();
        assert_eq!(folder.len(), 1);
        let mut both = vec![canvas.clone(), folder[0].clone()];
        if !canvas_first {
            both.reverse();
        }
        let preview = f.app.removal_preview(both.clone()).unwrap();
        let item = preview.items.iter().find(|i| i.course_id == canvas);
        let item = item.unwrap();
        assert_eq!(item.shared_folders, ["DEMO303-303"]);
        assert_eq!(item.downloaded_files, 0);
        if at_once {
            f.app.remove_courses(both, purge_now()).await.unwrap();
        } else {
            f.app.remove_courses(both, options()).await.unwrap();
            make_due(&f.app);
            f.app.purge_removed_courses(None, false).await.unwrap();
        }
        let removed = f.app.removed_courses().unwrap();
        assert!(removed.iter().all(|r| r.state == TombstoneState::Purged));
        assert!(f.downloads.join("slides.txt").exists());
        assert!(moved(&f.trash).is_empty());
    }
}

#[tokio::test]
async fn a_folder_source_on_the_downloads_shares_their_folders() {
    assert_downloads_shared("slides.txt", |_| ()).await;
}

#[tokio::test]
async fn a_folder_source_s_files_in_a_subfolder_share_the_folder_too() {
    assert_downloads_shared("Week 1/slides.txt", |f| {
        std::fs::create_dir(f.downloads.join("Week 1")).unwrap();
        let file = |name| f.downloads.join(name);
        std::fs::rename(file("slides.txt"), file("Week 1/slides.txt")).unwrap();
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_source_shares_the_downloads_through_a_link_too() {
    assert_downloads_shared("slides.txt", |f| {
        let files = paths::files_dir_in(f.app.data_dir());
        let disk = f.temp.path().join("disk");
        std::fs::rename(&files, &disk).unwrap();
        std::os::unix::fs::symlink(&disk, &files).unwrap();
    })
    .await;
}

/// The files another source's course has in a shared folder aren't copied as this one's, however
/// their paths are spelled.
#[tokio::test]
async fn kept_files_leave_a_folder_source_s_own_out() {
    let f = fixture().await;
    downloads_as_course_folders(&f).await;
    std::fs::write(f.downloads.join("mine.txt"), "my own").unwrap();
    let store = Store::open(&f.app.db_path()).unwrap();
    store
        .conn()
        .execute(
            "DELETE FROM materials WHERE course_id = ?1",
            [format!("{CANVAS}/course/303")],
        )
        .unwrap();
    f.app
        .remove_courses(vec![format!("{CANVAS}/course/303")], keep_now())
        .await
        .unwrap();
    let copy = f.downloads.with_file_name("DEMO303-303 (kept)");
    assert!(copy.join("mine.txt").exists());
    assert!(!copy.join("slides.txt").exists());
}

/// The clock was ahead when the backup was made. It is the one the student means, and it goes,
/// with a course and with the last source.
#[tokio::test]
async fn a_backup_from_a_clock_that_was_ahead_goes_too() {
    let tomorrow = std::time::SystemTime::now() + std::time::Duration::from_secs(24 * 3600);
    for with_source in [false, true] {
        let f = fixture().await;
        let backup = PathBuf::from(format!("{}.v3.bak", f.app.db_path().display()));
        std::fs::write(&backup, "old database").unwrap();
        let file = std::fs::File::options().write(true).open(&backup).unwrap();
        file.set_modified(tomorrow).unwrap();
        drop(file);
        if with_source {
            f.app.remove_source(CANVAS).unwrap();
            assert!(backup.exists());
            let removal = f.app.remove_source(&f.folder_source).unwrap();
            assert!(!removal.backup_left);
        } else {
            let options = RemoveOptions {
                delete_pre_update_backup: true,
                ..purge_now()
            };
            let report = f.app.remove_courses(vec!["DEMO101".into()], options);
            assert!(report.await.unwrap().backup_deleted);
        }
        assert!(!backup.exists(), "{with_source}");
    }
}

/// The Trash takes the files that waited: the report says so, as the course's data went before. It
/// is asked first, also when they may be deleted for good.
#[tokio::test]
async fn a_purge_says_which_waiting_files_the_trash_took() {
    for permanent in [false, true] {
        let f = fixture().await;
        f.trash.fail.store(true, Ordering::SeqCst);
        let report = f.app.remove_courses(vec!["DEMO303".into()], purge_now());
        let id = report.await.unwrap().removed[0].removed_id.clone();
        let purge = || {
            f.app
                .purge_removed_courses(Some(vec![id.clone()]), permanent)
        };
        if !permanent {
            assert!(purge().await.unwrap().moved_to_trash.is_empty());
        }
        f.trash.fail.store(false, Ordering::SeqCst);
        let report = purge().await.unwrap();
        assert_eq!(report.moved_to_trash, std::slice::from_ref(&id));
        assert!(report.purged.is_empty() && report.deleted_permanently.is_empty());
        // Nothing waits any more.
        assert!(purge().await.unwrap().moved_to_trash.is_empty());
    }
}

/// Not for a course whose data goes now, and not for files that the student took away meanwhile.
#[tokio::test]
async fn a_purge_says_nothing_of_the_trash_where_no_file_waited_for_it() {
    let f = fixture().await;
    f.app
        .remove_courses(vec!["DEMO303".into()], options())
        .await
        .unwrap();
    let id = format!("{CANVAS}/course/303");
    let purge = || f.app.purge_removed_courses(Some(vec![id.clone()]), false);
    let report = purge().await.unwrap();
    assert_eq!(report.purged, std::slice::from_ref(&id));
    assert_eq!(moved(&f.trash), std::slice::from_ref(&f.downloads));
    assert!(report.moved_to_trash.is_empty());

    let f = fixture().await;
    f.trash.fail.store(true, Ordering::SeqCst);
    f.app
        .remove_courses(vec!["DEMO303".into()], purge_now())
        .await
        .unwrap();
    std::fs::remove_dir_all(&f.downloads).unwrap();
    f.trash.fail.store(false, Ordering::SeqCst);
    let purge = f.app.purge_removed_courses(Some(vec![id]), false);
    let report = purge.await.unwrap();
    assert!(report.files_pending.is_empty() && report.moved_to_trash.is_empty());
}

/// A course whose folder is gone is kept for what the student set, and removed like any other
/// course: it doesn't come back with its folder, until it is restored, with its settings.
#[tokio::test]
async fn a_course_whose_folder_is_gone_can_be_removed_and_restored() {
    let f = fixture().await;
    let courses = f.temp.path().join("Courses");
    let away = f.temp.path().join("away");
    let sync = || {
        f.app
            .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
    };
    f.app
        .set_course_policy("DEMO101", AiPolicy::Prohibited, Some("syllabus p. 2"))
        .unwrap();
    std::fs::rename(courses.join("DEMO101 Intro"), &away).unwrap();
    let synced = sync().await.unwrap();
    assert!(
        synced.warnings.iter().any(|w| w.contains("DEMO101 Intro")),
        "{:?}",
        synced.warnings
    );
    let summary = f
        .app
        .list_courses()
        .unwrap()
        .into_iter()
        .find(|c| c.course.code.as_deref() == Some("DEMO101"))
        .expect("the course is still listed");
    assert!(summary.lifecycle.folder_not_found());
    assert!(!summary.lifecycle.suggest_removal);
    let overview = f.app.lifecycle_summary().unwrap();
    assert!(!overview.suggested.contains(&summary.course.id));
    assert_eq!(summary.timeline.current_week, None);
    let id = summary.course.id.clone();
    let store = Store::open(&f.app.db_path()).unwrap();
    assert!(
        store
            .file_record(REMEMBERED_FILES_KEY)
            .unwrap()
            .contains_key(&id)
    );

    let report = f
        .app
        .remove_courses(vec!["DEMO101".into()], purge_now())
        .await
        .unwrap();
    assert_eq!(report.removed[0].reason, RemovalReason::Other);
    assert!(store.get_course(&id).unwrap().is_none());
    assert_eq!(
        store
            .setting::<serde_json::Value>(REMEMBERED_FILES_KEY)
            .unwrap(),
        None,
        "nothing of it is left"
    );
    std::fs::rename(&away, courses.join("DEMO101 Intro")).unwrap();
    sync().await.unwrap();
    assert!(store.get_course(&id).unwrap().is_none(), "stays removed");
    let outcome = f
        .app
        .restore_course(&report.removed[0].removed_id)
        .await
        .unwrap();
    assert!(outcome.restored);
    let course = store.get_course(&id).unwrap().unwrap();
    assert_eq!(course.ai_policy, AiPolicy::Prohibited);
    assert_eq!(course.ai_policy_note.as_deref(), Some("syllabus p. 2"));
    assert!(course.enrollment_active);
}

/// A restore syncs the course's whole folder source. What that sync says it says once, so the
/// restore passes it on, whether the course is back or not.
#[tokio::test]
async fn a_restore_passes_on_what_its_sync_said() {
    for back in [true, false] {
        let f = fixture().await;
        let courses = f.temp.path().join("Courses");
        f.app.set_course_ai_access("DEMO202", false).unwrap();
        let report = f
            .app
            .remove_courses(vec!["DEMO101".into()], purge_now())
            .await
            .unwrap();
        if !back {
            std::fs::remove_dir_all(courses.join("DEMO101 Intro")).unwrap();
        }
        std::fs::create_dir(courses.join("Archive")).unwrap();
        std::fs::copy(
            courses.join("DEMO202 Methods/notes.txt"),
            courses.join("Archive/notes.txt"),
        )
        .unwrap();
        let outcome = f
            .app
            .restore_course(&report.removed[0].removed_id)
            .await
            .unwrap();
        assert_eq!(outcome.restored, back);
        let said = |warnings: &[String]| {
            let about = |w: &&String| w.starts_with("Archive: AI access is off");
            warnings.iter().filter(about).count()
        };
        assert_eq!(said(&outcome.warnings), 1, "{outcome:?}");
        let synced = f
            .app
            .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
            .await
            .unwrap();
        assert_eq!(said(&synced.warnings), 0, "{synced:?}");
    }
}

/// The same when that sync fails after it has said something.
#[tokio::test]
async fn a_restore_passes_on_what_its_sync_said_before_it_failed() {
    let f = fixture().await;
    let courses = f.temp.path().join("Courses");
    f.app.set_course_ai_access("DEMO202", false).unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO101".into()], purge_now())
        .await
        .unwrap();
    let id = &report.removed[0].removed_id;
    std::fs::create_dir(courses.join("Archive")).unwrap();
    std::fs::copy(
        courses.join("DEMO202 Methods/notes.txt"),
        courses.join("Archive/notes.txt"),
    )
    .unwrap();
    refuse(&f.app, &format!("INSERT ON courses WHEN NEW.id = '{id}'"));
    let outcome = f.app.restore_course(id).await.unwrap();
    assert!(!outcome.restored);
    assert_eq!(
        outcome.failure,
        Some(pagelamp_app::RestoreFailure::Other),
        "the sync failed"
    );
    let about = |w: &String| w.starts_with("Archive: AI access is off");
    assert!(outcome.warnings.iter().any(about), "{outcome:?}");
    accept_again(&f.app);
    assert!(f.app.restore_course(id).await.unwrap().restored);
}

/// Removed while its folder was already gone, then taken back before the purge: the course is
/// there with its settings, and its text is still known when it turns up elsewhere.
#[tokio::test]
async fn a_removal_of_a_missing_course_that_is_undone_loses_nothing() {
    let f = fixture().await;
    let courses = f.temp.path().join("Courses");
    let sync = || {
        f.app
            .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
    };
    f.app.set_course_ai_access("DEMO101", false).unwrap();
    std::fs::rename(courses.join("DEMO101 Intro"), f.temp.path().join("away")).unwrap();
    sync().await.unwrap();
    let report = f
        .app
        .remove_courses(vec!["DEMO101".into()], options())
        .await
        .unwrap();
    sync().await.unwrap();
    let outcome = f
        .app
        .restore_course(&report.removed[0].removed_id)
        .await
        .unwrap();
    assert!(outcome.restored);
    std::fs::rename(
        f.temp.path().join("away"),
        courses.join("DEMO202 Methods/old"),
    )
    .unwrap();
    sync().await.unwrap();
    let store = Store::open(&f.app.db_path()).unwrap();
    for code in ["DEMO101", "DEMO202"] {
        let course = store.resolve_course_with(code, true).unwrap();
        assert!(!course.ai_access, "{code}");
    }
}

/// "Forget" takes the last of a removed course's settings. The text the student kept from the AI
/// app stays closed all the same: in the course a sync closed for it, and when the course's own
/// folder brings it back. With other files, the course comes back as any new one.
#[tokio::test]
async fn forgetting_a_course_opens_none_of_its_closed_text() {
    for same_text in [true, false] {
        let f = fixture().await;
        let courses = f.temp.path().join("Courses");
        let sync = || {
            f.app
                .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        };
        let store = Store::open(&f.app.db_path()).unwrap();
        let methods = store.resolve_course("DEMO202").unwrap().id;
        let closed_for = || {
            store
                .closed_text(&methods)
                .unwrap()
                .closed_for
                .into_values()
        };
        f.app.set_course_ai_access("DEMO101", false).unwrap();
        std::fs::rename(
            courses.join("DEMO101 Intro"),
            courses.join("DEMO202 Methods/old"),
        )
        .unwrap();
        sync().await.unwrap();
        assert!(closed_for().eq(["DEMO101 Intro"]));

        let report = f
            .app
            .remove_courses(vec!["DEMO101".into()], purge_now())
            .await
            .unwrap();
        let id = &report.removed[0].removed_id;
        f.app.forget_removed_course(id).unwrap();
        let record = store.closed_text_record().unwrap();
        assert!(record.keys().eq([&methods]), "{record:?}");
        assert!(store.file_record(REMEMBERED_FILES_KEY).unwrap().is_empty());

        let text = if same_text {
            "Photosynthesis basics"
        } else {
            "Cell division"
        };
        std::fs::create_dir(courses.join("DEMO101 Intro")).unwrap();
        std::fs::write(courses.join("DEMO101 Intro/notes.txt"), text).unwrap();
        sync().await.unwrap();
        assert!(closed_for().eq(["DEMO101 Intro"]), "it stays closed");
        let back = store.get_course(id).unwrap().unwrap();
        assert_eq!(back.ai_access, !same_text);
        let found = store
            .search_ai_readable("photosynthesis", None, 10)
            .unwrap();
        assert!(found.is_empty(), "{found:?}");
    }
}

/// What the student had allowed a course goes with its settings too: forgotten, it comes back as a
/// new course, and the closed text in its folder closes it.
#[tokio::test]
async fn forgetting_a_course_forgets_whose_text_was_allowed_in_it() {
    let f = fixture().await;
    let courses = f.temp.path().join("Courses");
    let sync = || {
        f.app
            .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
    };
    f.app.set_course_ai_access("DEMO101", false).unwrap();
    std::fs::rename(
        courses.join("DEMO101 Intro"),
        courses.join("DEMO202 Methods/old"),
    )
    .unwrap();
    sync().await.unwrap();
    f.app.set_course_ai_access("DEMO202", true).unwrap();
    sync().await.unwrap();
    let store = Store::open(&f.app.db_path()).unwrap();
    assert!(store.resolve_course("DEMO202").unwrap().ai_access);

    let report = f
        .app
        .remove_courses(vec!["DEMO202".into()], purge_now())
        .await
        .unwrap();
    f.app
        .forget_removed_course(&report.removed[0].removed_id)
        .unwrap();
    sync().await.unwrap();
    let back = store.resolve_course("DEMO202").unwrap();
    assert!(!back.ai_access);
    let text = store.closed_text(&back.id).unwrap();
    assert!(text.allowed.is_empty());
    assert!(text.closed_for.into_values().eq(["DEMO101 Intro"]));
}

#[tokio::test]
async fn removing_the_source_forgets_its_missing_courses() {
    let f = fixture().await;
    f.app.set_course_ai_access("DEMO101", false).unwrap();
    // Its file is in another course now, which the sync closes for it.
    let courses = f.temp.path().join("Courses");
    std::fs::rename(
        courses.join("DEMO101 Intro"),
        courses.join("DEMO202 Methods/old"),
    )
    .unwrap();
    f.app
        .sync_source(&f.folder_source, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    let store = Store::open(&f.app.db_path()).unwrap();
    assert_eq!(store.file_record(REMEMBERED_FILES_KEY).unwrap().len(), 1);
    assert_eq!(store.closed_text_record().unwrap().len(), 1);
    f.app.remove_source(&f.folder_source).unwrap();
    assert!(store.file_record(REMEMBERED_FILES_KEY).unwrap().is_empty());
    assert!(store.closed_text_record().unwrap().is_empty());
}
