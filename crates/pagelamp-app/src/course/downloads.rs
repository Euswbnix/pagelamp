//! A removed course's folders of downloads (`files/<CODE>-<Canvas id>/`): which ones are its own,
//! and how the files a student keeps get a folder that nothing in PageLamp ever touches again
//! (docs/design/v0.3-course-calendar.md §8.3). `course::removal` and `App::remove_source` hold
//! `sync.lock` around everything here.
//!
//! When the course comes back, its downloads go to the course's folder again, and a later removal
//! takes that folder with all that is in it. So kept files never stay there: the folder is renamed
//! to `<name> (kept)`, or `<name> 2 (kept)` when that name is taken. No later sync, purge or source
//! removal finds such a name: a course's folder never has parentheses in its name, and ends in its
//! Canvas id.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Component, Path, PathBuf};

use pagelamp_core::removal::{SetAside, Tombstone, TombstoneState};
use pagelamp_core::store::Store;

#[cfg(test)]
pub(crate) use super::removal_walk::step;
use crate::{AppError, AppErrorKind, Result};

/// A place where PageLamp may quit: the tests quit at every one of them.
#[cfg(not(test))]
#[inline(always)]
pub(crate) fn step() {}

/// What a removed Canvas course has under `files/`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct CourseDownloads {
    /// Folders of this course only.
    pub folders: Vec<PathBuf>,
    /// Such a folder that is a symbolic link (moved to another disk, say). It is renamed like a
    /// kept folder, whatever the student chose: that touches nothing behind it, and a sync
    /// would reach through a link left in place.
    pub links: Vec<PathBuf>,
    /// Folders that stay where they are: another source's course uses them too, or (the same
    /// Canvas id under an older code) may.
    pub shared: Vec<PathBuf>,
}

/// What a removed course has under `files_dir` (`Owners::downloads_of`).
pub(crate) fn course_downloads(
    store: &Store,
    files_dir: &Path,
    tombstone: &Tombstone,
) -> Result<CourseDownloads> {
    Owners::read(store, files_dir)?.downloads_of(
        files_dir,
        &tombstone.course_id,
        tombstone.code.as_deref(),
        &tombstone.external_id,
        &HashSet::new(),
    )
}

/// The folders that each course in the database uses under `files/`, read once for a question
/// about several courses.
pub(crate) struct Owners {
    /// `files/`, and its canonical path where that differs (`below`).
    roots: Vec<PathBuf>,
    courses: HashMap<String, Uses>,
    /// `<CODE>-<id>` of each removed course whose data is deleted (by course id): its files can
    /// still wait there for the Trash, or be there again because the student put them back.
    gone: HashMap<String, String>,
}

struct Uses {
    source_id: String,
    claim: Claim,
    /// Its materials' files under `files/` (`below`).
    files: Vec<String>,
}

/// The folders that are a course's, or those of several.
#[derive(Clone, Default)]
struct Claim {
    /// `<CODE>-<id>` and the ones the materials' files are in (`dir_key`).
    folders: HashSet<String>,
    /// `-<id>`: the same course under another code.
    suffixes: HashSet<String>,
}

impl Claim {
    fn of(files_dir: &Path, code: Option<&str>, external_id: &str) -> Claim {
        Claim {
            folders: HashSet::from([own_folder(files_dir, code, external_id)]),
            suffixes: HashSet::from([suffix(external_id)]),
        }
    }

    fn add(&mut self, other: &Claim) {
        self.folders.extend(other.folders.iter().cloned());
        self.suffixes.extend(other.suffixes.iter().cloned());
    }

    fn older_code(&self, key: &str) -> bool {
        self.suffixes.iter().any(|suffix| key.ends_with(suffix))
    }
}

impl Owners {
    pub(crate) fn read(store: &Store, files_dir: &Path) -> Result<Owners> {
        // A folder source stores canonical paths (`\\?\C:\…` on Windows).
        let mut roots = vec![files_dir.to_path_buf()];
        roots.extend(
            files_dir
                .canonicalize()
                .ok()
                .filter(|path| path != files_dir),
        );
        let uses = store.list_all_courses()?.into_iter().map(|course| {
            let (folders, files): (Vec<String>, Vec<String>) = store
                .list_materials(&course.id)?
                .iter()
                .filter_map(|m| below(&roots, Path::new(m.local_path.as_deref()?)))
                .unzip();
            let mut claim = Claim::of(files_dir, course.code.as_deref(), &course.external_id);
            claim.folders.extend(folders);
            let uses = Uses {
                source_id: course.source_id,
                claim,
                files,
            };
            Ok((course.id, uses))
        });
        let courses: HashMap<String, Uses> = uses.collect::<Result<_>>()?;
        let gone = store
            .tombstones()?
            .into_iter()
            .filter(|t| !courses.contains_key(&t.course_id))
            .map(|t| {
                let folder = own_folder(files_dir, t.code.as_deref(), &t.external_id);
                (t.course_id, folder)
            })
            .collect();
        Ok(Owners {
            roots,
            courses,
            gone,
        })
    }

    /// What the Canvas course `id` has under `files_dir`: its own `<CODE>-<id>` folder, the
    /// folders its materials' files are in, and the same course under older codes (`…-<id>`),
    /// each with everything in it, the student's own files too. Every other course, of any
    /// source, owns what it uses, and a folder under an older code stays when another course
    /// shares the Canvas id; but not the courses in `going`, which are to be removed too. A course
    /// whose data is deleted still owns its `<CODE>-<id>` folder, unless that is this one's too.
    pub(crate) fn downloads_of(
        &self,
        files_dir: &Path,
        id: &str,
        code: Option<&str>,
        external_id: &str,
        going: &HashSet<String>,
    ) -> Result<CourseDownloads> {
        let mut own = Claim::of(files_dir, code, external_id);
        let mut others = Claim::default();
        for (other, uses) in &self.courses {
            if other == id {
                own.add(&uses.claim);
            } else if !going.contains(other) {
                others.add(&uses.claim);
            }
        }
        for (other, folder) in &self.gone {
            if other != id && !own.folders.contains(folder) {
                others.folders.insert(folder.clone());
            }
        }
        find(files_dir, &own, &others).map_err(|err| unreadable(&err))
    }

    /// The files in `shared` folders that only the course `id` may have there: all but the ones
    /// another course lists and this one doesn't. Also copies of files that Canvas no longer
    /// lists, and the student's own: which course they were for, nothing says.
    fn files_to_keep(&self, id: &str, shared: &[PathBuf]) -> io::Result<Vec<SharedFile>> {
        let listed = |own: bool| {
            let uses = self
                .courses
                .iter()
                .filter(move |(other, _)| (*other == id) == own);
            uses.flat_map(|(_, uses)| &uses.files)
                .collect::<HashSet<&String>>()
        };
        let (own, others) = (listed(true), listed(false));
        let mut files = Vec::new();
        for folder in shared {
            let mut keep = |entry: &std::fs::DirEntry, _: &std::fs::Metadata| {
                let path = entry.path();
                let others_only = below(&self.roots, &path)
                    .is_some_and(|(_, file)| others.contains(&file) && !own.contains(&file));
                if entry.file_type()?.is_file() && !others_only {
                    files.push(SharedFile {
                        folder: folder.clone(),
                        path,
                    });
                }
                Ok(())
            };
            walk(folder, &mut keep, &mut Err)?;
        }
        Ok(files)
    }

    /// What goes with the Canvas source `source_id`: what its courses have, and what its removed
    /// ones left for the Trash. Not the files of a removed course that the student keeps
    /// (`keeps_files`). What another source's course uses, or left for the Trash,
    /// stays.
    pub(crate) fn downloads_of_source(
        &self,
        store: &Store,
        files_dir: &Path,
        source_id: &str,
    ) -> Result<CourseDownloads> {
        let tombstones = store.tombstones()?;
        let keeps = |id: &str| {
            tombstones
                .iter()
                .any(|t| t.course_id == id && keeps_files(t))
        };
        let (mut own, mut others) = (Claim::default(), Claim::default());
        for (id, uses) in &self.courses {
            if uses.source_id != source_id {
                others.add(&uses.claim);
            } else if !keeps(id) {
                own.add(&uses.claim);
            }
        }
        // A removed course whose data is deleted has no row any more.
        let (of_source, of_others): (Vec<_>, Vec<_>) = tombstones
            .iter()
            .filter(|t| !self.courses.contains_key(&t.course_id))
            .partition(|t| t.source_id == source_id);
        let claim = |t: &Tombstone| Claim::of(files_dir, t.code.as_deref(), &t.external_id);
        for tombstone in of_source.into_iter().filter(|t| !keeps_files(t)) {
            own.add(&claim(tombstone));
        }
        for tombstone in of_others {
            let mut claim = claim(tombstone);
            // Nothing of it is under an older code any more when nothing waits for the Trash.
            if !tombstone.files_pending {
                claim.suffixes.clear();
            }
            // (A course that is there has the folder, not one that is gone.)
            claim.folders.retain(|key| !own.folders.contains(key));
            others.add(&claim);
        }
        find(files_dir, &own, &others).map_err(|err| unreadable(&err))
    }
}

/// Take out of `folders`, the ones of the removed course `purged`, those that a removed course of
/// another source left for the Trash, where a sync still moves them. A folder with this course's
/// own name is only left to one that has the same name.
pub(crate) fn leave_waiting(
    store: &Store,
    files_dir: &Path,
    purged: &Tombstone,
    folders: &mut Vec<PathBuf>,
) -> Result<()> {
    let own = own_folder(files_dir, purged.code.as_deref(), &purged.external_id);
    let mut waiting = Claim::default();
    for tombstone in store.tombstones()? {
        if tombstone.source_id != purged.source_id && tombstone.files_pending {
            let code = tombstone.code.as_deref();
            waiting.add(&Claim::of(files_dir, code, &tombstone.external_id));
        }
    }
    folders.retain(|folder| {
        let key = crate::dir_key(folder);
        !waiting.folders.contains(&key) && (key == own || !waiting.older_code(&key))
    });
    Ok(())
}

/// A file in a folder that another course uses too.
pub(crate) struct SharedFile {
    folder: PathBuf,
    /// In the folder or below it.
    path: PathBuf,
}

/// Whether the files in a removed course's folder stay when its source goes or it comes back: the
/// student keeps them, or put them back from the Trash after the purge.
pub(crate) fn keeps_files(tombstone: &Tombstone) -> bool {
    tombstone.keep_files || (tombstone.state != TombstoneState::Pending && !tombstone.files_pending)
}

/// Call `file` for everything in `folder` and below it that isn't a folder, with its metadata, and
/// `problem` for what can't be read (an error it returns ends the walk). Links are never followed,
/// but `folder` itself may be one.
fn walk(
    folder: &Path,
    file: &mut dyn FnMut(&std::fs::DirEntry, &std::fs::Metadata) -> io::Result<()>,
    problem: &mut dyn FnMut(io::Error) -> io::Result<()>,
) -> io::Result<()> {
    let mut left = vec![folder.to_path_buf()];
    while let Some(folder) = left.pop() {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(err) => {
                problem(err)?;
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    problem(err)?;
                    break;
                }
            };
            match entry.metadata() {
                Ok(meta) if meta.is_dir() => left.push(entry.path()),
                Ok(meta) => file(&entry, &meta)?,
                Err(err) => problem(err)?,
            }
        }
    }
    Ok(())
}

/// The folders under `files_dir` that are `own`'s and not `others`'. Only direct children (never
/// `..`), as they are on disk: names are compared without case and in NFC, as APFS and NTFS do,
/// so a folder that has two spellings in the database is listed once.
fn find(files_dir: &Path, own: &Claim, others: &Claim) -> io::Result<CourseDownloads> {
    let mut found = CourseDownloads::default();
    let entries = match std::fs::read_dir(files_dir) {
        Ok(entries) => entries,
        // (A link to a disk that isn't connected is "not found" too, but its files are there.)
        Err(err) if err.kind() == io::ErrorKind::NotFound && !exists(files_dir) => {
            return Ok(found);
        }
        Err(err) => return Err(err),
    };
    for entry in entries {
        let entry = entry?;
        // (PageLamp's own names are UTF-8.)
        let Some(key) = entry.file_name().to_str().map(crate::fold_name) else {
            continue;
        };
        let (named, used) = (own.folders.contains(&key), others.folders.contains(&key));
        if !named && (used || !own.older_code(&key)) {
            continue;
        }
        let kind = entry.file_type()?;
        if !kind.is_symlink() && !kind.is_dir() {
            continue;
        }
        let list = if used || (!named && others.older_code(&key)) {
            &mut found.shared
        } else if kind.is_symlink() {
            &mut found.links
        } else {
            &mut found.folders
        };
        list.push(entry.path());
    }
    for list in [&mut found.folders, &mut found.links, &mut found.shared] {
        list.sort();
    }
    Ok(found)
}

impl CourseDownloads {
    /// Add folders that `keep` copies files out of, for a source that goes: they stay, unless
    /// they are the source's alone.
    pub(crate) fn add_shared(&mut self, folders: Vec<PathBuf>) {
        for folder in folders {
            if ![&self.folders, &self.links, &self.shared]
                .iter()
                .any(|list| list.contains(&folder))
            {
                self.shared.push(folder);
            }
        }
        self.shared.sort();
    }

    /// What `folders` hold, with everything below them: what goes to the Trash or is kept. Also
    /// files PageLamp didn't put there. Not what the system adds by itself, nor anything behind a
    /// link. What can't be read doesn't stop the count, nor does it stop the removal, which moves
    /// each folder whole.
    pub(crate) fn count(&self) -> Count {
        let mut count = Count::default();
        for folder in &self.folders {
            let mut unread = false;
            // (Neither closure ends the walk.)
            let _ = walk(
                folder,
                &mut |entry, meta| {
                    if !SYSTEM_FILES.iter().any(|name| entry.file_name() == *name) {
                        count.files = count.files.saturating_add(1);
                        count.bytes = count.bytes.saturating_add(meta.len());
                    }
                    Ok(())
                },
                // (Gone since its folder was read: nothing to count.)
                &mut |err| {
                    unread |= err.kind() != io::ErrorKind::NotFound;
                    Ok(())
                },
            );
            if unread {
                count.uncounted.extend(names(std::slice::from_ref(folder)));
            }
        }
        count
    }
}

/// `CourseDownloads::count`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Count {
    pub files: u32,
    pub bytes: u64,
    /// Names of the folders in which something couldn't be read, so that there may be more.
    pub uncounted: Vec<String>,
}

/// What the Finder and the Explorer leave in a folder that was opened.
const SYSTEM_FILES: [&str; 3] = [".DS_Store", "desktop.ini", "Thumbs.db"];

fn own_folder(files_dir: &Path, code: Option<&str>, external_id: &str) -> String {
    crate::dir_key(&pagelamp_canvas::course_files_dir(
        files_dir,
        code,
        external_id,
    ))
}

/// Where `file` is below one of `roots`, as the file system compares names (`fold_name`): the folder
/// directly under the root that it is in, at any depth, and its whole path from there. Nothing for
/// a path with `..`, which could lead anywhere.
fn below(roots: &[PathBuf], file: &Path) -> Option<(String, String)> {
    let path = roots.iter().find_map(|root| file.strip_prefix(root).ok())?;
    let names = path.components().map(|part| match part {
        Component::Normal(name) => Some(crate::fold_name(&name.to_string_lossy())),
        _ => None,
    });
    let names = names.collect::<Option<Vec<String>>>()?;
    (names.len() > 1).then(|| (names[0].clone(), names.join("/")))
}

fn suffix(external_id: &str) -> String {
    crate::fold_name(&pagelamp_canvas::course_dir_suffix(external_id))
}

fn unreadable(err: &io::Error) -> AppError {
    AppError::new(
        AppErrorKind::Internal,
        format!("Could not read the folder of downloaded files: {err}"),
    )
}

/// The first free name for the kept files of `name`: `<name> (kept)`, `<name> 2 (kept)`, ….
fn kept_name(files_dir: &Path, name: &str) -> String {
    (1u32..)
        .map(|n| match n {
            1 => format!("{name} (kept)"),
            n => format!("{name} {n} (kept)"),
        })
        .find(|candidate| !exists(&files_dir.join(candidate)))
        .expect("a free name")
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Whether this rename has happened: a quit can leave recorded ones that haven't. (Nothing had
/// the new name when it was planned.)
fn renamed(files_dir: &Path, rename: &SetAside) -> bool {
    exists(&files_dir.join(&rename.to))
}

/// The renames that give each of `folders` (direct children of `files_dir`) its kept name.
fn plan(files_dir: &Path, folders: &[PathBuf]) -> Vec<SetAside> {
    names(folders)
        .into_iter()
        .map(|from| SetAside {
            to: kept_name(files_dir, &from),
            from,
        })
        .collect()
}

/// The folders' own names.
pub(crate) fn names(folders: &[PathBuf]) -> Vec<String> {
    folders
        .iter()
        .map(|folder| folder.file_name().unwrap_or_default().to_string_lossy())
        .map(|name| name.into_owned())
        .collect()
}

/// Whether the folder of downloads can be looked into (it needn't be there).
pub(crate) fn readable(files_dir: &Path) -> io::Result<()> {
    find(files_dir, &Claim::default(), &Claim::default()).map(drop)
}

/// All of `renames` or, when one fails (a file open on Windows), none.
fn rename_all(files_dir: &Path, renames: &[SetAside]) -> io::Result<()> {
    for (i, rename) in renames.iter().enumerate() {
        if let Err(err) = std::fs::rename(files_dir.join(&rename.from), files_dir.join(&rename.to))
        {
            for done in &renames[..i] {
                if let Err(err) =
                    std::fs::rename(files_dir.join(&done.to), files_dir.join(&done.from))
                {
                    tracing::warn!(target: "pagelamp::removal", "putting a kept folder back failed: {err}");
                }
            }
            return Err(err);
        }
        step();
    }
    Ok(())
}

/// Keep the files of `course_id` before its data goes: `folders` get their kept names, and its
/// files in `shared` folders are copied, all or none. The inner error is a file or folder that
/// can't be (one open on Windows): everything is as it was then. Returns the copies, which
/// `give_back` takes back if the data can't go after all.
pub(crate) fn keep(
    store: &Store,
    files_dir: &Path,
    course_id: &str,
    folders: &[PathBuf],
    shared: &[PathBuf],
) -> Result<io::Result<Vec<PathBuf>>> {
    let copies = match copy_shared(store, files_dir, course_id, shared)? {
        Ok(copies) => copies,
        Err(err) => return Ok(Err(err)),
    };
    step();
    let result = set_aside(store, files_dir, course_id, folders);
    if !matches!(result, Ok(Ok(()))) {
        drop_copies(&copies);
    }
    Ok(result?.map(|()| copies))
}

/// Copy the files of `course_id` out of `shared` folders, each folder's into a kept folder of its
/// own. The inner error is a file that can't be copied: no copy is left then.
pub(crate) fn copy_shared(
    store: &Store,
    files_dir: &Path,
    course_id: &str,
    shared: &[PathBuf],
) -> Result<io::Result<Vec<PathBuf>>> {
    if shared.is_empty() {
        return Ok(Ok(Vec::new()));
    }
    let files = Owners::read(store, files_dir)?.files_to_keep(course_id, shared);
    Ok(files.and_then(|files| copy_kept(files_dir, &files)))
}

/// Undo `keep`: the course can still be undone, so it finds its files where they were. Best
/// effort: what can't go back now stays recorded, and an undo tries again.
pub(crate) fn give_back(store: &Store, files_dir: &Path, course_id: &str, copies: &[PathBuf]) {
    drop_copies(copies);
    if let Err(err) = put_back(store, files_dir, course_id) {
        tracing::warn!(target: "pagelamp::removal", "putting kept files back failed: {:?}", err.kind);
    }
}

/// Give `folders` their kept names, all or none, and record that for `course_id` until its purge
/// is done (`Store::record_set_aside`), so `put_back` can undo it, also after a quit. The inner
/// error is a folder that can't be renamed: everything is as it was then.
fn set_aside(
    store: &Store,
    files_dir: &Path,
    course_id: &str,
    folders: &[PathBuf],
) -> Result<io::Result<()>> {
    // What a purge that a quit stopped has renamed already counts.
    let mut record = set_aside_already(store, files_dir, course_id)?;
    let renames = plan(files_dir, folders);
    record.extend(renames.iter().cloned());
    store.record_set_aside(course_id, &record)?;
    step();
    let result = rename_all(files_dir, &renames);
    if result.is_err() {
        // (Logged; what can't go back now stays recorded.)
        let _ = put_back(store, files_dir, course_id)?;
    }
    Ok(result)
}

/// Undo `set_aside` for `course_id` (or `set_aside_each` for a source's id), one a quit left
/// behind too. The inner error: a folder couldn't get its name back (it stays recorded).
pub(crate) fn put_back(store: &Store, files_dir: &Path, course_id: &str) -> Result<io::Result<()>> {
    let record = store.set_aside_record(course_id)?;
    if record.is_empty() {
        return Ok(Ok(()));
    }
    // On a disk that isn't connected, nothing says which renames happened: they stay recorded.
    if let Err(err) = readable(files_dir) {
        return Ok(Err(err));
    }
    let mut failed = Ok(());
    let mut left = Vec::new();
    // The latest first: it is the folder that had the name last.
    for rename in record.into_iter().rev() {
        if !renamed(files_dir, &rename) {
            continue;
        }
        // A sync has made the folder again: the old one keeps its new name, and isn't forgotten.
        if exists(&files_dir.join(&rename.from)) {
            left.push(rename);
            continue;
        }
        if let Err(err) = std::fs::rename(files_dir.join(&rename.to), files_dir.join(&rename.from))
        {
            tracing::warn!(target: "pagelamp::removal", "putting a kept folder back failed: {err}");
            failed = Err(err);
            left.push(rename);
        }
        step();
    }
    left.reverse();
    store.record_set_aside(course_id, &left)?;
    Ok(failed)
}

/// Give `folders` their kept names for good, all or none: they aren't the course's any more (its
/// data is deleted already), so nothing puts them back.
pub(crate) fn keep_for_good(files_dir: &Path, folders: &[PathBuf]) -> io::Result<Vec<SetAside>> {
    let renames = plan(files_dir, folders);
    rename_all(files_dir, &renames)?;
    Ok(renames)
}

/// The renames recorded for `id` (a course's or a source's) that have happened and not been
/// undone.
pub(crate) fn set_aside_already(
    store: &Store,
    files_dir: &Path,
    id: &str,
) -> Result<Vec<SetAside>> {
    let mut record = store.set_aside_record(id)?;
    record.retain(|rename| renamed(files_dir, rename));
    Ok(record)
}

/// Give each of `folders` its kept name, where that works, and record it for `id` (a source, or
/// a course of it) like `set_aside`, until the source's data is gone. Each folder with its new
/// name, or `None`: it can't be renamed and keeps its own.
pub(crate) fn set_aside_each(
    store: &Store,
    files_dir: &Path,
    id: &str,
    folders: Vec<PathBuf>,
) -> Result<Vec<(PathBuf, Option<PathBuf>)>> {
    if folders.is_empty() {
        return Ok(Vec::new());
    }
    let renames = plan(files_dir, &folders);
    let mut record = set_aside_already(store, files_dir, id)?;
    record.extend(renames.iter().cloned());
    store.record_set_aside(id, &record)?;
    step();
    let mut done = Vec::new();
    for (folder, rename) in folders.into_iter().zip(&renames) {
        let target = files_dir.join(&rename.to);
        let kept = match std::fs::rename(&folder, &target) {
            Ok(()) => Some(target),
            Err(err) => {
                tracing::warn!(target: "pagelamp::removal", "setting a folder aside failed: {err}");
                None
            }
        };
        step();
        done.push((folder, kept));
    }
    Ok(done)
}

/// Copy files the student keeps out of folders that another course uses too, each folder's into
/// a kept folder of its own. Returns the new folders; none is left behind when it fails. (A quit
/// before the data goes leaves a copy too many, which nothing names, but never a file too few.)
fn copy_kept(files_dir: &Path, files: &[SharedFile]) -> io::Result<Vec<PathBuf>> {
    let mut made: Vec<(&Path, PathBuf)> = Vec::new();
    let mut copy = || -> io::Result<()> {
        for SharedFile { folder, path } in files {
            let target = match made.iter().find(|(from, _)| *from == folder.as_path()) {
                Some((_, target)) => target.clone(),
                None => {
                    let name = folder.file_name().unwrap_or_default().to_string_lossy();
                    let target = files_dir.join(kept_name(files_dir, &name));
                    std::fs::create_dir(&target)?;
                    made.push((folder, target.clone()));
                    target
                }
            };
            let target = target.join(path.strip_prefix(folder).unwrap_or(path));
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(path, target)?;
        }
        Ok(())
    };
    let copied = copy();
    let made: Vec<PathBuf> = made.into_iter().map(|(_, target)| target).collect();
    match copied {
        Ok(()) => Ok(made),
        Err(err) => {
            drop_copies(&made);
            Err(err)
        }
    }
}

/// Take back `copy_kept`: the originals are where they were.
fn drop_copies(copies: &[PathBuf]) {
    for copy in copies {
        if let Err(err) = std::fs::remove_dir_all(copy) {
            tracing::warn!(target: "pagelamp::removal", "removing a copy failed: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One of two folders can't be renamed (it is gone here; a file in it is open on Windows):
    /// the other keeps its name and the copies go, so an undo finds the files where the
    /// materials say they are.
    #[test]
    fn files_are_kept_all_or_none() {
        let temp = tempfile::tempdir().unwrap();
        let files = temp.path();
        let store = Store::open_in_memory().unwrap();
        let folder = |name: &str| files.join(name);
        for name in ["DEMO1-1", "SHARED1-1"] {
            std::fs::create_dir(folder(name)).unwrap();
            std::fs::write(folder(name).join("notes.txt"), name).unwrap();
        }
        let shared = [folder("SHARED1-1")];
        let folders = [folder("DEMO1-1"), folder("OLD1-1")];
        let keep = || keep(&store, files, "demo/1", &folders, &shared).unwrap();
        keep().unwrap_err();
        assert!(folder("DEMO1-1").exists() && !folder("DEMO1-1 (kept)").exists());
        assert!(!folder("SHARED1-1 (kept)").exists());
        assert!(store.set_aside_record("demo/1").unwrap().is_empty());
        keep_for_good(files, &folders).unwrap_err();
        assert!(folder("DEMO1-1").exists() && !folder("DEMO1-1 (kept)").exists());

        std::fs::create_dir(folder("OLD1-1")).unwrap();
        let copies = keep().unwrap();
        assert!(folder("DEMO1-1 (kept)").exists() && folder("OLD1-1 (kept)").exists());
        assert_eq!(copies, [folder("SHARED1-1 (kept)")]);
        assert!(folder("SHARED1-1").join("notes.txt").exists());

        give_back(&store, files, "demo/1", &copies);
        assert!(folder("DEMO1-1").exists() && folder("OLD1-1").exists());
        assert!(!folder("SHARED1-1 (kept)").exists());
        assert!(store.set_aside_record("demo/1").unwrap().is_empty());
    }
    /// A quit between the record and the rename, then the student makes a folder of that name:
    /// it isn't taken for the course's when a later purge is undone.
    #[test]
    fn a_rename_that_never_happened_isnt_undone() {
        let temp = tempfile::tempdir().unwrap();
        let files = temp.path();
        let store = Store::open_in_memory().unwrap();
        let folder = |name: &str| files.join(name);
        let planned = SetAside {
            from: "DEMO1-1".into(),
            to: "DEMO1-1 (kept)".into(),
        };
        store.record_set_aside("demo/1", &[planned]).unwrap();
        for (name, text) in [("DEMO1-1", "the course's"), ("DEMO1-1 (kept)", "mine")] {
            std::fs::create_dir(folder(name)).unwrap();
            std::fs::write(folder(name).join("notes.txt"), text).unwrap();
        }
        let copies = keep(&store, files, "demo/1", &[folder("DEMO1-1")], &[])
            .unwrap()
            .unwrap();
        assert!(folder("DEMO1-1 2 (kept)").exists());
        give_back(&store, files, "demo/1", &copies);
        let text = |name: &str| std::fs::read_to_string(folder(name).join("notes.txt")).unwrap();
        assert_eq!(text("DEMO1-1"), "the course's");
        assert_eq!(text("DEMO1-1 (kept)"), "mine");
    }
}
