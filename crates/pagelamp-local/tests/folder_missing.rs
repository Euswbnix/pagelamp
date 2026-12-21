//! Course folders that go missing, come back, are renamed or turn up elsewhere: a sync never
//! deletes what the student set, and text the AI app may not read doesn't open up because its
//! folder moved (design v0.3-course-calendar.md §5.1). Synthetic course content.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{Days, Local, NaiveDate, Utc};
use pagelamp_core::ai::MaterialSharing;
use pagelamp_core::calendar::legacy_calendar;
use pagelamp_core::ingest::Extractor;
use pagelamp_core::model::*;
use pagelamp_core::removal::{RemovalReason, TombstoneState};
use pagelamp_core::source::{ProgressFn, SyncProgress, no_progress};
use pagelamp_core::store::{REMEMBERED_FILES_KEY, Store};
use pagelamp_core::term::{CONFIRMED_DATES_KEY, COPIED_DATES_KEY};
use pagelamp_core::views::{self, AsOf};
use pagelamp_local::{FolderSyncReport, sync_folder};
use serde_json::json;

const SOURCE: &str = "folder:demo";

fn add_source(store: &Store) {
    store
        .upsert_source(&SourceRecord {
            id: SOURCE.into(),
            kind: SourceKind::Folder,
            label: "Courses".into(),
            config: json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
}

fn store() -> Store {
    let store = Store::open_in_memory().unwrap();
    add_source(&store);
    store
}

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn sync_with(store: &Store, root: &Path, progress: ProgressFn<'_>) -> FolderSyncReport {
    sync_folder(store, SOURCE, root, None, &Extractor::default(), progress).unwrap()
}

fn sync(store: &Store, root: &Path) -> FolderSyncReport {
    sync_with(store, root, &no_progress)
}

fn id(dir: &str) -> String {
    format!("{SOURCE}/course/{dir}")
}

fn date(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
}

/// For what only counts until a day.
fn in_days(days: u64) -> NaiveDate {
    Local::now().date_naive() + Days::new(days)
}

/// The course row, which must be there.
fn course(store: &Store, dir: &str) -> Course {
    store
        .get_course(&id(dir))
        .unwrap()
        .unwrap_or_else(|| panic!("{dir} has no row"))
}

fn exists(store: &Store, dir: &str) -> bool {
    store.get_course(&id(dir)).unwrap().is_some()
}

fn readable(store: &Store, dir: &str) -> bool {
    course(store, dir).ai_materials().is_readable()
}

fn move_dir(root: &Path, from: &str, to: &str) {
    let to = root.join(to);
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    fs::rename(root.join(from), to).unwrap();
}

/// Whether an AI app's search finds `word`.
fn ai_finds(store: &Store, word: &str) -> bool {
    !store.search_ai_readable(word, None, 10).unwrap().is_empty()
}

/// One warning that contains every one of `parts`.
#[track_caller]
fn assert_warns(report: &FolderSyncReport, parts: &[&str]) {
    assert!(
        report
            .warnings
            .iter()
            .any(|w| parts.iter().all(|part| w.contains(part))),
        "no warning with {parts:?}: {:?}",
        report.warnings
    );
}

fn add_calendar(store: &Store, course_id: &str, origin: &str, state: &str) {
    let fingerprint = if origin == "legacy" { "legacy" } else { "f" };
    let calendar = legacy_calendar(date("2026-09-08"), Some(date("2026-12-18")));
    let calendar = serde_json::to_string(&calendar).unwrap();
    store
        .conn()
        .execute(
            "INSERT INTO course_calendars
                 (course_id, origin, state, calendar_json, evidence_json, checks_json,
                  manifest_json, fingerprint, created_at, decided_at)
             VALUES (?1, ?2, ?3, ?4, '[]', '{}', '[]', ?5, '2026-09-09T00:00:00Z', NULL)",
            [course_id, origin, state, &calendar, fingerprint],
        )
        .unwrap();
}

fn calendar_states(store: &Store, course_id: &str) -> Vec<String> {
    let mut statement = store
        .conn()
        .prepare("SELECT state FROM course_calendars WHERE course_id = ?1 ORDER BY state")
        .unwrap();
    statement
        .query_map([course_id], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Everything a student can set for a course, as one comparable value.
fn student_values(store: &Store, dir: &str) -> serde_json::Value {
    let course_id = id(dir);
    let sources: Option<String> = store
        .conn()
        .query_row(
            "SELECT calendar_sources FROM courses WHERE id = ?1",
            [&course_id],
            |row| row.get(0),
        )
        .unwrap();
    json!({
        "settings": store.course_settings(&course_id).unwrap(),
        "snoozed": store.course_term_data(&course_id).unwrap().unwrap().removal_snoozed_until,
        "calendar_sources": sources,
        "calendars": calendar_states(store, &course_id),
    })
}

type Setter = fn(&Store, &str);

/// Every single thing a student can set, each on its own.
const SETTINGS: [(&str, Setter); 12] = [
    ("policy", |s, c| {
        s.set_course_policy(c, AiPolicy::Prohibited, None).unwrap()
    }),
    ("note", |s, c| {
        s.set_course_policy(c, AiPolicy::Unknown, Some("syllabus p. 2"))
            .unwrap()
    }),
    ("ai access", |s, c| {
        s.set_course_ai_access(c, false).unwrap()
    }),
    ("sharing", |s, c| {
        s.set_course_material_sharing(c, MaterialSharing::NotAllowed)
            .unwrap()
    }),
    ("hidden", |s, c| s.set_course_hidden(c, true).unwrap()),
    ("term start", |s, c| {
        s.set_course_term(c, Some(date("2026-09-08")), None)
            .unwrap()
    }),
    ("term end", |s, c| {
        s.set_course_term(c, None, Some(date("2026-12-18")))
            .unwrap()
    }),
    ("still taking it", |s, c| {
        s.set_keep_current_until(c, Some(in_days(90))).unwrap()
    }),
    ("not now", |s, c| {
        s.set_removal_snoozed_until(c, Some(in_days(30))).unwrap()
    }),
    ("calendar", |s, c| add_calendar(s, c, "user", "accepted")),
    ("calendar turned down", |s, c| {
        add_calendar(s, c, "scan", "dismissed")
    }),
    ("calendar sources", |s, c| {
        s.conn()
            .execute(
                "UPDATE courses SET calendar_sources = '{\"include\":[],\"exclude\":[]}'
                 WHERE id = ?1",
                [c],
            )
            .unwrap();
    }),
];

#[test]
fn a_course_whose_folder_is_gone_keeps_whatever_the_student_set() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Courses");
    let store = store();
    let dirs: Vec<String> = (0..SETTINGS.len())
        .map(|n| format!("DEMO{} Course", 101 + n))
        .collect();
    for dir in &dirs {
        write(
            &root,
            &format!("{dir}/Week 1/notes.txt"),
            &format!("{dir} gammaword"),
        );
    }
    write(&root, "DEM212 Plain/notes.txt", "nothing set here");
    write(&root, "DEM301 Stays/notes.txt", "this folder stays");
    sync(&store, &root);
    for (dir, (_, set)) in dirs.iter().zip(SETTINGS) {
        set(&store, &id(dir));
    }
    let before: Vec<_> = dirs.iter().map(|d| student_values(&store, d)).collect();

    for dir in dirs.iter().map(String::as_str).chain(["DEM212 Plain"]) {
        move_dir(
            temp.path(),
            &format!("Courses/{dir}"),
            &format!("away/{dir}"),
        );
    }
    let report = sync(&store, &root);
    assert_eq!(report.courses, 1);
    for (dir, (name, _)) in dirs.iter().zip(SETTINGS) {
        assert!(exists(&store, dir), "{name}: the course was deleted");
        assert!(!course(&store, dir).enrollment_active, "{name}: not found");
        assert!(store.list_materials(&id(dir)).unwrap().is_empty());
        assert!(store.list_modules(&id(dir)).unwrap().is_empty());
    }
    assert!(store.search("gammaword", None, 10).unwrap().is_empty());
    assert!(!exists(&store, "DEM212 Plain"), "nothing was set: pruned");
    assert!(course(&store, "DEM301 Stays").enrollment_active);
    assert_warns(&report, &["DEMO101 Course", "settings"]);

    // Said once, not at every sync; the rows stay.
    let report = sync(&store, &root);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    for dir in &dirs {
        move_dir(
            temp.path(),
            &format!("away/{dir}"),
            &format!("Courses/{dir}"),
        );
    }
    sync(&store, &root);
    for ((dir, (name, _)), before) in dirs.iter().zip(SETTINGS).zip(before) {
        assert_eq!(student_values(&store, dir), before, "{name}");
        assert!(course(&store, dir).enrollment_active, "{name}");
        assert_eq!(store.list_materials(&id(dir)).unwrap().len(), 1, "{name}");
    }
    assert!(!store.search("gammaword", None, 20).unwrap().is_empty());
}

#[test]
fn the_dates_records_of_a_missing_course_stay() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path().join("Courses"), store());
    write(&root, "DEMO101 Intro/notes.txt", "one");
    write(&root, "DEM212 Methods/notes.txt", "two");
    sync(&store, &root);
    let (gone, here) = (id("DEMO101 Intro"), id("DEM212 Methods"));
    store
        .set_course_term(&gone, Some(date("2026-09-08")), None)
        .unwrap();
    store
        .set_setting(CONFIRMED_DATES_KEY, &BTreeSet::from([&gone]))
        .unwrap();
    store
        .set_setting(COPIED_DATES_KEY, &BTreeMap::from([(&gone, &here)]))
        .unwrap();
    move_dir(temp.path(), "Courses/DEMO101 Intro", "away");
    sync(&store, &root);
    assert_eq!(
        store
            .setting::<BTreeSet<String>>(CONFIRMED_DATES_KEY)
            .unwrap(),
        Some(BTreeSet::from([gone.clone()]))
    );
    assert_eq!(
        store
            .setting::<BTreeMap<String, String>>(COPIED_DATES_KEY)
            .unwrap(),
        Some(BTreeMap::from([(gone, here)]))
    );
}

/// The week view says why nothing is there, not that the course is over or hasn't started.
#[test]
fn the_week_of_a_missing_course_says_that_its_folder_is_missing() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/Week 1/notes.txt", "one");
    write(root, "DEM212 Methods/notes.txt", "two");
    sync(&store, root);
    let gone = id("DEMO101 Intro");
    store
        .set_course_term(&gone, Some(Local::now().date_naive()), None)
        .unwrap();
    fs::remove_dir_all(root.join("DEMO101 Intro")).unwrap();
    sync(&store, root);
    for week in [None, Some(1)] {
        let view = views::week_materials(&store, &gone, week, false, AsOf::now_local()).unwrap();
        let note = view.note.unwrap();
        assert!(note.contains("folder can't be found right now"), "{note}");
    }
}

/// The student paid for what an AI read, and it can't be made again for nothing: a proposal of
/// one that waits keeps the course, through the folder's return until the student decides. What
/// the scan proposes is found again, and one that was settled asks nothing any more.
#[test]
fn a_waiting_proposal_of_an_ai_keeps_a_course_whose_folder_is_gone() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path().join("Courses"), store());
    let kept = ["DEMO101 By a model", "DEMO102 By the AI app"];
    let pruned = ["DEMO103 By the scan", "DEMO104 Settled"];
    for dir in kept.into_iter().chain(pruned).chain(["DEM212 Methods"]) {
        write(&root, &format!("{dir}/notes.txt"), dir);
    }
    sync(&store, &root);
    add_calendar(&store, &id(kept[0]), "ai", "proposed");
    add_calendar(&store, &id(kept[1]), "ai_app", "proposed");
    add_calendar(&store, &id(pruned[0]), "scan", "proposed");
    add_calendar(&store, &id(pruned[1]), "ai", "superseded");
    let waiting = |dir: &str| {
        let proposals = store.calendar_proposals(&id(dir)).unwrap();
        proposals.iter().map(|row| row.id).collect::<Vec<_>>()
    };
    let before = kept.map(waiting);
    assert!(before.iter().all(|ids| ids.len() == 1));
    let moves = |from: &str, to: &str, dirs: &[&str]| {
        for dir in dirs {
            move_dir(
                temp.path(),
                &format!("{from}/{dir}"),
                &format!("{to}/{dir}"),
            );
        }
    };

    moves("Courses", "away", &[kept, pruned].concat());
    for _ in 0..2 {
        sync(&store, &root);
        for dir in kept {
            assert!(course(&store, dir).folder_not_found(), "{dir}");
        }
        assert_eq!(kept.map(waiting), before);
    }
    for dir in pruned {
        assert!(!exists(&store, dir), "{dir}");
    }

    moves("away", "Courses", &kept);
    sync(&store, &root);
    for dir in kept {
        assert!(course(&store, dir).enrollment_active, "{dir}");
        assert_eq!(store.list_materials(&id(dir)).unwrap().len(), 1, "{dir}");
    }
    assert_eq!(kept.map(waiting), before);

    // Either answer is the student's, which keeps the course as it always did.
    let now = Utc::now();
    store
        .accept_calendar_proposal(before[0][0], None, now)
        .unwrap();
    store.dismiss_calendar_proposal(before[1][0], now).unwrap();
    moves("Courses", "away", &kept);
    sync(&store, &root);
    assert_eq!(calendar_states(&store, &id(kept[0])), ["accepted"]);
    assert_eq!(calendar_states(&store, &id(kept[1])), ["dismissed"]);
}

/// A kept course isn't a dead end: with its settings back at their defaults the next sync
/// deletes it.
#[test]
fn a_missing_course_without_settings_any_more_is_pruned() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/notes.txt", "one");
    write(root, "DEM212 Methods/notes.txt", "two");
    sync(&store, root);
    let gone = id("DEMO101 Intro");
    store
        .set_course_policy(&gone, AiPolicy::LearningAid, Some("p. 2"))
        .unwrap();
    fs::remove_dir_all(root.join("DEMO101 Intro")).unwrap();
    sync(&store, root);
    assert!(exists(&store, "DEMO101 Intro"));
    store
        .set_course_policy(&gone, AiPolicy::Unknown, None)
        .unwrap();
    sync(&store, root);
    assert!(!exists(&store, "DEMO101 Intro"));
}

/// What has no effect any more keeps no course: a day that has passed, and the calendar the
/// upgrade from 0.1 made of dates the student has cleared since.
#[test]
fn settings_that_ran_out_keep_no_course() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    let passed = Local::now().date_naive() - Days::new(1);
    let dirs = ["DEMO101 Kept", "DEMO102 Not now", "DEMO103 Old dates"];
    for dir in dirs.into_iter().chain(["DEM212 Methods"]) {
        write(root, &format!("{dir}/notes.txt"), dir);
    }
    sync(&store, root);
    store
        .set_keep_current_until(&id(dirs[0]), Some(in_days(0)))
        .unwrap();
    store
        .set_removal_snoozed_until(&id(dirs[1]), Some(in_days(0)))
        .unwrap();
    add_calendar(&store, &id(dirs[2]), "legacy", "accepted");
    store
        .set_course_term(&id(dirs[2]), Some(date("2026-09-08")), None)
        .unwrap();
    for dir in dirs {
        fs::remove_dir_all(root.join(dir)).unwrap();
    }
    sync(&store, root);
    assert!(
        dirs.iter().all(|dir| exists(&store, dir)),
        "today still counts, and so do the dates"
    );

    store
        .set_keep_current_until(&id(dirs[0]), Some(passed))
        .unwrap();
    store
        .set_removal_snoozed_until(&id(dirs[1]), Some(passed))
        .unwrap();
    store.set_course_term(&id(dirs[2]), None, None).unwrap();
    assert_eq!(calendar_states(&store, &id(dirs[2])), ["accepted"]);
    sync(&store, root);
    for dir in dirs {
        assert!(!exists(&store, dir), "{dir}");
    }
}

/// A mount point without its disk, or a cloud folder being rebuilt.
#[test]
fn a_folder_that_lists_no_course_at_all_deletes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path().join("Courses"), store());
    write(&root, "DEMO101 Intro/notes.txt", "one gammaword");
    write(&root, "DEM212 Methods/notes.txt", "two gammaword");
    sync(&store, &root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    fs::rename(&root, temp.path().join("disk")).unwrap();
    // What a system leaves in such a folder isn't a course.
    write(&root, ".DS_Store", "junk");
    write(&root, "Icon.txt", "a file, not a folder");
    for _ in 0..2 {
        let report = sync(&store, &root);
        assert_eq!(report.courses, 0);
        assert_warns(&report, &["no course folders", "nothing was removed"]);
    }
    for dir in ["DEMO101 Intro", "DEM212 Methods"] {
        assert!(course(&store, dir).enrollment_active, "{dir}");
        assert_eq!(store.list_materials(&id(dir)).unwrap().len(), 1, "{dir}");
    }
    assert_eq!(store.search("gammaword", None, 10).unwrap().len(), 2);

    // A source that never had a course has nothing to lose, and nothing to say.
    let empty = self::store();
    assert!(sync(&empty, &root).warnings.is_empty());
}

#[cfg(unix)]
#[test]
fn a_link_in_the_folder_is_named_and_not_followed() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path().join("Courses"), store());
    write(&root, "DEMO101 Intro/notes.txt", "one gammaword");
    write(&root, "DEM212 Methods/notes.txt", "two");
    write(&root, "readme.txt", "not a course");
    sync(&store, &root);
    store
        .set_course_policy(&id("DEMO101 Intro"), AiPolicy::Prohibited, None)
        .unwrap();
    // The student moves the folder to another disk and leaves a link in its place.
    let elsewhere = temp.path().join("Big disk/DEMO101 Intro");
    move_dir(
        temp.path(),
        "Courses/DEMO101 Intro",
        "Big disk/DEMO101 Intro",
    );
    symlink(&elsewhere, root.join("DEMO101 Intro")).unwrap();
    // A link to the folder itself (a loop), one that leads nowhere, one to a file.
    symlink(&root, root.join("Everything")).unwrap();
    symlink(temp.path().join("nowhere"), root.join("DEMO909 Gone")).unwrap();
    symlink(root.join("readme.txt"), root.join("link.txt")).unwrap();

    let report = sync(&store, &root);
    for name in ["DEMO101 Intro", "Everything", "DEMO909 Gone"] {
        assert_warns(&report, &[name, "link"]);
    }
    assert!(
        !report.warnings.iter().any(|w| w.contains("link.txt")),
        "{:?}",
        report.warnings
    );
    assert!(
        !report
            .warnings
            .iter()
            .any(|w| w.contains(&*temp.path().to_string_lossy())),
        "no path: {:?}",
        report.warnings
    );
    assert_eq!(report.courses, 1);
    assert_eq!(
        course(&store, "DEMO101 Intro").ai_policy,
        AiPolicy::Prohibited
    );
    assert!(store.search("gammaword", None, 10).unwrap().is_empty());

    // The folder comes back in place of the link.
    fs::remove_file(root.join("DEMO101 Intro")).unwrap();
    fs::rename(&elsewhere, root.join("DEMO101 Intro")).unwrap();
    sync(&store, &root);
    assert!(course(&store, "DEMO101 Intro").enrollment_active);
    assert!(!readable(&store, "DEMO101 Intro"));
}

/// Sets something in every table and settings record that holds a course id.
fn fill_course(store: &Store, dir: &str, other: &str) {
    let course_id = id(dir);
    let file = format!("{SOURCE}/file/{dir}/Week 1/notes.txt");
    let module = format!("{SOURCE}/module/{dir}/Week 1");
    store
        .set_course_policy(&course_id, AiPolicy::Prohibited, Some("syllabus p. 2"))
        .unwrap();
    store
        .set_course_material_sharing(&course_id, MaterialSharing::NotAllowed)
        .unwrap();
    store
        .set_course_term(
            &course_id,
            Some(date("2026-09-08")),
            Some(date("2026-12-18")),
        )
        .unwrap();
    store
        .set_keep_current_until(&course_id, Some(in_days(90)))
        .unwrap();
    store
        .set_removal_snoozed_until(&course_id, Some(in_days(30)))
        .unwrap();
    add_calendar(store, &course_id, "user", "accepted");
    let conn = store.conn();
    conn.execute(
        "UPDATE course_calendars SET evidence_json = ?2, manifest_json = ?3, checks_json = ?4
         WHERE course_id = ?1",
        [
            &course_id,
            &json!([{ "material_id": file, "quote": "classes start" }]).to_string(),
            &json!([{ "material_id": file, "content_hash": "h", "chunk_ords": [0] }]).to_string(),
            &json!({
                "conflicts": [{ "options": [{ "evidence": [{ "material_id": file }] }] }],
                "not_shown": [{ "evidence": [{ "material_id": file, "quote": "Week 8" }] }],
            })
            .to_string(),
        ],
    )
    .unwrap();
    conn.execute(
        "UPDATE courses SET calendar_sources = ?2 WHERE id = ?1",
        [
            &course_id,
            &json!({ "include": [file], "exclude": [] }).to_string(),
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO generations (id, feature, course_id, backend, model, status, created_at,
                                  prompt_version, output_json, summary_json)
         VALUES ('g1', 'explain', ?1, 'demo', 'demo', 'accepted', '2026-10-01T00:00:00Z', 1,
                 ?2, ?3)",
        [
            &course_id,
            &json!({ "sources": [file] }).to_string(),
            &json!({ "modules": [module] }).to_string(),
        ],
    )
    .unwrap();
    store
        .upsert_source(&SourceRecord {
            id: "ical:demo".into(),
            kind: SourceKind::Ical,
            label: "Feed".into(),
            config: json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    conn.execute(
        "INSERT INTO events (id, source_id, course_id, kind, title, due_at, updated_at)
         VALUES ('ical:demo/event/1', 'ical:demo', ?1, 'assignment_due', 'Essay',
                 '2026-12-20T00:00:00Z', '2026-10-01T00:00:00Z')",
        [&course_id],
    )
    .unwrap();
    store
        .save_study_plan(&StudyPlan {
            horizon_start: date("2026-12-18"),
            horizon_end: date("2026-12-25"),
            items: vec![StudyPlanItem {
                date: date("2026-12-19"),
                course_id: Some(course_id.clone()),
                title: "Read week 1".into(),
                description: None,
                material_ids: vec![file],
                minutes: Some(30),
                done: false,
            }],
            notes: None,
        })
        .unwrap();
    store
        .set_setting(CONFIRMED_DATES_KEY, &BTreeSet::from([&course_id]))
        .unwrap();
    store
        .set_setting(
            COPIED_DATES_KEY,
            &BTreeMap::from([(&course_id, &id(other)), (&id(other), &course_id)]),
        )
        .unwrap();
    store
        .set_setting(
            "lifecycle.banner_snoozed",
            &json!({ "until": "2027-01-15", "courses": [course_id] }),
        )
        .unwrap();
    // Closed text: this course's own record, and another one that names it, also once removed.
    let closers = BTreeMap::from([(course_id.as_str(), dir)]);
    store.close_for_text_of(&id(other), &closers).unwrap();
    store.set_course_ai_access(&id(other), true).unwrap();
    store
        .remove_course(&id(other), RemovalReason::Other, true, false, Utc::now())
        .unwrap();
}

/// Every text cell of the database that still holds `needle`.
fn cells_with(store: &Store, needle: &str) -> Vec<String> {
    let names = |sql: &str, column: usize| -> Vec<String> {
        let mut statement = store.conn().prepare(sql).unwrap();
        statement
            .query_map([], |row| row.get(column))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let mut found = Vec::new();
    for table in names(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '%fts%'",
        0,
    ) {
        for column in names(&format!("PRAGMA table_info({table})"), 1) {
            let n: i64 = store
                .conn()
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE instr({column}, ?1) > 0"),
                    [needle],
                    |row| row.get(0),
                )
                .unwrap();
            if n > 0 {
                found.push(format!("{table}.{column}"));
            }
        }
    }
    found
}

#[test]
fn a_renamed_folder_keeps_everything_set_for_the_course() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/Week 1/notes.txt", "one gammaword");
    write(root, "DEM212 Methods/notes.txt", "two");
    sync(&store, root);
    fill_course(&store, "DEMO101 Intro", "DEM212 Methods");
    let before = student_values(&store, "DEMO101 Intro");
    // The test sees every place: the old name is in each table and record that holds ids.
    let places = cells_with(&store, "DEMO101 Intro");
    for place in [
        "courses.id",
        "courses.calendar_sources",
        "course_calendars.course_id",
        "course_calendars.checks_json",
        "course_calendars.evidence_json",
        "course_calendars.manifest_json",
        "generations.course_id",
        "generations.output_json",
        "generations.summary_json",
        "events.course_id",
        "study_plans.plan_json",
        "settings.value",
        "course_tombstones.settings_json",
    ] {
        assert!(places.iter().any(|p| p == place), "{place}: {places:?}");
    }

    move_dir(root, "DEMO101 Intro", "Demo 101 (biology)");
    let report = sync(&store, root);
    assert_warns(
        &report,
        &["DEMO101 Intro", "Demo 101 (biology)", "settings"],
    );
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(!exists(&store, "DEMO101 Intro"));
    let before = before
        .to_string()
        .replace("DEMO101 Intro", "Demo 101 (biology)");
    assert_eq!(
        student_values(&store, "Demo 101 (biology)").to_string(),
        before
    );
    let row = course(&store, "Demo 101 (biology)");
    assert_eq!(row.external_id, "Demo 101 (biology)");
    assert!(row.enrollment_active);
    assert_eq!(store.list_materials(&row.id).unwrap().len(), 1);
    assert_eq!(store.search("gammaword", None, 10).unwrap().len(), 1);
    assert_eq!(
        cells_with(&store, "DEMO101 Intro"),
        Vec::<String>::new(),
        "the old name is nowhere"
    );
    let renamed = cells_with(&store, "Demo 101 (biology)");
    for place in places {
        assert!(renamed.contains(&place), "{place}: {renamed:?}");
    }
}

#[test]
fn a_rename_is_recognised_by_the_code_in_course_toml_or_by_the_files() {
    // By the code course.toml gives, whatever the folder is called.
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "Biology/course.toml", "code = \"DEMO101\"\n");
    write(root, "Biology/notes.txt", "one");
    sync(&store, root);
    store
        .set_course_policy(&id("Biology"), AiPolicy::LearningAid, None)
        .unwrap();
    move_dir(root, "Biology", "Intro to life");
    write(root, "Intro to life/notes.txt", "rewritten meanwhile");
    sync(&store, root);
    assert_eq!(
        course(&store, "Intro to life").ai_policy,
        AiPolicy::LearningAid
    );
    assert!(!exists(&store, "Biology"));

    // By most of its files, when neither name has a code.
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), self::store());
    write(root, "Biology/Week 1/a.txt", "cells");
    write(root, "Biology/Week 2/b.txt", "leaves");
    write(root, "Biology/c.txt", "roots");
    sync(&store, root);
    store
        .set_course_policy(&id("Biology"), AiPolicy::LearningAid, None)
        .unwrap();
    move_dir(root, "Biology", "Life science");
    write(root, "Life science/c.txt", "roots, rewritten");
    sync(&store, root);
    assert_eq!(
        course(&store, "Life science").ai_policy,
        AiPolicy::LearningAid
    );
    assert!(!exists(&store, "Biology"));
}

/// A course whose files no sync has read yet (it was stopped, or they couldn't be read) is known
/// by their places and times.
#[test]
fn a_rename_is_recognised_before_any_file_was_read() {
    for (name, same_files) in [("renamed", true), ("another course", false)] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        // A handout it shares with a course that was read is no sign against it.
        write(root, "Zoology/handout.txt", "leaves");
        sync(&store, root);
        write(root, "Biology/Week 1/a.txt", "cells gammaword");
        write(root, "Biology/Week 2/b.txt", "leaves");
        stopped_sync(&store, root);
        assert!(store.course_file_hashes(&id("Biology")).unwrap().is_empty());
        store
            .set_course_policy(&id("Biology"), AiPolicy::Prohibited, None)
            .unwrap();
        move_dir(root, "Biology", "Life science");
        if !same_files {
            let long_ago = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
            for file in ["a", "b"] {
                let week = if file == "a" { 1 } else { 2 };
                let path = root.join(format!("Life science/Week {week}/{file}.txt"));
                let file = fs::File::options().write(true).open(path).unwrap();
                file.set_modified(long_ago).unwrap();
            }
        }
        sync(&store, root);
        assert_eq!(exists(&store, "Biology"), !same_files, "{name}");
        assert_eq!(readable(&store, "Life science"), !same_files, "{name}");
        assert_eq!(ai_finds(&store, "gammaword"), !same_files, "{name}");
    }
}

#[test]
fn a_hidden_course_is_still_hidden_after_a_rename_and_the_sync_says_so() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/notes.txt", "one");
    sync(&store, root);
    store.set_course_hidden(&id("DEMO101 Intro"), true).unwrap();
    move_dir(root, "DEMO101 Intro", "DEMO101 Biology");
    let report = sync(&store, root);
    assert!(course(&store, "DEMO101 Biology").hidden);
    assert_warns(&report, &["DEMO101 Biology", "hidden"]);
}

#[test]
fn nothing_is_guessed_when_a_rename_is_not_clear() {
    let sure = |store: &Store, dir: &str| {
        store
            .set_course_policy(&id(dir), AiPolicy::LearningAid, None)
            .unwrap();
    };
    let untouched = |store: &Store, old: &[&str], new: &[&str]| {
        for dir in old {
            assert_eq!(course(store, dir).ai_policy, AiPolicy::LearningAid, "{dir}");
            assert!(!course(store, dir).enrollment_active, "{dir}");
        }
        for dir in new {
            assert_eq!(course(store, dir).ai_policy, AiPolicy::Unknown, "{dir}");
            assert!(course(store, dir).enrollment_active, "{dir}");
        }
    };

    // One gone, one new, but another course.
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "cells");
    write(root, "DEMO101 Intro/b.txt", "leaves");
    sync(&store, root);
    sure(&store, "DEMO101 Intro");
    fs::remove_dir_all(root.join("DEMO101 Intro")).unwrap();
    write(root, "DEM212 Methods/a.txt", "cells");
    write(root, "DEM212 Methods/b.txt", "sampling");
    sync(&store, root);
    untouched(&store, &["DEMO101 Intro"], &["DEM212 Methods"]);

    // Two gone with the same code, one new.
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), self::store());
    write(root, "DEMO101 Lectures/a.txt", "cells");
    write(root, "DEMO101 Labs/a.txt", "leaves");
    sync(&store, root);
    sure(&store, "DEMO101 Lectures");
    sure(&store, "DEMO101 Labs");
    fs::remove_dir_all(root.join("DEMO101 Labs")).unwrap();
    move_dir(root, "DEMO101 Lectures", "DEMO101 Everything");
    sync(&store, root);
    untouched(
        &store,
        &["DEMO101 Lectures", "DEMO101 Labs"],
        &["DEMO101 Everything"],
    );

    // One gone, two new with the same code.
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), self::store());
    write(root, "DEMO101 Intro/a.txt", "cells");
    sync(&store, root);
    sure(&store, "DEMO101 Intro");
    move_dir(root, "DEMO101 Intro", "DEMO101 Lectures");
    write(root, "DEMO101 Labs/b.txt", "leaves");
    sync(&store, root);
    untouched(
        &store,
        &["DEMO101 Intro"],
        &["DEMO101 Lectures", "DEMO101 Labs"],
    );

    // A course that has been missing for a while doesn't pass its settings to this year's.
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), self::store());
    write(root, "DEMO101 2025/a.txt", "cells");
    write(root, "DEM212 Methods/a.txt", "sampling");
    sync(&store, root);
    sure(&store, "DEMO101 2025");
    fs::remove_dir_all(root.join("DEMO101 2025")).unwrap();
    sync(&store, root);
    write(root, "DEMO101 2026/a.txt", "cells, new edition");
    sync(&store, root);
    untouched(&store, &["DEMO101 2025"], &["DEMO101 2026"]);

    // Two courses with the code are missing, one of them since now: which one is it?
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), self::store());
    write(root, "DEMO101 2025/a.txt", "cells");
    write(root, "DEMO101 2026/a.txt", "leaves");
    sync(&store, root);
    sure(&store, "DEMO101 2025");
    sure(&store, "DEMO101 2026");
    fs::remove_dir_all(root.join("DEMO101 2025")).unwrap();
    sync(&store, root);
    fs::remove_dir_all(root.join("DEMO101 2026")).unwrap();
    write(root, "DEMO101 again/a.txt", "something else");
    sync(&store, root);
    untouched(
        &store,
        &["DEMO101 2025", "DEMO101 2026"],
        &["DEMO101 again"],
    );
}

/// "DEMO101" may not be read, "DEMO101 new" may; the student gives the first another name and
/// its old name to the second. One course is gone, one folder is new, with the same code: but
/// the new folder holds the closed course's files, so the open course's settings don't go there.
#[test]
fn courses_that_trade_names_open_nothing() {
    for edited in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        write(root, "DEMO101/a.txt", "one gammaword");
        write(root, "DEMO101/b.txt", "two gammaword");
        write(root, "DEMO101 new/c.txt", "three");
        sync(&store, root);
        store
            .set_course_policy(&id("DEMO101"), AiPolicy::Prohibited, None)
            .unwrap();
        store
            .set_course_policy(&id("DEMO101 new"), AiPolicy::LearningAid, None)
            .unwrap();
        move_dir(root, "DEMO101", "DEMO101 2025");
        move_dir(root, "DEMO101 new", "DEMO101");
        if edited {
            write(root, "DEMO101 2025/a.txt", "one gammaword, edited");
        }
        for _ in 0..2 {
            sync(&store, root);
            assert_eq!(
                course(&store, "DEMO101 2025").ai_policy,
                AiPolicy::Unknown,
                "not a rename"
            );
            assert!(!readable(&store, "DEMO101 2025"));
            assert!(!ai_finds(&store, "gammaword"));
            let open = course(&store, "DEMO101 new");
            assert_eq!(open.ai_policy, AiPolicy::LearningAid);
            assert!(!open.enrollment_active);
        }
    }
}

/// The code says which course a folder is only if no other course has it, there or removed.
#[test]
fn a_code_that_another_course_has_too_is_no_proof_of_a_rename() {
    for removed in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        write(root, "DEMO101 Lectures/a.txt", "cells");
        write(root, "DEMO101 Labs/b.txt", "leaves");
        sync(&store, root);
        store
            .set_course_policy(&id("DEMO101 Labs"), AiPolicy::LearningAid, None)
            .unwrap();
        if removed {
            let other = id("DEMO101 Lectures");
            store
                .remove_course(&other, RemovalReason::Other, true, false, Utc::now())
                .unwrap();
            store.purge_course(&other, Utc::now(), false).unwrap();
        }
        fs::remove_dir_all(root.join("DEMO101 Labs")).unwrap();
        write(root, "DEMO101 Seminar/c.txt", "something else");
        sync(&store, root);
        assert_eq!(
            course(&store, "DEMO101 Seminar").ai_policy,
            AiPolicy::Unknown
        );
        assert!(!course(&store, "DEMO101 Labs").enrollment_active);
    }
}

/// Nor when the folder holds another course's files.
#[test]
fn a_folder_with_another_course_s_files_is_not_the_course_its_code_names() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "Biology/a.txt", "cells");
    write(root, "Biology/b.txt", "leaves");
    write(root, "DEM212 Methods/rules.txt", "the same handout");
    write(root, "DEM212 Methods/c.txt", "sampling");
    sync(&store, root);
    store
        .set_course_policy(&id("DEM212 Methods"), AiPolicy::LearningAid, None)
        .unwrap();
    fs::remove_dir_all(root.join("DEM212 Methods")).unwrap();
    write(root, "DEM212 Biology/a.txt", "cells");
    write(root, "DEM212 Biology/b.txt", "leaves");
    write(root, "DEM212 Biology/rules.txt", "the same handout");
    sync(&store, root);
    assert_eq!(
        course(&store, "DEM212 Biology").ai_policy,
        AiPolicy::Unknown
    );
    assert!(!course(&store, "DEM212 Methods").enrollment_active);
}

/// A rename says which course it is, not that everything in its folder is the course's own:
/// what is new there is looked at as closely as in a new folder, where a copy is enough.
#[test]
fn a_renamed_course_that_got_closed_text_is_closed() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    write(root, "DEMO101 Intro/b.txt", "two");
    write(root, "DEM212 Methods/c.txt", "three");
    write(root, "DEM212 Methods/handout.txt", "two");
    sync(&store, root);
    store
        .set_course_policy(&id("DEMO101 Intro"), AiPolicy::Prohibited, None)
        .unwrap();
    store
        .set_course_policy(&id("DEM212 Methods"), AiPolicy::LearningAid, None)
        .unwrap();
    // The handout it always had is its own under any name.
    move_dir(root, "DEM212 Methods", "DEM212 Statistics");
    sync(&store, root);
    assert!(readable(&store, "DEM212 Statistics"));
    move_dir(root, "DEM212 Statistics", "DEM212 Sampling");
    write(root, "DEM212 Sampling/a.txt", "one gammaword");
    let report = sync(&store, root);
    assert_eq!(
        course(&store, "DEM212 Sampling").ai_policy,
        AiPolicy::LearningAid,
        "the same course"
    );
    assert!(!readable(&store, "DEM212 Sampling"));
    assert_warns(&report, &["DEM212 Sampling", "DEMO101 Intro", "AI access"]);
}

/// On a disk that ignores case this is the same folder, and the course's ids don't change.
#[test]
fn a_folder_whose_name_only_changes_case_is_the_same_course() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 intro/notes.txt", "one gammaword");
    write(root, "dem212 methods/notes.txt", "two");
    write(root, "DEM301 Gone/notes.txt", "three");
    sync(&store, root);
    for dir in ["DEMO101 intro", "dem212 methods", "DEM301 Gone"] {
        store.set_course_ai_access(&id(dir), false).unwrap();
    }
    let before = student_values(&store, "DEMO101 intro");
    // Through another name: a direct rename does nothing on some disks.
    for (from, to) in [
        ("DEMO101 intro", "DEMO101 Intro"),
        ("dem212 methods", "DEM212 Methods"),
    ] {
        move_dir(root, from, "between");
        move_dir(root, "between", to);
    }
    fs::remove_dir_all(root.join("DEM301 Gone")).unwrap();
    for _ in 0..2 {
        let report = sync(&store, root);
        assert_eq!(report.courses, 2);
        assert!(
            !report.warnings.iter().any(|w| w.contains("Intro")),
            "the same folder: {:?}",
            report.warnings
        );
        let courses = store.list_all_courses().unwrap();
        assert_eq!(courses.len(), 3, "{courses:?}");
        assert_eq!(student_values(&store, "DEMO101 intro"), before);
        assert_eq!(
            course(&store, "DEMO101 intro").name,
            "DEMO101 Intro",
            "shown as the folder is called now"
        );
        assert!(course(&store, "DEMO101 intro").enrollment_active);
        assert!(!readable(&store, "dem212 methods"));
        assert_eq!(store.search("gammaword", None, 10).unwrap().len(), 1);
    }
}

/// The same name, with an accented letter as one character or as a letter and its accent: what a
/// folder copied from another computer or unpacked from an archive can have.
#[test]
fn a_folder_whose_name_only_changes_its_unicode_form_is_the_same_course() {
    let (one, two) = ("Th\u{e9}orie", "The\u{301}orie");
    assert_ne!(one, two);
    for (before, now) in [(one, two), (two, one)] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        write(root, &format!("{before}/notes.txt"), "one gammaword");
        write(root, "DEM212 Methods/notes.txt", "two");
        sync(&store, root);
        store.set_course_ai_access(&id(before), false).unwrap();
        move_dir(root, before, "between");
        move_dir(root, "between", now);
        // (With a new folder next to it nothing would be taken for a rename.)
        write(root, "DEM301 New/notes.txt", "three");
        let report = sync(&store, root);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.courses, 3);
        assert_eq!(store.list_all_courses().unwrap().len(), 3);
        assert!(course(&store, before).enrollment_active);
        assert!(!readable(&store, before));
    }
}

#[test]
fn a_removed_course_stays_removed_when_its_folder_only_changes_case() {
    for (before, now) in [
        ("DEMO101 intro", "DEMO101 Intro"),
        ("Th\u{e9}orie", "The\u{301}orie"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        write(root, &format!("{before}/notes.txt"), "one");
        write(root, "DEM212 Methods/notes.txt", "two");
        sync(&store, root);
        let removed = id(before);
        store
            .remove_course(&removed, RemovalReason::Other, true, false, Utc::now())
            .unwrap();
        store.purge_course(&removed, Utc::now(), false).unwrap();
        move_dir(root, before, "between");
        move_dir(root, "between", now);
        assert_eq!(sync(&store, root).courses, 1);
        assert_eq!(store.list_all_courses().unwrap().len(), 1);
    }
}

/// The ways a student keeps a course's text from the AI app.
const CLOSED: [(&str, Setter); 3] = [
    ("prohibited", |s, c| {
        s.set_course_policy(c, AiPolicy::Prohibited, None).unwrap()
    }),
    ("access off", |s, c| {
        s.set_course_ai_access(c, false).unwrap()
    }),
    ("hidden", |s, c| s.set_course_hidden(c, true).unwrap()),
];

#[test]
fn text_the_ai_app_may_not_read_stays_closed_when_its_folder_moves_into_another() {
    for (name, close) in CLOSED {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        write(root, "DEMO101 Intro/Week 1/a.txt", "one gammaword");
        write(root, "DEMO101 Intro/Week 2/b.txt", "two gammaword");
        write(root, "DEM212 Methods/notes.txt", "three");
        sync(&store, root);
        close(&store, &id("DEMO101 Intro"));
        let before = student_values(&store, "DEMO101 Intro");

        // Into a new folder: not a rename, and the folder it is in now starts closed.
        move_dir(root, "DEMO101 Intro", "Archive/DEMO101 Intro");
        let report = sync(&store, root);
        assert!(exists(&store, "DEMO101 Intro"), "{name}: not a rename");
        assert!(!readable(&store, "Archive"), "{name}");
        assert_warns(&report, &["Archive", "DEMO101 Intro", "AI access"]);
        assert!(
            store
                .search_ai_readable("gammaword", None, 10)
                .unwrap()
                .is_empty()
        );
        assert!(readable(&store, "DEM212 Methods"), "{name}");

        // Back where it was: everything as before, though "Archive" is still there.
        move_dir(root, "Archive/DEMO101 Intro", "DEMO101 Intro");
        sync(&store, root);
        assert_eq!(student_values(&store, "DEMO101 Intro"), before, "{name}");
        assert!(course(&store, "DEMO101 Intro").enrollment_active);
        assert!(
            store
                .search_ai_readable("gammaword", None, 10)
                .unwrap()
                .is_empty(),
            "{name}"
        );
    }
}

/// Moved into a folder that has the course's own code: still a move. The course keeps its place,
/// for the day the folder moves back.
#[test]
fn a_course_moved_into_a_folder_of_the_same_code_is_not_renamed() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    sync(&store, root);
    store
        .set_course_policy(&id("DEMO101 Intro"), AiPolicy::Prohibited, Some("p. 2"))
        .unwrap();
    let before = student_values(&store, "DEMO101 Intro");
    move_dir(root, "DEMO101 Intro", "DEMO101 old/DEMO101 Intro");
    sync(&store, root);
    assert!(!course(&store, "DEMO101 Intro").enrollment_active);
    assert!(!readable(&store, "DEMO101 old"));
    move_dir(root, "DEMO101 old/DEMO101 Intro", "DEMO101 Intro");
    sync(&store, root);
    assert_eq!(student_values(&store, "DEMO101 Intro"), before);
    assert!(course(&store, "DEMO101 Intro").enrollment_active);
}

/// Only a part of the course moves out, into a folder of its own.
#[test]
fn a_new_folder_with_files_of_a_closed_course_that_is_still_there_starts_closed_too() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/notes.txt", "one");
    write(root, "DEMO101 Intro/Labs/lab 1.txt", "two gammaword");
    write(root, "DEM212 Methods/notes.txt", "three");
    sync(&store, root);
    store
        .set_course_policy(&id("DEMO101 Intro"), AiPolicy::Prohibited, None)
        .unwrap();
    move_dir(root, "DEMO101 Intro/Labs", "Labs");
    // A handout of both courses doesn't close a course that has been open all along.
    write(root, "DEM212 Methods/handout.txt", "one");
    let report = sync(&store, root);
    assert!(!readable(&store, "Labs"));
    assert_warns(&report, &["Labs", "DEMO101 Intro", "AI access"]);
    assert!(readable(&store, "DEM212 Methods"));
}

/// The student's choice about the new course stands: closing it is how it starts, not a rule
/// a sync enforces again and again. Also for files of that course that come later.
#[test]
fn a_student_who_opens_the_new_course_is_not_overruled() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    write(root, "DEMO101 Intro/b.txt", "two");
    write(root, "DEM212 Methods/c.txt", "three");
    sync(&store, root);
    for closed in ["DEMO101 Intro", "DEM212 Methods"] {
        store.set_course_ai_access(&id(closed), false).unwrap();
    }
    move_dir(root, "DEMO101 Intro/a.txt", "Archive/a.txt");
    sync(&store, root);
    assert!(!readable(&store, "Archive"));
    store.set_course_ai_access(&id("Archive"), true).unwrap();
    for content in ["something new", "something newer"] {
        write(root, "Archive/c.txt", content);
        let report = sync(&store, root);
        assert!(readable(&store, "Archive"), "{:?}", report.warnings);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    }
    move_dir(root, "DEMO101 Intro/b.txt", "Archive/b.txt");
    sync(&store, root);
    assert!(readable(&store, "Archive"));
    // Nobody asked the student about files of this one.
    move_dir(root, "DEM212 Methods/c.txt", "Archive/d.txt");
    let report = sync(&store, root);
    assert!(!readable(&store, "Archive"));
    assert_warns(&report, &["Archive", "\"DEM212 Methods\"", "AI access"]);
    assert!(!report.warnings[0].contains("DEMO101"), "{report:?}");
}

/// Nor while the sync that closed the course still runs, after one that was stopped, or after
/// its folder was away.
#[test]
fn a_student_who_opens_the_new_course_is_not_overruled_by_chance() {
    let closed_files = |root: &Path| {
        for name in ["a", "b", "c"] {
            write(root, &format!("DEMO101 Intro/{name}.txt"), name);
        }
    };
    for (case, stopped) in [("running", false), ("stopped", true)] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Courses");
        let db = temp.path().join("pagelamp.db");
        let store = Store::open(&db).unwrap();
        add_source(&store);
        closed_files(&root);
        sync(&store, &root);
        let closed = id("DEMO101 Intro");
        store.set_course_ai_access(&closed, false).unwrap();
        move_dir(&root, "DEMO101 Intro", "Archive/DEMO101 Intro");
        let cancel = pagelamp_core::source::CancelFlag::new();
        let extractor = Extractor::default().cancellable(cancel.clone());
        let opened = AtomicBool::new(false);
        let open = |event: SyncProgress| {
            if let SyncProgress::Step { message, .. } = &event
                && message == "Archive: indexing files"
                && !opened.swap(true, Ordering::Relaxed)
            {
                let student = Store::open(&db).unwrap();
                assert!(!readable(&student, "Archive"), "{case}");
                student.set_course_ai_access(&id("Archive"), true).unwrap();
                if stopped {
                    cancel.cancel();
                }
            }
        };
        let result = sync_folder(&store, SOURCE, &root, None, &extractor, &open);
        assert_eq!(result.is_err(), stopped, "{case}");
        assert!(opened.load(Ordering::Relaxed), "{case}");
        assert!(readable(&store, "Archive"), "{case}");
        let report = sync(&store, &root);
        assert!(readable(&store, "Archive"), "{case}");
        assert!(report.warnings.is_empty(), "{case}: {:?}", report.warnings);
    }

    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path().join("Courses"), store());
    closed_files(&root);
    write(&root, "DEM212 Methods/notes.txt", "two");
    sync(&store, &root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    move_dir(&root, "DEMO101 Intro", "Archive/DEMO101 Intro");
    sync(&store, &root);
    store.set_course_ai_access(&id("Archive"), true).unwrap();
    move_dir(temp.path(), "Courses/Archive", "away");
    sync(&store, &root);
    assert!(exists(&store, "Archive"), "the student opened it");
    move_dir(temp.path(), "away", "Courses/Archive");
    sync(&store, &root);
    assert!(readable(&store, "Archive"));
}

/// A course that only a sync closed is closed for the closed text in it, not for everything: what
/// the student put there from other courses closes nothing, there or back where it was.
#[test]
fn a_course_closed_by_a_sync_is_closed_for_the_closed_text_alone() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    write(root, "DEM212 Methods/b.txt", "two");
    write(root, "DEM301 Plain/c.txt", "three");
    let all = ["DEMO101 Intro", "DEM212 Methods", "DEM301 Plain"];
    sync(&store, root);
    store.set_course_ai_access(&id(all[0]), false).unwrap();
    for dir in all {
        move_dir(root, dir, &format!("Archive/{dir}"));
    }
    sync(&store, root);
    assert!(!readable(&store, "Archive"));
    assert!(exists(&store, all[0]));
    for dir in &all[1..] {
        assert!(!exists(&store, dir), "nothing was set for {dir}");
    }

    // A new course shares a file with one that was open all along, another with the closed one.
    write(root, "DEM410 New/b.txt", "two");
    write(root, "DEM411 New/a.txt", "one gammaword");
    let report = sync(&store, root);
    assert!(readable(&store, "DEM410 New"), "{:?}", report.warnings);
    assert!(!readable(&store, "DEM411 New"));
    assert_warns(&report, &["DEM411 New", "\"DEMO101 Intro\""]);

    // The move is undone.
    fs::remove_dir_all(root.join("DEM410 New")).unwrap();
    fs::remove_dir_all(root.join("DEM411 New")).unwrap();
    for dir in all {
        move_dir(root, &format!("Archive/{dir}"), dir);
    }
    fs::remove_dir_all(root.join("Archive")).unwrap();
    for _ in 0..2 {
        sync(&store, root);
        for dir in &all[1..] {
            assert!(readable(&store, dir), "{dir}");
        }
        assert!(!readable(&store, all[0]));
        assert!(!ai_finds(&store, "gammaword"));
        // The student set nothing for it, and its closed text is known by the course it is from.
        assert!(!exists(&store, "Archive"));
    }
}

/// Once the data of the closed course is deleted, only the course its files moved to knows that
/// they are closed text: it stays as long as that isn't known anywhere else.
#[test]
fn closed_text_is_known_after_the_course_it_is_from_was_deleted() {
    // Closed before the removal, or open until then.
    for closed in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path().join("Courses"), store());
        write(&root, "DEMO101 Intro/a.txt", "one gammaword");
        write(&root, "DEM212 Methods/b.txt", "two");
        write(&root, "Open/own.txt", "three");
        sync(&store, &root);
        let removed = id("DEMO101 Intro");
        store.set_course_ai_access(&removed, !closed).unwrap();
        store
            .remove_course(&removed, RemovalReason::Other, true, false, Utc::now())
            .unwrap();
        for dir in ["DEMO101 Intro", "DEM212 Methods"] {
            move_dir(&root, dir, &format!("Archive/{dir}"));
        }
        sync(&store, &root);
        assert!(!readable(&store, "Archive"));
        store.purge_course(&removed, Utc::now(), false).unwrap();

        // It is away for some syncs: kept, though the student set nothing for it.
        move_dir(temp.path(), "Courses/Archive", "away");
        for _ in 0..2 {
            sync(&store, &root);
            assert_eq!(exists(&store, "Archive"), closed);
        }
        // Its files turn up elsewhere, those of the open course first.
        move_dir(
            temp.path(),
            "away/DEM212 Methods/b.txt",
            "Courses/Open/b.txt",
        );
        sync(&store, &root);
        assert!(readable(&store, "Open"));
        move_dir(
            temp.path(),
            "away/DEMO101 Intro/a.txt",
            "Courses/Open/a.txt",
        );
        let report = sync(&store, &root);
        assert_eq!(readable(&store, "Open"), !closed);
        if closed {
            assert_warns(&report, &["Open", "\"Archive\"", "AI access"]);
            // Now "Open" knows it, and the other one has done its part.
            sync(&store, &root);
            assert!(!exists(&store, "Archive"));
            move_dir(&root, "Open/a.txt", "Fresh/a.txt");
            sync(&store, &root);
            assert!(!readable(&store, "Fresh"));
        }
        assert_eq!(ai_finds(&store, "gammaword"), !closed);
    }
}

fn remove(store: &Store, dir: &str) {
    store
        .remove_course(&id(dir), RemovalReason::Other, true, false, Utc::now())
        .unwrap();
}

/// "DEMO101 Intro" is closed, its files are in "Archive" now, and its data is deleted: only
/// "Archive" knows that they are closed text.
fn closed_text_in_archive(root: &Path) -> Store {
    let store = store();
    write(root, "DEMO101 Intro/f.txt", "one gammaword");
    write(root, "DEMO101 Intro/g.txt", "two deltaword");
    write(root, "DEM212 Methods/b.txt", "three");
    write(root, "Open/own.txt", "four");
    sync(&store, root);
    let closed = id("DEMO101 Intro");
    store.set_course_ai_access(&closed, false).unwrap();
    for dir in ["DEMO101 Intro", "DEM212 Methods"] {
        move_dir(root, dir, &format!("Archive/{dir}"));
    }
    sync(&store, root);
    remove(&store, "DEMO101 Intro");
    store.purge_course(&closed, Utc::now(), false).unwrap();
    sync(&store, root);
    assert!(store.closed_text(&id("Archive")).unwrap().closed_by_sync());
    store
}

/// Such a course is closed for that text alone then too.
#[test]
fn a_course_closed_by_a_sync_closes_nothing_else_after_the_other_one_was_deleted() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let store = closed_text_in_archive(root);
    write(root, "DEM410 New/b.txt", "three");
    write(root, "DEM411 New/f.txt", "one gammaword");
    let report = sync(&store, root);
    assert!(readable(&store, "DEM410 New"), "{:?}", report.warnings);
    assert!(!readable(&store, "DEM411 New"));
    // (And the sync says where the switch is.)
    let parts = ["DEM411 New", "\"Archive\"", "on the course's AI policy tab"];
    assert_warns(&report, &parts);
}

/// The student closes the course that alone knows the text, after one of those files left it:
/// the text stays known, wherever the file turns up, and when this course's data goes too.
#[test]
fn closed_text_stays_known_when_the_student_closes_the_course_that_knows_it() {
    let g = "Archive/DEMO101 Intro/g.txt";
    for how in ["hidden", "no AI", "off", "removed"] {
        let archive = id("Archive");
        let close = |store: &Store| match how {
            "hidden" => store.set_course_hidden(&archive, true).unwrap(),
            "off" => store.set_course_ai_access(&archive, false).unwrap(),
            "removed" => remove(store, "Archive"),
            _ => store
                .set_course_policy(&archive, AiPolicy::Prohibited, None)
                .unwrap(),
        };
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Courses");
        let store = closed_text_in_archive(&root);
        move_dir(temp.path(), &format!("Courses/{g}"), "g.txt");
        sync(&store, &root);
        close(&store);
        sync(&store, &root);
        move_dir(temp.path(), "g.txt", "Courses/Fresh/g.txt");
        let report = sync(&store, &root);
        assert!(!readable(&store, "Fresh"), "{how}");
        assert_warns(&report, &["Fresh", "\"Archive\""]);

        // Its data goes before another sync: the course it was closed for knows the text.
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let store = closed_text_in_archive(root);
        move_dir(root, g, "Fresh/g.txt");
        sync(&store, root);
        assert!(!readable(&store, "Fresh"));
        close(&store);
        if how != "removed" {
            remove(&store, "Archive");
        }
        store.purge_course(&archive, Utc::now(), false).unwrap();
        move_dir(root, "Fresh/g.txt", "Other/g.txt");
        sync(&store, root);
        assert!(!readable(&store, "Other"), "{how}");
        assert!(!ai_finds(&store, "deltaword"), "{how}");
    }
}

/// Removed, deleted and synced back: closed by a sync it stays closed, for the same reason, and
/// opened by the student it stays open.
#[test]
fn a_restored_course_is_closed_for_the_same_reason_or_stays_open() {
    for opened in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        write(root, "DEMO101 Intro/a.txt", "one gammaword");
        write(root, "DEMO101 Intro/b.txt", "two");
        sync(&store, root);
        store
            .set_course_ai_access(&id("DEMO101 Intro"), false)
            .unwrap();
        move_dir(root, "DEMO101 Intro/a.txt", "Labs/a.txt");
        sync(&store, root);
        let labs = id("Labs");
        if opened {
            store.set_course_ai_access(&labs, true).unwrap();
        }
        // What a sync did isn't something the student set.
        assert_eq!(store.course_settings(&labs).unwrap().customised(), opened);
        store
            .remove_course(&labs, RemovalReason::Other, true, false, Utc::now())
            .unwrap();
        store.purge_course(&labs, Utc::now(), false).unwrap();
        assert!(store.closed_text_record().unwrap().is_empty());
        store
            .set_tombstone_state(&labs, TombstoneState::Restoring)
            .unwrap();
        sync(&store, root);
        store.apply_restored_settings(&labs, Utc::now()).unwrap();
        assert_eq!(readable(&store, "Labs"), opened);
        let text = store.closed_text(&labs).unwrap();
        let closer = id("DEMO101 Intro");
        assert_eq!(text.closed_for.contains_key(&closer), !opened, "{text:?}");
        assert_eq!(text.allowed.contains(&closer), opened, "{text:?}");
        // Anything else of that course changes nothing.
        move_dir(root, "DEMO101 Intro/b.txt", "Labs/b.txt");
        sync(&store, root);
        assert_eq!(readable(&store, "Labs"), opened);
    }
}

/// A folder read before the closed course (by its name) holds only files the closed course got
/// since the last sync.
#[test]
fn a_copy_of_what_the_closed_course_just_got_is_known() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one");
    write(root, "Open/own.txt", "two");
    sync(&store, root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    write(root, "DEMO101 Intro/b.txt", "new gammaword");
    write(root, "A copy/b.txt", "new gammaword");
    let report = sync(&store, root);
    assert!(!readable(&store, "A copy"));
    assert_warns(&report, &["A copy", "DEMO101 Intro", "AI access"]);
    assert!(readable(&store, "Open"));
}

/// The student writes on a handout in the closed course: it didn't move to the course that has
/// the blank one. But a file whose place was taken by another one did.
#[test]
fn a_file_edited_in_the_closed_course_didnt_move() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/handout.txt", "one gammaword");
    write(root, "DEMO101 Intro/plan.txt", "two");
    write(root, "Open/own.txt", "three");
    sync(&store, root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    write(root, "Open/handout.txt", "one gammaword");
    sync(&store, root);
    write(root, "DEMO101 Intro/handout.txt", "one gammaword, my notes");
    for _ in 0..2 {
        let report = sync(&store, root);
        assert!(readable(&store, "Open"), "{:?}", report.warnings);
    }
    // From then on the blank one is the open course's own.
    fs::remove_file(root.join("DEMO101 Intro/handout.txt")).unwrap();
    sync(&store, root);
    assert!(readable(&store, "Open"));

    move_dir(root, "DEMO101 Intro/plan.txt", "Open/old plan.txt");
    write(root, "DEMO101 Intro/plan.txt", "the next plan");
    let report = sync(&store, root);
    assert!(!readable(&store, "Open"));
    assert_warns(&report, &["Open", "DEMO101 Intro", "AI access"]);
}

/// Nor did one the student writes on in the course that alone knows it as closed text.
#[test]
fn a_file_edited_in_a_course_closed_by_a_sync_didnt_move() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let store = closed_text_in_archive(root);
    write(root, "Open/f.txt", "one gammaword");
    sync(&store, root);
    assert!(readable(&store, "Open"), "a handout of both");
    let original = "Archive/DEMO101 Intro/f.txt";
    write(root, original, "one gammaword, my notes");
    for _ in 0..2 {
        let report = sync(&store, root);
        assert!(readable(&store, "Open"), "{:?}", report.warnings);
    }
}

/// A copy the open course was allowed to have stays one under its new name.
#[test]
fn a_copy_stays_a_copy_when_the_open_course_is_renamed() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    write(root, "DEM212 Methods/own.txt", "two");
    sync(&store, root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    write(root, "DEM212 Methods/copy.txt", "one gammaword");
    sync(&store, root);
    move_dir(root, "DEM212 Methods", "DEM212 Statistics");
    for _ in 0..2 {
        let report = sync(&store, root);
        assert!(!exists(&store, "DEM212 Methods"));
        assert!(
            readable(&store, "DEM212 Statistics"),
            "{:?}",
            report.warnings
        );
    }
    // It is still one: when the original goes, the text has moved after all.
    fs::remove_file(root.join("DEMO101 Intro/a.txt")).unwrap();
    sync(&store, root);
    assert!(!readable(&store, "DEM212 Statistics"));
}

/// A file that can't be read at the moment (a cloud file while offline) isn't gone.
#[cfg(unix)]
#[test]
fn a_copy_closes_nothing_while_the_original_cant_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    write(root, "Open/own.txt", "two");
    sync(&store, root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    write(root, "Open/copy.txt", "one gammaword");
    sync(&store, root);
    let file = root.join("DEMO101 Intro/a.txt");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&file).is_ok() {
        return; // This user reads everything (root).
    }
    for _ in 0..2 {
        sync(&store, root);
        assert!(readable(&store, "Open"));
    }
    // Gone, it is gone.
    fs::remove_file(&file).unwrap();
    sync(&store, root);
    assert!(!readable(&store, "Open"));
}

/// Files of two closed courses: the student is told of both, and opening the course is a
/// decision about both. The closed course can get another name meanwhile.
#[test]
fn a_course_closed_for_two_names_both_and_follows_their_names() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    for (dir, text) in [("DEMO101 Intro", "one"), ("DEM212 Methods", "two")] {
        write(root, &format!("{dir}/a.txt"), &format!("{text} gammaword"));
        write(root, &format!("{dir}/b.txt"), &format!("{text} more"));
        write(root, &format!("{dir}/c.txt"), &format!("{text} and more"));
    }
    sync(&store, root);
    for dir in ["DEMO101 Intro", "DEM212 Methods"] {
        store
            .set_course_policy(&id(dir), AiPolicy::Prohibited, None)
            .unwrap();
    }
    move_dir(root, "DEMO101 Intro/a.txt", "Labs/a.txt");
    sync(&store, root);
    // More closed text in a course a sync closed adds to the reason, without a word.
    move_dir(root, "DEM212 Methods/a.txt", "Labs/b.txt");
    let report = sync(&store, root);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    move_dir(root, "DEMO101 Intro", "DEMO101 Biology");
    sync(&store, root);
    let reasons = |store: &Store| -> Vec<String> {
        let text = store.closed_text(&id("Labs")).unwrap();
        text.closed_for.into_keys().collect()
    };
    assert_eq!(
        reasons(&store),
        [id("DEM212 Methods"), id("DEMO101 Biology")]
    );
    store.set_course_ai_access(&id("Labs"), true).unwrap();
    assert!(reasons(&store).is_empty());
    for dir in ["DEMO101 Biology", "DEM212 Methods"] {
        move_dir(root, &format!("{dir}/b.txt"), &format!("Labs/{dir}.txt"));
        sync(&store, root);
        assert!(readable(&store, "Labs"), "{dir}");
    }
}

/// The folder may be away for a while (several syncs) before it turns up inside another one,
/// also one that has been there all along.
#[test]
fn closed_text_is_still_known_after_several_syncs_and_in_a_course_that_exists() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path().join("Courses"), store());
    write(&root, "DEMO101 Intro/Week 1/a.txt", "one gammaword");
    write(&root, "Archive/old.txt", "from last year");
    sync(&store, &root);
    store
        .set_course_policy(&id("DEMO101 Intro"), AiPolicy::Prohibited, None)
        .unwrap();
    move_dir(temp.path(), "Courses/DEMO101 Intro", "away");
    sync(&store, &root);
    sync(&store, &root);
    assert!(readable(&store, "Archive"));
    move_dir(temp.path(), "away", "Courses/Archive/DEMO101 Intro");
    write(&root, "DEM212 New/copy.txt", "one gammaword");
    let report = sync(&store, &root);
    for dir in ["Archive", "DEM212 New"] {
        assert!(!readable(&store, dir), "{dir}");
        assert_warns(&report, &[dir, "DEMO101 Intro", "AI access"]);
    }
}

#[test]
fn files_of_a_missing_course_the_ai_app_may_read_close_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    write(root, "DEM212 Methods/empty.txt", "");
    write(root, "DEM212 Methods/b.txt", "two");
    write(root, "DEM301 Here/c.txt", "three");
    sync(&store, root);
    store
        .set_course_policy(&id("DEMO101 Intro"), AiPolicy::LearningAid, Some("p. 2"))
        .unwrap();
    store
        .set_course_ai_access(&id("DEM212 Methods"), false)
        .unwrap();
    move_dir(root, "DEMO101 Intro", "Archive/DEMO101 Intro");
    fs::remove_dir_all(root.join("DEM212 Methods")).unwrap();
    // Two empty files have the same content and nothing in common.
    write(root, "Archive/empty.txt", "");
    sync(&store, root);
    assert!(readable(&store, "Archive"));
    assert!(readable(&store, "DEM301 Here"));
}

/// A course that returns shares a file with one that is still missing: the file was its own
/// before, and the student let the AI app read it.
#[test]
fn a_returning_course_is_not_closed_by_a_file_it_always_had() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path().join("Courses"), store());
    for dir in ["DEMO101 Intro", "DEM212 Methods"] {
        write(&root, &format!("{dir}/rules.txt"), "the same handout");
        write(&root, &format!("{dir}/own.txt"), dir);
    }
    write(&root, "DEM301 Here/c.txt", "three");
    sync(&store, &root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    store
        .set_course_policy(&id("DEM212 Methods"), AiPolicy::LearningAid, None)
        .unwrap();
    move_dir(temp.path(), "Courses/DEMO101 Intro", "away/1");
    move_dir(temp.path(), "Courses/DEM212 Methods", "away/2");
    sync(&store, &root);
    sync(&store, &root);
    move_dir(temp.path(), "away/2", "Courses/DEM212 Methods");
    sync(&store, &root);
    assert!(readable(&store, "DEM212 Methods"));
    assert!(course(&store, "DEM212 Methods").enrollment_active);
}

/// What an AI app could read while the sync runs: the course is closed from the moment it is
/// there, before any of its text.
#[test]
fn the_new_course_is_closed_before_any_of_its_text_can_be_read() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Courses");
    let db = temp.path().join("pagelamp.db");
    let store = Store::open(&db).unwrap();
    add_source(&store);
    write(&root, "DEMO101 Intro/z.txt", "one gammaword");
    sync(&store, &root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    // The other files come first, and they are read before the one that gives it away.
    move_dir(&root, "DEMO101 Intro", "Archive/zz DEMO101 Intro");
    for n in 0..4 {
        write(&root, &format!("Archive/a{n}.txt"), "gammaword too");
    }
    let seen = std::sync::Mutex::new(0);
    sync_with(&store, &root, &|event| {
        let reader = Store::open_read_only(&db).unwrap();
        if let Some(course) = reader.get_course(&id("Archive")).unwrap() {
            *seen.lock().unwrap() += 1;
            assert!(!course.ai_materials().is_readable(), "{event:?}");
        }
        assert!(
            reader
                .search_ai_readable("gammaword", None, 10)
                .unwrap()
                .is_empty(),
            "{event:?}"
        );
    });
    assert!(*seen.lock().unwrap() >= 5, "looked at every file");
    assert!(!readable(&store, "Archive"));
}

/// A sync stopped right after the folder was found missing leaves nothing half done.
#[test]
fn a_stopped_sync_keeps_the_settings_and_the_closed_text() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    sync(&store, root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    move_dir(root, "DEMO101 Intro", "Archive/DEMO101 Intro");
    let cancel = pagelamp_core::source::CancelFlag::new();
    let extractor = Extractor::default().cancellable(cancel.clone());
    let stop = |_: SyncProgress| cancel.cancel();
    let err = sync_folder(&store, SOURCE, root, None, &extractor, &stop).unwrap_err();
    assert!(err.cancelled, "{err:?}");
    assert!(exists(&store, "DEMO101 Intro"));
    sync(&store, root);
    assert!(exists(&store, "DEMO101 Intro"));
    assert!(!readable(&store, "Archive"));
}

/// Closed text that moves into a course that was there before, while a folder with the closed
/// course's name is there as well.
#[test]
fn closed_text_is_known_in_an_open_course_though_the_closed_name_is_still_there() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 4] = [
        ("the two folders trade names", |root| {
            move_dir(root, "DEMO101 Intro", "between");
            move_dir(root, "Open", "DEMO101 Intro");
            move_dir(root, "between", "Open");
        }),
        ("the old name is used for something else", |root| {
            move_dir(root, "DEMO101 Intro", "Open/last year");
            write(root, "DEMO101 Intro/new.txt", "this year's");
        }),
        ("one file moves", |root| {
            move_dir(root, "DEMO101 Intro/Week 1/a.txt", "Open/a.txt");
        }),
        ("one file takes the place of another", |root| {
            move_dir(root, "DEMO101 Intro/Week 1/a.txt", "Open/own.txt");
        }),
    ];
    for (name, change) in changes {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        write(root, "DEMO101 Intro/Week 1/a.txt", "one gammaword");
        write(root, "DEMO101 Intro/b.txt", "two");
        write(root, "Open/own.txt", "three");
        sync(&store, root);
        store
            .set_course_policy(&id("DEMO101 Intro"), AiPolicy::Prohibited, None)
            .unwrap();
        change(root);
        let report = sync(&store, root);
        assert!(!readable(&store, "Open"), "{name}");
        assert_warns(&report, &["Open", "DEMO101 Intro", "AI access"]);
        assert!(!readable(&store, "DEMO101 Intro"), "{name}");
        assert!(!ai_finds(&store, "gammaword"), "{name}");
    }
}

/// A copy is no move: a handout can belong to both courses, wherever the closed one keeps it.
/// When that course doesn't have it any more, the text has moved after all.
#[test]
fn a_copy_closes_a_course_when_the_original_goes() {
    // Read before "Open", or after it.
    for closed in ["DEMO101", "ZZ101"] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        let [intro, biology] = ["Intro", "Biology"].map(|name| format!("{closed} {name}"));
        write(root, &format!("{intro}/Week 1/a.txt"), "one gammaword");
        write(root, &format!("{intro}/b.txt"), "two");
        write(root, "Open/own.txt", "three");
        sync(&store, root);
        store
            .set_course_policy(&id(&intro), AiPolicy::Prohibited, None)
            .unwrap();
        write(root, "Open/copy.txt", "one gammaword");
        let stays_open = |dir: &str| {
            for _ in 0..2 {
                let report = sync(&store, root);
                assert!(readable(&store, "Open"), "{dir}: {:?}", report.warnings);
            }
            assert!(!readable(&store, dir));
        };
        stays_open(&intro);
        // Its own folder is put in order, then renamed.
        move_dir(
            root,
            &format!("{intro}/Week 1/a.txt"),
            &format!("{intro}/Handouts/a.txt"),
        );
        stays_open(&intro);
        move_dir(root, &intro, &biology);
        stays_open(&biology);

        // The copy itself doesn't change when the original goes.
        fs::remove_file(root.join(&biology).join("Handouts/a.txt")).unwrap();
        let report = sync(&store, root);
        assert!(!readable(&store, "Open"));
        assert_warns(&report, &["Open", &biology, "AI access"]);
        // The student decides what it is from now on.
        store.set_course_ai_access(&id("Open"), true).unwrap();
        sync(&store, root);
        assert!(readable(&store, "Open"));
    }
}

/// A course the student opens (again) is opened with everything it holds, copies included.
#[test]
fn a_copy_in_a_course_the_student_opens_is_its_own() {
    for sync_between in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        write(root, "DEMO101 Intro/a.txt", "one gammaword");
        write(root, "Open/own.txt", "two");
        sync(&store, root);
        store
            .set_course_ai_access(&id("DEMO101 Intro"), false)
            .unwrap();
        write(root, "Open/copy.txt", "one gammaword");
        sync(&store, root);
        assert!(readable(&store, "Open"));
        store.set_course_ai_access(&id("Open"), false).unwrap();
        if sync_between {
            sync(&store, root);
        }
        store.set_course_ai_access(&id("Open"), true).unwrap();
        fs::remove_dir_all(root.join("DEMO101 Intro")).unwrap();
        sync(&store, root);
        assert!(readable(&store, "Open"), "a sync between: {sync_between}");
    }
}

/// Turned off by the student, a course a sync had closed is closed like any other: for all its
/// files, and without that reason.
#[test]
fn a_course_the_student_closes_after_a_sync_did_is_closed_for_all_its_files() {
    for student_closes in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        write(root, "DEMO101 Intro/a.txt", "one");
        write(root, "DEMO101 Intro/b.txt", "two");
        sync(&store, root);
        store
            .set_course_ai_access(&id("DEMO101 Intro"), false)
            .unwrap();
        move_dir(root, "DEMO101 Intro/a.txt", "Archive/a.txt");
        write(root, "Archive/own.txt", "three");
        sync(&store, root);
        assert!(!readable(&store, "Archive"));
        assert!(store.closed_text(&id("Archive")).unwrap().closed_by_sync());
        if student_closes {
            store.set_course_ai_access(&id("Archive"), false).unwrap();
            assert!(!store.closed_text(&id("Archive")).unwrap().closed_by_sync());
        }
        write(root, "DEM301 New/own.txt", "three");
        sync(&store, root);
        assert_eq!(readable(&store, "DEM301 New"), !student_closes);
    }
}

/// What a course had while the other one was still open is its own: closing that one later,
/// or losing its folder, doesn't close it.
#[test]
fn a_file_both_courses_had_before_one_was_closed_closes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/rules.txt", "the same handout");
    write(root, "Open/rules.txt", "the same handout");
    sync(&store, root);
    store
        .set_course_policy(&id("DEMO101 Intro"), AiPolicy::Prohibited, None)
        .unwrap();
    sync(&store, root);
    fs::remove_dir_all(root.join("DEMO101 Intro")).unwrap();
    sync(&store, root);
    assert!(readable(&store, "Open"));
}

/// The student moves files while a sync runs: each file is judged again when its text is
/// stored, so what moves after the folders were compared is found too, at once.
#[test]
fn closed_text_that_moves_during_a_sync_is_not_opened() {
    type Move = fn(&Path, &str);
    let moves: [(&str, &str, Move); 2] = [
        (
            "Open: scanning files",
            "the whole folder",
            |root, closed| {
                move_dir(root, closed, &format!("Open/{closed}"));
            },
        ),
        ("Open: indexing files", "one file", |root, closed| {
            move_dir(root, &format!("{closed}/a.txt"), "Open/own.txt");
        }),
    ];
    for closed_first in [false, true] {
        for (step, name, change) in moves {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("Courses");
            let db = temp.path().join("pagelamp.db");
            let store = Store::open(&db).unwrap();
            add_source(&store);
            // Read before "Open", or after it.
            let closed = if closed_first { "DEMO101" } else { "ZZ101" };
            write(&root, &format!("{closed}/a.txt"), "one gammaword");
            write(&root, "Open/own.txt", "two");
            sync(&store, &root);
            store.set_course_ai_access(&id(closed), false).unwrap();
            if closed_first {
                // Also text that this very sync reads for the first time.
                write(&root, &format!("{closed}/a.txt"), "another gammaword");
            }
            let moved = AtomicBool::new(false);
            let report = sync_with(&store, &root, &|event| {
                if let SyncProgress::Step { message, .. } = &event
                    && message == step
                    && !moved.swap(true, Ordering::Relaxed)
                {
                    change(&root, closed);
                }
                let reader = Store::open_read_only(&db).unwrap();
                assert!(!ai_finds(&reader, "gammaword"), "{name}: {event:?}");
            });
            assert!(moved.load(Ordering::Relaxed), "{name}");
            assert!(!readable(&store, "Open"), "{name}");
            assert_warns(&report, &["Open", closed, "AI access"]);
            for _ in 0..2 {
                sync(&store, &root);
                assert!(!readable(&store, "Open"), "{name}");
            }
        }
    }
}

/// A sync that stops at the first course it reads.
fn stopped_sync(store: &Store, root: &Path) {
    let cancel = pagelamp_core::source::CancelFlag::new();
    let extractor = Extractor::default().cancellable(cancel.clone());
    let stop = |event: SyncProgress| {
        if matches!(event, SyncProgress::Step { .. }) {
            cancel.cancel();
        }
    };
    let err = sync_folder(store, SOURCE, root, None, &extractor, &stop).unwrap_err();
    assert!(err.cancelled, "{err:?}");
}

/// Nor what an open course had: a handout it shares with a closed one is still its own when the
/// sync that should have read it again was stopped.
#[test]
fn a_stopped_sync_doesnt_forget_what_an_open_course_had() {
    for renamed in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path().join("Courses"), store());
        write(&root, "A first/first.txt", "read before the others");
        write(&root, "DEMO101 Intro/rules.txt", "the same handout");
        write(&root, "DEM212 Methods/rules.txt", "the same handout");
        write(&root, "DEM212 Methods/own.txt", "two");
        sync(&store, &root);
        store
            .set_course_ai_access(&id("DEMO101 Intro"), false)
            .unwrap();
        store
            .set_course_policy(&id("DEM212 Methods"), AiPolicy::LearningAid, None)
            .unwrap();
        move_dir(temp.path(), "Courses/DEMO101 Intro", "away/1");
        let now = if renamed {
            sync(&store, &root);
            move_dir(&root, "DEM212 Methods", "DEM212 Statistics");
            "DEM212 Statistics"
        } else {
            move_dir(temp.path(), "Courses/DEM212 Methods", "away/2");
            sync(&store, &root);
            move_dir(temp.path(), "away/2", "Courses/DEM212 Methods");
            "DEM212 Methods"
        };
        stopped_sync(&store, &root);
        assert!(store.list_materials(&id(now)).unwrap().is_empty());
        sync(&store, &root);
        assert!(readable(&store, now), "renamed: {renamed}");
        assert_eq!(course(&store, now).ai_policy, AiPolicy::LearningAid);
    }
}

/// A sync that stops before it read the closed course again forgets nothing of it: its files
/// are known when they turn up elsewhere at the next one.
#[test]
fn a_stopped_sync_doesnt_forget_what_a_closed_course_held() {
    for renamed in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path().join("Courses"), store());
        write(&root, "A first/first.txt", "read before the others");
        write(&root, "DEMO101 Intro/a.txt", "one gammaword");
        write(&root, "DEMO101 Intro/b.txt", "two");
        write(&root, "Open/own.txt", "three");
        sync(&store, &root);
        // (Closed courses are read before the others.)
        for dir in ["A first", "DEMO101 Intro"] {
            store.set_course_ai_access(&id(dir), false).unwrap();
        }
        let now = if renamed {
            move_dir(&root, "DEMO101 Intro", "DEMO101 Biology");
            "DEMO101 Biology"
        } else {
            move_dir(temp.path(), "Courses/DEMO101 Intro", "away");
            sync(&store, &root);
            move_dir(temp.path(), "away", "Courses/DEMO101 Intro");
            "DEMO101 Intro"
        };
        stopped_sync(&store, &root);
        assert!(course(&store, now).enrollment_active);
        assert!(store.list_materials(&id(now)).unwrap().is_empty());

        move_dir(&root, &format!("{now}/a.txt"), "Open/a.txt");
        let report = sync(&store, &root);
        assert!(!readable(&store, "Open"), "renamed: {renamed}");
        assert_warns(&report, &["Open", now, "AI access"]);
    }
}

/// A file that takes the place of another and looks the same from outside (its time didn't
/// change) is judged when its text is read.
#[test]
fn closed_text_in_a_file_that_seems_unchanged_is_known() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    write(root, "Open/own.txt", "two");
    let same_time = |relative: &str| {
        let file = fs::File::options()
            .write(true)
            .open(root.join(relative))
            .unwrap();
        let at = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_790_000_000);
        file.set_modified(at).unwrap();
    };
    same_time("DEMO101 Intro/a.txt");
    same_time("Open/own.txt");
    sync(&store, root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    move_dir(root, "DEMO101 Intro/a.txt", "Open/own.txt");
    let report = sync(&store, root);
    assert!(!readable(&store, "Open"));
    assert_warns(&report, &["Open", "DEMO101 Intro", "AI access"]);
}

/// A file that can't be read in one sync is judged in the one that reads it.
#[cfg(unix)]
#[test]
fn closed_text_in_a_file_that_could_not_be_read_at_first_is_known() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    write(root, "Open/own.txt", "two");
    sync(&store, root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    move_dir(root, "DEMO101 Intro/a.txt", "Open/own.txt");
    let file = root.join("Open/own.txt");
    let mode = |mode| fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    if fs::read(&file).is_ok() {
        return; // This user reads everything (root).
    }
    let report = sync(&store, root);
    assert_warns(&report, &["own.txt", "could not read"]);
    mode(0o644);
    sync(&store, root);
    assert!(!readable(&store, "Open"));
    assert!(!ai_finds(&store, "gammaword"));
}

/// The records of a folder sync don't outlive their reason.
#[test]
fn what_is_remembered_of_files_goes_when_it_is_not_needed() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path().join("Courses"), store());
    let remembered = || -> Vec<(String, usize)> {
        let record = store.file_record(REMEMBERED_FILES_KEY).unwrap();
        record.into_iter().map(|(id, f)| (id, f.len())).collect()
    };
    let copies = || -> Vec<(String, usize)> {
        let record = store.closed_text_record().unwrap();
        record
            .into_iter()
            .map(|(id, text)| (id, text.copies.len()))
            .collect()
    };
    write(&root, "DEMO101 Intro/a.txt", "one");
    write(&root, "DEM212 Methods/b.txt", "two");
    sync(&store, &root);
    assert_eq!(remembered(), [], "nothing is closed");
    let (closed, open) = (id("DEMO101 Intro"), id("DEM212 Methods"));
    store.set_course_ai_access(&closed, false).unwrap();
    store
        .set_course_policy(&open, AiPolicy::LearningAid, None)
        .unwrap();
    write(&root, "DEM212 Methods/copy.txt", "one");
    sync(&store, &root);
    assert_eq!(remembered(), [(closed.clone(), 1)]);
    assert_eq!(copies(), [(open.clone(), 1)]);

    // Missing, an open course is remembered too; back and read, it isn't any more.
    move_dir(temp.path(), "Courses/DEM212 Methods", "away");
    sync(&store, &root);
    let both = [(open.clone(), 2), (closed.clone(), 1)];
    assert_eq!(remembered(), both);
    move_dir(temp.path(), "away", "Courses/DEM212 Methods");
    sync(&store, &root);
    assert_eq!(remembered(), [(closed.clone(), 1)]);
    assert!(readable(&store, "DEM212 Methods"), "still a copy");
    assert_eq!(copies(), [(open.clone(), 1)]);

    // A course that goes takes its entries with it.
    write(&root, "DEM301 Plain/copy.txt", "something");
    sync(&store, &root);
    write(&root, "DEM301 Plain/copy.txt", "one");
    sync(&store, &root);
    assert_eq!(copies().len(), 2);
    fs::remove_dir_all(root.join("DEM301 Plain")).unwrap();
    sync(&store, &root);
    assert!(!exists(&store, "DEM301 Plain"));
    assert_eq!(copies(), [(open, 1)]);

    // The student opens the closed course.
    store.set_course_ai_access(&closed, true).unwrap();
    sync(&store, &root);
    assert_eq!(remembered(), []);
    assert_eq!(copies(), []);
}

/// While a removed course is synced back, an AI app can look at any moment: the course is closed
/// from its first row on if it was, and no search finds its text before it is there again.
#[test]
fn a_course_that_is_being_restored_is_closed_from_the_start() {
    let open: (&str, Setter) = ("open", |s, c| {
        s.set_course_policy(c, AiPolicy::LearningAid, None).unwrap()
    });
    for (name, set) in CLOSED.into_iter().chain([open]) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Courses");
        let db = temp.path().join("pagelamp.db");
        let store = Store::open(&db).unwrap();
        add_source(&store);
        write(&root, "DEMO101 Intro/a.txt", "one gammaword");
        write(&root, "DEMO101 Intro/b.txt", "two gammaword");
        sync(&store, &root);
        let removed = id("DEMO101 Intro");
        set(&store, &removed);
        let before = student_values(&store, "DEMO101 Intro");
        store
            .remove_course(&removed, RemovalReason::Other, true, false, Utc::now())
            .unwrap();
        store.purge_course(&removed, Utc::now(), false).unwrap();
        store
            .set_tombstone_state(&removed, TombstoneState::Restoring)
            .unwrap();
        let indexed = AtomicBool::new(false);
        sync_with(&store, &root, &|event| {
            let reader = Store::open_read_only(&db).unwrap();
            if let Some(course) = reader.get_course(&removed).unwrap() {
                let closed = course.hidden || !course.ai_materials().is_readable();
                assert_eq!(closed, name != "open", "{name}: {event:?}");
                let read = !reader.course_file_hashes(&removed).unwrap().is_empty();
                indexed.fetch_or(read, Ordering::Relaxed);
            }
            let found = reader.search("gammaword", None, 10).unwrap();
            assert!(found.is_empty(), "{name}: {event:?}");
        });
        assert!(indexed.load(Ordering::Relaxed), "looked at its text");
        store.apply_restored_settings(&removed, Utc::now()).unwrap();
        assert_eq!(student_values(&store, "DEMO101 Intro"), before, "{name}");
        let found = store.search_ai_readable("gammaword", None, 10).unwrap();
        assert_eq!(found.is_empty(), name != "open", "{name}");
    }
}

/// The sync that brings a course back may close it, for text of another one that moved into its
/// folder meanwhile. Its old settings don't open it again.
#[test]
fn a_restored_course_with_closed_text_stays_closed() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/a.txt", "one gammaword");
    write(root, "DEM212 Methods/b.txt", "two");
    sync(&store, root);
    store
        .set_course_ai_access(&id("DEMO101 Intro"), false)
        .unwrap();
    let removed = id("DEM212 Methods");
    store
        .remove_course(&removed, RemovalReason::Other, true, false, Utc::now())
        .unwrap();
    store.purge_course(&removed, Utc::now(), false).unwrap();
    move_dir(root, "DEMO101 Intro", "DEM212 Methods/DEMO101 Intro");
    store
        .set_tombstone_state(&removed, TombstoneState::Restoring)
        .unwrap();
    sync(&store, root);
    store.apply_restored_settings(&removed, Utc::now()).unwrap();
    assert!(!readable(&store, "DEM212 Methods"));
    assert!(!ai_finds(&store, "gammaword"));
}

/// Undoing a removal leaves a course as it was, also one whose AI access a sync turned off: for
/// which course it did stays known.
#[test]
fn an_undone_removal_keeps_why_a_sync_turned_ai_access_off() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO101 Intro/notes.txt", "one");
    write(root, "Labs/sheet.txt", "two");
    sync(&store, root);
    let (closer, closed) = (id("DEMO101 Intro"), id("Labs"));
    let closers = BTreeMap::from([(closer.as_str(), "DEMO101 Intro")]);
    store.close_for_text_of(&closed, &closers).unwrap();
    let before = store.closed_text(&closed).unwrap();
    assert!(before.closed_by_sync());

    store
        .remove_course(&closed, RemovalReason::Other, false, false, Utc::now())
        .unwrap();
    store.undo_removal(&closed).unwrap();
    assert_eq!(store.closed_text(&closed).unwrap(), before);
    assert!(!course(&store, "Labs").ai_access);

    // Turned on again by the student, it stays on for more files of that course.
    store.set_course_ai_access(&closed, true).unwrap();
    assert!(
        store
            .closed_text(&closed)
            .unwrap()
            .allowed
            .contains(&closer)
    );
}

/// A material the student took out of the syllabus readings stays out when its course folder gets
/// a new name and the file moves inside it before the next sync.
#[test]
fn a_removed_source_stays_out_when_its_folder_is_renamed_and_the_file_moves() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO120 Cells/old outline.txt", "Classes begin soon.");
    write(root, "DEMO120 Cells/notes.txt", "cells");
    sync(&store, root);
    let removed = format!("{SOURCE}/file/DEMO120 Cells/old outline.txt");
    store
        .set_calendar_sources(&id("DEMO120 Cells"), &BTreeMap::from([(removed, false)]))
        .unwrap();

    move_dir(root, "DEMO120 Cells", "DEMO120 Fall");
    fs::create_dir(root.join("DEMO120 Fall/archive")).unwrap();
    fs::rename(
        root.join("DEMO120 Fall/old outline.txt"),
        root.join("DEMO120 Fall/archive/old outline.txt"),
    )
    .unwrap();
    sync(&store, root);

    let signals = store.calendar_signals(&id("DEMO120 Fall")).unwrap();
    let choices: Vec<_> = store
        .list_materials(&id("DEMO120 Fall"))
        .unwrap()
        .iter()
        .map(|m| (m.title.clone(), signals.choice_of(m)))
        .collect();
    assert_eq!(choices.len(), 2, "{choices:?}");
    for (title, choice) in choices {
        let expected = title.contains("outline").then_some(false);
        assert_eq!(choice, expected, "{title}");
    }
}

/// Of two files with the same content the student took out one. The other one keeps its tick when
/// the folder gets a new name, or is missing for a sync and comes back.
#[test]
fn an_identical_copy_keeps_its_tick_when_its_folder_is_renamed_or_comes_back() {
    let temp = tempfile::tempdir().unwrap();
    let (root, store) = (temp.path(), store());
    write(root, "DEMO120/outline.txt", "Classes begin soon.");
    write(root, "DEMO120/Week 1/outline.txt", "Classes begin soon.");
    write(root, "DEMO101 Intro/notes.txt", "cells");
    sync(&store, root);
    let removed = format!("{SOURCE}/file/DEMO120/Week 1/outline.txt");
    store
        .set_calendar_sources(&id("DEMO120"), &BTreeMap::from([(removed, false)]))
        .unwrap();
    let choices = |dir: &str| {
        let signals = store.calendar_signals(&id(dir)).unwrap();
        let materials = store.list_materials(&id(dir)).unwrap();
        let choices = materials
            .iter()
            .map(|m| (m.id.contains("/Week 1/"), signals.choice_of(m)));
        choices.collect::<BTreeMap<_, _>>()
    };
    let expected = BTreeMap::from([(false, None), (true, Some(false))]);
    assert_eq!(choices("DEMO120"), expected);

    move_dir(root, "DEMO120", "DEMO120 Fall");
    sync(&store, root);
    assert_eq!(choices("DEMO120 Fall"), expected, "renamed");

    let away = tempfile::tempdir().unwrap();
    let kept = away.path().join("kept");
    fs::rename(root.join("DEMO120 Fall"), &kept).unwrap();
    sync(&store, root);
    assert!(course(&store, "DEMO120 Fall").folder_not_found());
    fs::rename(&kept, root.join("DEMO120 Fall")).unwrap();
    sync(&store, root);
    assert!(!course(&store, "DEMO120 Fall").folder_not_found());
    assert_eq!(choices("DEMO120 Fall"), expected, "back again");

    // Nor does it lose it when the one taken out gets other words.
    write(root, "DEMO120 Fall/Week 1/outline.txt", "Another outline.");
    sync(&store, root);
    assert_eq!(choices("DEMO120 Fall"), expected, "edited");
}

/// Of two files with the same content the student took out both. The one that moves stays out,
/// though the other one is still there, also when the course folder is renamed as well.
#[test]
fn a_removed_copy_that_moves_stays_out_though_another_one_is_there() {
    for renamed in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path(), store());
        write(root, "DEMO120/outline.txt", "Classes begin soon.");
        write(root, "DEMO120/Week 1/outline.txt", "Classes begin soon.");
        write(root, "DEMO120/notes.txt", "cells");
        sync(&store, root);
        let removed = ["outline.txt", "Week 1/outline.txt"]
            .map(|file| (format!("{SOURCE}/file/DEMO120/{file}"), false));
        store
            .set_calendar_sources(&id("DEMO120"), &BTreeMap::from(removed))
            .unwrap();

        let dir = if renamed { "DEMO120 Fall" } else { "DEMO120" };
        if renamed {
            move_dir(root, "DEMO120", dir);
        }
        fs::rename(
            root.join(dir).join("Week 1"),
            root.join(dir).join("Archive"),
        )
        .unwrap();
        // (Twice: what the first sync stored holds at the next one.)
        for _ in 0..2 {
            sync(&store, root);
            let signals = store.calendar_signals(&id(dir)).unwrap();
            let materials = store.list_materials(&id(dir)).unwrap();
            assert_eq!(materials.len(), 3);
            for m in materials {
                let expected = m.title.contains("outline").then_some(false);
                assert_eq!(signals.choice_of(&m), expected, "{}", m.id);
            }
        }
    }
}
