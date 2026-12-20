//! The download folder is open to the student: what they change, add or move there is theirs.
//! A sync replaces only what PageLamp downloaded itself and nobody changed since, and it
//! deletes nothing.

use std::collections::BTreeMap;

use chrono::DateTime;
use pagelamp_core::source::{CancelFlag, SyncStage};

use super::*;
use crate::SyncReport;

const V1: &str = "2026-09-20T10:00:00Z";
const V2: &str = "2026-10-20T10:00:00Z";
const V3: &str = "2026-11-20T10:00:00Z";

/// A file as Canvas has it: id, name, change date, text.
type Served<'a> = (u64, &'a str, &'a str, &'a str);

/// Canvas as it is from now on: one course with this code, whose Files list is `files`. They
/// are all in one folder there, except those with an id from 700 on.
async fn serve_as(f: &Fixture, code: &str, files: &[Served<'_>]) {
    f.canvas.reset().await;
    f.storage.reset().await;
    let listed = files
        .iter()
        .map(|(id, name, updated_at, _)| {
            let mut file = f.file(*id, name, 20);
            file["updated_at"] = json!(updated_at);
            file["folder_id"] = json!(if *id < 700 { 900 } else { 901 });
            if name.ends_with(".png") {
                file["content-type"] = json!("image/png");
            }
            file
        })
        .collect();
    let course = json!([{"id": 101, "name": "Intro to Demo Studies", "course_code": code}]);
    f.get("/users/self", json!({"id": 1, "name": "Demo Student"}))
        .await;
    f.get("/courses", course).await;
    f.get(
        "/courses/101/tabs",
        json!([{"id": "modules"}, {"id": "files"}]),
    )
    .await;
    f.get("/courses/101/modules", json!([])).await;
    f.get("/courses/101/files", Value::Array(listed)).await;
    f.get("/courses/101/assignments", json!([])).await;
    f.get("/announcements", json!([])).await;
    f.get("/planner/items", json!([])).await;
    for (id, _, _, text) in files {
        content(f, *id, text).await;
    }
}

/// What a download of file `id` gives.
async fn content(f: &Fixture, id: u64, text: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/files/{id}/download")))
        .respond_with(ResponseTemplate::new(302).insert_header(
            "Location",
            format!("{}/blob/{id}", f.storage.uri()).as_str(),
        ))
        .mount(&f.canvas)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/blob/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_string(text))
        .mount(&f.storage)
        .await;
}

async fn serve(f: &Fixture, files: &[Served<'_>]) {
    serve_as(f, "DEMO101", files).await;
}

/// The course's download folder.
fn folder(f: &Fixture) -> PathBuf {
    f.files.join("DEMO101-101")
}

/// The plain files in the course's download folder: name → text.
fn on_disk(f: &Fixture) -> BTreeMap<String, String> {
    in_folder(&folder(f))
}

fn in_folder(folder: &Path) -> BTreeMap<String, String> {
    std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_file())
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().to_string(),
                std::fs::read_to_string(entry.path()).unwrap(),
            )
        })
        .collect()
}

fn texts(files: &[(&str, &str)]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
}

/// The row of file `id` (a Canvas id).
fn row(f: &Fixture, id: u64) -> Material {
    let materials = f.store().list_materials(&course101(f)).unwrap();
    material(&materials, &format!("/file/{id}")).clone()
}

/// Every kind of full sync that downloads nothing: the student's, and the app's own.
async fn plain_syncs(f: &Fixture) {
    f.sync(&f.options(false)).await.unwrap();
    let automatic = SyncOptions {
        automatic: true,
        ..f.options(false)
    };
    let api = f.api_for(true);
    sync_with(&api, &f.db, &f.source, &automatic, &no_progress)
        .await
        .unwrap();
}

/// A Trash that takes files, and what it took.
fn trash() -> (crate::Trash, std::sync::Arc<Mutex<Vec<PathBuf>>>) {
    let took = std::sync::Arc::new(Mutex::new(Vec::new()));
    let taken = std::sync::Arc::clone(&took);
    let trash = crate::Trash::new(move |file| {
        taken.lock().unwrap().push(file.to_path_buf());
        std::fs::remove_file(file).map_err(|err| err.to_string())
    });
    (trash, took)
}

/// What the Trash took so far, by file name.
fn names(took: &Mutex<Vec<PathBuf>>) -> Vec<String> {
    let took = took.lock().unwrap();
    took.iter()
        .map(|file| file.file_name().unwrap().to_string_lossy().to_string())
        .collect()
}

/// How many materials have this word in their text.
fn found(f: &Fixture, word: &str) -> usize {
    f.store().search(word, None, 5).unwrap().len()
}

/// How many of the sync's warnings name this.
fn named(report: &SyncReport, name: &str) -> usize {
    report.warnings.iter().filter(|w| w.contains(name)).count()
}

const SLIDES: Served<'_> = (501, "slides.txt", V1, "chlorophyll slides");
const NOTES: Served<'_> = (502, "notes.txt", V1, "stomata notes");

#[tokio::test]
async fn a_sync_leaves_the_students_own_files_alone() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES, NOTES]).await;
    f.sync(&f.options(true)).await.unwrap();
    // Their own file, an annotated copy under another name, one that looks unfinished, and a
    // folder of their own.
    let own = [
        ("my notes.txt", "exam tips"),
        ("501-slides annotated.txt", "chlorophyll slides + my notes"),
        ("draft.part", "my draft"),
    ];
    for (name, text) in own {
        std::fs::write(folder(&f).join(name), text).unwrap();
    }
    let inside = folder(&f).join("essay/outline.txt");
    std::fs::create_dir_all(inside.parent().unwrap()).unwrap();
    std::fs::write(&inside, "my outline").unwrap();
    let mut expected = texts(&own);
    expected.extend(texts(&[
        ("501-slides.txt", "chlorophyll slides"),
        ("502-notes.txt", "stomata notes"),
    ]));

    plain_syncs(&f).await;
    assert_eq!(on_disk(&f), expected);
    f.sync(&f.options(true)).await.unwrap();
    assert_eq!(on_disk(&f), expected);
    assert_eq!(std::fs::read_to_string(&inside).unwrap(), "my outline");
}

#[tokio::test]
async fn a_copy_stays_when_its_file_leaves_canvas_or_is_locked() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES, NOTES]).await;
    f.sync(&f.options(true)).await.unwrap();
    std::fs::write(folder(&f).join("501-slides.txt"), "slides + my notes").unwrap();
    let expected = texts(&[
        ("501-slides.txt", "slides + my notes"),
        ("502-notes.txt", "stomata notes"),
    ]);

    // One was uploaded again, which gives it another id; the other is gone.
    serve(&f, &[(601, "slides.txt", V2, "chlorophyll corrected")]).await;
    plain_syncs(&f).await;
    assert!(!has_material(&f, "/file/501") && !has_material(&f, "/file/502"));
    assert_eq!(on_disk(&f), expected);

    // The new one is downloaded beside them.
    f.sync(&f.options(true)).await.unwrap();
    let mut with_new = expected.clone();
    with_new.extend(texts(&[("601-slides.txt", "chlorophyll corrected")]));
    assert_eq!(on_disk(&f), with_new);

    // An empty Files list is a complete one.
    serve(&f, &[]).await;
    plain_syncs(&f).await;
    assert_eq!(on_disk(&f), with_new);

    // Both are listed again, locked.
    f.canvas.reset().await;
    let locked = |id, name| {
        let mut file = f.file(id, name, 20);
        file["url"] = Value::Null;
        file["locked_for_user"] = json!(true);
        file
    };
    one_course(&f, json!([{"id": "modules"}, {"id": "files"}])).await;
    f.get("/courses/101/modules", json!([])).await;
    f.get(
        "/courses/101/files",
        json!([locked(501, "slides.txt"), locked(502, "notes.txt")]),
    )
    .await;
    plain_syncs(&f).await;
    f.sync(&f.options(true)).await.unwrap();
    assert_eq!(on_disk(&f), with_new);
}

#[tokio::test]
async fn a_list_that_was_not_read_completely_costs_no_file_either() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    f.sync(&f.options(true)).await.unwrap();
    std::fs::write(folder(&f).join("my notes.txt"), "exam tips").unwrap();
    let before = on_disk(&f);
    f.canvas.reset().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/courses/101/files"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&f.canvas)
        .await;
    one_course(&f, json!([{"id": "modules"}, {"id": "files"}])).await;
    f.get("/courses/101/modules", json!([])).await;
    plain_syncs(&f).await;
    assert!(has_material(&f, "/file/501"));
    assert_eq!(on_disk(&f), before);
}

#[tokio::test]
async fn a_new_version_moves_a_changed_copy_aside() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES, NOTES]).await;
    f.sync(&f.options(true)).await.unwrap();
    let slides = folder(&f).join("501-slides.txt");
    std::fs::write(&slides, "slides + handwritten").unwrap();

    serve(
        &f,
        &[
            (501, "slides.txt", V2, "chlorophyll revised"),
            (502, "notes.txt", V2, "stomata revised"),
        ],
    )
    .await;
    let (bin, took) = trash();
    let options = SyncOptions {
        trash: Some(bin),
        ..f.options(true)
    };
    let report = f.sync(&options).await.unwrap();
    // The unchanged copy goes to the Trash; the changed one is kept beside the new version.
    assert_eq!(took.lock().unwrap().len(), 1);
    let mut expected = texts(&[
        ("501-slides.txt", "chlorophyll revised"),
        ("501-slides (my copy).txt", "slides + handwritten"),
        ("502-notes.txt", "stomata revised"),
    ]);
    assert_eq!(on_disk(&f), expected);
    let kept = named(&report, "beside it as \"501-slides (my copy).txt\"");
    assert_eq!(kept, 1, "{:?}", report.warnings);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    // It is the student's file now: not a material, not searched, never touched again.
    assert!(f.store().search("handwritten", None, 5).unwrap().is_empty());
    assert_eq!(f.store().search("revised", None, 5).unwrap().len(), 2);
    assert_eq!(row(&f, 501).local_path.as_deref(), slides.to_str());
    plain_syncs(&f).await;
    assert_eq!(on_disk(&f), expected);

    // Changed again before the next version: both stay.
    std::fs::write(&slides, "revised + second thoughts").unwrap();
    serve(&f, &[(501, "slides.txt", V3, "chlorophyll final"), NOTES]).await;
    f.sync(&options).await.unwrap();
    expected.insert("501-slides.txt".into(), "chlorophyll final".into());
    expected.insert(
        "501-slides (my copy 2).txt".into(),
        "revised + second thoughts".into(),
    );
    // (The notes' date went back: downloaded again, over a copy nobody changed.)
    expected.insert("502-notes.txt".into(), "stomata notes".into());
    assert_eq!(on_disk(&f), expected);
}

#[tokio::test]
async fn a_new_date_without_new_content_leaves_a_changed_copy_where_it_is() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    f.sync(&f.options(true)).await.unwrap();
    std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();
    // Moved or re-dated in Canvas: the same bytes come down again.
    serve(&f, &[(501, "slides.txt", V2, "chlorophyll slides")]).await;
    let report = f.sync(&f.options(true)).await.unwrap();
    assert_eq!(report.warnings, Vec::<String>::new());
    assert_eq!(
        on_disk(&f),
        texts(&[("501-slides.txt", "slides + handwritten")])
    );
    // Its text is still the course's, not the student's.
    assert_eq!(row(&f, 501).text_status, TextStatus::Ok);
    assert_eq!(f.store().search("chlorophyll", None, 5).unwrap().len(), 1);
    assert!(f.store().search("handwritten", None, 5).unwrap().is_empty());
    // The new date is recorded: it isn't downloaded a third time.
    let report = f.sync(&f.options(true)).await.unwrap();
    assert_eq!(report.files_downloaded, 0);
}

/// A file without text in it (a scan, a picture, one that can't be read) is known to have none:
/// what the student adds to it stays in place as well.
#[tokio::test]
async fn a_changed_copy_of_a_file_without_text_stays_where_it_is_too() {
    let f = Fixture::new().await;
    let at = |date| {
        [
            (501, "scan.txt", date, "  "),
            (502, "photo.png", date, "a picture"),
            (503, "broken.pdf", date, "not a PDF"),
        ]
    };
    serve(&f, &at(V1)).await;
    f.sync(&f.options(true)).await.unwrap();
    let states = || [501, 502, 503].map(|id| (row(&f, id).text_status, row(&f, id).content_hash));
    let read = states();
    assert_eq!(
        read.clone().map(|(status, _)| status),
        [TextStatus::Ok, TextStatus::Unsupported, TextStatus::Error]
    );
    let changed = texts(&[
        ("501-scan.txt", "handwritten 1"),
        ("502-photo.png", "handwritten 2"),
        ("503-broken.pdf", "handwritten 3"),
    ]);
    for (name, text) in &changed {
        std::fs::write(folder(&f).join(name), text).unwrap();
    }
    for date in [V2, V3] {
        serve(&f, &at(date)).await;
        let report = f.sync(&f.options(true)).await.unwrap();
        assert_eq!(report.files_downloaded, 3);
        assert_eq!(report.warnings, Vec::<String>::new());
        assert_eq!(on_disk(&f), changed);
        assert_eq!(states(), read);
        assert_eq!(found(&f, "handwritten"), 0);
    }
}

/// The instructor hides a file and shows it again: PageLamp forgot its text in between, so it
/// needs a copy without the student's notes to read.
#[tokio::test]
async fn a_file_that_comes_back_to_canvas_is_read_without_the_students_notes() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES, NOTES]).await;
    f.sync(&f.options(true)).await.unwrap();
    std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();
    serve(&f, &[]).await;
    plain_syncs(&f).await;
    assert!(!has_material(&f, "/file/501") && !has_material(&f, "/file/502"));

    serve(&f, &[SLIDES, NOTES]).await;
    plain_syncs(&f).await;
    let report = f.sync(&f.options(true)).await.unwrap();
    assert_eq!(
        on_disk(&f),
        texts(&[
            ("501-slides.txt", "chlorophyll slides"),
            ("501-slides (my copy).txt", "slides + handwritten"),
            ("502-notes.txt", "stomata notes"),
        ])
    );
    assert_eq!(found(&f, "handwritten"), 0);
    assert_eq!((found(&f, "chlorophyll"), found(&f, "stomata")), (1, 1));
    // The student is told, and not that the file changed: it didn't.
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert_eq!(
        named(&report, "beside it as \"501-slides (my copy).txt\""),
        1
    );
    assert_eq!(named(&report, "slides.txt was downloaded again."), 1);
    assert_eq!(named(&report, "new version"), 0);
}

/// Canvas names the file "Week 3" and later "slides" again: the copy under the first name is
/// the student's since the first change, whatever the file's content does meanwhile.
#[tokio::test]
async fn a_changed_copy_is_not_the_files_again_when_its_old_name_comes_back() {
    for text in ["chlorophyll slides", "chlorophyll revised"] {
        let f = Fixture::new().await;
        let (bin, took) = trash();
        let options = SyncOptions {
            trash: Some(bin),
            ..f.options(true)
        };
        serve(&f, &[SLIDES]).await;
        f.sync(&options).await.unwrap();
        std::fs::write(
            folder(&f).join("501-slides.txt"),
            "old slides + handwritten",
        )
        .unwrap();
        serve(&f, &[(501, "Week 3.txt", V2, text)]).await;
        f.sync(&options).await.unwrap();
        assert_eq!(
            on_disk(&f),
            texts(&[
                ("501-slides.txt", "old slides + handwritten"),
                ("501-Week 3.txt", text),
            ])
        );

        serve(&f, &[(501, "slides.txt", V3, text)]).await;
        let report = f.sync(&options).await.unwrap();
        assert_eq!(
            on_disk(&f),
            texts(&[
                ("501-slides (my copy).txt", "old slides + handwritten"),
                ("501-slides.txt", text),
            ])
        );
        assert_eq!(names(&took), ["501-Week 3.txt"]);
        assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
        assert_eq!(named(&report, "as \"501-slides (my copy).txt\""), 1);
        let now = row(&f, 501);
        assert!(now.local_path.unwrap().ends_with("501-slides.txt"));
        assert_eq!(now.text_status, TextStatus::Ok);
        assert_eq!(found(&f, "handwritten"), 0);
        assert_eq!(found(&f, "chlorophyll"), 1);
    }
}

#[tokio::test]
async fn a_changed_copy_stays_under_its_name_when_canvas_renames_the_file() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES, NOTES]).await;
    f.sync(&f.options(true)).await.unwrap();
    std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();
    serve(
        &f,
        &[
            (501, "Week 3.txt", V2, "chlorophyll revised"),
            (502, "Week 4.txt", V2, "stomata revised"),
        ],
    )
    .await;
    let report = f.sync(&f.options(true)).await.unwrap();
    // Without a Trash to move it to, the unchanged old copy stays too.
    assert_eq!(
        on_disk(&f),
        texts(&[
            ("501-slides.txt", "slides + handwritten"),
            ("501-Week 3.txt", "chlorophyll revised"),
            ("502-notes.txt", "stomata notes"),
            ("502-Week 4.txt", "stomata revised"),
        ])
    );
    assert!(row(&f, 501).local_path.unwrap().ends_with("501-Week 3.txt"));
    assert_eq!(named(&report, "501-slides.txt"), 1, "{:?}", report.warnings);
    assert_eq!(named(&report, "502-"), 0, "{:?}", report.warnings);
}

/// The way most new versions come: the instructor uploads the file again, and Canvas replaces
/// the one of that name in that folder by a file with an id of its own.
#[tokio::test]
async fn an_upload_in_place_of_a_file_is_its_new_version() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES, NOTES]).await;
    let (bin, took) = trash();
    let options = SyncOptions {
        trash: Some(bin),
        ..f.options(true)
    };
    f.sync(&options).await.unwrap();
    std::fs::write(folder(&f).join("502-notes.txt"), "stomata + handwritten").unwrap();
    let before = on_disk(&f);
    serve(
        &f,
        &[
            (601, "slides.txt", V2, "chlorophyll revised"),
            (602, "notes.txt", V2, "stomata revised"),
        ],
    )
    .await;
    // Nothing moves before the new version is here.
    plain_syncs(&f).await;
    assert_eq!(on_disk(&f), before);
    let report = f.sync(&options).await.unwrap();
    assert_eq!(names(&took), ["501-slides.txt"]);
    let mut expected = texts(&[
        ("502-notes.txt", "stomata + handwritten"),
        ("601-slides.txt", "chlorophyll revised"),
        ("602-notes.txt", "stomata revised"),
    ]);
    assert_eq!(on_disk(&f), expected);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert_eq!(named(&report, "beside it as \"502-notes.txt\""), 1);

    // And again. The student was told about their copy; it is theirs now.
    serve(
        &f,
        &[
            (611, "slides.txt", V3, "chlorophyll final"),
            (612, "notes.txt", V3, "stomata final"),
        ],
    )
    .await;
    let report = f.sync(&options).await.unwrap();
    assert_eq!(report.warnings, Vec::<String>::new());
    let gone = ["501-slides.txt", "601-slides.txt", "602-notes.txt"];
    let taken = || {
        let mut taken = names(&took);
        taken.sort();
        taken
    };
    assert_eq!(taken(), gone);
    expected.remove("601-slides.txt");
    expected.remove("602-notes.txt");
    expected.extend(texts(&[
        ("611-slides.txt", "chlorophyll final"),
        ("612-notes.txt", "stomata final"),
    ]));
    assert_eq!(on_disk(&f), expected);

    // A file of the same name in another folder of Canvas is another file, and one of another
    // name in the same folder is too: the copies of the two that are gone stay.
    serve(
        &f,
        &[
            (701, "slides.txt", V3, "another week's slides"),
            (620, "exam.txt", V3, "exam outline"),
        ],
    )
    .await;
    let report = f.sync(&options).await.unwrap();
    assert_eq!(report.warnings, Vec::<String>::new());
    assert_eq!(taken(), gone);
    expected.extend(texts(&[
        ("701-slides.txt", "another week's slides"),
        ("620-exam.txt", "exam outline"),
    ]));
    assert_eq!(on_disk(&f), expected);
}

/// The download folder is named after the course's code, so a new version can land in another
/// folder than the copy the student changed. The sync says where that copy is.
#[tokio::test]
async fn a_changed_copy_under_an_older_course_code_is_named_with_its_folder() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES, NOTES]).await;
    f.sync(&f.options(true)).await.unwrap();
    let slides = folder(&f).join("501-slides.txt");
    std::fs::write(&slides, "slides + handwritten").unwrap();
    serve_as(
        &f,
        "DEMO101A",
        &[
            (501, "slides.txt", V2, "chlorophyll revised"),
            (502, "notes.txt", V2, "stomata revised"),
        ],
    )
    .await;
    let (bin, took) = trash();
    let options = SyncOptions {
        trash: Some(bin),
        ..f.options(true)
    };
    let report = f.sync(&options).await.unwrap();
    assert_eq!(
        in_folder(&f.files.join("DEMO101A-101")),
        texts(&[
            ("501-slides.txt", "chlorophyll revised"),
            ("502-notes.txt", "stomata revised"),
        ])
    );
    assert_eq!(
        on_disk(&f),
        texts(&[("501-slides.txt", "slides + handwritten")])
    );
    assert_eq!(names(&took), ["502-notes.txt"]);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    let place = format!("kept as \"{}\"", slides.display());
    assert_eq!(named(&report, &place), 1, "{:?}", report.warnings);
    assert_eq!(named(&report, "beside"), 0, "{:?}", report.warnings);
}

#[tokio::test]
async fn names_are_compared_as_the_disk_does() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES, (502, "Résumé.txt", V1, "stomata notes")]).await;
    f.sync(&f.options(true)).await.unwrap();
    // The disk may spell an accented name its own way (decomposed).
    std::fs::rename(
        folder(&f).join("502-Résumé.txt"),
        folder(&f).join("502-Re\u{301}sume\u{301}.txt"),
    )
    .unwrap();
    let before = on_disk(&f);
    // The course code changes its letter case: on many disks that is the same folder.
    serve_as(
        &f,
        "Demo101",
        &[SLIDES, (502, "Résumé.txt", V1, "stomata notes")],
    )
    .await;
    plain_syncs(&f).await;
    assert_eq!(on_disk(&f), before);
    assert!(Path::new(&row(&f, 501).local_path.unwrap()).is_file());

    // The file changes its letter case too, with a new version.
    std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();
    serve(
        &f,
        &[
            (501, "Slides.txt", V2, "chlorophyll revised"),
            (502, "Résumé.txt", V1, "stomata notes"),
        ],
    )
    .await;
    f.sync(&f.options(true)).await.unwrap();
    let copy = row(&f, 501).local_path.unwrap();
    assert_eq!(
        std::fs::read_to_string(copy).unwrap(),
        "chlorophyll revised"
    );
    let now = on_disk(&f);
    assert!(
        now.values().any(|text| text == "slides + handwritten"),
        "{now:?}"
    );
    assert!(now.values().any(|text| text == "stomata notes"), "{now:?}");

    // With a Trash and nothing changed by the student: the old spelling may be the new file,
    // which is never what goes there.
    let (bin, _) = trash();
    serve(&f, &[(501, "SLIDES.txt", V3, "chlorophyll final")]).await;
    let options = SyncOptions {
        trash: Some(bin),
        ..f.options(true)
    };
    f.sync(&options).await.unwrap();
    let copy = row(&f, 501).local_path.unwrap();
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "chlorophyll final");
    let now = on_disk(&f);
    assert!(
        now.values().any(|text| text == "slides + handwritten"),
        "{now:?}"
    );
}

/// On a disk that ignores letter case the new name is the student's copy. Its text was recorded
/// for the old spelling, which is another path to the database.
#[tokio::test]
async fn a_new_spelling_of_a_name_does_not_bring_in_the_students_notes() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    f.sync(&f.options(true)).await.unwrap();
    std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();
    serve(&f, &[(501, "Slides.txt", V2, "chlorophyll slides")]).await;
    let report = f.sync(&f.options(true)).await.unwrap();
    let copy = row(&f, 501).local_path.unwrap();
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "chlorophyll slides");
    let now = on_disk(&f);
    assert!(
        now.len() == 2 && now.values().any(|text| text == "slides + handwritten"),
        "{now:?}"
    );
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert_eq!((found(&f, "handwritten"), found(&f, "chlorophyll")), (0, 1));
}

#[tokio::test]
async fn files_an_older_or_new_database_does_not_know_stay() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES, NOTES]).await;
    f.sync(&f.options(true)).await.unwrap();
    std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();
    let before = on_disk(&f);
    // The student went back to a backup, or started again: no row names these files.
    f.store().remove_source(&f.source).unwrap();
    f.store()
        .upsert_source(&SourceRecord {
            id: f.source.clone(),
            kind: SourceKind::Canvas,
            label: "Demo Canvas".into(),
            config: json!({ "base_url": f.canvas.uri() }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    plain_syncs(&f).await;
    assert_eq!(on_disk(&f), before);
    // A download then meets a file it knows nothing about: it may be the student's.
    f.sync(&f.options(true)).await.unwrap();
    assert_eq!(
        on_disk(&f),
        texts(&[
            ("501-slides.txt", "chlorophyll slides"),
            ("501-slides (my copy).txt", "slides + handwritten"),
            ("502-notes.txt", "stomata notes"),
        ])
    );
}

#[tokio::test]
async fn files_stay_when_the_data_folder_moves() {
    let mut f = Fixture::new().await;
    serve(&f, &[SLIDES, NOTES]).await;
    f.sync(&f.options(true)).await.unwrap();
    std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();
    std::fs::write(folder(&f).join("my notes.txt"), "exam tips").unwrap();
    let before = on_disk(&f);
    let moved = f.files.with_file_name("moved");
    std::fs::rename(&f.files, &moved).unwrap();
    f.files = moved;
    plain_syncs(&f).await;
    assert_eq!(on_disk(&f), before);
    // The database forgot the files' text with their place: it is read from clean copies.
    let report = f.sync(&f.options(true)).await.unwrap();
    assert_eq!(
        on_disk(&f),
        texts(&[
            ("501-slides.txt", "chlorophyll slides"),
            ("501-slides (my copy).txt", "slides + handwritten"),
            ("502-notes.txt", "stomata notes"),
            ("my notes.txt", "exam tips"),
        ])
    );
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert_eq!(named(&report, "501-slides (my copy).txt"), 1);
    assert_eq!(found(&f, "handwritten"), 0);
    assert_eq!((found(&f, "chlorophyll"), found(&f, "stomata")), (1, 1));
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_course_folder_is_the_students() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    let documents = f.files.with_file_name("documents");
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&f.files).unwrap();
    std::fs::write(documents.join("essay.txt"), "my essay").unwrap();
    std::os::unix::fs::symlink(&documents, folder(&f)).unwrap();
    f.sync(&f.options(true)).await.unwrap();
    plain_syncs(&f).await;
    assert_eq!(
        in_folder(&documents),
        texts(&[
            ("501-slides.txt", "chlorophyll slides"),
            ("essay.txt", "my essay"),
        ])
    );
}

#[tokio::test]
async fn two_addresses_of_one_canvas_leave_each_others_files_alone() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    f.sync(&f.options(true)).await.unwrap();
    // The same course at another address, in the same database and the same folder.
    let mut other = Fixture::new().await;
    other.db = f.db.clone();
    other.files = f.files.clone();
    other
        .store()
        .upsert_source(&SourceRecord {
            id: other.source.clone(),
            kind: SourceKind::Canvas,
            label: "Demo Canvas (other address)".into(),
            config: json!({ "base_url": other.canvas.uri() }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    serve(&other, &[SLIDES]).await;
    let before = on_disk(&f);
    plain_syncs(&other).await;
    assert_eq!(on_disk(&f), before);
    assert!(Path::new(&row(&f, 501).local_path.unwrap()).is_file());

    // Both downloaded it; the second then gets a version with another name. The old copy is
    // still the first one's.
    let (bin, took) = trash();
    let options = SyncOptions {
        trash: Some(bin),
        ..other.options(true)
    };
    other.sync(&options).await.unwrap();
    serve(&other, &[(501, "Week 3.txt", V2, "chlorophyll revised")]).await;
    other.sync(&options).await.unwrap();
    assert!(took.lock().unwrap().is_empty());
    assert_eq!(
        on_disk(&f),
        texts(&[
            ("501-slides.txt", "chlorophyll slides"),
            ("501-Week 3.txt", "chlorophyll revised"),
        ])
    );
}

/// A download sync that the student stops (or quits) while the text of the first file it
/// downloaded is being read.
async fn download_stopped_while_reading(f: &Fixture) {
    let cancel = CancelFlag::new();
    let mut options = f.options(true);
    options.extractor = pagelamp_core::ingest::Extractor::default().cancellable(cancel.clone());
    let stop = |progress| {
        if let SyncProgress::Step { stage, .. } = progress
            && stage == Some(SyncStage::DownloadingFiles)
        {
            cancel.cancel();
        }
    };
    let err = sync_with(&f.api(), &f.db, &f.source, &options, &stop)
        .await
        .unwrap_err();
    assert!(err.cancelled, "{err:?}");
}

/// When Canvas says this version is from.
fn dated(date: &str) -> Option<DateTime<Utc>> {
    Some(date.parse().unwrap())
}

#[tokio::test]
async fn a_copy_whose_reading_was_stopped_is_still_a_copy() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    // The sync that sees the file first is the one that downloads it.
    download_stopped_while_reading(&f).await;
    let slides = folder(&f).join("501-slides.txt");
    assert_eq!(row(&f, 501).text_status, TextStatus::Pending);
    assert_eq!(row(&f, 501).published_at, dated(V1));
    std::fs::write(&slides, "slides + handwritten").unwrap();
    let before = on_disk(&f);

    // The next sync keeps it, and reads it without downloading it again.
    f.sync(&f.options(false)).await.unwrap();
    assert_eq!(on_disk(&f), before);
    let now = row(&f, 501);
    assert_eq!(now.local_path.as_deref(), slides.to_str());
    assert_eq!(now.text_status, TextStatus::Ok);
    assert_eq!(now.published_at, dated(V1));
    let report = f.sync(&f.options(true)).await.unwrap();
    assert_eq!(report.files_downloaded, 0);
    assert_eq!(on_disk(&f), before);
}

#[tokio::test]
async fn a_new_version_whose_reading_was_stopped_is_read_by_the_next_sync() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    f.sync(&f.options(true)).await.unwrap();
    serve(&f, &[(501, "slides.txt", V2, "stomata instead")]).await;
    download_stopped_while_reading(&f).await;
    // The earlier version's text isn't this file's any more.
    let now = row(&f, 501);
    assert_eq!(now.text_status, TextStatus::Pending);
    assert_eq!(now.published_at, dated(V2));
    assert!(f.store().search("chlorophyll", None, 5).unwrap().is_empty());

    f.sync(&f.options(false)).await.unwrap();
    assert_eq!(row(&f, 501).text_status, TextStatus::Ok);
    assert_eq!(f.store().search("stomata", None, 5).unwrap().len(), 1);
    let report = f.sync(&f.options(true)).await.unwrap();
    assert_eq!(report.files_downloaded, 0);
}

/// The student wrote in a copy before its text was read, and then it is downloaded again: now
/// there is a clean one to read, even if nothing changed in Canvas but the date.
#[tokio::test]
async fn a_copy_changed_before_it_was_read_makes_way_for_a_clean_one() {
    for renamed in [false, true] {
        let f = Fixture::new().await;
        if renamed {
            // Its text was read under another name, from the same bytes.
            serve(&f, &[(501, "Week 3.txt", V1, "chlorophyll slides")]).await;
            f.sync(&f.options(true)).await.unwrap();
        }
        serve(&f, &[(501, "slides.txt", V2, "chlorophyll slides")]).await;
        download_stopped_while_reading(&f).await;
        assert_eq!(row(&f, 501).text_status, TextStatus::Pending);
        std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();

        serve(&f, &[(501, "slides.txt", V3, "chlorophyll slides")]).await;
        f.sync(&f.options(true)).await.unwrap();
        assert_eq!(on_disk(&f)["501-slides.txt"], "chlorophyll slides");
        assert_eq!(
            on_disk(&f)["501-slides (my copy).txt"],
            "slides + handwritten"
        );
        assert_eq!(row(&f, 501).text_status, TextStatus::Ok);
        assert_eq!(found(&f, "handwritten"), 0);
        assert_eq!(found(&f, "chlorophyll"), 1);
    }
}

/// A course that hides its Files list, with file 701 in this version linked from its syllabus.
async fn serve_linked(f: &Fixture, updated_at: &str, text: &str) {
    f.canvas.reset().await;
    f.storage.reset().await;
    f.get("/users/self", json!({"id": 1, "name": "Demo Student"}))
        .await;
    f.get(
        "/courses",
        json!([{"id": 101, "name": "Intro to Demo Studies", "course_code": "DEMO101",
                "syllabus_body": "<p>The <a href=\"/courses/101/files/701\">handout</a>.</p>"}]),
    )
    .await;
    f.get("/courses/101/tabs", json!([{"id": "modules"}])).await;
    f.get("/courses/101/modules", json!([])).await;
    f.get("/courses/101/assignments", json!([])).await;
    f.get("/announcements", json!([])).await;
    f.get("/planner/items", json!([])).await;
    let mut file = f.file(701, "handout.txt", 20);
    file["updated_at"] = json!(updated_at);
    f.get("/courses/101/files/701", file).await;
    content(f, 701, text).await;
}

/// Canvas is asked about a file it doesn't list only once a week. That is no reason to leave
/// the text of its copy unread until then.
#[tokio::test]
async fn a_linked_file_whose_reading_was_stopped_is_read_by_the_next_sync() {
    let f = Fixture::new().await;
    serve_linked(&f, V1, "xylem handout").await;
    f.sync(&f.options(true)).await.unwrap();
    assert_eq!(found(&f, "xylem"), 1);
    serve_linked(&f, V2, "phloem handout").await;
    download_stopped_while_reading(&f).await;
    assert_eq!(row(&f, 701).text_status, TextStatus::Pending);
    let about_the_file = async || {
        let requests = f.canvas.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|request| request.url.path().contains("/files/701"))
            .count()
    };
    let before = about_the_file().await;

    f.sync(&f.options(false)).await.unwrap();
    assert_eq!(row(&f, 701).text_status, TextStatus::Ok);
    assert_eq!(row(&f, 701).published_at, dated(V2));
    assert_eq!((found(&f, "xylem"), found(&f, "phloem")), (0, 1));
    assert_eq!(about_the_file().await, before, "Canvas isn't asked again");
}

/// The file left Canvas before its copy was read: there is no material to read it for.
#[tokio::test]
async fn an_unread_copy_of_a_file_that_left_canvas_stays_unread() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    download_stopped_while_reading(&f).await;
    assert_eq!(row(&f, 501).text_status, TextStatus::Pending);
    let before = on_disk(&f);
    serve(&f, &[NOTES]).await;
    let report = f.sync(&f.options(false)).await.unwrap();
    assert_eq!(report.warnings, Vec::<String>::new());
    assert!(!has_material(&f, "/file/501") && has_material(&f, "/file/502"));
    assert_eq!(on_disk(&f), before);
    assert_eq!(found(&f, "chlorophyll"), 0);
}

/// After an update a copy is read again for a better text (`read_again`), whether Canvas has a newer
/// version or not: what the student wrote in it is still theirs.
#[tokio::test]
async fn a_copy_that_is_read_again_brings_in_nothing_of_the_students() {
    let too_long = "x".repeat(2000); // more than `max_file_bytes`, though the list says 20
    for (version, download) in [
        ((501, "slides.txt", V1, "chlorophyll slides"), false),
        ((501, "slides.txt", V2, "stomata instead"), false),
        ((501, "slides.txt", V2, too_long.as_str()), true),
    ] {
        for changed in [false, true] {
            let f = Fixture::new().await;
            serve(&f, &[SLIDES]).await;
            f.sync(&f.options(true)).await.unwrap();
            let id = row(&f, 501).id;
            let chunk = Chunk {
                material_id: id.clone(),
                ord: 0,
                locator: None,
                text: "an earlier version's text".into(),
            };
            f.store().replace_chunks(&id, &[chunk]).unwrap();
            let listed = json!({ "version": 1, "materials": { id.as_str(): 0 } });
            f.store().set_setting(READ_AGAIN_KEY, &listed).unwrap();
            if changed {
                std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();
            }
            let before = on_disk(&f);

            serve(&f, &[version]).await;
            f.sync(&f.options(download)).await.unwrap();
            assert_eq!(on_disk(&f), before);
            assert_eq!(row(&f, 501).published_at, dated(V1));
            let texts = ["chlorophyll", "earlier", "handwritten"].map(|word| found(&f, word));
            let case = (version.2, download, changed);
            assert_eq!(
                texts,
                if changed { [0, 1, 0] } else { [1, 0, 0] },
                "{case:?}"
            );
            assert!(
                f.store().text_to_read_again().unwrap().is_empty(),
                "{case:?}"
            );
        }
    }
}

/// The app shows only the first lines of a download's notes. Files over the size limit are
/// named at every download; where the student's copy is now is said once.
#[tokio::test]
async fn where_a_changed_copy_is_comes_before_the_files_over_the_size_limit() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    f.sync(&f.options(true)).await.unwrap();
    std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();
    serve(&f, &[(501, "slides.txt", V2, "chlorophyll revised")]).await;
    let mut slides = f.file(501, "slides.txt", 20);
    slides["updated_at"] = json!(V2);
    let recording = |id| f.file(id, &format!("lecture {id}.mp4"), 5000);
    Mock::given(method("GET"))
        .and(path("/api/v1/courses/101/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            recording(401),
            recording(402),
            recording(403),
            slides
        ])))
        .with_priority(1)
        .mount(&f.canvas)
        .await;
    let report = f.sync(&f.options(true)).await.unwrap();
    assert_eq!(report.warnings.len(), 4, "{:?}", report.warnings);
    assert!(report.warnings[0].contains("501-slides (my copy).txt"));
    assert_eq!(named(&report, "larger than the download limit"), 3);
}

#[tokio::test]
async fn a_failed_download_changes_nothing() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    f.sync(&f.options(true)).await.unwrap();
    std::fs::write(folder(&f).join("501-slides.txt"), "slides + handwritten").unwrap();
    let before = on_disk(&f);
    let too_long = "x".repeat(2000); // more than `max_file_bytes`, though the list says 20
    serve(&f, &[(501, "slides.txt", V2, &too_long)]).await;
    let report = f.sync(&f.options(true)).await.unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("kept the earlier copy")),
        "{:?}",
        report.warnings
    );
    assert_eq!(on_disk(&f), before);
    // The earlier copy keeps its date and its text: the next download asks again.
    assert_eq!(row(&f, 501).published_at, dated(V1));
    assert_eq!(f.store().search("chlorophyll", None, 5).unwrap().len(), 1);

    // A file that was never downloaded has its date all the same.
    serve(&f, &[SLIDES, (502, "notes.txt", V2, &too_long)]).await;
    f.sync(&f.options(true)).await.unwrap();
    let notes = row(&f, 502);
    assert_eq!(notes.text_status, TextStatus::NotDownloaded);
    assert_eq!(notes.published_at, dated(V2));
}

#[tokio::test]
async fn only_pagelamps_own_unfinished_download_is_cleaned_up() {
    let f = Fixture::new().await;
    serve(&f, &[SLIDES]).await;
    f.sync(&f.options(true)).await.unwrap();
    // A killed sync left one; the others only look like it.
    let partial = folder(&f).join(crate::copies::PARTIAL_NAME);
    std::fs::write(&partial, "half a fi").unwrap();
    std::fs::write(folder(&f).join("501-slides.txt.part"), "mine").unwrap();
    std::fs::write(folder(&f).join("draft.part"), "mine too").unwrap();
    plain_syncs(&f).await;
    assert_eq!(
        on_disk(&f),
        texts(&[
            ("501-slides.txt", "chlorophyll slides"),
            ("501-slides.txt.part", "mine"),
            ("draft.part", "mine too"),
        ])
    );
    // And it is no obstacle to the next download.
    std::fs::write(&partial, "half a fi").unwrap();
    serve(&f, &[(501, "slides.txt", V2, "chlorophyll revised")]).await;
    f.sync(&f.options(true)).await.unwrap();
    assert_eq!(on_disk(&f)["501-slides.txt"], "chlorophyll revised");
    assert!(!partial.exists());
}
