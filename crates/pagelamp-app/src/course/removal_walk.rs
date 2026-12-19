//! Every sequence of up to four things (three on Windows) that can happen to a removed Canvas
//! course and its downloaded files: remove it with or without keeping them, purge, a Trash that
//! fails, files put back from it, undo, restore, forget, sync, remove the source. Each of them
//! is also cut short by a quit at every `step` of PageLamp's own work (not inside a sync). After
//! each one: no file is gone for good unless the student chose that, kept files never go to the
//! Trash, and what wasn't cut short is done. Synthetic data only; the Trash is a folder.
//!
//! Sequences that lead to the same state (database, files, Trash working or not) are followed
//! once. The Canvas here shows its Files tab, so a course's sync knows every file it lists.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use pagelamp_core::model::{SourceKind, SourceRecord};
use pagelamp_core::paths;
use pagelamp_core::removal::{SetAside, TombstoneState};
use pagelamp_core::secrets::{MemorySecrets, SecretBackend};
use pagelamp_core::store::Store;
use serde_json::json;

use crate::trash::FileTrash;
use crate::{App, RemoveOptions, SyncRequest};

// ----- quitting ---------------------------------------------------------------------------------

thread_local! {
    /// Quit at the step after this many.
    static QUIT_IN: Cell<Option<u32>> = const { Cell::new(None) };
}

struct Quit;

/// `downloads::step`: quits here when a test asked for it. The unwinding drops the lock and the
/// database connections and rolls a transaction back, as the end of the process does.
pub(crate) fn step() {
    match QUIT_IN.get() {
        None => {}
        Some(0) => {
            QUIT_IN.set(None);
            std::panic::resume_unwind(Box::new(Quit));
        }
        Some(n) => QUIT_IN.set(Some(n - 1)),
    }
}

/// Run `f`, quitting after `steps` steps. `false`: it ended before that.
fn quits(steps: u32, f: impl FnOnce()) -> bool {
    QUIT_IN.set(Some(steps));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    QUIT_IN.set(None);
    match result {
        Ok(()) => false,
        Err(panic) if panic.is::<Quit>() => true,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

// ----- the world --------------------------------------------------------------------------------

/// Moves into a folder of its own, or fails.
struct FolderTrash {
    bin: PathBuf,
    fails: AtomicBool,
}

impl FileTrash for FolderTrash {
    fn trash(&self, path: &Path) -> Result<(), String> {
        if self.fails.load(Ordering::SeqCst) {
            return Err("couldn't be moved to the Trash".into());
        }
        let name = path.file_name().unwrap().to_string_lossy();
        let target = (0..)
            .map(|n| self.bin.join(format!("{n}~{name}")))
            .find(|target| !target.exists())
            .unwrap();
        std::fs::rename(path, target).map_err(|err| err.to_string())
    }
}

/// DEMO808 with one file, whose every download has a content of its own ("copy 0007").
async fn canvas() -> wiremock::MockServer {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, Request, ResponseTemplate};
    let server = wiremock::MockServer::start().await;
    let get = |at: &str, body: serde_json::Value| {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .with_priority(1)
    };
    let file = json!({
        "id": 8081, "display_name": "notes.txt", "filename": "notes.txt",
        "content-type": "text/plain", "size": 9, "url": format!("{}/files/8081/download", server.uri()),
        "updated_at": "2026-09-01T12:00:00Z", "locked_for_user": false
    });
    let tabs = ["home", "modules", "files"].map(|id| json!({"id": id, "label": id}));
    get("/api/v1/users/self", json!({"id": 1, "name": "Demo"}))
        .mount(&server)
        .await;
    get("/api/v1/courses", json!([{
        "id": 808, "name": "Demo DEMO808", "course_code": "DEMO808", "workflow_state": "available"
    }]))
    .mount(&server)
    .await;
    get("/api/v1/courses/808/tabs", json!(tabs))
        .mount(&server)
        .await;
    get("/api/v1/courses/808/files", json!([file]))
        .mount(&server)
        .await;
    let copies = AtomicU32::new(1);
    Mock::given(method("GET"))
        .and(path("/files/8081/download"))
        .respond_with(move |_: &Request| {
            let n = copies.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_raw(format!("copy {n:04}"), "text/plain")
        })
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

/// Where one thread runs the app. A state is copied in, and the paths the database holds follow.
struct Place {
    root: tempfile::TempDir,
    runtime: tokio::runtime::Runtime,
    canvas: String,
}

impl Place {
    fn new(canvas: &str) -> Place {
        Place {
            root: tempfile::tempdir().unwrap(),
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            canvas: canvas.to_string(),
        }
    }

    fn data(&self) -> PathBuf {
        self.root.path().join("data")
    }

    fn bin(&self) -> PathBuf {
        self.root.path().join("bin")
    }

    fn course_id(&self) -> String {
        format!("{}/course/808", self.source_id())
    }

    fn source_id(&self) -> String {
        pagelamp_canvas::source_id(&self.canvas)
    }

    fn store(&self) -> Store {
        Store::open(&paths::db_path_in(&self.data())).unwrap()
    }

    fn open(&self, trash_fails: bool) -> App {
        let secrets = MemorySecrets::new();
        secrets
            .set(&self.source_id(), "demo-token-not-real")
            .unwrap();
        let app = App::open_at_with_secrets(self.data(), Arc::new(secrets)).unwrap();
        app.set_trash(Arc::new(FolderTrash {
            bin: self.bin(),
            fails: AtomicBool::new(trash_fails),
        }));
        app
    }

    fn add_source(&self) {
        self.store()
            .upsert_source(&SourceRecord {
                id: self.source_id(),
                kind: SourceKind::Canvas,
                label: "Demo LMS".into(),
                config: json!({ "base_url": self.canvas }),
                last_synced_at: None,
                last_error: None,
                last_error_kind: None,
            })
            .unwrap();
    }

    fn run<T>(&self, future: impl Future<Output = T>) -> T {
        self.runtime.block_on(future)
    }

    /// The course synced with its file, and what it has under an older code.
    fn first_state(&self) -> State {
        std::fs::create_dir_all(self.bin()).unwrap();
        let app = self.open(false);
        self.add_source();
        self.run(app.sync_source(&self.source_id(), with_files(), |_| {}))
            .unwrap();
        let old = paths::files_dir_in(&self.data()).join("OLD808-808");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("old.txt"), "copy 0000").unwrap();
        drop(app);
        self.save(false, false, false)
    }

    /// Everything in the Trash goes back where it was, unless something is there.
    fn put_back(&self) {
        for entry in std::fs::read_dir(self.bin()).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            let (_, name) = name.split_once('~').unwrap();
            let target = paths::files_dir_in(&self.data()).join(name);
            if !target.exists() {
                std::fs::rename(entry.path(), target).unwrap();
            }
        }
    }

    fn save(&self, trash_fails: bool, files_gone: bool, put_back: bool) -> State {
        let dir = tempfile::tempdir().unwrap();
        copy_tree(self.root.path(), dir.path());
        State {
            view: self.view(trash_fails, files_gone, put_back),
            dir: Arc::new(dir),
            root: self.root.path().to_path_buf(),
        }
    }

    fn load(&self, state: &State) {
        for dir in [self.data(), self.bin()] {
            let _ = std::fs::remove_dir_all(dir);
        }
        copy_tree(state.dir.path(), self.root.path());
        self.store()
            .conn()
            .execute(
                "UPDATE materials SET local_path = replace(local_path, ?1, ?2)",
                [&state.root, &self.root.path().to_path_buf()].map(|p| p.display().to_string()),
            )
            .unwrap();
    }

    /// `files_gone`: it may miss files that went by choice. `put_back`: what is in its folders
    /// may be from the Trash.
    fn view(&self, trash_fails: bool, files_gone: bool, put_back: bool) -> View {
        let store = self.store();
        let id = self.course_id();
        let files = paths::files_dir_in(&self.data());
        let local = store.list_materials(&id).unwrap();
        let missing = local
            .iter()
            .filter_map(|m| m.local_path.as_deref())
            .any(|path| !Path::new(path).is_file());
        let files = contents(&files);
        let removed = store.tombstone(&id).unwrap();
        let purged = removed
            .as_ref()
            .is_some_and(|t| t.state == TombstoneState::Purged);
        let in_trash = contents(&self.bin());
        View {
            trash_fails,
            files_already_gone: files_gone && missing,
            put_back: put_back && purged && files.keys().any(|name| !is_kept(name)),
            source: store.get_source(&self.source_id()).unwrap().is_some(),
            course: store.get_course(&id).unwrap().map(|c| c.hidden),
            removed: removed.map(|t| (t.state.as_str(), t.keep_files, t.files_pending)),
            due: store.due_purges(Utc::now()).unwrap().len() == 1,
            set_aside: [id, self.source_id()]
                .map(|id| store.set_aside_record(&id).unwrap())
                .concat(),
            missing,
            downloaded: local.iter().any(|m| m.local_path.is_some()),
            files,
            can_go_back: in_trash
                .keys()
                .map(|name| name.split_once('~').unwrap().1.to_string())
                .collect(),
            trash: in_trash.into_values().collect(),
        }
    }
}

fn with_files() -> SyncRequest {
    SyncRequest {
        download_files: true,
        ..SyncRequest::default()
    }
}

fn copy_tree(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&target).unwrap();
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A file in a folder that was set aside (`<folder>/<name>`).
fn is_kept(name: &str) -> bool {
    name.split('/').next().unwrap().ends_with("(kept)")
}

/// Every file two levels down: `<folder>/<name>` and what is in it.
fn contents(dir: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let Ok(folders) = std::fs::read_dir(dir) else {
        return found;
    };
    for folder in folders {
        let folder = folder.unwrap();
        for file in std::fs::read_dir(folder.path()).unwrap() {
            let file = file.unwrap();
            let name = format!(
                "{}/{}",
                folder.file_name().to_string_lossy(),
                file.file_name().to_string_lossy()
            );
            found.insert(name, std::fs::read_to_string(file.path()).unwrap());
        }
    }
    found
}

/// A saved state: the data folder and the Trash, as they were under `root`.
#[derive(Clone)]
struct State {
    view: View,
    dir: Arc<tempfile::TempDir>,
    root: PathBuf,
}

#[derive(Clone, Debug)]
struct View {
    trash_fails: bool,
    /// A source removal quit after moving the downloads to the Trash: the source is still there,
    /// and removing it was the student's choice.
    files_already_gone: bool,
    /// The student put files back from the Trash, and they are in the course's folders.
    put_back: bool,
    source: bool,
    /// The course's row, and whether it is hidden.
    course: Option<bool>,
    /// State, files kept, files waiting for the Trash.
    removed: Option<(&'static str, bool, bool)>,
    /// The next sync purges it.
    due: bool,
    set_aside: Vec<SetAside>,
    /// A material's local copy isn't there.
    missing: bool,
    downloaded: bool,
    files: BTreeMap<String, String>,
    trash: BTreeSet<String>,
    /// Where the files in the Trash were.
    can_go_back: BTreeSet<String>,
}

impl View {
    /// What decides how it goes on (which download a file came from doesn't).
    fn key(&self) -> String {
        let numbers: BTreeSet<&String> = self.files.values().collect();
        let files: Vec<_> = self
            .files
            .iter()
            .map(|(name, text)| (name, numbers.iter().position(|n| *n == text)))
            .collect();
        format!(
            "{:?}",
            (
                (self.trash_fails, self.files_already_gone, self.put_back),
                (self.source, self.course, self.removed, self.due),
                &self.set_aside,
                (self.missing, self.downloaded),
                files,
                &self.can_go_back,
            )
        )
    }

    fn is(&self, state: TombstoneState) -> bool {
        self.removed.is_some_and(|(s, ..)| s == state.as_str())
    }

    /// The files in the course's own folders, or (`kept`) in those set aside.
    fn in_folders(&self, kept: bool) -> BTreeSet<&String> {
        self.files
            .iter()
            .filter(|(name, _)| is_kept(name) == kept)
            .map(|(_, text)| text)
            .collect()
    }

    fn everything(&self) -> BTreeSet<&String> {
        self.files.values().chain(&self.trash).collect()
    }
}

// ----- what can happen --------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Remove {
        keep: bool,
        now: bool,
    },
    DeleteNow,
    DeletePermanently,
    TrashFails,
    /// The student puts files of a purged course back from the Trash.
    PutBack,
    Restore,
    Forget,
    Sync,
    /// A sync once the 7 days are over.
    LateSync,
    RemoveSource,
}

const OPS: [Op; 13] = [
    Op::Remove {
        keep: true,
        now: false,
    },
    Op::Remove {
        keep: true,
        now: true,
    },
    Op::Remove {
        keep: false,
        now: false,
    },
    Op::Remove {
        keep: false,
        now: true,
    },
    Op::DeleteNow,
    Op::DeletePermanently,
    Op::TrashFails,
    Op::PutBack,
    Op::Restore,
    Op::Forget,
    Op::Sync,
    Op::LateSync,
    Op::RemoveSource,
];

impl Op {
    /// Refusals (nothing to undo, not purged yet, …) are part of it: they change nothing. What
    /// must not be refused, `done` says.
    fn run(self, place: &Place, app: &App) {
        let id = place.course_id();
        match self {
            Op::Remove { keep, now } => {
                let options = RemoveOptions {
                    reason: None,
                    keep_downloaded_files: keep,
                    purge_now: now,
                    delete_pre_update_backup: false,
                };
                let _ = place.run(app.remove_courses(vec![id], options));
            }
            Op::DeleteNow | Op::DeletePermanently => {
                let permanent = self == Op::DeletePermanently;
                let _ = place.run(app.purge_removed_courses(Some(vec![id]), permanent));
            }
            Op::TrashFails => {}
            Op::PutBack => {
                let removed = place.store().tombstone(&id).unwrap();
                if removed.is_some_and(|t| t.state == TombstoneState::Purged) {
                    place.put_back();
                }
            }
            Op::Restore => drop(place.run(app.restore_course(&id))),
            Op::Forget => drop(app.forget_removed_course(&id)),
            Op::Sync | Op::LateSync => {
                if self == Op::LateSync {
                    place
                        .store()
                        .conn()
                        .execute(
                            "UPDATE course_tombstones SET purge_after = '2026-01-01T00:00:00Z'
                             WHERE state = 'pending'",
                            [],
                        )
                        .unwrap();
                }
                // A source that was removed is added again.
                place.add_source();
                let result = place
                    .run(app.sync_source(&place.source_id(), with_files(), |_| {}))
                    .unwrap();
                assert!(result.ok, "{:?}", result.error);
            }
            Op::RemoveSource => drop(app.remove_source(&place.source_id())),
        }
    }
}

/// What must hold after `op` took `before` to `after` (`quit`: it didn't get to its end).
fn broken(op: Op, quit: bool, before: &View, after: &View) -> Option<String> {
    let keeps = |view: &View| view.removed.is_some_and(|(_, keep, _)| keep);
    let waits = |view: &View| matches!(view.removed, Some((_, _, true)));
    // Purged, and nothing waits for the Trash: what is in the folder, the student put back there.
    let put_back = before.is(TombstoneState::Purged) && !waits(before);
    let chosen = match op {
        // "Delete files permanently", where the Trash failed: the only one that deletes for good.
        Op::DeletePermanently if before.trash_fails && !keeps(before) && !put_back => {
            before.in_folders(false)
        }
        _ => BTreeSet::new(),
    };
    let there = after.everything();
    let gone: Vec<_> = before
        .everything()
        .into_iter()
        .filter(|text| !there.contains(*text) && !chosen.contains(*text))
        .collect();
    if !gone.is_empty() {
        return Some(format!("gone for good: {gone:?}"));
    }
    let set_aside = before.in_folders(true);
    let kept = keeps(before) || keeps(after) || put_back;
    for text in after.trash.difference(&before.trash) {
        if kept || set_aside.contains(text) {
            return Some(format!("a kept file in the Trash: {text}"));
        }
    }
    // Back in the lists: its files are where the database says they are.
    if after.course.is_some()
        && after.removed.is_none()
        && after.missing
        && !after.files_already_gone
    {
        return Some("a course without its files".into());
    }
    let free = after.in_folders(false).is_empty();
    // Purged, and nothing said to wait: nothing of it is left (unless the student puts it back).
    if matches!(after.removed, Some(("purged", _, false))) && !free && !after.put_back {
        return Some("files left in the folder of a purged course".into());
    }
    if !quit && !done(op, before, after, free) {
        return Some("it wasn't done".into());
    }
    // A finished purge leaves no plan behind that a later undo would follow.
    if !after.set_aside.is_empty() && !after.is(TombstoneState::Pending) {
        return Some("a record of renames without a purge".into());
    }
    None
}

/// Whether `op` did what it says, whatever an earlier quit left behind (`free`: the course's
/// folders are gone). Where it has nothing to do, or refuses rightly, there is nothing to check.
fn done(op: Op, before: &View, after: &View, free: bool) -> bool {
    let purged = |view: &View| view.is(TombstoneState::Purged);
    let pending = before.is(TombstoneState::Pending);
    let waited = matches!(before.removed, Some((_, _, true)));
    let waits = matches!(after.removed, Some((_, _, true)));
    // After a purge its files are gone from its folders, or (the Trash failed) said to wait.
    let purge_done = |permanent: bool| {
        purged(after) && (waits != free) && (free || (before.trash_fails && !permanent))
    };
    match op {
        Op::Remove { now, .. } if before.course.is_some() && before.removed.is_none() => {
            match now {
                true => purge_done(false),
                false => after.is(TombstoneState::Pending) && before.files == after.files,
            }
        }
        // There is nothing left to purge, and files put back aren't touched.
        Op::DeleteNow | Op::DeletePermanently
            if purged(before) && !waited && !before.removed.is_some_and(|r| r.1) =>
        {
            purged(after) && before.files == after.files
        }
        Op::DeleteNow | Op::DeletePermanently if before.removed.is_some() => {
            purge_done(op == Op::DeletePermanently)
        }
        Op::LateSync if pending => purge_done(false),
        Op::Sync if before.due => purge_done(false),
        Op::Sync | Op::LateSync if waited => purge_done(false),
        // Every folder a quit left renamed has its name back.
        Op::Restore if pending => {
            let renamed = |name: &String| {
                let folder = name.split('/').next().unwrap();
                before.set_aside.iter().any(|rename| rename.to == folder)
            };
            after.course.is_some()
                && after.removed.is_none()
                && !after.files.keys().any(renamed)
                && before.files.len() == after.files.len()
        }
        Op::Restore if before.removed.is_some() => {
            after.course.is_some() && after.removed.is_none() && free
        }
        Op::Forget if purged(before) && !waited => after.removed.is_none() && free,
        // What isn't kept is in the Trash, or (the Trash failed) kept all the same.
        Op::RemoveSource => {
            let kept = before.trash_fails || before.put_back || before.removed.is_some_and(|r| r.1);
            let in_trash = |text: &&String| after.trash.contains(*text);
            !after.source && free && (kept || before.in_folders(false).iter().all(in_trash))
        }
        _ => true,
    }
}

// ----- the walk ---------------------------------------------------------------------------------

/// The states `op` takes `state` to: done, and quit at each of its steps.
fn after(place: &Place, state: &State, op: Op) -> Vec<(String, bool, State)> {
    let mut found = Vec::new();
    let trash_fails = state.view.trash_fails != (op == Op::TrashFails);
    for steps in 0.. {
        place.load(state);
        let quit = quits(steps, || {
            let app = place.open(trash_fails);
            op.run(place, &app);
        });
        // The next launch.
        drop(place.open(trash_fails));
        let view = &state.view;
        let kept =
            view.is(TombstoneState::Pending) && view.removed.is_some_and(|(_, keep, _)| keep);
        // (Where the Trash failed, the next launch gives the folders their names back.)
        let source_half_gone = op == Op::RemoveSource && quit && !kept && !trash_fails;
        let next = place.save(
            trash_fails,
            view.files_already_gone || source_half_gone,
            view.put_back || (op == Op::PutBack && !view.can_go_back.is_empty()),
        );
        let name = match quit {
            true => format!("{op:?}, quit at step {steps}"),
            false => format!("{op:?}"),
        };
        found.push((name, quit, next));
        if !quit {
            return found;
        }
    }
    unreachable!("an operation has an end")
}

#[test]
fn no_file_is_gone_for_good_unless_the_student_chose_it() {
    // (Creating and copying files is slow on the Windows runners.)
    const DEPTH: usize = if cfg!(windows) { 3 } else { 4 };
    let servers = tokio::runtime::Runtime::new().unwrap();
    let server = servers.block_on(canvas());
    let uri = server.uri();
    let first = Place::new(&uri).first_state();
    assert_eq!(first.view.files.len(), 2, "{:?}", first.view.files);

    let mut seen = HashSet::from([first.view.key()]);
    let mut level: Vec<(Vec<String>, State)> = vec![(Vec::new(), first)];
    let runs = AtomicU32::new(0);
    for depth in 1..=DEPTH {
        let work: Mutex<Vec<(&Vec<String>, &State, Op)>> = Mutex::new(
            level
                .iter()
                .flat_map(|(path, state)| OPS.map(|op| (path, state, op)))
                .collect(),
        );
        let next: Mutex<Vec<(Vec<String>, State)>> = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(|| {
                    let place = Place::new(&uri);
                    loop {
                        let Some((path, state, op)) = work.lock().unwrap().pop() else {
                            return;
                        };
                        for (name, quit, result) in after(&place, state, op) {
                            runs.fetch_add(1, Ordering::Relaxed);
                            let mut path = path.clone();
                            path.push(name);
                            if let Some(why) = broken(op, quit, &state.view, &result.view) {
                                panic!(
                                    "{why}\nafter: {}\nbefore: {:#?}\nafter: {:#?}",
                                    path.join(" → "),
                                    state.view,
                                    result.view
                                );
                            }
                            if depth < DEPTH {
                                next.lock().unwrap().push((path, result));
                            }
                        }
                    }
                });
            }
        });
        let mut found = next.into_inner().unwrap();
        // The same path for a state in every run.
        found.sort_by(|(a, _), (b, _)| a.cmp(b));
        found.retain(|(_, state)| seen.insert(state.view.key()));
        eprintln!(
            "{depth}: {} new states, {} runs",
            found.len(),
            runs.load(Ordering::Relaxed)
        );
        level = found;
    }
}
