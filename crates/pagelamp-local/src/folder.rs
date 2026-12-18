//! Folder source: `<root>/<COURSE>/**` → courses, modules, materials (see the crate docs).
//!
//! First `course_folders::settle` compares the folders with the courses of the source: what is
//! missing, what was renamed. Then the sync order per course: one short transaction writes the
//! course, its modules and every material's metadata and prunes what disappeared; then each
//! supported file is indexed with `ingest::index_file` OUTSIDE any transaction (text extraction
//! is slow and must not hold the write lock). Unchanged files are skipped cheaply by ingest.
//!
//! Files that turn up here with the content of a course the AI app may not read close this
//! course too (`CourseDir::closed_by`): its AI access goes off in that first transaction. Each
//! file is judged again in the transaction that stores its text, because the student can move
//! files while a sync runs.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use chrono::{DateTime, NaiveDate, SubsecRound, Utc};
use pagelamp_core::Store;
use pagelamp_core::ingest::{self, Extractor, IndexOutcome};
use pagelamp_core::model::{CourseUpsert, MaterialKind, MaterialUpsert, Module, TextStatus};
use pagelamp_core::source::{ProgressFn, SourceError, SyncProgress, SyncStage};
use pagelamp_core::store::{COPIED_FILES_KEY, REMEMBERED_FILES_KEY};
use pagelamp_core::timeline::parse_week_hint;
use regex::Regex;
use walkdir::WalkDir;

use crate::FolderSyncReport;
use crate::course_folders::{self, ClosedCourse, CourseFolder, Listing};

/// Leading course-code token of a directory name, e.g. "CSC413H1 Neural Nets" → "CSC413H1",
/// "mat 137 notes" → "MAT137". Case-insensitive; the result is upper-cased without spaces.
static COURSE_CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^([A-Z]{2,4})\s?(\d{3}[A-Z0-9]*)(?:$|[\s_\-–—.,:(])").expect("valid regex")
});

/// Per-course metadata files (skipped as materials).
const COURSE_FILES: [&str; 2] = ["course.toml", "course.json"];

pub(crate) fn sync_folder(
    store: &Store,
    source_id: &str,
    root: &Path,
    default_term_start: Option<NaiveDate>,
    extractor: &Extractor,
    progress: ProgressFn<'_>,
) -> Result<FolderSyncReport, SourceError> {
    // Only the folder's own name: this message is shown to the AI app by `sync_status`, and
    // the full path would include the user name.
    let not_found = || {
        let name = root
            .file_name()
            .map(|n| format!(" '{}'", n.to_string_lossy()))
            .unwrap_or_default();
        SourceError::not_found(format!(
            "The course folder{name} does not exist or cannot be read."
        ))
    };
    if !root.is_dir() {
        return Err(not_found());
    }
    let listing = Listing::read(root).map_err(|_| not_found())?;
    let settled = course_folders::settle(store, source_id, &listing, extractor)?;

    let mut report = FolderSyncReport::default();
    for message in settled.messages {
        progress(SyncProgress::Warning(message.clone()));
        report.warnings.push(message);
    }
    // Removed courses (calendar design §5) are not read. The student's folder is never changed.
    let tombstones = store.tombstone_states(source_id)?;
    for folder in &settled.folders {
        if tombstones
            .get(&folder.key)
            .is_some_and(|state| state.skipped_by_sync())
        {
            continue;
        }
        report.courses += 1;
        let course = CourseDir {
            source_id,
            folder,
            default_term_start,
            extractor,
            closed: &settled.closed,
        };
        course.sync(store, progress, &mut report)?;
    }
    Ok(report)
}

/// One course directory being synced.
pub(crate) struct CourseDir<'a> {
    pub source_id: &'a str,
    pub folder: &'a CourseFolder,
    pub default_term_start: Option<NaiveDate>,
    pub extractor: &'a Extractor,
    /// The source's courses the AI app may not read.
    pub closed: &'a [ClosedCourse],
}

/// Whose text a file holds (`CourseDir::origin`).
enum Origin<'a> {
    /// The course's own, as far as anyone can tell.
    Own,
    /// Also that of a closed course, which still has it.
    Copy,
    /// That of a closed course.
    ClosedBy(&'a ClosedCourse),
}

/// A file found under a course directory.
pub(crate) struct FoundFile {
    pub path: PathBuf,
    pub material: MaterialUpsert,
    pub supported: bool,
}

impl CourseDir<'_> {
    fn sync(
        &self,
        store: &Store,
        progress: ProgressFn<'_>,
        report: &mut FolderSyncReport,
    ) -> Result<(), SourceError> {
        let warn = |report: &mut FolderSyncReport, message: String| {
            progress(SyncProgress::Warning(message.clone()));
            report.warnings.push(message);
        };
        let CourseFolder {
            dir_name,
            path: dir,
            key,
            course_id,
            ..
        } = self.folder;
        let meta = match read_course_meta(dir) {
            Ok(meta) => meta,
            Err(message) => {
                warn(report, format!("{dir_name}: {message}"));
                CourseMeta::default()
            }
        };
        for message in &meta.warnings {
            warn(report, format!("{dir_name}: {message}"));
        }
        let code = meta.code.clone().or_else(|| course_code(dir_name));
        let label = code.clone().unwrap_or_else(|| dir_name.clone());
        progress(SyncProgress::Step {
            message: format!("{label}: scanning files"),
            current: None,
            total: None,
            stage: Some(SyncStage::ScanningFiles),
            course: Some(label.clone()),
        });

        let (modules, files, walk_complete) = self.scan(|message| warn(report, message));
        // course.toml `outline = "…"`: the file it names, as a material of this course.
        let outline = match meta.outline.as_deref() {
            Some(path) => {
                let path = path.trim_start_matches("./").replace('\\', "/");
                let id = format!("{}/file/{key}/{path}", self.source_id);
                if files.iter().any(|f| f.material.id == id) {
                    Some(id)
                } else {
                    warn(
                        report,
                        format!(
                            "{dir_name}: course.toml names the outline {path:?}, which isn't in \
                             the folder"
                        ),
                    );
                    None
                }
            }
            None => None,
        };
        let closed_by = self.closed_text(store, &files)?;
        let upsert = CourseUpsert {
            id: course_id.clone(),
            source_id: self.source_id.to_string(),
            external_id: key.clone(),
            code,
            name: meta.name.unwrap_or_else(|| dir_name.clone()),
            term_start: meta.term_start.or(self.default_term_start),
            term_end: meta.term_end,
            url: url::Url::from_directory_path(dir).ok().map(String::from),
            syllabus_text: None,
            lms: Default::default(),
        };
        store.in_transaction(|store| {
            store.upsert_course(&upsert)?;
            if closed_by.is_some() {
                self.close(store)?;
            }
            store.replace_modules(course_id, &modules)?;
            for file in &files {
                store.upsert_material(&file.material)?;
                if !file.supported {
                    // Listed so students still see it; never read or hashed.
                    store.set_text_state(&file.material.id, TextStatus::Unsupported, None, None)?;
                }
            }
            if walk_complete {
                let keep: Vec<String> = files.iter().map(|f| f.material.id.clone()).collect();
                store.prune_materials(course_id, &keep)?;
            }
            store.set_named_outline(course_id, outline.as_deref())?;
            store.set_course_institution(course_id, meta.institution.as_deref())?;
            Ok(())
        })?;
        let closed_message = |closed: &ClosedCourse| {
            format!(
                "{dir_name}: AI access is off for this course now, because it holds files of \
                 {:?}, which your AI app may not read. You can turn it on in the course's settings",
                closed.name
            )
        };
        if let Some(closed) = closed_by {
            warn(report, closed_message(closed));
        }
        if !walk_complete {
            warn(
                report,
                format!(
                    "{label}: some folders could not be read; nothing was removed from this course"
                ),
            );
        }
        report.modules += modules.len();
        report.materials += files.len();

        // Set by the check below, in the transaction that stores the file.
        let closed_now: Cell<Option<&ClosedCourse>> = Cell::new(None);
        let check = |store: &Store, hash: &str| {
            closed_now.set(self.judge_new_text(store, hash)?);
            Ok(())
        };
        let mut all_read = walk_complete;
        let supported: Vec<&FoundFile> = files.iter().filter(|f| f.supported).collect();
        for (index, file) in supported.iter().enumerate() {
            if self.extractor.is_cancelled() {
                return Err(SourceError::cancelled());
            }
            progress(SyncProgress::Step {
                message: format!("{label}: indexing files"),
                current: Some(to_u32(index + 1)),
                total: Some(to_u32(supported.len())),
                stage: Some(SyncStage::IndexingFiles),
                course: Some(label.clone()),
            });
            let mime = file.material.mime.as_deref();
            let outcome = ingest::index_file_checked(
                store,
                &file.material.id,
                &file.path,
                mime,
                self.extractor,
                &check,
            );
            if let Some(closed) = closed_now.take()
                && outcome.is_ok()
            {
                warn(report, closed_message(closed));
            }
            if let Some(message) = self.extractor.take_warning() {
                warn(report, message);
            }
            match outcome {
                // A file the text reader already failed on is not read again (see ingest).
                Ok(IndexOutcome::Unchanged | IndexOutcome::Skipped(_)) => {
                    report.files_unchanged += 1
                }
                Ok(IndexOutcome::Indexed { .. }) => report.files_indexed += 1,
                Ok(IndexOutcome::Empty) => {
                    report.files_indexed += 1;
                    warn(
                        report,
                        format!("{}: no extractable text (scanned?)", file.material.title),
                    );
                }
                Ok(IndexOutcome::Unsupported) => {}
                // Tried again next sync; the extractor's warning covers every such file.
                Ok(IndexOutcome::Deferred(_)) => all_read = false,
                Ok(IndexOutcome::Failed(message)) => {
                    warn(report, format!("{}: {message}", file.material.title));
                }
                // The file vanished or became unreadable during the sync: not fatal.
                Err(pagelamp_core::Error::Io(err)) => {
                    all_read = false;
                    warn(
                        report,
                        format!("{}: could not read the file ({err})", file.material.title),
                    );
                }
                Err(other) => return Err(other.into()),
            }
        }
        // The files of an open course are known from what was read of them now; what was
        // remembered while its folder was missing has done its part.
        if all_read
            && store
                .get_course(course_id)?
                .is_some_and(|course| !course_folders::is_closed(&course))
        {
            store.forget_files(REMEMBERED_FILES_KEY, |id| id == course_id)?;
        }
        Ok(())
    }

    /// The closed course whose text this folder holds, if there is one: looked for before the
    /// course is written, so that a folder with such files is closed from the start.
    ///
    /// Only files that are new here, or changed, can bring such text in, or copies that were
    /// left alone until now (`COPIED_FILES_KEY`). A file that can't be read now is judged when
    /// it is (`judge_new_text`).
    fn closed_text(
        &self,
        store: &Store,
        files: &[FoundFile],
    ) -> Result<Option<&ClosedCourse>, SourceError> {
        if !self.can_be_closed(store)? {
            return Ok(None);
        }
        let read_at: BTreeMap<String, Option<DateTime<Utc>>> = store
            .list_materials(&self.folder.course_id)?
            .into_iter()
            .filter(|file| {
                let hash = file.content_hash.as_ref();
                hash.is_some_and(|hash| self.folder.known_files.contains(hash))
            })
            .map(|file| (file.id, file.published_at))
            .collect();
        for file in files.iter().filter(|file| file.supported) {
            let modified = file.material.published_at.map(|at| at.trunc_subsecs(0));
            if read_at.get(&file.material.id) == Some(&modified) && modified.is_some() {
                continue;
            }
            if self.extractor.is_cancelled() {
                return Err(SourceError::cancelled());
            }
            let Ok(hash) = ingest::sha256_file(&file.path) else {
                continue;
            };
            if let Origin::ClosedBy(course) = self.origin(store, &hash)? {
                return Ok(Some(course));
            }
        }
        Ok(None)
    }

    /// Judge a file's content in the transaction that stores its text: it closes the course
    /// (which one it came from is returned), or is kept in mind as a copy.
    fn judge_new_text(
        &self,
        store: &Store,
        hash: &str,
    ) -> pagelamp_core::Result<Option<&ClosedCourse>> {
        if !self.can_be_closed(store)? {
            return Ok(None);
        }
        match self.origin(store, hash)? {
            Origin::Own => Ok(None),
            Origin::Copy => {
                let mut copies = store.file_record(COPIED_FILES_KEY)?;
                let own = copies.entry(self.folder.course_id.clone()).or_default();
                own.insert(hash.to_string());
                store.set_file_record(COPIED_FILES_KEY, &copies)?;
                Ok(None)
            }
            Origin::ClosedBy(course) => {
                self.close(store)?;
                Ok(Some(course))
            }
        }
    }

    /// Whether there is anything to look for: not in a course the AI app may not read anyway.
    /// (So a student who turns AI access on again isn't overruled by the next sync: the files
    /// are the course's own by then.)
    fn can_be_closed(&self, store: &Store) -> pagelamp_core::Result<bool> {
        Ok(self
            .closed
            .iter()
            .any(|c| c.course_id != self.folder.course_id)
            && store
                .get_course(&self.folder.course_id)?
                .is_none_or(|course| course.ai_materials().is_readable()))
    }

    /// Turn AI access off for this course.
    fn close(&self, store: &Store) -> pagelamp_core::Result<()> {
        store.set_course_ai_access(&self.folder.course_id, false)?;
        store.forget_files(COPIED_FILES_KEY, |id| id == self.folder.course_id)
    }

    /// Whose text a file with this content is. A folder whose name is new is closed by any file
    /// of a closed course: parts of that course may have moved here. A course that was there
    /// before is closed only by a file that the closed course doesn't have any more, else every
    /// shared handout would close it.
    fn origin(&self, store: &Store, hash: &str) -> pagelamp_core::Result<Origin<'_>> {
        if self.folder.known_files.contains(hash) {
            return Ok(Origin::Own);
        }
        let mut origin = Origin::Own;
        for course in self.closed {
            if course.course_id == self.folder.course_id || !course.knows(store, hash)? {
                continue;
            }
            if self.folder.is_new || !course.holds(store, self.source_id, self.extractor, hash)? {
                return Ok(Origin::ClosedBy(course));
            }
            origin = Origin::Copy;
        }
        Ok(origin)
    }

    /// Walk the course directory: modules (first-level sub-directories) and files.
    /// `walk_complete` is false when any part could not be read (then nothing is pruned).
    pub(crate) fn scan(&self, mut warn: impl FnMut(String)) -> (Vec<Module>, Vec<FoundFile>, bool) {
        let dir = self.folder.path.as_path();
        let dir_name = self.folder.dir_name.as_str();
        let mut modules: BTreeMap<String, Module> = BTreeMap::new();
        let mut files = Vec::new();
        let mut walk_complete = true;
        let walker = WalkDir::new(dir)
            .follow_links(false)
            .min_depth(1)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|entry| !is_hidden(&entry.file_name().to_string_lossy()));
        for entry in walker {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    walk_complete = false;
                    // Relative to the source folder: never the absolute path (user name).
                    let place = err
                        .path()
                        .and_then(|p| p.strip_prefix(dir).ok())
                        .map_or_else(
                            || dir_name.to_string(),
                            |rest| Path::new(dir_name).join(rest).display().to_string(),
                        );
                    warn(format!("could not read {place}"));
                    continue;
                }
            };
            let file_type = entry.file_type();
            if file_type.is_symlink() {
                continue;
            }
            let Ok(relative) = entry.path().strip_prefix(dir) else {
                continue;
            };
            let parts: Vec<String> = relative
                .components()
                .filter_map(|c| match c {
                    Component::Normal(part) => Some(part.to_string_lossy().to_string()),
                    _ => None,
                })
                .collect();
            if file_type.is_dir() {
                if let [module_dir] = parts.as_slice() {
                    let id = self.module_id(module_dir);
                    modules.insert(
                        id.clone(),
                        Module {
                            id,
                            course_id: self.folder.course_id.clone(),
                            name: module_dir.clone(),
                            position: None,
                            unlock_at: None,
                            week_hint: parse_week_hint(module_dir),
                        },
                    );
                }
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            if let [only] = parts.as_slice()
                && COURSE_FILES.contains(&only.to_ascii_lowercase().as_str())
            {
                continue;
            }
            files.push(self.found_file(entry.path(), &parts, entry.metadata().ok()));
        }
        let mut modules: Vec<Module> = modules.into_values().collect();
        for (position, module) in modules.iter_mut().enumerate() {
            module.position = Some(position as i64);
        }
        (modules, files, walk_complete)
    }

    fn found_file(
        &self,
        path: &Path,
        parts: &[String],
        metadata: Option<std::fs::Metadata>,
    ) -> FoundFile {
        let file_name = parts.last().cloned().unwrap_or_default();
        let stem = Path::new(&file_name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        // Week: the file's own name, else the nearest enclosing folder that names a week.
        let week_hint = parse_week_hint(&stem).or_else(|| {
            parts[..parts.len().saturating_sub(1)]
                .iter()
                .rev()
                .find_map(|dir| parse_week_hint(dir))
        });
        let module_id = (parts.len() > 1).then(|| self.module_id(&parts[0]));
        let mime = mime_guess::from_path(path).first_raw().map(str::to_string);
        let supported = pagelamp_extract::is_supported(path, mime.as_deref());
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let published_at = metadata
            .and_then(|m| m.modified().ok())
            .map(DateTime::<Utc>::from);
        FoundFile {
            path: path.to_path_buf(),
            supported,
            material: MaterialUpsert {
                id: format!(
                    "{}/file/{}/{}",
                    self.source_id,
                    self.folder.key,
                    parts.join("/")
                ),
                course_id: self.folder.course_id.clone(),
                module_id,
                kind: MaterialKind::File,
                title: file_name,
                url: url::Url::from_file_path(&absolute).ok().map(String::from),
                local_path: Some(absolute.to_string_lossy().to_string()),
                mime,
                published_at,
                week_hint,
            },
        }
    }

    fn module_id(&self, module_dir: &str) -> String {
        format!("{}/module/{}/{module_dir}", self.source_id, self.folder.key)
    }
}

/// Values from `course.toml` / `course.json`.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct CourseMeta {
    pub code: Option<String>,
    pub name: Option<String>,
    pub term_start: Option<NaiveDate>,
    pub term_end: Option<NaiveDate>,
    /// The course's outline, a path inside the course folder (a syllabus-reading candidate).
    pub outline: Option<String>,
    /// The school, for its session codes and calendar (calendar design §6.3, D50): only
    /// "uoft" is known.
    pub institution: Option<String>,
    /// One message per setting we don't know (a typo would otherwise be silently ignored).
    pub warnings: Vec<String>,
}

/// The settings `course.toml` / `course.json` may contain.
const COURSE_KEYS: [&str; 6] = [
    "code",
    "name",
    "term_start",
    "term_end",
    "outline",
    "institution",
];

/// The schools `institution` may name.
const KNOWN_INSTITUTIONS: [&str; 1] = ["uoft"];

/// `institution` as a known school, or a warning and none.
fn known_institution(meta: &mut CourseMeta, file: &str) {
    let Some(value) = meta.institution.take() else {
        return;
    };
    let lower = value.to_ascii_lowercase();
    if KNOWN_INSTITUTIONS.contains(&lower.as_str()) {
        meta.institution = Some(lower);
    } else {
        let value: String = value.chars().take(40).collect();
        meta.warnings.push(format!(
            "{file}: institution {value:?} isn't a school PageLamp knows (use \"uoft\"); ignored"
        ));
    }
}

/// Warnings for known settings whose value is not text (or a date), e.g. `code = 101`.
fn wrong_types(file: &str, wrong: impl Fn(&str) -> bool) -> Vec<String> {
    COURSE_KEYS
        .iter()
        .filter(|key| wrong(key))
        .map(|key| {
            let expected = if key.starts_with("term_") {
                "a date like 2026-09-08"
            } else {
                "text in quotes"
            };
            format!("{file}: {key} must be {expected}; ignored")
        })
        .collect()
}

/// Warnings for the keys of a course file that aren't `COURSE_KEYS`.
fn unknown_keys<'a>(file: &str, keys: impl Iterator<Item = &'a String>) -> Vec<String> {
    keys.filter(|key| !COURSE_KEYS.contains(&key.as_str()))
        .map(|key| {
            let key: String = key.chars().take(40).collect();
            format!(
                "{file}: unknown setting {key:?} ignored (use {})",
                COURSE_KEYS.join(", ")
            )
        })
        .collect()
}

/// Largest `course.toml` / `course.json` we read (they hold four short settings).
const MAX_COURSE_FILE_BYTES: u64 = 64 * 1024;

/// The text of the course file at `path`, `Ok(None)` when there is none. Like the rest of the
/// walk it never follows a link: a linked file could be anything on the computer, and its
/// text would end up in warnings and logs. Messages never quote the file's content.
fn read_course_file(path: &Path, name: &str) -> Result<Option<String>, String> {
    use std::io::Read;
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("{name} could not be read ({})", err.kind())),
    };
    if metadata.file_type().is_symlink() {
        return Err(format!("{name} is a link to another file and was ignored"));
    }
    if !metadata.is_file() {
        return Ok(None);
    }
    let too_large = || {
        format!(
            "{name} is larger than {} KB and was ignored",
            MAX_COURSE_FILE_BYTES / 1024
        )
    };
    if metadata.len() > MAX_COURSE_FILE_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_COURSE_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|err| format!("{name} could not be read ({})", err.kind()))?;
    if bytes.len() as u64 > MAX_COURSE_FILE_BYTES {
        return Err(too_large());
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| format!("{name} is not UTF-8 text"))
}

/// "line L, column C" of byte `offset` in `text`.
fn position(text: &str, offset: usize) -> String {
    let mut end = offset.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let before = &text[..end];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    format!("line {line}, column {column}")
}

/// Read `course.toml` (preferred) or `course.json` in `dir`. Missing files → defaults; a
/// malformed, linked or oversized file → `Err(message)` (the caller warns and ignores it).
pub(crate) fn read_course_meta(dir: &Path) -> Result<CourseMeta, String> {
    if let Some(text) = read_course_file(&dir.join("course.toml"), "course.toml")? {
        let table: toml::Table = toml::from_str(&text).map_err(|err| {
            let at = err
                .span()
                .map(|span| format!(" at {}", position(&text, span.start)))
                .unwrap_or_default();
            format!("course.toml is not valid TOML{at}")
        })?;
        let text_of = |key: &str| match table.get(key)? {
            toml::Value::String(s) => Some(s.clone()),
            // Bare TOML dates: term_start = 2026-09-08
            toml::Value::Datetime(dt) => dt.date.map(|d| d.to_string()),
            _ => None,
        };
        let mut meta = meta_from(text_of).map_err(|err| format!("course.toml: {err}"))?;
        meta.warnings = unknown_keys("course.toml", table.keys());
        meta.warnings.extend(wrong_types("course.toml", |key| {
            table.contains_key(key) && text_of(key).is_none()
        }));
        if std::fs::symlink_metadata(dir.join("course.json")).is_ok() {
            meta.warnings
                .push("course.json is ignored because there is a course.toml".to_string());
        }
        known_institution(&mut meta, "course.toml");
        return Ok(meta);
    }
    if let Some(text) = read_course_file(&dir.join("course.json"), "course.json")? {
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|err| {
            format!(
                "course.json is not valid JSON at line {}, column {}",
                err.line(),
                err.column()
            )
        })?;
        let text_of = |key: &str| value.get(key)?.as_str().map(str::to_string);
        let mut meta = meta_from(text_of).map_err(|err| format!("course.json: {err}"))?;
        if let Some(object) = value.as_object() {
            meta.warnings = unknown_keys("course.json", object.keys());
            meta.warnings.extend(wrong_types("course.json", |key| {
                object.contains_key(key) && text_of(key).is_none()
            }));
        }
        known_institution(&mut meta, "course.json");
        return Ok(meta);
    }
    Ok(CourseMeta::default())
}

fn meta_from(get: impl Fn(&str) -> Option<String>) -> Result<CourseMeta, String> {
    let text = |key: &str| {
        get(key)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let date = |key: &str| -> Result<Option<NaiveDate>, String> {
        text(key)
            .map(|v| {
                NaiveDate::parse_from_str(&v, "%Y-%m-%d")
                    .map_err(|_| format!("{key} must be a date like 2026-09-08"))
            })
            .transpose()
    };
    Ok(CourseMeta {
        code: text("code"),
        name: text("name"),
        term_start: date("term_start")?,
        term_end: date("term_end")?,
        outline: text("outline"),
        institution: text("institution"),
        warnings: Vec::new(),
    })
}

/// Course code from a directory name (see `COURSE_CODE`).
pub(crate) fn course_code(dir_name: &str) -> Option<String> {
    let captures = COURSE_CODE.captures(dir_name.trim())?;
    Some(format!("{}{}", &captures[1], &captures[2]).to_ascii_uppercase())
}

pub(crate) fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn course_codes_from_directory_names() {
        assert_eq!(
            course_code("DEMO101H1 Intro to Demo Studies").as_deref(),
            Some("DEMO101H1")
        );
        assert_eq!(course_code("demo 101 notes").as_deref(), Some("DEMO101"));
        assert_eq!(course_code("ABC123"), Some("ABC123".into()));
        assert_eq!(
            course_code("MAT137Y1-lectures").as_deref(),
            Some("MAT137Y1")
        );
        assert_eq!(course_code("Intro to Demo Studies"), None);
        assert_eq!(course_code("DEMOS101"), None, "5 letters is not a code");
        assert_eq!(course_code("AB12 notes"), None);
    }

    #[test]
    fn course_meta_names_a_known_institution() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("course.toml"), "institution = \"UofT\"\n").unwrap();
        let meta = read_course_meta(dir.path()).unwrap();
        assert_eq!(meta.institution.as_deref(), Some("uoft"));
        assert!(meta.warnings.is_empty(), "{:?}", meta.warnings);
        std::fs::remove_file(dir.path().join("course.toml")).unwrap();
        std::fs::write(
            dir.path().join("course.json"),
            r#"{"institution": "elsewhere"}"#,
        )
        .unwrap();
        let meta = read_course_meta(dir.path()).unwrap();
        assert_eq!(meta.institution, None);
        assert_eq!(
            meta.warnings,
            [
                "course.json: institution \"elsewhere\" isn't a school PageLamp knows (use \"uoft\"); ignored"
            ]
        );
    }

    #[test]
    fn course_meta_from_toml_and_json() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_course_meta(dir.path()).unwrap(), CourseMeta::default());

        std::fs::write(
            dir.path().join("course.json"),
            r#"{"code": "DEMO202", "name": "Advanced Demo Studies", "term_start": "2026-09-08"}"#,
        )
        .unwrap();
        let meta = read_course_meta(dir.path()).unwrap();
        assert_eq!(meta.code.as_deref(), Some("DEMO202"));
        assert_eq!(meta.term_start, NaiveDate::from_ymd_opt(2026, 9, 8));

        // course.toml wins; bare TOML dates and strings both work.
        std::fs::write(
            dir.path().join("course.toml"),
            "code = \"DEMO303\"\nterm_start = 2026-09-10\nterm_end = \"2026-12-20\"\n",
        )
        .unwrap();
        let meta = read_course_meta(dir.path()).unwrap();
        assert_eq!(meta.code.as_deref(), Some("DEMO303"));
        assert_eq!(meta.name, None);
        // (course.json from above is still there.)
        assert_eq!(
            meta.warnings,
            ["course.json is ignored because there is a course.toml"]
        );
        assert_eq!(meta.term_start, NaiveDate::from_ymd_opt(2026, 9, 10));
        assert_eq!(meta.term_end, NaiveDate::from_ymd_opt(2026, 12, 20));

        // Settings of the wrong type, and a course.json next to course.toml, are reported.
        std::fs::write(
            dir.path().join("course.toml"),
            "code = 101\nterm_end = 7\nname = \"Demo\"\n",
        )
        .unwrap();
        let meta = read_course_meta(dir.path()).unwrap();
        assert_eq!(meta.name.as_deref(), Some("Demo"));
        assert_eq!(meta.code, None);
        let warnings = meta.warnings.join("\n");
        assert!(
            warnings.contains("code must be text in quotes"),
            "{warnings}"
        );
        assert!(warnings.contains("term_end must be a date"), "{warnings}");
        assert!(warnings.contains("course.json is ignored"), "{warnings}");
        std::fs::remove_file(dir.path().join("course.json")).unwrap();

        // A misspelt setting is reported, not silently ignored.
        std::fs::write(
            dir.path().join("course.toml"),
            "code = \"DEMO303\"\nterm_sart = 2026-09-10\n",
        )
        .unwrap();
        let meta = read_course_meta(dir.path()).unwrap();
        assert_eq!(meta.code.as_deref(), Some("DEMO303"));
        assert_eq!(meta.warnings.len(), 1);
        assert!(
            meta.warnings[0].contains("unknown setting \"term_sart\""),
            "{:?}",
            meta.warnings
        );

        std::fs::write(
            dir.path().join("course.toml"),
            "term_start = \"next monday\"\n",
        )
        .unwrap();
        assert!(
            read_course_meta(dir.path())
                .unwrap_err()
                .contains("term_start")
        );
        std::fs::write(
            dir.path().join("course.toml"),
            "code = \"DEMO303\"\nname = [unclosed secret-text",
        )
        .unwrap();
        let err = read_course_meta(dir.path()).unwrap_err();
        assert!(
            err.starts_with("course.toml is not valid TOML at line 2"),
            "{err}"
        );
        assert!(!err.contains("secret-text"), "{err}");
    }

    #[test]
    fn course_files_that_are_links_or_huge_are_ignored_without_quoting_them() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("course.json"), "{\"name\": secret-text}").unwrap();
        let err = read_course_meta(dir.path()).unwrap_err();
        assert!(
            err.starts_with("course.json is not valid JSON at line 1"),
            "{err}"
        );
        assert!(!err.contains("secret-text"), "{err}");

        std::fs::write(
            dir.path().join("course.toml"),
            "x".repeat(MAX_COURSE_FILE_BYTES as usize + 1),
        )
        .unwrap();
        assert!(
            read_course_meta(dir.path())
                .unwrap_err()
                .contains("larger than 64 KB")
        );

        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let target = outside.path().join("private.toml");
            std::fs::write(&target, "name = \"secret-text\"\n").unwrap();
            std::fs::remove_file(dir.path().join("course.toml")).unwrap();
            std::os::unix::fs::symlink(&target, dir.path().join("course.toml")).unwrap();
            let err = read_course_meta(dir.path()).unwrap_err();
            assert!(err.contains("is a link"), "{err}");
            assert!(!err.contains("secret-text"), "{err}");
        }
    }
}
