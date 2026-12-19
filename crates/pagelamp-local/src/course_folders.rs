//! Which courses a folder sync reads, keeps, renames or forgets (calendar design §5.1). The
//! folder's name is the course's identity, but its absence says little: a folder can be
//! renamed, moved away for a while, replaced by a link, or on a disk that isn't connected. So,
//! before any course is read, `settle` compares the folders with the courses of the source:
//!
//! - Every course folder is there again, or still: nothing to do.
//! - The listing has an entry that can't be judged: no course is deleted, renamed or marked.
//! - One course is gone, one folder is new, and they clearly are the same course
//!   (`same_course`): the course moves to the new name with everything the student set. Any
//!   other combination is not guessed. (A name that only changes case or its Unicode form is no
//!   rename at all: the course keeps its identity, see `CourseFolder::key`.)
//! - Another course is gone: it is deleted only if the student set nothing for it, no calendar
//!   proposal of an AI waits (`Store::has_student_settings`) and no closed text would be forgotten
//!   with it. Otherwise its row stays, marked as not found, without its modules and materials.
//!
//! What the AI app may not read is known by its content (`ClosedCourse`), for the course in
//! which the same files turn up. What those files are is remembered (`REMEMBERED_FILES_KEY`)
//! before any course is read: reading one replaces what the database knows of it, and the sync
//! can stop before it comes to the folder the files are in now. In a course that only a sync
//! closed (`ClosedText`) the rest of the text is not closed: it closes nothing elsewhere, and is
//! no reason to keep the course when its folder is gone.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, SubsecRound, Utc};
use pagelamp_core::Store;
use pagelamp_core::ingest::{self, Extractor};
use pagelamp_core::model::{Course, TextStatus};
use pagelamp_core::removal::TombstoneState;
use pagelamp_core::source::SourceError;
use pagelamp_core::store::{ClosedText, ClosedTextRecord, REMEMBERED_FILES_KEY};
use pagelamp_core::views::AsOf;
use unicode_normalization::UnicodeNormalization;

use crate::folder::{CourseDir, course_code, is_hidden, read_course_meta};

/// What is directly in the source's folder, without hidden entries.
#[derive(Debug, Default)]
pub(crate) struct Listing {
    /// The course folders, by name.
    pub dirs: Vec<(String, PathBuf)>,
    /// Links to a folder, or to something that isn't there now. They are not followed: the
    /// target could be the folder itself or contain it, be a course folder that is listed too
    /// (one folder, two courses), or lie anywhere on the computer, where the student didn't
    /// ask PageLamp to read. They are named, so that the course isn't missed in silence.
    links: Vec<String>,
    /// Entries that can't be judged (`None`: not even by name): what they are, and whether a
    /// course is gone, is unknown.
    unread: Vec<Option<String>>,
}

/// A directory entry, as far as it could be read.
struct Entry {
    name: String,
    path: PathBuf,
    file_type: io::Result<std::fs::FileType>,
}

impl Listing {
    pub fn read(root: &Path) -> io::Result<Listing> {
        Ok(Listing::of(std::fs::read_dir(root)?.map(|entry| {
            entry.map(|entry| Entry {
                name: entry.file_name().to_string_lossy().to_string(),
                path: entry.path(),
                // Does not follow links.
                file_type: entry.file_type(),
            })
        })))
    }

    fn of(entries: impl Iterator<Item = io::Result<Entry>>) -> Listing {
        let mut listing = Listing::default();
        for entry in entries {
            let Ok(entry) = entry else {
                listing.unread.push(None);
                continue;
            };
            if is_hidden(&entry.name) {
                continue;
            }
            match entry.file_type {
                Ok(kind) if kind.is_dir() => listing.dirs.push((entry.name, entry.path)),
                Ok(kind) if kind.is_symlink() => {
                    if std::fs::metadata(&entry.path).map_or(true, |target| target.is_dir()) {
                        listing.links.push(entry.name);
                    }
                }
                Ok(_) => {}
                Err(_) => listing.unread.push(Some(entry.name)),
            }
        }
        listing.dirs.sort();
        listing.links.sort();
        listing
    }

    /// Whether a folder that isn't listed really isn't there.
    fn complete(&self) -> bool {
        self.unread.is_empty()
    }

    fn warnings(&self) -> Vec<String> {
        let mut warnings: Vec<String> = self
            .links
            .iter()
            .map(|name| {
                format!(
                    "{name:?} is a link, and links are not followed: it was not read. To have it \
                     as a course, put the folder itself here"
                )
            })
            .collect();
        if !self.complete() {
            let names: Vec<&str> = self.unread.iter().flatten().map(String::as_str).collect();
            let names = if names.is_empty() {
                String::new()
            } else {
                format!(" ({})", list(&names))
            };
            warnings.push(format!(
                "Some entries of the course folder could not be read{names}; no course was removed"
            ));
        }
        warnings
    }
}

/// A folder in the source's folder, and the course it is.
#[derive(Debug, Clone)]
pub(crate) struct CourseFolder {
    /// The folder's name now.
    pub dir_name: String,
    pub path: PathBuf,
    /// The name the course is known by (its external id, part of every id): the folder's name,
    /// or that name as it was spelt before if only the case or the Unicode form changed since.
    pub key: String,
    pub course_id: String,
    /// The source had no course of this name before this sync. (So also for a course that only
    /// just got the name: what else is in its folder is as unknown as in any new one.)
    pub is_new: bool,
    /// What the course's files contained before this sync (SHA-256), so that a file it always
    /// had never counts as another course's. Without `known_copies`.
    pub known_files: BTreeSet<String>,
    /// The copies of closed text it had before this sync (`ClosedText::copies`): those count once
    /// the closed course doesn't have them any more.
    pub known_copies: BTreeSet<String>,
}

/// A course that holds text the AI app may not read, known by the content of its files: all of
/// them if the student closed it (`Before::is_closed`), else those of a closed course that is
/// gone (`ClosedText::files`).
#[derive(Debug)]
pub(crate) struct ClosedCourse {
    pub course_id: String,
    pub name: String,
    /// `None` when it isn't there.
    folder: Option<CourseFolder>,
    /// What its files contained at any sync since it was closed, or before it went missing.
    files: BTreeSet<String>,
    /// The student closed it, so a file it only just got is closed text too.
    by_student: bool,
    /// What is in its folder in this sync (`holds`): the places of each content.
    places: OnceCell<BTreeMap<String, Vec<PathBuf>>>,
}

impl ClosedCourse {
    /// Whether this content is closed text because of this course: one of its files has it, or
    /// had it.
    pub fn knows(&self, store: &Store, hash: &str) -> pagelamp_core::Result<bool> {
        Ok(self.files.contains(hash)
            || (self.by_student && !store.course_files_with(&self.course_id, hash)?.is_empty()))
    }

    /// Whether a file with this content is in its folder at this moment. The same content in
    /// another course is a copy then, and otherwise the file was moved there.
    pub fn holds(
        &self,
        store: &Store,
        source_id: &str,
        extractor: &Extractor,
        hash: &str,
    ) -> pagelamp_core::Result<bool> {
        let Some(folder) = &self.folder else {
            return Ok(false);
        };
        // Mostly it is where it was at the last sync (under the folder's name now).
        let start = file_prefix(source_id, &folder.key);
        for id in store.course_files_with(&self.course_id, hash)? {
            let Some(place) = id.strip_prefix(&start) else {
                continue;
            };
            let path = folder.path.join(place);
            match ingest::sha256_file(&path) {
                Ok(now) if now == hash => return Ok(true),
                // It can't be read at this moment (a cloud file while offline), which doesn't
                // mean that it went: the next sync looks again.
                Err(err) if err.kind() != io::ErrorKind::NotFound && is_file(&path) => {
                    return Ok(true);
                }
                _ => {}
            }
        }
        if self.places.get().is_none() {
            let mut places: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
            for file in readable_files(source_id, folder, extractor) {
                if extractor.is_cancelled() {
                    return Err(pagelamp_core::Error::Cancelled);
                }
                if let Ok(hash) = ingest::sha256_file(&file.path) {
                    places.entry(hash).or_default().push(file.path);
                }
            }
            let _ = self.places.set(places);
        }
        let has_it = |path: &PathBuf| ingest::sha256_file(path).is_ok_and(|now| now == hash);
        let places = self.places.get().and_then(|places| places.get(hash));
        Ok(places.into_iter().flatten().any(has_it))
    }
}

/// Whether there is a file at `path` itself (a link isn't one).
fn is_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|entry| entry.is_file())
}

/// The source's courses as the database knows them before this sync.
struct Before {
    rows: Vec<Course>,
    /// What each course's files contained (by id), also of those gone by now, and the closed text
    /// recorded for it.
    contents: BTreeMap<String, BTreeSet<String>>,
    closed_text: ClosedTextRecord,
    /// For the courses `closed_text` says nothing about.
    no_closed_text: ClosedText,
}

impl Before {
    fn contents(&self, course: &Course) -> &BTreeSet<String> {
        &self.contents[&course.id]
    }

    fn closed_text(&self, course: &Course) -> &ClosedText {
        let recorded = self.closed_text.get(&course.id);
        recorded.unwrap_or(&self.no_closed_text)
    }

    /// Whether the AI app may not read the course because the student said so: policy "No AI",
    /// AI access off, hidden, or removed (which hides it).
    fn is_closed(&self, course: &Course) -> bool {
        course.hidden || !self.closed_text(course).student_shares(course)
    }

    /// The closed text in it.
    fn closed_files(&self, course: &Course) -> &BTreeSet<String> {
        if self.is_closed(course) {
            self.contents(course)
        } else {
            &self.closed_text(course).files
        }
    }

    /// Whether some closed text in `course`, which is gone, isn't known by any of the courses
    /// that stay: there it is closed text of their own, or a sync closed them for this one.
    fn alone_knows_closed_text<'a>(
        &self,
        course: &Course,
        staying: impl Iterator<Item = &'a Course>,
    ) -> bool {
        let mut files: BTreeSet<&String> = self.closed_files(course).iter().collect();
        for other in staying {
            let for_this_one = self.closed_text(other).closed_for.contains_key(&course.id);
            files.retain(|hash| {
                !self.closed_files(other).contains(*hash)
                    && !(for_this_one && self.contents(other).contains(*hash))
            });
        }
        !files.is_empty()
    }
}

/// The courses of the source as this sync finds them.
#[derive(Debug, Default)]
pub(crate) struct Settled {
    /// In the order to read them: closed courses first, so that a copy of a file they only just
    /// got is known when the folder it is in is read.
    pub folders: Vec<CourseFolder>,
    pub closed: Vec<ClosedCourse>,
    /// For the sync's report.
    pub messages: Vec<String>,
}

pub(crate) fn course_id(source_id: &str, key: &str) -> String {
    format!("{source_id}/course/{key}")
}

/// The start of the ids of a course's files; the place in its folder follows.
pub(crate) fn file_prefix(source_id: &str, key: &str) -> String {
    format!("{source_id}/file/{key}/")
}

/// Compare the folders with the source's courses and write what follows from it, in one
/// transaction, before any course is read (see the module docs).
pub(crate) fn settle(
    store: &Store,
    source_id: &str,
    listing: &Listing,
    extractor: &Extractor,
) -> Result<Settled, SourceError> {
    let mut messages = listing.warnings();
    let rows: Vec<Course> = store
        .list_all_courses()?
        .into_iter()
        .filter(|course| course.source_id == source_id)
        .collect();
    // Removed courses (calendar design §5) are never renamed or marked here. A pending one
    // keeps its row until its purge, even when its folder was renamed or moved meanwhile (undo
    // must find it); a purged one has none.
    let tombstones = store.tombstone_states(source_id)?;
    let removed = |course: &Course| tombstones.contains_key(&course.external_id);
    if listing.dirs.is_empty() {
        // A mount point without its disk, or a cloud folder that isn't ready, looks like this.
        if listing.complete() && rows.iter().any(|course| !removed(course)) {
            messages.push(
                "There are no course folders in this folder right now; nothing was removed. (A \
                 disk that isn't connected, or a cloud folder that isn't ready, can look like \
                 this.)"
                    .to_string(),
            );
        }
        return Ok(Settled {
            messages,
            ..Settled::default()
        });
    }

    let known: BTreeSet<&str> = rows
        .iter()
        .map(|course| course.external_id.as_str())
        .chain(tombstones.keys().map(String::as_str))
        .collect();
    let mut folders = identify(source_id, &listing.dirs, &known);
    let found: BTreeSet<String> = folders.iter().map(|f| f.course_id.clone()).collect();
    let recorded = store.file_record(REMEMBERED_FILES_KEY)?;
    let closed_text = store.closed_text_record()?;
    let mut contents = BTreeMap::new();
    for course in &rows {
        let mut files = store.course_file_hashes(&course.id)?;
        files.extend(recorded.get(&course.id).into_iter().flatten().cloned());
        let closed = closed_text.get(&course.id).map(|text| &text.files);
        files.extend(closed.into_iter().flatten().cloned());
        contents.insert(course.id.clone(), files);
    }
    let before = Before {
        rows,
        contents,
        closed_text,
        no_closed_text: ClosedText::default(),
    };
    let rows = &before.rows;

    let mut gone: Vec<&Course> = rows.iter().filter(|c| !found.contains(&c.id)).collect();
    let mut renamed: Option<Rename<'_>> = None;
    if listing.complete() {
        let missing: Vec<&Course> = gone.iter().copied().filter(|c| !removed(c)).collect();
        if let Some((course, folder)) = one_each(&missing, &folders)
            && same_course(store, source_id, course, folder, &before, extractor)?
        {
            messages.push(format!(
                "The folder {:?} is now called {:?}: the course and your settings for it moved \
                 to the new name{}",
                course.external_id,
                folder.dir_name,
                if course.hidden {
                    "; it is still hidden"
                } else {
                    ""
                }
            ));
            renamed = Some(Rename {
                course,
                key: folder.key.clone(),
                course_id: folder.course_id.clone(),
                path: folder.path.clone(),
            });
            gone.retain(|other| other.id != course.id);
        }
    }
    let is_gone = |course: &Course| gone.iter().any(|other| other.id == course.id);
    let new_name = |course: &Course| renamed.as_ref().filter(|r| r.course.id == course.id);
    let id_now = |course: &Course| {
        new_name(course)
            .map_or(&course.id, |r| &r.course_id)
            .clone()
    };

    let mut closed: Vec<ClosedCourse> = Vec::new();
    for course in rows {
        let files = before.closed_files(course);
        if files.is_empty() && !before.is_closed(course) {
            continue;
        }
        let course_id = id_now(course);
        let folder = folders.iter().find(|folder| folder.course_id == course_id);
        closed.push(ClosedCourse {
            name: new_name(course)
                .map_or(&course.external_id, |r| &r.key)
                .clone(),
            folder: folder.cloned(),
            files: files.clone(),
            by_student: before.is_closed(course),
            places: OnceCell::new(),
            course_id,
        });
    }
    // A copy is one only as long as another course with it is closed, and what a course the AI
    // app may not read holds is its own once the student opens it. A copy whose original was
    // edited or replaced where it was is its own too: that one didn't move.
    let mut copies: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for course in rows.iter().filter(|c| c.ai_materials().is_readable()) {
        let id = id_now(course);
        let others = || closed.iter().filter(|other| other.course_id != id);
        for hash in &before.closed_text(course).copies {
            if extractor.is_cancelled() {
                return Err(SourceError::cancelled());
            }
            if others().any(|other| other.files.contains(hash))
                && !changed_in_place(store, source_id, &before, &folders, &id_now, hash)?
            {
                copies.entry(id.clone()).or_default().insert(hash.clone());
            }
        }
    }
    for course in rows {
        let id = id_now(course);
        if let Some(folder) = folders.iter_mut().find(|folder| folder.course_id == id) {
            folder.known_copies = copies.get(&id).cloned().unwrap_or_default();
            let own = before.contents(course).difference(&folder.known_copies);
            folder.known_files = own.cloned().collect();
        }
    }
    let is_closed_now = |id: &str| closed.iter().any(|course| course.course_id == id);
    folders.sort_by_key(|folder| !is_closed_now(&folder.course_id));

    let mut present: Vec<String> = found.into_iter().collect();
    let mut kept: Vec<&Course> = Vec::new();
    let today = AsOf::now_local().today;
    store.in_transaction(|store| {
        if listing.complete() {
            if let Some(rename) = &renamed {
                rename.write(store, source_id)?;
            }
            store.mark_enrollment_active(source_id, &present)?;
            let mut unset: Vec<&Course> = Vec::new();
            for course in &gone {
                match tombstones.get(&course.external_id) {
                    Some(TombstoneState::Pending) => present.push(course.id.clone()),
                    Some(_) => {}
                    None if store.has_student_settings(&course.id, today)? => kept.push(course),
                    None => unset.push(course),
                }
            }
            present.extend(kept.iter().map(|course| course.id.clone()));
            for course in unset {
                let staying = rows.iter().filter(|c| present.contains(&id_now(c)));
                if before.alone_knows_closed_text(course, staying) {
                    kept.push(course);
                    present.push(course.id.clone());
                }
            }
            for course in &kept {
                store.prune_materials(&course.id, &[])?;
                store.replace_modules(&course.id, &[])?;
            }
            store.prune_courses(source_id, &present)?;
        } else {
            // Only what is certain: the folders that were read are there.
            let still = rows.iter().filter(|course| course.enrollment_active);
            present.extend(still.map(|course| course.id.clone()));
            store.mark_enrollment_active(source_id, &present)?;
            present = rows.iter().map(|course| course.id.clone()).collect();
        }

        // Of the courses that are left, under their ids now. An open one whose folder is back,
        // or has a new name, keeps its entry until it has been read (`CourseDir::sync`).
        let own = format!("{source_id}/");
        let left = || {
            rows.iter()
                .filter(|course| present.contains(&id_now(course)))
        };
        let is_read = |c: &Course| new_name(c).is_none() && !recorded.contains_key(&c.id);
        let mut remembered = recorded.clone();
        remembered.retain(|id, _| !id.starts_with(&own));
        remembered.extend(
            left()
                .filter(|c| before.is_closed(c) || is_gone(c) || !is_read(c))
                .map(|course| (id_now(course), before.contents(course).clone()))
                .filter(|(_, files)| !files.is_empty()),
        );
        store.set_file_record(REMEMBERED_FILES_KEY, &remembered)?;
        for course in rows.iter().filter(|c| !present.contains(&id_now(c))) {
            store.hand_over_closed_text(&course.id, before.closed_files(course))?;
        }
        let mut closed_text = store.closed_text_record()?;
        closed_text.retain(|id, _| present.contains(id) || !id.starts_with(&own));
        for (id, text) in &mut closed_text {
            if id.starts_with(&own) {
                let copies = copies.get(id);
                text.copies
                    .retain(|hash| copies.is_some_and(|copies| copies.contains(hash)));
            }
        }
        store.set_closed_text_record(&closed_text)
    })?;

    // Said once, when a course goes missing; from then on the course lists show it.
    let newly: Vec<&str> = kept
        .iter()
        .filter(|course| course.enrollment_active)
        .map(|course| course.external_id.as_str())
        .collect();
    if !newly.is_empty() {
        let until = match newly.as_slice() {
            [_] => "its folder is back under this name, or you remove the course",
            _ => "their folders are back under these names, or you remove the courses",
        };
        messages.push(format!(
            "Not in the course folder any more: {}. Your settings are kept until {until}",
            list(&newly)
        ));
    }
    Ok(Settled {
        folders,
        closed,
        messages,
    })
}

/// Whether a course in which this content is closed text has another file now where it had one
/// with it.
fn changed_in_place(
    store: &Store,
    source_id: &str,
    before: &Before,
    folders: &[CourseFolder],
    id_now: &impl Fn(&Course) -> String,
    hash: &str,
) -> pagelamp_core::Result<bool> {
    let closed_there = |course: &&Course| before.closed_files(course).contains(hash);
    for course in before.rows.iter().filter(closed_there) {
        let id = id_now(course);
        let Some(folder) = folders.iter().find(|folder| folder.course_id == id) else {
            continue;
        };
        let start = file_prefix(source_id, &course.external_id);
        for file in store.course_files_with(&course.id, hash)? {
            let Some(place) = file.strip_prefix(&start) else {
                continue;
            };
            let path = folder.path.join(place);
            if is_file(&path) && ingest::sha256_file(&path).is_ok_and(|now| now != hash) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A course whose folder has a new name.
struct Rename<'a> {
    course: &'a Course,
    key: String,
    course_id: String,
    path: PathBuf,
}

impl Rename<'_> {
    fn write(&self, store: &Store, source_id: &str) -> pagelamp_core::Result<()> {
        let mut prefixes = Vec::from(["file", "module"].map(|kind| {
            let start = |key: &str| format!("{source_id}/{kind}/{key}/");
            (start(&self.course.external_id), start(&self.key))
        }));
        // What a calendar proposal quotes names its file by address too: with the old one the next
        // scan would take the same words for new ones.
        let now = url::Url::from_directory_path(&self.path).ok();
        if let (Some(before), Some(now)) = (&self.course.url, now) {
            prefixes.push((before.clone(), now.into()));
        }
        store.change_course_id(&self.course.id, &self.course_id, &self.key, &prefixes)
    }
}

/// The course each folder is. A name the source doesn't know is a known course whose name only
/// changed case or Unicode form (an accented letter as one character or as two) if exactly one
/// course, whose own name isn't listed, can be meant: some disks ignore both, and a course must
/// not lose its identity (or its removal) over it.
fn identify(
    source_id: &str,
    dirs: &[(String, PathBuf)],
    known: &BTreeSet<&str>,
) -> Vec<CourseFolder> {
    let listed: BTreeSet<&str> = dirs.iter().map(|(name, _)| name.as_str()).collect();
    dirs.iter()
        .map(|(name, path)| {
            let mut key = name.as_str();
            if !known.contains(key) {
                let plain = |name: &str| name.nfc().collect::<String>().to_lowercase();
                let same = |other: &&str| plain(other) == plain(name);
                let mut before = known.difference(&listed).copied().filter(|k| same(k));
                let alone = listed
                    .difference(known)
                    .copied()
                    .filter(|n| same(n))
                    .count()
                    == 1;
                if let (Some(old), None, true) = (before.next(), before.next(), alone) {
                    key = old;
                }
            }
            CourseFolder {
                dir_name: name.clone(),
                path: path.clone(),
                key: key.to_string(),
                course_id: course_id(source_id, key),
                is_new: !known.contains(key),
                known_files: BTreeSet::new(),
                known_copies: BTreeSet::new(),
            }
        })
        .collect()
}

/// The only course that went missing since the last sync and the only new folder, if there is
/// exactly one of each.
fn one_each<'a, 'b>(
    missing: &[&'a Course],
    folders: &'b [CourseFolder],
) -> Option<(&'a Course, &'b CourseFolder)> {
    let mut vanished = missing.iter().filter(|course| course.enrollment_active);
    let mut new = folders.iter().filter(|folder| folder.is_new);
    match (vanished.next(), vanished.next(), new.next(), new.next()) {
        (Some(course), None, Some(folder), None) => Some((course, folder)),
        _ => None,
    }
}

/// Whether `folder` clearly is `course` under a new name: it has the course's code, which no
/// other course of the source has (missing, removed or there: folders can trade names), or most
/// of their files are the same, each in the same place. Not when the course's folder is inside
/// the new one: that is a move, and it may move back. And never when the folder holds more of
/// another course's files than of this one's.
fn same_course(
    store: &Store,
    source_id: &str,
    course: &Course,
    folder: &CourseFolder,
    known: &Before,
    extractor: &Extractor,
) -> Result<bool, SourceError> {
    if folder.path.join(&course.external_id).is_dir() {
        return Ok(false);
    }
    // What was at each place: the content, or only the time of a file that no sync has read yet
    // (a new folder name doesn't change it). Empty files say nothing: they are on neither side.
    enum Place {
        Read(String),
        Unread(DateTime<Utc>),
    }
    let start = file_prefix(source_id, &course.external_id);
    let before: BTreeMap<String, Place> = store
        .list_materials(&course.id)?
        .into_iter()
        .filter(|file| file.text_status != TextStatus::Unsupported)
        .filter_map(|file| {
            let place = file.id.strip_prefix(&start)?.to_string();
            let before = match file.content_hash {
                Some(hash) if known.contents(course).contains(&hash) => Place::Read(hash),
                Some(_) => return None,
                None => Place::Unread(file.published_at?),
            };
            Some((place, before))
        })
        .collect();
    let files = readable_files(source_id, folder, extractor);
    let mut now: Vec<(&str, String)> = Vec::new();
    for file in &files {
        if extractor.is_cancelled() {
            return Err(SourceError::cancelled());
        }
        if let Ok(hash) = ingest::sha256_file(&file.path) {
            now.push((&file.place, hash));
        }
    }
    let unread = files
        .iter()
        .filter(|file| match before.get(&file.place) {
            Some(Place::Unread(at)) => file.modified == Some(*at),
            _ => false,
        })
        .count();
    let others = || known.rows.iter().filter(|other| other.id != course.id);
    let files_of = |course: &Course| {
        let has = |(_, hash): &&(&str, String)| known.contents(course).contains(hash);
        now.iter().filter(has).count()
    };
    let own = files_of(course) + unread;
    if others().any(|other| files_of(other) > own) {
        return Ok(false);
    }

    let bare = |code: &str| code.replace(char::is_whitespace, "").to_uppercase();
    let code = read_course_meta(&folder.path)
        .ok()
        .and_then(|meta| meta.code)
        .or_else(|| course_code(&folder.dir_name))
        .map(|code| bare(&code));
    let has_code = |other: Option<&str>| code.is_some() && other.map(bare) == code;
    let removed = store.tombstones()?;
    if has_code(course.code.as_deref())
        && !others().any(|other| has_code(other.code.as_deref()))
        && !removed
            .iter()
            .any(|other| other.source_id == source_id && has_code(other.code.as_deref()))
    {
        return Ok(true);
    }

    let read = now
        .iter()
        .filter(|(place, hash)| matches!(before.get(*place), Some(Place::Read(was)) if was == hash))
        .count();
    Ok(2 * (read + unread) > before.len().max(files.len()))
}

/// A file whose text can be read (`readable_files`).
struct ReadableFile {
    /// Its place in the course's folder.
    place: String,
    path: PathBuf,
    /// To the second, as the database keeps it.
    modified: Option<DateTime<Utc>>,
}

/// The files in `folder` whose text can be read, without empty ones.
fn readable_files(
    source_id: &str,
    folder: &CourseFolder,
    extractor: &Extractor,
) -> Vec<ReadableFile> {
    let start = file_prefix(source_id, &folder.key);
    let dir = CourseDir {
        source_id,
        folder,
        default_term_start: None,
        extractor,
        closed: &[],
    };
    // (What can't be read is said when the course itself is read.)
    let (_, files, _) = dir.scan(|_| {});
    files
        .into_iter()
        .filter(|file| file.supported)
        .filter(|file| std::fs::metadata(&file.path).is_ok_and(|m| m.len() > 0))
        .filter_map(|file| {
            Some(ReadableFile {
                place: file.material.id.strip_prefix(&start)?.to_string(),
                path: file.path,
                modified: file.material.published_at.map(|at| at.trunc_subsecs(0)),
            })
        })
        .collect()
}

/// "A, B, C and 4 more".
fn list(names: &[&str]) -> String {
    const SHOWN: usize = 5;
    let mut text = names[..names.len().min(SHOWN)].join(", ");
    if names.len() > SHOWN {
        text.push_str(&format!(" and {} more", names.len() - SHOWN));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(root: &Path, name: &str) -> Entry {
        let path = root.join(name);
        Entry {
            name: name.to_string(),
            file_type: std::fs::symlink_metadata(&path).map(|m| m.file_type()),
            path,
        }
    }

    #[test]
    fn an_entry_that_cannot_be_judged_makes_the_listing_incomplete() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("DEMO101 Intro")).unwrap();
        std::fs::write(temp.path().join("notes.txt"), "a file").unwrap();
        let good = ["DEMO101 Intro", "notes.txt"].map(|name| Ok(entry(temp.path(), name)));
        let listing = Listing::of(good.into_iter());
        assert!(listing.complete());
        assert!(listing.warnings().is_empty());

        // The file system names an entry but not what it is (here: it isn't there any more).
        let bad = ["DEMO101 Intro", "DEM212 Methods"].map(|name| Ok(entry(temp.path(), name)));
        let listing = Listing::of(bad.into_iter());
        assert_eq!(listing.dirs.len(), 1);
        assert!(!listing.complete());
        let warnings = listing.warnings();
        assert!(warnings[0].contains("(DEM212 Methods)"), "{warnings:?}");
        assert!(warnings[0].contains("no course was removed"));

        // The listing itself breaks off; a hidden entry says nothing.
        let hidden = Entry {
            name: ".Trashes".into(),
            path: temp.path().join(".Trashes"),
            file_type: Err(io::Error::other("no access")),
        };
        assert!(Listing::of([Ok(hidden)].into_iter()).complete());
        let broken = [
            Ok(entry(temp.path(), "DEMO101 Intro")),
            Err(io::Error::other("broke off")),
        ];
        let listing = Listing::of(broken.into_iter());
        assert_eq!((listing.dirs.len(), listing.complete()), (1, false));
        assert!(!listing.warnings()[0].contains('('));
    }

    /// With such a listing nobody knows which courses are gone: no course is deleted, renamed
    /// or marked as not found, even one without settings; what was listed is there.
    #[test]
    fn an_incomplete_listing_changes_no_course() {
        use pagelamp_core::model::{CourseUpsert, SourceKind, SourceRecord};
        const SOURCE: &str = "folder:demo";
        let temp = tempfile::tempdir().unwrap();
        for dir in ["DEMO101 Biology", "DEM301 Back"] {
            std::fs::create_dir(temp.path().join(dir)).unwrap();
        }
        let store = Store::open_in_memory().unwrap();
        store
            .upsert_source(&SourceRecord {
                id: SOURCE.into(),
                kind: SourceKind::Folder,
                label: "Courses".into(),
                config: serde_json::json!({}),
                last_synced_at: None,
                last_error: None,
                last_error_kind: None,
            })
            .unwrap();
        for name in ["DEMO101 Intro", "DEM301 Back"] {
            store
                .upsert_course(&CourseUpsert {
                    id: course_id(SOURCE, name),
                    source_id: SOURCE.into(),
                    external_id: name.into(),
                    code: course_code(name),
                    name: name.into(),
                    term_start: None,
                    term_end: None,
                    url: None,
                    syllabus_text: None,
                    lms: Default::default(),
                })
                .unwrap();
        }
        // "DEM301 Back" was missing until now.
        store
            .mark_enrollment_active(SOURCE, &[course_id(SOURCE, "DEMO101 Intro")])
            .unwrap();

        let names = ["DEMO101 Biology", "DEM301 Back", "not there any more"];
        let listing = Listing::of(names.map(|name| Ok(entry(temp.path(), name))).into_iter());
        let settled = settle(&store, SOURCE, &listing, &Extractor::default()).unwrap();
        assert_eq!(settled.folders.len(), 2);
        assert!(settled.folders[1].is_new, "no rename: {settled:?}");
        assert_eq!(settled.messages.len(), 1, "{:?}", settled.messages);
        let courses = store.list_all_courses().unwrap();
        assert_eq!(courses.len(), 2);
        assert!(courses.iter().all(|course| course.enrollment_active));

        // The same folders with nothing left in doubt: a rename.
        let listing = Listing::of(
            names[..2]
                .iter()
                .map(|name| Ok(entry(temp.path(), name)))
                .collect::<Vec<_>>()
                .into_iter(),
        );
        settle(&store, SOURCE, &listing, &Extractor::default()).unwrap();
        let courses = store.list_all_courses().unwrap();
        let names: Vec<&str> = courses.iter().map(|c| c.external_id.as_str()).collect();
        assert_eq!(names, ["DEM301 Back", "DEMO101 Biology"]);
    }

    #[test]
    fn names_are_listed_up_to_five() {
        assert_eq!(list(&["A"]), "A");
        assert_eq!(list(&["A", "B"]), "A, B");
        let many = ["A", "B", "C", "D", "E", "F", "G"];
        assert_eq!(list(&many), "A, B, C, D, E and 2 more");
    }

    #[test]
    fn a_name_in_another_case_is_the_known_course_only_if_one_can_be_meant() {
        let keys = |listed: &[&str], known: &[&str]| -> Vec<(String, bool)> {
            let dirs: Vec<_> = listed
                .iter()
                .map(|name| (name.to_string(), PathBuf::from(name)))
                .collect();
            identify("folder:demo", &dirs, &known.iter().copied().collect())
                .into_iter()
                .map(|folder| (folder.key, folder.is_new))
                .collect()
        };
        let of = |key: &str, new: bool| (key.to_string(), new);
        assert_eq!(keys(&["Demo"], &["demo"]), [of("demo", false)]);
        assert_eq!(keys(&["ÉTUDES"], &["Études"]), [of("Études", false)]);
        // A disk that tells case apart can hold both; the known one keeps its course.
        assert_eq!(
            keys(&["Demo", "demo"], &["demo"]),
            [of("Demo", true), of("demo", false)]
        );
        // Two folders for one course, or two courses for one folder: no guess.
        assert_eq!(
            keys(&["DEMO", "Demo"], &["demo"]),
            [of("DEMO", true), of("Demo", true)]
        );
        assert_eq!(keys(&["DEMO"], &["demo", "Demo"]), [of("DEMO", true)]);
    }
}
