//! Canvas sync orchestration over any `CanvasTransport`.
//!
//! Per course: fetch structure (tabs, modules, files, pages, assignments, announcements),
//! then write metadata in ONE short transaction on a fresh `Store` inside `spawn_blocking`,
//! then index page/announcement/syllabus HTML and (only when asked) download + index files —
//! each outside any transaction. No `Store` is ever held across `.await`.
//!
//! A `user_level_only` sync (one nobody is at the app for) makes no request with a course in
//! its path: the course list, planner items and announcements only. The rules below then keep
//! everything it didn't read: modules, files, pages and links stay as the last full sync left
//! them. Like any sync it removes only what it read completely: an announcement that left the
//! listing, a syllabus that became empty, a planner note that is gone. Assignment due dates
//! come from the planner instead (its window only: a new or moved date is taken, none is
//! removed).
//!
//! What a full sync reads of a course beyond its lists (`cover`, `pagelamp_core::coverage`):
//! - The Home page, like any other page when the Pages list names it. `front_page` is asked
//!   for only when no Pages list that was read names the Home page, and the Home is a page or
//!   Canvas doesn't say what it is.
//! - Pages and files of the same course that a text it read links to (the Home page, the
//!   syllabus, module and listed pages, announcements), one level deep and within limits. The
//!   request is built from the course id and the slug or file id; an address written in a
//!   text is never requested. A linked file is asked about, never downloaded for that. With
//!   the Pages list read, a link to a page the list doesn't have isn't followed: it is
//!   another address of a listed page, or a page this student can't open.
//! - Never: a list the navigation hides, or either list while the navigation couldn't be
//!   read; a module's page the student is asked to view and hasn't (reading it could mark it
//!   as viewed), by any path; any page while that can't be known (the module list wasn't read
//!   completely). While no Pages list says which slugs the course has, a link that could be
//!   another address of such a page isn't followed either (`Cover::could_be_guarded`).
//! - Two requests can't be checked before Canvas answers: `front_page` the first time (the
//!   Home page's slug isn't known yet), and a link whose address says nothing about its page.
//!   When the answer is a page the student is asked to view, the sync report tells the
//!   student that Canvas may show it as viewed; a linked page's text isn't kept, the Home
//!   page's is; and neither is asked for again while the module asks for the view. A Home
//!   page the Pages list names is known by its slug before any request: when a module asks
//!   for the view, the record keeps that slug, read or not, so a sync that can't read the
//!   list doesn't ask for it by `front_page`.
//! - An automatic sync reads a page no list dates (the Home page, a linked page, a module's
//!   page while the Pages list is hidden) at most once a day: reading it may show in Canvas
//!   as the student viewing it. A sync the student starts reads it.
//! - Other addresses that led to a page are remembered with the page (`PageRead::also`) and
//!   not asked for again; they never replace the page's own entry or its place in a module.
//!   A slug that was a page's own, once the page is read under another, is asked for once
//!   more: another page may have it now, and the answer's page id says whose it is.
//! - A file a link led to is still asked about once a week, and taken by a download, when
//!   no text links to it any more: the request is built from the id in the record's key.
//! - A link to a page Canvas doesn't have (404) is remembered with the time. An automatic
//!   sync asks about it again a week later, and it takes no place under the limit in
//!   between; a sync the student starts asks at once, as it reads a page again inside the
//!   day (the page may have been made since). It is the author's dead link, like one to a
//!   file that isn't there: no entry, and not counted as not read. Any other failed request
//!   for a linked page (a 403, say) is noted as failed.
//! - What wasn't read is noted with a reason in the course's record, written with its
//!   materials. A failed request for the Home page or a linked item is such a note, not a
//!   failed sync, and so is a list (modules, Pages, Files) that couldn't be read. A page
//!   that is listed without its text keeps the change date of the text PageLamp has, so it
//!   is read when it can be.
//! - Pages are read in a fixed order (the Home page, module pages, listed pages), and a
//!   limit counts every linked item it takes, read now or kept from a recent read, so the
//!   limits cut the same links every time.
//!
//! Safety rules (a sync must never destroy what it merely failed to see):
//! - Materials are pruned per kind, and only when every listing that kind depends on was read
//!   completely (all pages, every item understood). A hidden tab, a 403, a failed fetch or a
//!   cut-off pagination keeps the existing materials of that kind. Announcements older than
//!   the synced window are kept.
//! - A page or a file only a link led to is kept while no list can say it is gone (the
//!   record names them); a linked file Canvas no longer has stays and is noted.
//! - Courses are NEVER deleted by a Canvas sync: one that leaves the active list (term ended,
//!   enrollment concluded) keeps all its data and is marked `enrollment_active = false`.
//!   Removing old courses is the student's decision.
//! - Events are replaced only for what was re-read completely: a course's assignments, and
//!   planner items of the synced courses (plus personal notes).
//! - A file's new version date is recorded only once the new version is on disk, so an
//!   interrupted download is retried next time, and the earlier copy keeps its text until then.
//!   From then on the new version counts as unread until its text is indexed: a sync that is
//!   stopped in between leaves it to the next one, which doesn't download it again.
//! - No file in the download folder is deleted for good, and only a copy that still is what
//!   PageLamp downloaded makes way for a newer version: the folder is open to the student
//!   (`copies`). A copy stays when its file leaves Canvas, although its row goes.
//! - Only an expired/revoked token, persistent throttling, a network failure on an API call
//!   or a local database error aborts the sync; a failed file download is a warning.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use chrono::{DateTime, TimeDelta, Utc};
use pagelamp_core::auto_sync;
use pagelamp_core::brand::PRODUCT_NAME;
use pagelamp_core::coverage::{
    self, CourseHomeKind, CourseHomeState, CoverageArea, CoverageListState, CoverageReason,
    FileSeen, FoundLink, NotRead, PageRead,
};
use pagelamp_core::dates::{Tz, time_zone};
use pagelamp_core::downloads::{self, Download};
use pagelamp_core::ingest::{self, IndexOutcome};
use pagelamp_core::model::{
    CourseUpsert, DownloadBlock, Event, Material, MaterialKind, MaterialUpsert, Module, TextStatus,
};
use pagelamp_core::source::{CourseSyncSummary, ProgressFn, SourceError, SyncProgress, SyncStage};
use pagelamp_core::store::Store;
use pagelamp_core::views::AsOf;

use crate::api::{Api, Listing};
use crate::copies::{self, Known, Placed, Saved};
use crate::cover::{self, Cover, Rank};
use crate::endpoint::Endpoint;
use crate::json::{self, CanvasId};
use crate::map::{self, Ids, Placement};
use crate::transport::{CanvasError, CanvasTransport};
use crate::{SyncOptions, SyncReport};

/// How far back announcements are synced, and the planner window.
const ANNOUNCEMENT_DAYS: i64 = 365;
/// A week and a day: the window is counted from the UTC date, which an evening in America is
/// ahead of, and the check of a first class (`calendar::assemble`, V8) counts on the week.
const PLANNER_DAYS_BACK: i64 = 8;
const PLANNER_DAYS_AHEAD: i64 = 120;
/// Longest local file name we create (bytes; file systems allow 255).
const MAX_FILE_NAME_BYTES: usize = 150;

/// A failure that stops the whole sync.
pub(crate) fn fatal(err: &CanvasError) -> Option<SourceError> {
    Some(match err {
        CanvasError::Unauthorized => SourceError::auth(
            "Canvas rejected the access token (it has expired or was revoked). Create a new token \
             in Canvas and update it.",
        ),
        CanvasError::RateLimited => SourceError::rate_limited(
            "Canvas kept throttling requests. Wait a few minutes and sync again.",
        ),
        CanvasError::Network(detail) => {
            SourceError::network(format!("Could not reach Canvas ({detail})."))
        }
        // The local database failing would repeat for every course.
        CanvasError::Store(detail) => {
            SourceError::other(format!("Could not save Canvas data ({detail})."))
        }
        CanvasError::Cancelled => SourceError::cancelled(),
        _ => return None,
    })
}

/// The first error of a call that must succeed (e.g. `/users/self`, the course list).
pub(crate) fn required(err: CanvasError, what: &str) -> SourceError {
    fatal(&err)
        .or_else(|| passing(&err))
        .unwrap_or_else(|| match err {
            CanvasError::NotFound => no_canvas_here(),
            other => SourceError::other(format!("Could not read {what} from Canvas: {other}.")),
        })
}

/// A failure on Canvas's side that may pass by itself (a 5xx): reported like a network
/// failure, which is what it is to the student. An automatic sync keeps those quiet.
pub(crate) fn passing(err: &CanvasError) -> Option<SourceError> {
    match err {
        CanvasError::Http(status) if (500..600).contains(status) => Some(SourceError::network(
            format!("Canvas is having trouble (HTTP {status}). Try again later."),
        )),
        _ => None,
    }
}

/// The Canvas address answered, but not with the Canvas API.
pub(crate) fn no_canvas_here() -> SourceError {
    SourceError::not_found("No Canvas API was found at this address — check the Canvas URL.")
}

/// Run a store job on the blocking pool with a fresh read-write `Store`.
async fn with_store<T: Send + 'static>(
    db: &Path,
    job: impl FnOnce(&Store) -> Result<T, pagelamp_core::Error> + Send + 'static,
) -> Result<T, CanvasError> {
    let db = db.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let store = Store::open(&db)?;
        job(&store)
    })
    .await
    .map_err(|err| CanvasError::Store(format!("sync task crashed: {err}")))?
    .map_err(|err| match err {
        pagelamp_core::Error::Cancelled => CanvasError::Cancelled,
        other => CanvasError::Store(other.to_string()),
    })
}

pub(crate) struct Syncer<'a, T> {
    pub api: &'a Api<T>,
    pub db: &'a Path,
    pub source_id: &'a str,
    pub options: &'a SyncOptions,
    pub progress: ProgressFn<'a>,
    pub now: DateTime<Utc>,
    /// Requests this sync has made for linked pages and files, over all courses
    /// (`cover::MAX_FOLLOW_REQUESTS`).
    pub follow_requests: AtomicU32,
}

/// What one course contributed.
#[derive(Default)]
struct CourseResult {
    modules: usize,
    materials: usize,
    pages: usize,
    files: usize,
    files_downloaded: usize,
    /// Downloaded files plus pages/announcements whose text was (re)indexed.
    files_indexed: usize,
    /// Events from the assignments endpoint, if it was read completely.
    events: Option<Vec<Event>>,
    /// The announcements of the window were read completely.
    announcements_read: bool,
    /// A full sync got an answer about the course's modules: the listing, or that the student
    /// has none to see (403, 404). False when it failed in a way that may pass (5xx, a bad
    /// answer) and for a sync that didn't ask.
    structure_read: bool,
    /// What the course's record says, for the summary line (zeros for a sync that wrote none).
    linked_pages: u32,
    linked_files: u32,
    not_read: u32,
    pages_hidden: bool,
    files_hidden: bool,
}

/// Which material kinds this sync may prune (their listings were read completely).
#[derive(Clone, Copy)]
struct Complete {
    files: bool,
    pages: bool,
    links: bool,
    announcements: bool,
}

impl Complete {
    fn kind(&self, kind: MaterialKind) -> bool {
        match kind {
            MaterialKind::File => self.files,
            MaterialKind::Page => self.pages,
            MaterialKind::ExternalLink => self.links,
            MaterialKind::Announcement => self.announcements,
            MaterialKind::Syllabus => true,
        }
    }

    fn all(&self) -> bool {
        self.files && self.pages && self.links && self.announcements
    }
}

/// Page/announcement/syllabus HTML to index after the metadata write.
struct HtmlJob {
    material_id: String,
    html: String,
}

/// A file to download after the metadata write. `material` carries the NEW version date,
/// written only once the file is on disk.
struct DownloadJob {
    material: MaterialUpsert,
    url: url::Url,
    dest: PathBuf,
    /// Canvas's folder of the file, and its name there (`downloads::Download`).
    folder: Option<String>,
    name: Option<String>,
    /// The copy the row points at, if there is one (a failure keeps it).
    copy: Option<PathBuf>,
}

/// A copy on this computer to read (again): the text reader could not read it last time for a
/// reason that may have gone away (`ingest::needs_retry`), reading it was interrupted, or a newer
/// version makes a better text of it (`pagelamp_core::read_again`). Not downloaded again: every
/// download counts as a view.
struct ReindexJob {
    material_id: String,
    title: String,
    path: PathBuf,
    mime: Option<String>,
}

impl ReindexJob {
    /// Read the material's copy. `None` if it has none on this computer.
    fn of(material: &Material) -> Option<ReindexJob> {
        let path = PathBuf::from(material.local_path.as_deref()?);
        path.is_file().then(|| ReindexJob {
            material_id: material.id.clone(),
            title: material.title.clone(),
            path,
            mime: material.mime.clone(),
        })
    }
}

impl<T: CanvasTransport> Syncer<'_, T> {
    fn ids(&self) -> Ids<'_> {
        Ids {
            source: self.source_id,
        }
    }

    /// This sync's moment on the student's clock, for dates that have no time.
    fn clock(&self) -> AsOf {
        AsOf {
            now: self.now,
            ..AsOf::now_local()
        }
    }

    /// Stop here if the student stopped the sync (between courses, requests and files).
    fn check_cancelled(&self) -> Result<(), CanvasError> {
        if self.options.extractor.is_cancelled() {
            Err(CanvasError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn warn(&self, report: &mut SyncReport, message: String) {
        (self.progress)(SyncProgress::Warning(message.clone()));
        report.warnings.push(message);
    }

    /// Tell the student that an earlier copy of a file is kept, and where: beside the new
    /// version at `new`, or in another folder (the course's code changed since, for example).
    fn warn_kept(&self, report: &mut SyncReport, title: &str, kept: &Path, new: &Path) {
        let name = kept.file_name().unwrap_or_default().to_string_lossy();
        let beside = match (kept.parent(), new.parent()) {
            (Some(a), Some(b)) => a == b || copies::same_file(a, b),
            _ => false,
        };
        let place = if beside {
            format!("beside it as \"{name}\"")
        } else {
            format!("as \"{}\"", kept.display())
        };
        self.warn(
            report,
            format!(
                "{title} was downloaded again. Your earlier copy may have your changes, so it is \
                 kept {place}"
            ),
        );
    }

    /// After a download: the copies it takes the place of under other names go to the Trash if
    /// nobody changed them (`copies::retire`). They are `renamed`, this file's own earlier copy
    /// under another name, with the SHA-256 recorded for it, and the copies of files that this
    /// one was uploaded in place of. Returns those that stay because they may have changes.
    async fn retire_earlier(
        &self,
        course_id: &str,
        material_id: &str,
        download: &Download,
        renamed: Option<(PathBuf, Option<String>)>,
    ) -> Result<Vec<PathBuf>, CanvasError> {
        let (course_id, material_id) = (course_id.to_string(), material_id.to_string());
        let download = download.clone();
        let (files_dir, trash) = (self.options.files_dir.clone(), self.options.trash.clone());
        with_store(self.db, move |store| {
            let new = Path::new(&download.path);
            let mut kept = Vec::new();
            let mut retire = |old: PathBuf, known: Option<&str>| {
                if !is_copy_of_another(store, &material_id, &old)?
                    && copies::retire(&old, new, &files_dir, known, trash.as_ref())
                {
                    kept.push(old);
                }
                Ok::<_, pagelamp_core::Error>(())
            };
            if let Some((old, known)) = renamed {
                retire(old, known.as_deref())?;
            }
            for (id, old) in downloads::replaced_by(store, &course_id, &material_id, &download)? {
                retire(PathBuf::from(old.path), Some(&old.sha256))?;
                downloads::forget(store, &course_id, &id)?;
            }
            Ok(kept)
        })
        .await
    }

    /// A link to an announcement PageLamp has synced: it is read, so there is nothing to note.
    fn is_synced_announcement(
        &self,
        link: &FoundLink,
        materials: &BTreeMap<String, MaterialUpsert>,
        existing: &HashMap<String, Material>,
    ) -> bool {
        let FoundLink::NotFollowed {
            area: CoverageArea::Discussions,
            url,
            ..
        } = link
        else {
            return false;
        };
        cover::discussion_topic_id(url).is_some_and(|id| {
            let material = self.ids().announcement(&CanvasId(id.to_string()));
            materials.contains_key(&material) || existing.contains_key(&material)
        })
    }

    /// Whether this sync may still ask for a linked page or file (and count it if so).
    fn take_follow(&self) -> bool {
        let mut made = self.follow_requests.load(Ordering::SeqCst);
        loop {
            if made >= cover::MAX_FOLLOW_REQUESTS {
                return false;
            }
            match self.follow_requests.compare_exchange(
                made,
                made + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return true,
                // Another request was counted meanwhile: look again.
                Err(now) => made = now,
            }
        }
    }

    /// After indexing one file: warn about it if it could not be read (and, once per sync,
    /// when the text reader could not start). True when its text is indexed.
    fn record_index(
        &self,
        report: &mut SyncReport,
        label: &str,
        title: &str,
        outcome: IndexOutcome,
    ) -> bool {
        if let Some(message) = self.options.extractor.take_warning() {
            self.warn(report, message);
        }
        match outcome {
            IndexOutcome::Indexed { .. } | IndexOutcome::Unchanged | IndexOutcome::Empty => true,
            IndexOutcome::Failed(message) => {
                self.warn(report, format!("{label}: {title}: {message}"));
                false
            }
            IndexOutcome::Skipped(kind) => {
                let message = ingest::worker_failure_message(kind);
                self.warn(report, format!("{label}: {title}: {message}"));
                false
            }
            // Tried again next sync; the extractor's warning covers every such file.
            IndexOutcome::Unsupported | IndexOutcome::Deferred(_) => false,
        }
    }

    fn step(
        &self,
        stage: SyncStage,
        course: Option<&str>,
        message: String,
        current: Option<usize>,
        total: Option<usize>,
    ) {
        (self.progress)(SyncProgress::Step {
            message,
            current: current.map(to_u32),
            total: total.map(to_u32),
            stage: Some(stage),
            course: course.map(str::to_string),
        });
    }

    pub(crate) async fn run(&self) -> Result<SyncReport, SourceError> {
        // Same reading as when the source was added: a moved or redirecting Canvas says so.
        self.step(
            SyncStage::CheckingAccess,
            None,
            "Checking the Canvas token".into(),
            None,
            None,
        );
        let _user: json::User = self
            .api
            .get_one(Endpoint::UsersSelf)
            .await
            .map_err(crate::probe_error)?;
        self.run_inner().await.map_err(|err| {
            fatal(&err)
                .or_else(|| passing(&err))
                .unwrap_or_else(|| SourceError::other(format!("Canvas sync failed: {err}.")))
        })
    }

    async fn run_inner(&self) -> Result<SyncReport, CanvasError> {
        let mut report = SyncReport::default();

        self.step(
            SyncStage::ListingCourses,
            None,
            "Listing courses".into(),
            None,
            None,
        );
        let listing = self.api.get_all::<json::Course>(Endpoint::Courses).await?;
        if !listing.complete() {
            self.warn(
                &mut report,
                "The course list could not be read completely; no course was removed".into(),
            );
        }
        let active: Vec<(&json::Course, CourseUpsert)> = listing
            .items
            .iter()
            .filter_map(|c| Some((c, map::course(self.ids(), &self.api.base, c)?)))
            .collect();
        // Removed courses (a pending or purged tombstone) aren't synced; a restore is.
        let source_id = self.source_id.to_string();
        let tombstones =
            with_store(self.db, move |store| store.tombstone_states(&source_id)).await?;
        let removed = |upsert: &CourseUpsert| {
            tombstones
                .get(&upsert.external_id)
                .is_some_and(|state| state.skipped_by_sync())
        };
        for (_, upsert) in &active {
            if removed(upsert) && !self.options.only_courses.is_empty() && self.wanted(upsert) {
                self.warn(
                    &mut report,
                    format!(
                        "{}: removed from PageLamp; restore it first",
                        upsert.code.as_deref().unwrap_or(&upsert.name)
                    ),
                );
            }
        }
        let selected: Vec<&(&json::Course, CourseUpsert)> = active
            .iter()
            .filter(|(_, upsert)| self.wanted(upsert) && !removed(upsert))
            .collect();
        let selected_ids: HashSet<String> = selected.iter().map(|(_, u)| u.id.clone()).collect();

        let source_id = self.source_id.to_string();
        let existing_events: Vec<Event> = with_store(self.db, move |store| {
            let all =
                store.list_events(DateTime::<Utc>::MIN_UTC, DateTime::<Utc>::MAX_UTC, None)?;
            Ok(all
                .into_iter()
                .filter(|e| e.source_id == source_id)
                .collect())
        })
        .await?;

        // Courses a user-level sync creates have no structure until a full sync reads them.
        let known_courses: HashSet<String> = if self.options.user_level_only {
            let source_id = self.source_id.to_string();
            with_store(self.db, move |store| {
                Ok(store
                    .list_courses(true)?
                    .into_iter()
                    .filter(|course| course.source_id == source_id)
                    .map(|course| course.id)
                    .collect())
            })
            .await?
        } else {
            HashSet::new()
        };

        let mut new_events: Vec<Event> = Vec::new();
        let mut refreshed_courses: HashSet<String> = HashSet::new();
        let mut announcements_read = true;
        for (index, (canvas, upsert)) in selected.iter().enumerate() {
            self.check_cancelled()?;
            let label = upsert.code.clone().unwrap_or_else(|| upsert.name.clone());
            self.step(
                SyncStage::ReadingCourse,
                Some(&label),
                format!("{label}: reading"),
                Some(index + 1),
                Some(selected.len()),
            );
            let warnings_before = report.warnings.len();
            let first_seen = self.options.user_level_only && !known_courses.contains(&upsert.id);
            match self
                .sync_course(canvas, upsert, first_seen, &label, &mut report)
                .await
            {
                Ok(result) => {
                    announcements_read &= result.announcements_read;
                    report.course_summaries.push(CourseSyncSummary {
                        course: label.clone(),
                        modules: to_u32(result.modules),
                        pages: to_u32(result.pages),
                        files: to_u32(result.files),
                        events: to_u32(result.events.as_ref().map_or(0, Vec::len)),
                        warnings: to_u32(report.warnings.len() - warnings_before),
                        linked_pages: result.linked_pages,
                        linked_files: result.linked_files,
                        not_read: result.not_read,
                        pages_hidden: result.pages_hidden,
                        files_hidden: result.files_hidden,
                    });
                    report.courses += 1;
                    if first_seen {
                        report.new_courses.push(upsert.id.clone());
                    } else if result.structure_read {
                        report.read_courses.push(upsert.id.clone());
                    } else if !self.options.user_level_only {
                        report.unread_courses.push(upsert.id.clone());
                    }
                    report.modules += result.modules;
                    report.materials += result.materials;
                    report.files_downloaded += result.files_downloaded;
                    report.files_indexed += result.files_indexed;
                    if let Some(events) = result.events {
                        refreshed_courses.insert(upsert.id.clone());
                        new_events.extend(events);
                    }
                }
                Err(err) if fatal(&err).is_some() => return Err(err),
                Err(err) => {
                    announcements_read = false;
                    if !self.options.user_level_only {
                        report.unread_courses.push(upsert.id.clone());
                    }
                    self.warn(&mut report, format!("{label}: skipped ({err})"));
                }
            }
        }

        // Planner items (personal notes, calendar events, ungraded to-dos) of the synced
        // courses; items of other courses are left alone.
        let course_map: HashMap<String, String> = selected
            .iter()
            .map(|(canvas, upsert)| (canvas.id.0.clone(), upsert.id.clone()))
            .collect();
        let today = self.now.date_naive();
        let planner = self
            .api
            .get_all::<json::PlannerItem>(Endpoint::PlannerItems {
                start: today - TimeDelta::days(PLANNER_DAYS_BACK),
                end: today + TimeDelta::days(PLANNER_DAYS_AHEAD),
            })
            .await;
        let course_of = |id: &CanvasId| course_map.get(&id.0).cloned();
        let zone = |course: &CourseUpsert| time_zone(course.lms.time_zone.as_deref()?);
        let zone_of = |id: &CanvasId| {
            let (_, course) = selected.iter().find(|(canvas, _)| canvas.id == *id)?;
            zone(course)
        };
        let zones: Vec<Tz> = selected
            .iter()
            .filter_map(|(_, course)| zone(course))
            .collect();
        let at = self.clock();
        // What the planner says is done, for every item it returned (also of courses not synced
        // this time: the answer is Canvas's either way).
        let mut done_answers = Vec::new();
        let planner_refreshed = match planner {
            Ok(listing) if listing.complete() => {
                for item in &listing.items {
                    done_answers.extend(map::planner_done(self.ids(), item));
                }
                new_events.extend(listing.items.iter().filter_map(|item| {
                    let (ids, base) = (self.ids(), &self.api.base);
                    map::planner_item(ids, base, item, course_of, zone_of, &zones, at)
                }));
                if self.options.user_level_only {
                    // No course's assignments were read, so their due dates come from the
                    // planner: the ones inside its window are added or moved. An assignment
                    // that lost its date or was removed stays until the next full sync, and a
                    // known one keeps its kind and link.
                    let known: HashMap<&str, &Event> = existing_events
                        .iter()
                        .map(|event| (event.id.as_str(), event))
                        .collect();
                    new_events.extend(listing.items.iter().filter_map(|item| {
                        let found =
                            map::planner_due_date(self.ids(), &self.api.base, item, course_of, at)?;
                        let mut event = found.event;
                        match known.get(event.id.as_str()) {
                            Some(old) => {
                                event.kind = old.kind;
                                event.url = old.url.clone();
                            }
                            None if found.known_only => return None,
                            None => {}
                        }
                        Some(event)
                    }));
                }
                true
            }
            Ok(_) => {
                self.warn(
                    &mut report,
                    "Planner items could not be read completely".into(),
                );
                false
            }
            Err(err) if fatal(&err).is_some() => return Err(err),
            Err(err) => {
                self.warn(&mut report, format!("Planner items not updated ({err})"));
                false
            }
        };

        // Courses are never deleted here (a course that left Canvas's active list — term
        // ended, enrollment concluded — is what a student needs during exams). After a
        // complete course list, record which ones are still active; `listed` includes
        // date-restricted stubs, which are still enrolled.
        let listed: Vec<String> = listing
            .items
            .iter()
            .map(|c| self.ids().course(&c.id))
            .collect();
        let mark_enrollment = listing.complete();
        // Listed but restricted by date: never upserted (`map::course`), so only the flag of
        // an existing row, or of a removed course, is recorded (calendar design §5 S2: such a
        // course can't be synced again once removed).
        let restricted: Vec<String> = listing
            .items
            .iter()
            .filter(|c| c.access_restricted_by_date == Some(true))
            .map(|c| self.ids().course(&c.id))
            .collect();
        let planner_prefix = format!("{}/planner/", self.source_id);
        let kept = existing_events.into_iter().filter(|event| {
            if event.id.starts_with(&planner_prefix) {
                let refreshed_here = match &event.course_id {
                    None => true,
                    Some(course) => selected_ids.contains(course),
                };
                return !(planner_refreshed && refreshed_here);
            }
            event
                .course_id
                .as_ref()
                .is_none_or(|course| !refreshed_courses.contains(course))
        });
        let mut events: BTreeMap<String, Event> = kept.map(|e| (e.id.clone(), e)).collect();
        for event in new_events {
            events.insert(event.id.clone(), event);
        }
        let events: Vec<Event> = events.into_values().collect();
        report.events = events.len();

        let source_id = self.source_id.to_string();
        with_store(self.db, move |store| {
            // Together: a done mark never outlives, even for a moment, the answer it followed.
            store.in_transaction(|store| {
                store.replace_events(&source_id, &events)?;
                store.record_source_done(&source_id, &done_answers)
            })?;
            if mark_enrollment {
                store.mark_enrollment_active(&source_id, &listed)?;
            }
            for course in &restricted {
                match store.set_course_access_restricted(course, true) {
                    Ok(()) => {}
                    // No row: it was removed (then a restore says why it doesn't come back), or
                    // never seen with its full fields (nothing to mark).
                    Err(pagelamp_core::Error::NotFound(_)) => {
                        store.set_removed_course_restricted(course, true)?;
                    }
                    Err(err) => return Err(err),
                }
            }
            Ok(())
        })
        .await?;
        report.requests = self.api.transport.requests_made();
        report.user_level_read = listing.complete() && planner_refreshed && announcements_read;
        Ok(report)
    }

    /// `only_courses` matches our id, the Canvas id, or a code prefix (case/space-insensitive).
    fn wanted(&self, course: &CourseUpsert) -> bool {
        if self.options.only_courses.is_empty() {
            return true;
        }
        let code = course.code.as_deref().map(squash).unwrap_or_default();
        self.options.only_courses.iter().any(|want| {
            want == &course.id
                || want == &course.external_id
                || (!code.is_empty() && !want.trim().is_empty() && code.starts_with(&squash(want)))
        })
    }

    /// A per-course problem: fatal ones propagate, others become a warning.
    fn soft(
        &self,
        report: &mut SyncReport,
        label: &str,
        what: &str,
        err: CanvasError,
    ) -> Result<(), CanvasError> {
        if fatal(&err).is_some() {
            return Err(err);
        }
        self.warn(report, format!("{label}: {what} not available ({err})"));
        Ok(())
    }

    /// A listing that loses items must not be used for pruning: warn and report incomplete.
    fn check_listing<I>(
        &self,
        report: &mut SyncReport,
        label: &str,
        what: &str,
        listing: &Listing<I>,
    ) -> bool {
        if !listing.complete() {
            self.warn(
                report,
                format!("{label}: {what} could not be read completely; nothing of it was removed"),
            );
        }
        listing.complete()
    }

    /// `first_seen`: a `user_level_only` sync meets this course for the first time.
    async fn sync_course(
        &self,
        canvas: &json::Course,
        upsert: &CourseUpsert,
        first_seen: bool,
        label: &str,
        report: &mut SyncReport,
    ) -> Result<CourseResult, CanvasError> {
        let api = self.api;
        let cid = &canvas.id;
        let course_id = upsert.id.clone();
        let ids = self.ids();

        // Only a full sync asks for anything under `/courses/:id/`. Without it nothing below
        // is read, and (not being read completely) nothing of it is pruned.
        let full = !self.options.user_level_only;

        // What this sync reads of the course and what it doesn't (`cover`). Only a full sync
        // writes it.
        let previous = if full {
            let course_id = course_id.clone();
            with_store(self.db, move |store| coverage::read(store, &course_id)).await?
        } else {
            None
        };
        let mut cover = Cover::new(self.now, previous);
        // Unchanged pages and copies whose stored text an earlier version's reader made.
        let read_again = if full {
            with_store(self.db, |store| store.text_to_read_again()).await?
        } else {
            BTreeSet::new()
        };

        // Tabs tell which areas the student can see (hidden tabs are usually omitted).
        let tabs = if full {
            match api
                .get_all::<json::Tab>(Endpoint::Tabs { course: cid })
                .await
            {
                Ok(listing) => Some(listing.items),
                Err(err) => {
                    self.soft(report, label, "tabs", err)?;
                    None
                }
            }
        } else {
            None
        };
        // A list is asked for only when the navigation is known to show it: when the tabs
        // couldn't be read, neither the Pages nor the Files list is asked for this time.
        let visible = |tab: &str| {
            tabs.as_ref()
                .is_some_and(|tabs| tabs.iter().any(|t| t.id == tab && t.hidden != Some(true)))
        };
        if full {
            cover.tabs(&api.base, tabs.as_deref());
        }

        // ---- modules + items ------------------------------------------------------------------
        let mut modules_ok = true;
        let mut modules: Option<Vec<Module>> = None;
        let mut module_items: Vec<(Placement, json::ModuleItem)> = Vec::new();
        let module_listing = if full {
            Some(
                api.get_all::<json::Module>(Endpoint::Modules { course: cid })
                    .await,
            )
        } else {
            None
        };
        let structure_read = matches!(
            &module_listing,
            Some(Ok(_) | Err(CanvasError::Forbidden | CanvasError::NotFound))
        );
        // Canvas says the student has no modules to see.
        let no_modules_here = matches!(
            &module_listing,
            Some(Err(CanvasError::Forbidden | CanvasError::NotFound))
        );
        match module_listing {
            None => modules_ok = false,
            Some(Ok(listing)) => {
                modules_ok &= self.check_listing(report, label, "modules", &listing);
                let mut list = Vec::new();
                for module in &listing.items {
                    let mapped = map::module(ids, &course_id, module);
                    let placement = Placement {
                        module_id: Some(mapped.id.clone()),
                        module_week: mapped.week_hint,
                    };
                    let items: Vec<json::ModuleItem> = match &module.items {
                        Some(values) => {
                            let parsed: Vec<json::ModuleItem> = values
                                .iter()
                                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                                .collect();
                            modules_ok &= parsed.len() == values.len();
                            parsed
                        }
                        None if module.items_count.unwrap_or(1) > 0 => {
                            let endpoint = Endpoint::ModuleItems {
                                course: cid,
                                module: &module.id,
                            };
                            match api.get_all::<json::ModuleItem>(endpoint).await {
                                Ok(items) => {
                                    modules_ok &=
                                        self.check_listing(report, label, "module items", &items);
                                    items.items
                                }
                                Err(err) => {
                                    modules_ok = false;
                                    self.soft(report, label, "module items", err)?;
                                    Vec::new()
                                }
                            }
                        }
                        None => Vec::new(),
                    };
                    module_items.extend(items.into_iter().map(|item| (placement.clone(), item)));
                    list.push(mapped);
                }
                modules = Some(list);
            }
            Some(Err(err)) => {
                modules_ok = false;
                self.soft(report, label, "modules", err)?;
            }
        }
        if modules_ok {
            cover.record.modules_list = CoverageListState::Read;
        } else if no_modules_here {
            cover.record.modules_list = CoverageListState::Hidden;
        } else if full {
            // With it, no page body is read in this sync: nothing says which pages a module
            // asks the student to view.
            cover.list_failed(CoverageArea::Modules);
        }
        // Every "view this page" requirement the student has is known: a page that isn't a
        // module's page can be read without marking anything as viewed.
        let must_view_known = modules_ok || no_modules_here;

        // ---- files (only when the Files tab is visible; module items still bring files) --------
        let mut files_ok = modules_ok;
        let mut files: HashMap<CanvasId, json::File> = HashMap::new();
        if !full {
            files_ok = false;
        } else if visible("files") {
            match api
                .get_all::<json::File>(Endpoint::Files { course: cid })
                .await
            {
                Ok(listing) => {
                    let complete = self.check_listing(report, label, "the files list", &listing);
                    files_ok &= complete;
                    if complete {
                        cover.record.files_list = CoverageListState::Read;
                    } else {
                        cover.list_failed(CoverageArea::Files);
                    }
                    files.extend(listing.items.into_iter().map(|f| (f.id.clone(), f)));
                }
                Err(err) => {
                    files_ok = false;
                    cover.list_failed(CoverageArea::Files);
                    self.soft(report, label, "files list", err)?;
                }
            }
        } else {
            // Hidden, or not known this time. No warning: the record says which, and the
            // course's summary line names a hidden list (`files_hidden`).
            files_ok = false;
        }

        // ---- pages ------------------------------------------------------------------------------
        let mut pages_ok = modules_ok;
        let mut pages: HashMap<String, json::Page> = HashMap::new(); // by slug
        // The slugs in the order pages are read: never the map's own order.
        let mut listed_order: Vec<String> = Vec::new();
        if full && visible("pages") {
            match api
                .get_all::<json::Page>(Endpoint::Pages { course: cid })
                .await
            {
                Ok(listing) => {
                    let complete = self.check_listing(report, label, "the pages list", &listing);
                    pages_ok &= complete;
                    if complete {
                        cover.record.pages_list = CoverageListState::Read;
                    } else {
                        cover.list_failed(CoverageArea::Pages);
                    }
                    for page in listing.items {
                        match page.url.clone() {
                            Some(slug) => {
                                if !pages.contains_key(&slug) {
                                    listed_order.push(slug.clone());
                                }
                                pages.insert(slug, page);
                            }
                            None => pages_ok = false,
                        }
                    }
                }
                Err(err) => {
                    pages_ok = false;
                    cover.list_failed(CoverageArea::Pages);
                    self.soft(report, label, "pages", err)?;
                }
            }
        } else {
            pages_ok = false;
        }
        let listed: HashSet<String> = listed_order.iter().cloned().collect();

        // ---- assignments → due dates only ----------------------------------------------------
        let events = if full {
            match api
                .get_all::<json::Assignment>(Endpoint::Assignments { course: cid })
                .await
            {
                Ok(listing) => {
                    let complete = self.check_listing(report, label, "assignments", &listing);
                    let at = self.clock();
                    let events: Vec<Event> = listing
                        .items
                        .iter()
                        .filter_map(|a| map::assignment(ids, &api.base, &course_id, a, at))
                        .collect();
                    complete.then_some(events)
                }
                Err(err) => {
                    self.soft(report, label, "assignments", err)?;
                    None
                }
            }
        } else {
            // Not read: the course's assignment dates stay as the last full sync left them.
            None
        };

        // ---- announcements of the window ----------------------------------------------------------
        let today = self.now.date_naive();
        let window_start = today - TimeDelta::days(ANNOUNCEMENT_DAYS);
        let mut announcements_ok = true;
        let announcements_read;
        let announcements = match api
            .get_all::<json::Announcement>(Endpoint::Announcements {
                course: cid,
                start: window_start,
                end: today + TimeDelta::days(1),
            })
            .await
        {
            Ok(listing) => {
                announcements_ok &= self.check_listing(report, label, "announcements", &listing);
                announcements_read = announcements_ok;
                listing.items
            }
            Err(err) => {
                // Nothing is pruned after a failure. But "not for this student" (403, 404) is
                // an answer, like a closed Modules tab: the course's announcements count as
                // read, or a light run could never finish for a student in such a course.
                announcements_ok = false;
                announcements_read = matches!(err, CanvasError::Forbidden | CanvasError::NotFound);
                self.soft(report, label, "announcements", err)?;
                Vec::new()
            }
        };

        // ---- build materials -----------------------------------------------------------------------
        let existing: HashMap<String, Material> = {
            let course_id = course_id.clone();
            with_store(self.db, move |store| {
                Ok(store
                    .list_materials(&course_id)?
                    .into_iter()
                    .map(|m| (m.id.clone(), m))
                    .collect())
            })
            .await?
        };
        let mut materials: BTreeMap<String, MaterialUpsert> = BTreeMap::new();
        let mut file_objects: HashMap<String, json::File> = HashMap::new();
        let mut html_jobs: Vec<HtmlJob> = Vec::new();
        let mut placements: HashMap<String, Placement> = HashMap::new();
        let mut module_page_order: Vec<String> = Vec::new();

        for file in files.values() {
            let material = map::file(
                ids,
                &api.base,
                cid,
                &course_id,
                file,
                None,
                &Placement::default(),
            );
            file_objects.insert(material.id.clone(), clone_file(file));
            materials.insert(material.id.clone(), material);
        }
        for (placement, item) in &module_items {
            match item.kind.as_deref() {
                Some("File") => {
                    let Some(file_id) = &item.content_id else {
                        files_ok = false;
                        continue;
                    };
                    let file = match files.get(file_id) {
                        Some(file) => Some(clone_file(file)),
                        None => match api
                            .get_one::<json::File>(Endpoint::File {
                                course: cid,
                                file: file_id,
                            })
                            .await
                        {
                            Ok(file) => Some(file),
                            Err(err) => {
                                files_ok = false;
                                self.soft(report, label, "a module file", err)?;
                                None
                            }
                        },
                    };
                    if let Some(file) = file {
                        let material = map::file(
                            ids,
                            &api.base,
                            cid,
                            &course_id,
                            &file,
                            item.title.as_deref(),
                            placement,
                        );
                        file_objects.insert(material.id.clone(), file);
                        materials.insert(material.id.clone(), material);
                    }
                }
                Some("Page") => match &item.page_url {
                    Some(slug) => {
                        if item.would_mark_viewed() {
                            cover.guard(slug, item);
                        }
                        placements.insert(slug.clone(), placement.clone());
                        module_page_order.push(slug.clone());
                        pages.entry(slug.clone()).or_default();
                    }
                    None => pages_ok = false,
                },
                Some("ExternalUrl") => {
                    if let Some(material) = map::link(ids, &course_id, item, placement) {
                        materials.insert(material.id.clone(), material);
                    }
                }
                // Assignments, quizzes, discussions, tools: not course material. Noted.
                _ => cover.module_item(item),
            }
        }
        // ---- the Home page --------------------------------------------------------------------
        // When the Home is a page, it is read like any other page. `front_page` is asked for
        // only when no Pages list that was read names it, and the Home is a page or Canvas
        // doesn't say what it is.
        let home_kind = CourseHomeKind::from_canvas(canvas.default_view.as_deref());
        cover.record.home.kind = home_kind;
        let pages_list_read = cover.record.pages_list == CoverageListState::Read;
        let files_list_read = cover.record.files_list == CoverageListState::Read;
        let home_may_be_a_page =
            matches!(home_kind, CourseHomeKind::Page | CourseHomeKind::Unknown);
        let mut prefetched: HashMap<String, json::Page> = HashMap::new();
        // A listed front page is the Home only when the Home is a page (or isn't said).
        let mut home_slug: Option<String> = listed_order
            .iter()
            .find(|slug| {
                home_may_be_a_page
                    && pages
                        .get(*slug)
                        .is_some_and(|page| page.front_page == Some(true))
            })
            .cloned();
        // What the last full sync recorded as the Home page: its slug, its read and state. A
        // failure isn't carried into a sync that doesn't ask: nothing failed in it. The state
        // is then what PageLamp has of the page.
        let earlier_home = cover.previous.as_ref().and_then(|previous| {
            let id = previous.home.material_id.as_ref()?;
            let read = previous.followed.pages.get(id)?;
            let state = match previous.home.state {
                CourseHomeState::Failed => {
                    if existing
                        .get(id)
                        .is_some_and(|old| old.text_status == TextStatus::Ok)
                    {
                        CourseHomeState::Read
                    } else {
                        CourseHomeState::Unknown
                    }
                }
                state => state,
            };
            Some((read.slug.clone(), read.read_at, state))
        });
        // The Home page isn't asked for in this sync: what the last sync has of it stays.
        let mut home_untouched = false;
        if !full || home_slug.is_some() {
            // Nothing of the course is asked for, or the loop below reads the page.
        } else if home_kind == CourseHomeKind::Page
            || (home_kind == CourseHomeKind::Unknown && !pages_list_read)
        {
            let failed_home = |cover: &mut Cover| {
                cover.record.home.state = CourseHomeState::Failed;
                cover.note(
                    Rank::Home,
                    NotRead::new(
                        CoverageArea::Home,
                        CoverageReason::FailedThisSync,
                        None,
                        Some(&cover::course_address(&api.base, cid)),
                    ),
                );
            };
            let earlier_slug = earlier_home.as_ref().map(|(slug, ..)| slug.clone());
            if !must_view_known {
                // Whether a module asks the student to view the Home page isn't known this
                // time: no request.
                failed_home(&mut cover);
                home_untouched = true;
                home_slug = earlier_slug;
            } else if let Some((slug, _, state)) = earlier_home
                .as_ref()
                .filter(|(slug, ..)| cover.is_guarded_page(Some(slug), None))
            {
                // Known from an earlier sync to be a page a module asks the student to view:
                // not read again while that holds (`guard` noted it).
                cover.record.home.state = *state;
                home_untouched = true;
                home_slug = Some(slug.clone());
            } else if let Some((slug, _, state)) =
                earlier_home.as_ref().filter(|(slug, read_at, _)| {
                    let page = cover.earlier_page(slug);
                    self.options.automatic
                        && cover::within(*read_at, cover::REREAD_AFTER, self.now)
                        && !page.is_some_and(|(id, _)| read_again.contains(&id))
                })
            {
                // An automatic sync that read the Home page less than a day ago leaves it alone
                // (the loop below keeps what the last sync recorded).
                cover.record.home.state = *state;
                home_slug = Some(slug.clone());
            } else {
                self.check_cancelled()?;
                match api
                    .get_one::<json::Page>(Endpoint::FrontPage { course: cid })
                    .await
                {
                    Ok(page) => match page.url.clone() {
                        Some(slug) => {
                            // The one page that can't be checked before it is read: its slug
                            // isn't known until Canvas answers. When a module asks the student
                            // to view it, the text is kept, it is no longer "not read", and the
                            // student is told.
                            if cover.is_guarded_page(Some(&slug), page.page_id.as_ref()) {
                                cover.unguard_note(&slug);
                                self.warn(
                                    report,
                                    format!(
                                        "{label}: {PRODUCT_NAME} read the Home page \"{}\", \
                                         which a module asks you to view. Canvas may show it \
                                         as viewed.",
                                        page.title.as_deref().unwrap_or(&slug)
                                    ),
                                );
                            }
                            home_slug = Some(slug.clone());
                            prefetched.insert(slug, page);
                        }
                        None => failed_home(&mut cover),
                    },
                    // The course has no front page: nothing went wrong.
                    Err(CanvasError::NotFound) => {
                        cover.record.home.state = CourseHomeState::Missing;
                    }
                    Err(err) => {
                        cover::follow_failed(err)?;
                        failed_home(&mut cover);
                        // What an earlier sync read of it stays.
                        home_untouched = true;
                        home_slug = earlier_slug;
                    }
                }
            }
        } else if home_kind != CourseHomeKind::Unknown {
            cover.record.home.state = CourseHomeState::NotAPage;
        }
        if let Some(slug) = &home_slug {
            pages.entry(slug.clone()).or_default();
        }

        // ---- pages, in a fixed order: the Home page, module pages, listed pages ------------------
        let mut order: Vec<String> = Vec::new();
        let mut in_order: HashSet<String> = HashSet::new();
        for slug in home_slug
            .iter()
            .chain(&module_page_order)
            .chain(&listed_order)
        {
            if in_order.insert(slug.clone()) {
                order.push(slug.clone());
            }
        }
        // What the texts link to, for the follow step: the Home page apart, the rest in order.
        let mut home_links: Option<cover::Scanned> = None;
        let mut page_links: Vec<cover::Scanned> = Vec::new();
        // S4: the front page, when the pages list says which one it is (None: it doesn't).
        let mut front_page: Option<Option<String>> =
            (pages_ok && pages.values().any(|p| p.front_page.is_some())).then_some(None);
        for slug in &order {
            let entry = &pages[slug];
            let placement = placements.get(slug).cloned().unwrap_or_default();
            let is_home = home_slug.as_deref() == Some(slug.as_str());
            // What the record has for this slug. A listed page is known by its id, and a slug
            // can pass from one page to another: only the same page's entry counts.
            let earlier = cover.earlier_page(slug).filter(|(id, _)| {
                entry
                    .page_id
                    .as_ref()
                    .is_none_or(|page_id| *id == ids.page(page_id))
            });
            let guarded = cover.is_guarded_page(Some(slug), entry.page_id.as_ref());
            let locked = entry.locked_for_user == Some(true);
            let listed_id = entry.page_id.as_ref().map(|id| ids.page(id));
            let is_to_be_read = listed_id
                .as_ref()
                .or(earlier.as_ref().map(|(id, _)| id))
                .is_some_and(|id| read_again.contains(id));
            let unchanged = !is_to_be_read
                && listed_id.is_some_and(|id| {
                    existing.get(&id).is_some_and(|old| {
                        old.text_status == TextStatus::Ok
                            && entry.updated_at.is_some()
                            && old.published_at == entry.updated_at
                    })
                });
            // No list dates this page: an automatic sync reads it again only after a day.
            let read_lately = self.options.automatic
                && !is_to_be_read
                && entry.updated_at.is_none()
                && earlier.as_ref().is_some_and(|(_, read)| {
                    cover::within(read.read_at, cover::REREAD_AFTER, self.now)
                });
            // Stored by a version that didn't look at links, in a course whose Files list
            // can't say what its pages link to: read once more.
            let rescan = unchanged && earlier.is_none() && !files_list_read;
            let wanted = !(guarded
                || locked
                || read_lately
                || (unchanged && !rescan)
                || (is_home && home_untouched));
            let mut failed = false;
            let mut unknown = false;
            let page = if let Some(page) = prefetched.remove(slug) {
                Some(page)
            } else if !wanted {
                None
            } else if !must_view_known {
                // Whether a module asks the student to view this page isn't known this time
                // (the module list's own entry says that it failed).
                unknown = true;
                None
            } else {
                self.check_cancelled()?;
                match api
                    .get_one::<json::Page>(Endpoint::Page {
                        course: cid,
                        url_or_id: slug,
                    })
                    .await
                {
                    Ok(page) => Some(page),
                    Err(err) => {
                        pages_ok = false;
                        failed = true;
                        self.soft(report, label, "a page", err)?;
                        None
                    }
                }
            };
            let address = entry
                .html_url
                .clone()
                .unwrap_or_else(|| cover::page_address(&api.base, cid, slug));
            if failed {
                cover.note(
                    Rank::Failed,
                    NotRead::new(
                        CoverageArea::Pages,
                        CoverageReason::FailedThisSync,
                        entry.title.as_deref(),
                        Some(&address),
                    ),
                );
            }
            let source = page.as_ref().unwrap_or(entry);
            let Some(page_id) = source.page_id.clone().or_else(|| entry.page_id.clone()) else {
                // Neither read now nor listed: only the last sync's record names it.
                match earlier {
                    Some((id, read)) => {
                        cover.carried_page(&id, &read, existing.get(&id), &address);
                        if guarded
                            && existing
                                .get(&id)
                                .is_some_and(|old| old.text_status != TextStatus::Ok)
                        {
                            cover
                                .record
                                .unread
                                .insert(id.clone(), CoverageReason::WouldMarkViewed);
                        }
                        let links = cover::Scanned {
                            links: read.links.clone(),
                            off_site: read.off_site_links,
                            cut: false,
                        };
                        if is_home {
                            cover.record.home.material_id = Some(id.clone());
                            home_links = Some(links);
                        } else {
                            page_links.push(links);
                        }
                        cover.record.followed.pages.insert(id, read);
                    }
                    None if !wanted => {}
                    None => pages_ok = false,
                }
                continue;
            };
            let mut material = map::page(ids, &api.base, &course_id, &page_id, source, &placement);
            let material_id = material.id.clone();
            if entry.front_page == Some(true)
                && let Some(front) = front_page.as_mut()
            {
                *front = Some(material_id.clone());
            }
            let title = source.title.clone();
            // Only the record says this page exists when no list or module names it.
            let linked = !listed.contains(slug) && !placements.contains_key(slug);
            let locked = locked
                || page
                    .as_ref()
                    .is_some_and(|page| page.locked_for_user == Some(true) && page.body.is_none());
            let stored = existing
                .get(&material_id)
                .filter(|old| old.text_status == TextStatus::Ok);
            let mut has_text = stored.is_some();
            // (The answer says which page the slug names now.)
            let earlier = earlier.filter(|(id, _)| *id == material_id);
            let also = earlier
                .as_ref()
                .map(|(_, read)| read.also.clone())
                .unwrap_or_default();
            let links = match page {
                Some(page) => {
                    let scanned = page
                        .body
                        .as_deref()
                        .map(|body| cover::scan(&api.base, cid, body))
                        .unwrap_or_default();
                    if scanned.cut {
                        cover.cut_body(CoverageArea::Pages, title.as_deref(), &address);
                    }
                    cover.record.followed.pages.insert(
                        material_id.clone(),
                        PageRead {
                            slug: slug.clone(),
                            read_at: Some(self.now),
                            linked,
                            links: scanned.links.clone(),
                            off_site_links: scanned.off_site,
                            also,
                            locked,
                            cut: scanned.cut,
                        },
                    );
                    if let Some(body) = page.body {
                        has_text = true;
                        html_jobs.push(HtmlJob {
                            material_id: material_id.clone(),
                            html: body,
                        });
                    }
                    Some(scanned)
                }
                None => {
                    // No body was read this time. The stored text keeps its own date, so the
                    // page still counts as changed when it can be read again.
                    if let Some(old) = stored {
                        material.published_at = old.published_at;
                    }
                    // The Home page that the list names, that a module asks the student to
                    // view and that was never read: the record keeps its slug. A later sync
                    // that can't read the list then still knows which page the Home is, and
                    // doesn't ask for it by `front_page`.
                    let never_read = (is_home && guarded).then(|| {
                        let read = PageRead {
                            slug: slug.clone(),
                            ..PageRead::default()
                        };
                        (material_id.clone(), read)
                    });
                    earlier.or(never_read).map(|(_, mut read)| {
                        read.linked = linked;
                        read.locked = locked;
                        if read.cut {
                            cover.cut_body(CoverageArea::Pages, title.as_deref(), &address);
                        }
                        let links = cover::Scanned {
                            links: read.links.clone(),
                            off_site: read.off_site_links,
                            cut: false,
                        };
                        cover
                            .record
                            .followed
                            .pages
                            .insert(material_id.clone(), read);
                        links
                    })
                }
            };
            if locked {
                cover.note(
                    Rank::Locked,
                    NotRead::new(
                        CoverageArea::Pages,
                        CoverageReason::Locked,
                        title.as_deref(),
                        Some(&address),
                    ),
                );
            }
            // A page that is listed without its text: why.
            if !has_text {
                let reason = if guarded {
                    Some(CoverageReason::WouldMarkViewed)
                } else if locked {
                    Some(CoverageReason::Locked)
                } else if failed || unknown {
                    Some(CoverageReason::FailedThisSync)
                } else {
                    None
                };
                cover
                    .record
                    .unread
                    .extend(reason.map(|reason| (material_id.clone(), reason)));
            }
            if is_home {
                cover.record.home.material_id = Some(material_id.clone());
                if !home_untouched {
                    cover.record.home.state = if locked {
                        CourseHomeState::Locked
                    } else if has_text {
                        CourseHomeState::Read
                    } else if failed {
                        CourseHomeState::Failed
                    } else {
                        CourseHomeState::Unknown
                    };
                }
                home_links = links;
            } else {
                page_links.extend(links);
            }
            materials.insert(material_id, material);
        }
        // S4 without a Pages list: when no Pages list was read, the Home page is the front page,
        // as far as PageLamp has its text (read now, or kept from an earlier sync). Not a Home
        // page that couldn't be read, nor one a module asks the student to view that was never
        // read. A Pages list that was read decides alone, as before: it names the front page or
        // says there is none.
        if full
            && !pages_list_read
            && cover.record.home.state == CourseHomeState::Read
            && let Some(home) = &cover.record.home.material_id
        {
            front_page = Some(Some(home.clone()));
        }
        for announcement in &announcements {
            let material = map::announcement(ids, &api.base, &course_id, announcement);
            if let Some(message) = &announcement.message {
                html_jobs.push(HtmlJob {
                    material_id: material.id.clone(),
                    html: message.clone(),
                });
            }
            materials.insert(material.id.clone(), material);
        }
        if let Some(body) = canvas
            .syllabus_body
            .as_deref()
            .filter(|b| !b.trim().is_empty())
        {
            let material = map::syllabus(ids, &api.base, cid, &course_id);
            html_jobs.push(HtmlJob {
                material_id: material.id.clone(),
                html: body.to_string(),
            });
            materials.insert(material.id.clone(), material);
        }

        // ---- what the texts link to, one level deep (`cover`) -------------------------------------
        if full {
            // The texts in this order: the Home page, the syllabus, module pages, listed pages,
            // announcements (newest first).
            let mut seeds: Vec<cover::Scanned> = Vec::new();
            seeds.extend(home_links);
            if let Some(body) = canvas.syllabus_body.as_deref() {
                let scanned = cover::scan(&api.base, cid, body);
                if scanned.cut {
                    cover.cut_body(
                        CoverageArea::Syllabus,
                        None,
                        &cover::syllabus_address(&api.base, cid),
                    );
                }
                seeds.push(scanned);
            }
            seeds.extend(page_links);
            let mut newest_first: Vec<&json::Announcement> = announcements.iter().collect();
            newest_first.sort_by_key(|announcement| std::cmp::Reverse(announcement.posted_at));
            for announcement in newest_first {
                if let Some(message) = &announcement.message {
                    let scanned = cover::scan(&api.base, cid, message);
                    if scanned.cut {
                        cover.cut_body(
                            CoverageArea::Announcements,
                            announcement.title.as_deref(),
                            announcement
                                .html_url
                                .as_deref()
                                .unwrap_or(&cover::course_address(&api.base, cid)),
                        );
                    }
                    seeds.push(scanned);
                }
            }

            let mut to_follow: Vec<String> = Vec::new();
            let mut wanted_pages: HashSet<String> = HashSet::new();
            let mut file_ids: Vec<String> = Vec::new();
            let mut wanted_files: HashSet<String> = HashSet::new();
            let mut off_site: u32 = 0;
            for seed in &seeds {
                off_site = off_site.saturating_add(seed.off_site);
                for link in &seed.links {
                    match link {
                        FoundLink::Page { slug } => {
                            // With the Pages list read, a slug it doesn't have can only be
                            // another address of a listed page, or a page this student can't
                            // open: nothing to ask for.
                            if !in_order.contains(slug)
                                && !pages_list_read
                                && wanted_pages.insert(slug.clone())
                            {
                                to_follow.push(slug.clone());
                            }
                        }
                        FoundLink::File { id } => {
                            if wanted_files.insert(id.clone()) {
                                file_ids.push(id.clone());
                            }
                        }
                        other => {
                            if !self.is_synced_announcement(other, &materials, &existing) {
                                cover.link(other);
                            }
                        }
                    }
                }
            }

            // Linked pages. `taken_pages` counts the places under the course's limit that are
            // used: a request, made or about to be (whatever it answers), and a page kept from
            // a read less than a day old. So a limit leaves out the same links at every sync.
            let mut taken_pages = 0usize;
            // Links the last sync remembers as dead, with when each was asked about.
            let dead_before = cover
                .previous
                .as_ref()
                .map(|previous| previous.followed.dead_pages.clone())
                .unwrap_or_default();
            for slug in &to_follow {
                // A page this sync has read answers to this address too.
                if cover
                    .record
                    .followed
                    .pages
                    .values()
                    .any(|read| read.answers_to(slug))
                {
                    continue;
                }
                let address = cover::page_address(&api.base, cid, slug);
                // What the record has for this address. Not when the address was the page's
                // own slug and the page was read in this sync under another one: the slug may
                // be another page's now. It is asked for once, and the answer's page id says
                // whose it is.
                let earlier = cover.earlier_page(slug).filter(|(id, read)| {
                    read.also.iter().any(|other| other == slug)
                        || !cover.record.followed.pages.contains_key(id)
                });
                let not_read =
                    |reason| NotRead::new(CoverageArea::Pages, reason, None, Some(&address));
                // What the last sync recorded for this address stays unless this sync reads it.
                let keep_earlier = |cover: &mut Cover| {
                    if let Some((id, read)) = &earlier
                        && !cover.record.followed.pages.contains_key(id)
                    {
                        cover.carried_page(id, read, existing.get(id), &address);
                        cover.record.followed.pages.insert(id.clone(), read.clone());
                    }
                };
                if let Some((id, read)) = &earlier {
                    // An address Canvas answered with this page before, and this sync has the
                    // page: nothing to ask for.
                    if let Some(known) = cover.record.followed.pages.get_mut(id) {
                        if !known.answers_to(slug) {
                            known.also.push(slug.clone());
                        }
                        continue;
                    }
                    // It led to a page a module asks the student to view.
                    if cover.is_guarded_page(Some(&read.slug), None) {
                        cover.note(Rank::MustView, not_read(CoverageReason::WouldMarkViewed));
                        keep_earlier(&mut cover);
                        continue;
                    }
                }
                // Canvas had no page at this address less than a week ago: an automatic sync
                // doesn't ask again yet. A dead link is the author's: nothing is noted, and it
                // takes no place under the limit. A sync the student starts asks (below), as
                // it reads a page again inside the day: an instructor may write the link
                // first and make the page later.
                if self.options.automatic
                    && let Some(asked) = dead_before.get(slug).copied().filter(|asked| {
                        cover::within(Some(*asked), cover::RECHECK_DEAD_AFTER, self.now)
                    })
                {
                    cover.record.followed.dead_pages.insert(slug.clone(), asked);
                    keep_earlier(&mut cover);
                    continue;
                }
                if !must_view_known {
                    // Whether a module asks the student to view it isn't known this time.
                    cover.note(Rank::Failed, not_read(CoverageReason::FailedThisSync));
                    keep_earlier(&mut cover);
                    continue;
                }
                if cover.could_be_guarded(slug) {
                    // It could be a page a module asks the student to view, under another
                    // address (no Pages list says which slugs exist).
                    cover.note(Rank::MustView, not_read(CoverageReason::WouldMarkViewed));
                    keep_earlier(&mut cover);
                    continue;
                }
                let read_lately = self.options.automatic
                    && earlier.as_ref().is_some_and(|(id, read)| {
                        cover::within(read.read_at, cover::REREAD_AFTER, self.now)
                            && !read_again.contains(id)
                    });
                let read: Option<PageRead> = if taken_pages >= cover::MAX_LINKED_PAGES {
                    cover.capped(CoverageArea::Pages, &address);
                    keep_earlier(&mut cover);
                    None
                } else if read_lately {
                    // Read less than a day ago: its stored links are used again.
                    taken_pages += 1;
                    keep_earlier(&mut cover);
                    earlier.as_ref().map(|(_, read)| read.clone())
                } else if !self.take_follow() {
                    cover.capped(CoverageArea::Pages, &address);
                    keep_earlier(&mut cover);
                    None
                } else {
                    taken_pages += 1;
                    self.check_cancelled()?;
                    match api
                        .get_one::<json::Page>(Endpoint::Page {
                            course: cid,
                            url_or_id: slug,
                        })
                        .await
                    {
                        Ok(page) => 'answer: {
                            let Some(page_id) = page.page_id.clone() else {
                                cover.note(Rank::Failed, not_read(CoverageReason::FailedThisSync));
                                keep_earlier(&mut cover);
                                break 'answer None;
                            };
                            let own_slug = page.url.clone().unwrap_or_else(|| slug.clone());
                            let mut material = map::page(
                                ids,
                                &api.base,
                                &course_id,
                                &page_id,
                                &page,
                                &Placement::default(),
                            );
                            // The address led to a page a module asks the student to view.
                            // Its text isn't kept, the address is remembered so it isn't
                            // asked for again, and the student is told.
                            if cover.is_guarded_page(page.url.as_deref(), Some(&page_id)) {
                                self.warn(
                                    report,
                                    format!(
                                        "{label}: {PRODUCT_NAME} opened \"{}\", a page a module \
                                         asks you to view, through a link with another \
                                         address. Canvas may show it as viewed.",
                                        page.title.as_deref().unwrap_or(&own_slug)
                                    ),
                                );
                                let known = cover
                                    .record
                                    .followed
                                    .pages
                                    .entry(material.id.clone())
                                    .or_insert_with(|| PageRead {
                                        slug: own_slug.clone(),
                                        read_at: Some(self.now),
                                        ..PageRead::default()
                                    });
                                if !known.answers_to(slug) {
                                    known.also.push(slug.clone());
                                }
                                break 'answer None;
                            }
                            // Another address of a page the sync already has: remembered on
                            // that page's entry, which stays as it is (and so does its place
                            // in a module).
                            if let Some(known) = cover.record.followed.pages.get_mut(&material.id) {
                                if !known.answers_to(slug) {
                                    known.also.push(slug.clone());
                                }
                                break 'answer None;
                            }
                            if materials.contains_key(&material.id) {
                                break 'answer None;
                            }
                            // A page a module gave earlier keeps its place in the module.
                            if let Some(old) = existing.get(&material.id) {
                                material.module_id = old.module_id.clone();
                                material.week_hint = old.week_hint;
                            }
                            let scanned = page
                                .body
                                .as_deref()
                                .map(|body| cover::scan(&api.base, cid, body))
                                .unwrap_or_default();
                            let locked = page.locked_for_user == Some(true) && page.body.is_none();
                            if scanned.cut {
                                cover.cut_body(
                                    CoverageArea::Pages,
                                    page.title.as_deref(),
                                    &address,
                                );
                            }
                            // (Other addresses are the page's own: only from its entry.)
                            let mut also = earlier
                                .as_ref()
                                .filter(|(id, _)| *id == material.id)
                                .map(|(_, read)| read.also.clone())
                                .unwrap_or_default();
                            if own_slug != *slug && !also.contains(slug) {
                                also.push(slug.clone());
                            }
                            let read = PageRead {
                                slug: own_slug,
                                read_at: Some(self.now),
                                linked: true,
                                links: scanned.links,
                                off_site_links: scanned.off_site,
                                also,
                                locked,
                                cut: scanned.cut,
                            };
                            cover
                                .record
                                .followed
                                .pages
                                .insert(material.id.clone(), read.clone());
                            if locked {
                                cover.note(
                                    Rank::Locked,
                                    NotRead::new(
                                        CoverageArea::Pages,
                                        CoverageReason::Locked,
                                        page.title.as_deref(),
                                        Some(&address),
                                    ),
                                );
                                if existing
                                    .get(&material.id)
                                    .is_none_or(|old| old.text_status != TextStatus::Ok)
                                {
                                    cover
                                        .record
                                        .unread
                                        .insert(material.id.clone(), CoverageReason::Locked);
                                }
                            }
                            if let Some(body) = page.body {
                                html_jobs.push(HtmlJob {
                                    material_id: material.id.clone(),
                                    html: body,
                                });
                            }
                            materials.insert(material.id.clone(), material);
                            Some(read)
                        }
                        // Canvas has no page at this address: a dead link. Remembered with
                        // the time (renewed when it is asked about again), so an automatic
                        // sync leaves it alone for a week from now. Nothing PageLamp failed
                        // to read: no entry. (A copy from an earlier sync stays; nothing a
                        // link once led to is deleted.)
                        Err(CanvasError::NotFound) => {
                            cover
                                .record
                                .followed
                                .dead_pages
                                .insert(slug.clone(), self.now);
                            keep_earlier(&mut cover);
                            None
                        }
                        Err(err) => {
                            cover::follow_failed(err)?;
                            cover.note(Rank::Failed, not_read(CoverageReason::FailedThisSync));
                            keep_earlier(&mut cover);
                            None
                        }
                    }
                };
                let Some(read) = read else {
                    continue;
                };
                off_site = off_site.saturating_add(read.off_site_links);
                // One level only: of what a linked page links to, the files are asked about
                // and the pages are noted.
                for link in &read.links {
                    match link {
                        FoundLink::Page { slug: deeper } => {
                            if !in_order.contains(deeper) && !wanted_pages.contains(deeper) {
                                cover.capped(
                                    CoverageArea::Pages,
                                    &cover::page_address(&api.base, cid, deeper),
                                );
                            }
                        }
                        FoundLink::File { id } => {
                            if wanted_files.insert(id.clone()) {
                                file_ids.push(id.clone());
                            }
                        }
                        other => {
                            if !self.is_synced_announcement(other, &materials, &existing) {
                                cover.link(other);
                            }
                        }
                    }
                }
            }

            // Files a link led to in an earlier sync that no text read in this one links to:
            // at the end, under the same limits, so they are still asked about once a week
            // and taken by a download. The request is built from the id the record's key
            // holds.
            if let Some(previous) = &cover.previous {
                for material_id in previous.followed.files.keys() {
                    if existing.contains_key(material_id)
                        && let Some(id) = ids.file_id(material_id)
                        && crate::links::is_canvas_id(id)
                        && wanted_files.insert(id.to_string())
                    {
                        file_ids.push(id.to_string());
                    }
                }
            }

            // Linked files: what Canvas says about them, never their content. `taken_files`
            // counts like `taken_pages`: a request, or a file kept from a check less than a
            // week old.
            let mut taken_files = 0usize;
            for id in &file_ids {
                let file_id = CanvasId(id.clone());
                let material_id = ids.file(&file_id);
                if materials.contains_key(&material_id) {
                    // The Files list or a module names it.
                    continue;
                }
                let address = cover::file_address(&api.base, cid, id);
                let stored = existing.get(&material_id);
                // What the last sync recorded, for a file PageLamp still has.
                let earlier = cover
                    .previous
                    .as_ref()
                    .and_then(|previous| previous.followed.files.get(&material_id))
                    .filter(|_| stored.is_some())
                    .cloned();
                let keep_earlier = |cover: &mut Cover| {
                    if let Some(seen) = &earlier {
                        let title = stored.map(|old| old.title.as_str());
                        cover.carried_file(seen, title, &address);
                        cover
                            .record
                            .followed
                            .files
                            .insert(material_id.clone(), seen.clone());
                    }
                };
                let checked_lately = earlier.as_ref().is_some_and(|seen| {
                    cover::within(seen.checked_at, cover::RECHECK_FILE_AFTER, self.now)
                });
                if taken_files >= cover::MAX_LINKED_FILES {
                    cover.capped(CoverageArea::Files, &address);
                    keep_earlier(&mut cover);
                    continue;
                }
                if checked_lately && !self.options.download_files {
                    taken_files += 1;
                    keep_earlier(&mut cover);
                    continue;
                }
                if !self.take_follow() {
                    cover.capped(CoverageArea::Files, &address);
                    keep_earlier(&mut cover);
                    continue;
                }
                taken_files += 1;
                self.check_cancelled()?;
                match api
                    .get_one::<json::File>(Endpoint::File {
                        course: cid,
                        file: &file_id,
                    })
                    .await
                {
                    Ok(file) => {
                        let material = map::file(
                            ids,
                            &api.base,
                            cid,
                            &course_id,
                            &file,
                            None,
                            &Placement::default(),
                        );
                        if materials.contains_key(&material.id) {
                            // Another form of an id the Files list or a module names.
                            continue;
                        }
                        cover.record.followed.files.insert(
                            material.id.clone(),
                            FileSeen {
                                checked_at: Some(self.now),
                                gone: false,
                            },
                        );
                        file_objects.insert(material.id.clone(), file);
                        materials.insert(material.id.clone(), material);
                    }
                    Err(CanvasError::NotFound) => {
                        // A link to nothing says nothing; a file PageLamp has stays, noted.
                        if let Some(old) = stored {
                            let seen = FileSeen {
                                checked_at: Some(self.now),
                                gone: true,
                            };
                            cover.carried_file(&seen, Some(&old.title), &address);
                            cover
                                .record
                                .followed
                                .files
                                .insert(material_id.clone(), seen);
                        }
                    }
                    Err(err) => {
                        cover::follow_failed(err)?;
                        cover.note(
                            Rank::Failed,
                            NotRead::new(
                                CoverageArea::Files,
                                CoverageReason::FailedThisSync,
                                stored.map(|old| old.title.as_str()),
                                Some(&address),
                            ),
                        );
                        keep_earlier(&mut cover);
                    }
                }
            }

            // Linked pages and files no text names any more stay as they are: stage 1 deletes
            // nothing a link once led to.
            // And while the Pages list couldn't be read, the entries of the pages only it gives
            // stay too (as they are): the next sync that reads the list then finds its
            // unchanged pages known, and doesn't read them again.
            let pages_list_failed = cover.record.pages_list == CoverageListState::Failed;
            if let Some(previous) = cover.previous.take() {
                for (id, read) in previous.followed.pages {
                    if (read.linked || pages_list_failed)
                        && existing.contains_key(&id)
                        && !materials.contains_key(&id)
                        && !cover.record.followed.pages.contains_key(&id)
                    {
                        if read.linked {
                            let address = cover::page_address(&api.base, cid, &read.slug);
                            cover.carried_page(&id, &read, existing.get(&id), &address);
                        }
                        cover.record.followed.pages.insert(id, read);
                    }
                }
                for (id, seen) in previous.followed.files {
                    if let Some(old) = existing.get(&id)
                        && !materials.contains_key(&id)
                        && !cover.record.followed.files.contains_key(&id)
                    {
                        let address = old.url.clone().unwrap_or_default();
                        cover.carried_file(&seen, Some(&old.title), &address);
                        cover.record.followed.files.insert(id, seen);
                    }
                }
            }
            cover.record.counts.off_site_links = off_site;
        }

        // ---- files: download (when asked), keep earlier copies, or mark not downloaded -----------
        let course_dir = crate::course_files_dir(
            &self.options.files_dir,
            upsert.code.as_deref(),
            &upsert.external_id,
        );
        let mut downloads: Vec<DownloadJob> = Vec::new();
        let mut reindex: Vec<ReindexJob> = Vec::new();
        // An earlier sync may have downloaded a file whose text is still unread: it was stopped,
        // or the file changed, while it was read. Or a better reader is to read it.
        let is_unread =
            |m: &&Material| m.text_status == TextStatus::Pending || read_again.contains(&m.id);
        let mut not_downloaded: Vec<String> = Vec::new();
        // Said after the downloads: it is the same at every one, and a changed copy that got
        // another name is news (the app shows only the first few notes of a download).
        let mut too_large: Vec<String> = Vec::new();
        // Why a not-downloaded file can't be downloaded on request; other files are cleared.
        let mut blocked: HashMap<String, DownloadBlock> = HashMap::new();
        for (id, material) in materials.iter_mut() {
            let Some(file) = file_objects.get(id) else {
                continue;
            };
            let old = existing.get(id);
            // An earlier sync downloaded this file and the copy is still there.
            let copy = old.filter(|m| {
                m.text_status != TextStatus::NotDownloaded
                    && m.local_path
                        .as_deref()
                        .is_some_and(|p| Path::new(p).is_file())
            });
            let unread = copy.filter(is_unread);
            let same_version = copy.is_some_and(|m| m.published_at == material.published_at);
            if same_version {
                material.local_path = copy.and_then(|m| m.local_path.clone());
                let retry = unread.or(copy.filter(|m| ingest::needs_retry(m)));
                reindex.extend(retry.and_then(ReindexJob::of));
                continue;
            }
            let asked = self.options.download_files
                && self
                    .options
                    .only_files
                    .as_ref()
                    .is_none_or(|only| only.contains(id));
            let downloadable = asked
                && file.locked_for_user != Some(true)
                && file.size.is_none_or(|s| s <= self.options.max_file_bytes);
            let link = file.url.as_deref().and_then(|u| url::Url::parse(u).ok());
            let has_link = link.is_some();
            match (downloadable, link) {
                (true, Some(url)) => {
                    let dest = course_dir.join(file_name(file));
                    let job = DownloadJob {
                        material: {
                            let mut new = material.clone();
                            new.local_path = Some(dest.to_string_lossy().to_string());
                            new
                        },
                        url,
                        dest,
                        folder: file.folder_id.as_ref().map(|id| id.0.clone()),
                        name: shown_name(file).map(str::to_string),
                        copy: copy
                            .and_then(|m| m.local_path.as_deref())
                            .map(PathBuf::from),
                    };
                    // Until the new version is on disk, the row of an earlier copy keeps the
                    // OLD version date with it, so an interrupted download is retried next
                    // time. (A file that isn't downloaded is asked for again anyway.)
                    match copy {
                        Some(copy) => {
                            material.published_at = copy.published_at;
                            material.local_path = copy.local_path.clone();
                        }
                        None => not_downloaded.push(id.clone()),
                    }
                    downloads.push(job);
                }
                _ => {
                    if asked && file.size.is_some_and(|s| s > self.options.max_file_bytes) {
                        too_large.push(format!(
                            "{label}: {} skipped (larger than the download limit)",
                            material.title
                        ));
                    }
                    match copy {
                        // Keep the earlier text (and its version date, so a later download
                        // sync still sees that the file changed).
                        Some(copy) => {
                            material.local_path = copy.local_path.clone();
                            material.published_at = copy.published_at;
                            reindex.extend(unread.and_then(ReindexJob::of));
                        }
                        None => {
                            not_downloaded.push(id.clone());
                            let max = self.options.max_file_bytes;
                            let block = if file.locked_for_user == Some(true) || !has_link {
                                // Canvas gives no (usable) download link to this student.
                                Some(DownloadBlock::Locked)
                            } else if let Some(size) = file.size {
                                (size > max).then_some(DownloadBlock::TooLarge)
                            } else {
                                // Size not listed: keep what an earlier download found out.
                                old.and_then(|m| m.download_blocked)
                                    .filter(|b| *b == DownloadBlock::TooLarge)
                            };
                            if let Some(block) = block {
                                blocked.insert(id.clone(), block);
                            }
                        }
                    }
                }
            }
        }
        let links: Vec<String> = materials
            .values()
            .filter(|m| m.kind == MaterialKind::ExternalLink)
            .map(|m| m.id.clone())
            .collect();

        // ---- write metadata in one short transaction -----------------------------------------------
        let complete = Complete {
            files: files_ok,
            pages: pages_ok,
            links: modules_ok,
            announcements: announcements_ok,
        };
        let window_start_instant = window_start
            .and_hms_opt(0, 0, 0)
            .expect("midnight exists")
            .and_utc();
        let mut keep: Vec<String> = materials.keys().cloned().collect();
        keep.extend(
            existing
                .values()
                .filter(|m| {
                    !complete.kind(m.kind)
                        || (m.kind == MaterialKind::Announcement
                            && m.published_at.is_none_or(|p| p < window_start_instant))
                })
                .map(|m| m.id.clone()),
        );
        // What only the record knows of (linked pages and files) is never pruned.
        let needs_attention = cover.needs_attention();
        let mut record = cover.finish();
        keep.extend(record.followed.keep().map(str::to_string));
        // An unread copy of a file Canvas didn't describe in this sync is read now as well: a
        // file known only from a link is asked about once a week, or Canvas has it no more.
        if full {
            let kept: BTreeSet<&String> = keep.iter().collect();
            let unread = kept.into_iter().filter_map(|id| {
                existing.get(id).filter(|m| {
                    m.kind == MaterialKind::File && is_unread(m) && !file_objects.contains_key(id)
                })
            });
            reindex.extend(unread.filter_map(ReindexJob::of));
        }
        let result_modules = modules.as_ref().map_or(0, Vec::len);
        let result_materials = materials.len();
        let result_pages = materials
            .values()
            .filter(|m| m.kind == MaterialKind::Page)
            .count();
        let result_files = materials
            .values()
            .filter(|m| m.kind == MaterialKind::File)
            .count();
        // S5: files of this course the syllabus links to. All of them: one that this sync didn't
        // look at (a user-level sync asks about none) keeps its mark, and `set_calendar_links`
        // marks only what the store has.
        let linked: std::collections::BTreeSet<String> = canvas
            .syllabus_body
            .as_deref()
            .map(|html| map::syllabus_file_links(ids, cid, html))
            .unwrap_or_default();
        // With the pages and files this sync left as they were (read lately, or kept by the
        // record).
        let kept_pages = record
            .followed
            .pages
            .keys()
            .filter(|id| !materials.contains_key(*id) && existing.contains_key(*id))
            .count();
        let kept_files = record
            .followed
            .files
            .keys()
            .filter(|id| !materials.contains_key(*id) && existing.contains_key(*id))
            .count();
        record.counts.pages = to_u32(result_pages + kept_pages);
        record.counts.files = to_u32(result_files + kept_files);
        // (The Home page is kept by the record too, but no link led to it.)
        let home_id = record.home.material_id.clone();
        record.counts.linked_pages = to_u32(
            record
                .followed
                .pages
                .iter()
                .filter(|(id, read)| read.linked && home_id.as_ref() != Some(*id))
                .count(),
        );
        record.counts.linked_files = to_u32(record.followed.files.len());
        // For the summary line (a sync that writes no record has nothing to say).
        let summary_of = |record: &coverage::CourseCoverage| {
            (
                record.counts.linked_pages,
                record.counts.linked_files,
                needs_attention,
                record.pages_list == CoverageListState::Hidden,
                record.files_list == CoverageListState::Hidden,
            )
        };
        let (linked_pages, linked_files, not_read, pages_hidden, files_hidden) = if full {
            summary_of(&record)
        } else {
            Default::default()
        };
        {
            let upsert = upsert.clone();
            let course_id = course_id.clone();
            let materials: Vec<MaterialUpsert> = materials.into_values().collect();
            let modules = modules.clone();
            with_store(self.db, move |store| {
                store.in_transaction(|store| {
                    store.upsert_course(&upsert)?;
                    if first_seen {
                        // Its modules and materials aren't read by this run. That is recorded
                        // with the course itself, so it holds whatever happens to the rest of
                        // the run, until a full sync reads the course.
                        let mut light = auto_sync::light_sync(store)?;
                        if light.structure_pending.insert(course_id.clone()) {
                            store.set_setting(auto_sync::LIGHT_SYNC_KEY, &light)?;
                        }
                    }
                    let module_ids: HashSet<String> = match &modules {
                        Some(modules) => {
                            store.replace_modules(&course_id, modules)?;
                            modules.iter().map(|m| m.id.clone()).collect()
                        }
                        None => store
                            .list_modules(&course_id)?
                            .into_iter()
                            .map(|m| m.id)
                            .collect(),
                    };
                    for material in &materials {
                        let mut material = material.clone();
                        if material
                            .module_id
                            .as_ref()
                            .is_some_and(|m| !module_ids.contains(m))
                        {
                            material.module_id = None;
                        }
                        store.upsert_material(&material)?;
                        if material.kind == MaterialKind::File {
                            let block = blocked.get(&material.id).copied();
                            store.set_download_blocked(&material.id, block)?;
                        }
                    }
                    for id in &not_downloaded {
                        store.set_text_state(id, TextStatus::NotDownloaded, None, None)?;
                    }
                    for id in &links {
                        store.set_text_state(id, TextStatus::Unsupported, None, None)?;
                    }
                    store.prune_materials(&course_id, &keep)?;
                    store.set_calendar_links(
                        &course_id,
                        Some(&linked),
                        front_page.as_ref().map(|front| front.as_deref()),
                    )?;
                    if full {
                        coverage::write(store, &course_id, &record)?;
                    }
                    Ok(())
                })
            })
            .await?;
        }

        // ---- index HTML (pages, announcements, syllabus) ------------------------------------------
        let indexed_html = with_store(self.db, move |store| {
            let mut indexed = 0;
            for job in html_jobs {
                if let IndexOutcome::Indexed { .. } | IndexOutcome::Empty =
                    ingest::index_html(store, &job.material_id, &job.html)?
                {
                    indexed += 1;
                }
            }
            Ok(indexed)
        })
        .await?;

        // ---- download + index files (only when asked) ---------------------------------------------
        let mut files_downloaded = 0;
        let mut files_indexed = 0;
        let total = downloads.len();
        // What PageLamp downloaded before: only that may be replaced.
        let mut known = if downloads.is_empty() {
            BTreeMap::new()
        } else {
            let course_id = course_id.clone();
            with_store(self.db, move |store| downloads::read(store, &course_id)).await?
        };
        for (index, job) in downloads.into_iter().enumerate() {
            self.check_cancelled()?;
            self.step(
                SyncStage::DownloadingFiles,
                Some(label),
                format!("{label}: downloading files"),
                Some(index + 1),
                Some(total),
            );
            let title = job.material.title.clone();
            let known = match known.remove(&job.material.id) {
                Some(Download { sha256, .. }) => {
                    let (material, hash) = (job.material.clone(), sha256.clone());
                    let is_read = with_store(self.db, move |store| {
                        // The same path as a string: any other makes `upsert_material` forget
                        // the text.
                        Ok(store.get_material(&material.id)?.is_some_and(|row| {
                            row.local_path == material.local_path && is_read_from(&row, &hash)
                        }))
                    })
                    .await?;
                    Some(Known { sha256, is_read })
                }
                None => None,
            };
            match api
                .transport
                .download(
                    job.url.clone(),
                    job.dest.clone(),
                    self.options.max_file_bytes,
                    known.clone(),
                    self.options.trash.clone(),
                )
                .await
            {
                Ok(Saved { sha256, placed }) => {
                    files_downloaded += 1;
                    if let Placed::Beside(kept) = &placed {
                        self.warn_kept(report, &format!("{label}: {title}"), kept, &job.dest);
                    }
                    let (material, dest) = (job.material, job.dest);
                    let download = Download {
                        sha256,
                        path: dest.to_string_lossy().to_string(),
                        folder: job.folder,
                        name: job.name,
                    };
                    // Point the row at the new copy, with its version date, and record what was
                    // downloaded. A text that was read from other bytes goes: from here on the
                    // row is unread until the new text is there.
                    let has_text = {
                        let (course_id, material) = (course_id.clone(), material.clone());
                        let download = download.clone();
                        with_store(self.db, move |store| {
                            store.in_transaction(|store| {
                                store.upsert_material(&material)?;
                                downloads::record(store, &course_id, &material.id, &download)?;
                                let row = store
                                    .get_material(&material.id)?
                                    .filter(|row| is_read_from(row, &download.sha256));
                                if row.is_none() {
                                    let unread = TextStatus::Pending;
                                    store.set_text_state(&material.id, unread, None, None)?;
                                }
                                Ok(row.is_some_and(|row| row.text_status == TextStatus::Ok))
                            })
                        })
                        .await?
                    };
                    // What of the copies it takes the place of, under other names?
                    let known = known.map(|known| known.sha256);
                    let earlier = job.copy.filter(|old| *old != dest).map(|old| (old, known));
                    let kept = self
                        .retire_earlier(&course_id, &material.id, &download, earlier)
                        .await?;
                    for old in kept {
                        self.warn_kept(report, &format!("{label}: {title}"), &old, &dest);
                    }
                    // The file on disk has the student's changes, which aren't the course's
                    // material; its text from before them is known.
                    if placed == Placed::Changed {
                        files_indexed += usize::from(has_text);
                        continue;
                    }
                    let extractor = self.options.extractor.clone();
                    let outcome = with_store(self.db, move |store| {
                        index_copy(
                            store,
                            &material.id,
                            &dest,
                            material.mime.as_deref(),
                            &extractor,
                        )
                    })
                    .await?;
                    if self.record_index(report, label, &title, outcome) {
                        files_indexed += 1;
                    }
                }
                // An expired token aborts; anything else about ONE file is a warning.
                Err(CanvasError::Unauthorized) => return Err(CanvasError::Unauthorized),
                Err(err) => {
                    // Larger than its listed size said: asking again won't help.
                    if matches!(err, CanvasError::TooLarge) && job.copy.is_none() {
                        let id = job.material.id.clone();
                        with_store(self.db, move |store| {
                            store.set_download_blocked(&id, Some(DownloadBlock::TooLarge))
                        })
                        .await?;
                    }
                    let copy = existing.get(&job.material.id).filter(is_unread);
                    reindex.extend(copy.and_then(ReindexJob::of));
                    let note = if job.copy.is_some() {
                        " (kept the earlier copy)"
                    } else {
                        ""
                    };
                    self.warn(
                        report,
                        format!("{label}: {title} could not be downloaded ({err}){note}"),
                    );
                }
            }
        }

        for message in too_large {
            self.warn(report, message);
        }

        // ---- read copies again whose text wasn't read last time ----------------------------------
        for job in reindex {
            self.check_cancelled()?;
            let extractor = self.options.extractor.clone();
            let ReindexJob {
                material_id,
                title,
                path,
                mime,
            } = job;
            let outcome = with_store(self.db, move |store| {
                index_copy(store, &material_id, &path, mime.as_deref(), &extractor)
            })
            .await?;
            if self.record_index(report, label, &title, outcome) {
                files_indexed += 1;
            }
        }

        // An unfinished download a killed sync left. Nothing else in the folder is PageLamp's to
        // delete (`copies`).
        if full {
            let _ = tokio::fs::remove_file(course_dir.join(copies::PARTIAL_NAME)).await;
        }
        if !complete.all() {
            tracing::debug!(course = %label, "partial listing: kept existing materials of incomplete kinds");
        }

        Ok(CourseResult {
            modules: result_modules,
            materials: result_materials,
            pages: result_pages,
            files: result_files,
            files_downloaded,
            files_indexed: files_indexed + indexed_html,
            events,
            announcements_read,
            structure_read,
            linked_pages,
            linked_files,
            not_read,
            pages_hidden,
            files_hidden,
        })
    }
}

/// Whether this file's text, or that it has none, was read from the bytes with this SHA-256.
fn is_read_from(row: &Material, sha256: &str) -> bool {
    row.text_status != TextStatus::Pending && row.content_hash.as_deref() == Some(sha256)
}

/// Read a copy's text. One that can't be read now stays unread, and the next sync tries again.
/// A file whose text can't be extracted isn't read (or downloaded) again and again. Nor is a copy
/// that the student has changed since its text was read: the changes aren't the course's material.
fn index_copy(
    store: &Store,
    material_id: &str,
    path: &Path,
    mime: Option<&str>,
    extractor: &ingest::Extractor,
) -> Result<IndexOutcome, pagelamp_core::Error> {
    let index = || {
        let row = store.get_material(material_id)?;
        if let Some(row) = row.filter(|row| row.text_status == TextStatus::Ok)
            && !is_read_from(&row, &ingest::sha256_file(path)?)
        {
            store.was_read_again(material_id)?;
            return Ok(IndexOutcome::Unchanged);
        }
        ingest::index_file_using(store, material_id, path, mime, extractor)
    };
    match index() {
        Err(pagelamp_core::Error::Io(err)) => Ok(IndexOutcome::Failed(err.to_string())),
        other => other,
    }
}

/// Whether another material's copy is this file: two sources for one Canvas (it has two
/// addresses) share the course's folder.
fn is_copy_of_another(
    store: &Store,
    material_id: &str,
    file: &Path,
) -> Result<bool, pagelamp_core::Error> {
    for course in store.list_all_courses()? {
        let shared = store.list_materials(&course.id)?.iter().any(|m| {
            m.id != material_id
                && m.local_path
                    .as_deref()
                    .is_some_and(|path| copies::same_file(Path::new(path), file))
        });
        if shared {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `json::File` is not `Clone` (it never needs to be, except here).
fn clone_file(file: &json::File) -> json::File {
    json::File {
        id: file.id.clone(),
        display_name: file.display_name.clone(),
        filename: file.filename.clone(),
        folder_id: file.folder_id.clone(),
        content_type: file.content_type.clone(),
        size: file.size,
        url: file.url.clone(),
        created_at: file.created_at,
        updated_at: file.updated_at,
        locked_for_user: file.locked_for_user,
    }
}

/// `<CODE>-<canvas id>` with only safe characters (a directory name under `files_dir`).
pub(crate) fn course_dir_name(code: Option<&str>, external_id: &str) -> String {
    format!(
        "{}-{}",
        safe_name(code.unwrap_or("course"), 40),
        safe_name(external_id, 40)
    )
}

/// The file's name as Canvas shows it.
fn shown_name(file: &json::File) -> Option<&str> {
    file.display_name.as_deref().or(file.filename.as_deref())
}

/// `<file id>-<sanitised name>`, at most `MAX_FILE_NAME_BYTES` bytes with the extension kept:
/// unique per file, never a path traversal, valid on every file system.
fn file_name(file: &json::File) -> String {
    let name = safe_name(shown_name(file).unwrap_or("file"), 200);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 10 => {
            (stem.to_string(), format!(".{ext}"))
        }
        _ => (name.clone(), String::new()),
    };
    let prefix = format!("{}-", safe_name(&file.id.0, 40));
    let room = MAX_FILE_NAME_BYTES.saturating_sub(prefix.len() + ext.len());
    format!("{prefix}{}{ext}", truncate_bytes(&stem, room))
}

/// Longest prefix of `text` with at most `max` bytes, cut at a character boundary.
fn truncate_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Keep letters, digits, `.`, `-`, `_` and spaces; everything else (separators, `..` runs,
/// control characters) becomes `_`; no leading dot; at most `max` characters.
pub(crate) fn safe_name(name: &str, max: usize) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.replace("..", "_");
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    let cleaned: String = cleaned.chars().take(max).collect();
    if cleaned.is_empty() {
        "_".into()
    } else {
        cleaned
    }
}

fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_uppercase)
        .collect()
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_safe() {
        assert_eq!(safe_name("../../etc/passwd", 120), "____etc_passwd");
        assert_eq!(safe_name(".hidden", 120), "hidden");
        assert_eq!(safe_name("Week 3 slides.pdf", 120), "Week 3 slides.pdf");
        assert_eq!(safe_name("a\u{0}b/c\\d:e", 120), "a_b_c_d_e");
        assert_eq!(safe_name("", 120), "_");
        assert_eq!(safe_name(&"x".repeat(500), 120).len(), 120);
        assert!(!safe_name("....", 10).contains(".."));
    }

    #[test]
    fn local_file_names_fit_every_file_system_and_keep_the_extension() {
        let file = |name: &str| json::File {
            id: CanvasId("501".into()),
            display_name: Some(name.into()),
            filename: None,
            folder_id: None,
            content_type: None,
            size: None,
            url: None,
            created_at: None,
            updated_at: None,
            locked_for_user: None,
        };
        let cjk = file_name(&file(&("講".repeat(100) + ".pdf")));
        assert!(cjk.len() <= MAX_FILE_NAME_BYTES, "{} bytes", cjk.len());
        assert!(cjk.starts_with("501-講") && cjk.ends_with(".pdf"));
        assert_eq!(file_name(&file("notes.part")), "501-notes.part");
        assert_eq!(file_name(&file("../x")), "501-__x");
        assert_eq!(
            course_dir_name(Some("DEMO101 F/LEC"), "101"),
            "DEMO101 F_LEC-101"
        );
    }
}
