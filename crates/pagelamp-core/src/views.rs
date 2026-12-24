//! Read views shared by the App facade (desktop app, CLI) and the MCP server.
//!
//! Every function takes an open `Store` (read-only is enough) plus an `AsOf` ("now" and the
//! student's local calendar date) so results are deterministic in tests. Field names are part
//! of both the frontend contract (via `pagelamp schema`) and the MCP tool output — rename
//! with care and tell the frontend.
//!
//! Views return raw data. Presentation concerns that only MCP needs (the
//! `<course_material>` wrappers, the `guidance` string, output caps in characters) live in
//! `pagelamp-mcp`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveTime, TimeDelta, Utc};
use pagelamp_extract::FailureKind;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::auto_sync::{self, AutoSync, LightSync};
use crate::calendar::CalendarInForce;
use crate::coverage::{self, CoverageReason, CoverageView};
use crate::dates::{self, Tz, course_date, time_zone};
use crate::lifecycle::{self, LifecycleInput};
use crate::model::*;
use crate::store::{MIGRATED_FINGERPRINT, Store};
use crate::term::phase::materials_week_on;
use crate::term::same_session::{self, Donor, DonorInput, Lend};
use crate::term::session::{SessionKey, session_hint};
use crate::term::{
    CONFIRMED_DATES_KEY, COPIED_DATES_KEY, ResolvedTerm, TermInput, TermResolution, resolve_term,
};
use crate::timeline;
use crate::{Error, Result};

mod digest;
mod exams;
mod places;
mod progress;

pub use digest::{DigestCourse, DigestPlan, WeeklyDigest, weekly_digest};
pub use exams::{ExamAhead, ExamAheadKind, ExamAheadState, exams_ahead};
pub use places::{DeadlinePlace, DeadlinePlaces, KeptDeadline, place_deadlines};
pub(crate) use progress::{PlanProgress, plan_progress};

/// Window for "recent" materials/announcements in overviews.
pub const RECENT_DAYS: u32 = 14;
/// Window for "upcoming" deadlines in overviews and course summaries.
pub const UPCOMING_DAYS: u32 = 21;
/// A source whose last successful sync is older than this is reported as stale, unless the
/// automatic sync's interval asks for longer (`AutoSync::stale_after`).
pub const STALE_AFTER_HOURS: i64 = 24;

/// The moment a view is computed for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AsOf {
    pub now: Timestamp,
    /// The student's local calendar date (drives timeline/week inference).
    pub today: NaiveDate,
    /// The machine's time zone: the dates of courses without one of their own (folder
    /// courses) are taken in it, so they agree with `today`. None → UTC.
    pub tz: Option<Tz>,
}

impl AsOf {
    /// Current instant; `today` and `tz` in the machine's time zone.
    ///
    /// Both come from the operating system's zone setting (`iana-time-zone`: CoreFoundation on
    /// macOS, `/etc/localtime` on Linux, the Windows API), not from chrono's reading of a `TZ`
    /// environment variable, so the desktop app and every `pagelamp mcp` an AI app starts
    /// (possibly with its own environment) compute the same `today` and the same course dates.
    /// (On macOS the system itself lets a `TZ` that names a zone win.) Only when the
    /// system zone can't be determined does `today` fall back to chrono's `Local`.
    pub fn now_local() -> Self {
        let now: DateTime<Utc> = Utc::now();
        let tz = local_time_zone();
        let today = match tz {
            Some(tz) => now.with_timezone(&tz).date_naive(),
            None => now.with_timezone(&Local).date_naive(),
        };
        AsOf { now, today, tz }
    }

    /// `now` in the time zone of that IANA name (a list that is drawn for the student's own
    /// calendar); a name nobody knows: the machine's zone, as `now_local`.
    pub fn in_zone(now: Timestamp, zone: &str) -> Self {
        let mut at = AsOf {
            now,
            today: now.date_naive(),
            tz: time_zone(zone).or_else(local_time_zone),
        };
        at.today = at.local_date(now);
        at
    }

    /// A fixed moment (tests, previews): `today` as given, UTC for courses without a zone.
    pub fn at(now: Timestamp, today: NaiveDate) -> Self {
        AsOf {
            now,
            today,
            tz: None,
        }
    }

    /// `instant` as the student's clock shows it: the same moment, with the offset their time
    /// zone has at that moment, so it is right on both sides of a change to summer time. A
    /// deadline at 23:59 is already the next day in UTC for the Americas, and the day before
    /// for much of Asia in the morning: whatever is read as a day or a time of day, by a
    /// person or a model, goes through here. (Without a known zone: chrono's `Local`, as
    /// `today` does.)
    pub fn local(&self, instant: Timestamp) -> DateTime<FixedOffset> {
        match self.tz {
            Some(tz) => instant.with_timezone(&tz).fixed_offset(),
            None => instant.with_timezone(&Local).fixed_offset(),
        }
    }

    /// The student's calendar date at `instant` (see `local`).
    pub fn local_date(&self, instant: Timestamp) -> NaiveDate {
        self.local(instant).date_naive()
    }

    /// The student's time of day; `None` when `now` isn't on `today`, as for a day somebody chose.
    pub fn time_of_day(&self) -> Option<NaiveTime> {
        let clock = self.local(self.now);
        (clock.date_naive() == self.today).then(|| clock.time())
    }

    /// The last second of `day` on the student's clock: how something with a date and no time
    /// is stored (`dates::end_of_day`).
    pub fn end_of_day(&self, day: NaiveDate) -> Timestamp {
        match self.tz {
            Some(tz) => dates::end_of_day(day, &tz),
            None => dates::end_of_day(day, &Local),
        }
    }

    /// Where "the next `days` days" end for the student: with the day that many days from
    /// today, not as many times 24 hours from now, which would leave out that day's evening
    /// (when most work is due). 0 is the rest of today.
    fn days_ahead(&self, days: u32) -> Timestamp {
        self.end_of_day(dates::add_days(self.today, days.into()))
    }

    /// Where "the last `days` days" start: with the day that many days ago. 0 is now: what was
    /// due earlier today is over.
    fn days_back(&self, days: u32) -> Timestamp {
        if days == 0 {
            return self.now;
        }
        let first = dates::add_days(self.today, -i64::from(days));
        match self.tz {
            Some(tz) => dates::start_of_day(first, &tz),
            None => dates::start_of_day(first, &Local),
        }
    }
}

/// The operating system's IANA time zone, if it can be determined (see `AsOf::now_local`).
fn local_time_zone() -> Option<Tz> {
    iana_time_zone::get_timezone()
        .ok()
        .and_then(|name| time_zone(&name))
}

/// A deadline/event enriched with its course's code and name (all `Event` fields are
/// flattened into the same JSON object).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Deadline {
    #[serde(flatten)]
    pub event: Event,
    pub course_code: Option<String>,
    pub course_name: Option<String>,
    /// Set when the deadline is done, by the student's tick or its course's site
    /// (`Store::done_marks`); absent when it is open, and for what is no deadline (a class).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<DoneMark>,
}

impl Deadline {
    /// Not done: what lists of work still to do keep.
    pub fn is_open(&self) -> bool {
        self.done.is_none()
    }
}

/// Per-course counts shown in course lists.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct CourseCounts {
    pub modules: u32,
    pub materials: u32,
    /// Materials whose text the student's AI app can read: indexed materials, but 0 unless
    /// the course's `ai_materials` state is `readable`.
    pub indexed_materials: u32,
    /// Deadlines due in the next `UPCOMING_DAYS` days that aren't done.
    pub upcoming_deadlines: u32,
}

/// One row of the course list ("where is each course this week").
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct CourseSummary {
    pub course: Course,
    /// Effective AI access to this course's material text (`Course::ai_materials`).
    pub ai_materials: AiMaterialsState,
    /// Why AI access is off, if a folder sync turned it off and not the student: the names of the
    /// courses the AI app may not read whose files were in this course's folder. Only for views
    /// that show hidden courses too (the student's own): the AI app never gets these names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ai_access_off_for: Vec<String>,
    pub timeline: CourseTimeline,
    /// Upcoming / current / finishing / ended, the Past group and removal suggestions.
    pub lifecycle: CourseLifecycle,
    pub counts: CourseCounts,
    /// The soonest deadline that isn't done.
    pub next_deadline: Option<Deadline>,
    /// Label of the source this course came from (e.g. "Quercus", "~/Courses").
    pub source_label: String,
    /// When that source last synced in full (the freshness of the course's modules and
    /// materials).
    pub last_synced_at: Option<Timestamp>,
    /// When the source's deadlines and announcements were last read: `last_synced_at`, or a
    /// later automatic sync that read only those (`auto_sync::LightSync`).
    pub deadlines_synced_at: Option<Timestamp>,
    /// An automatic sync found this course, and no full sync has read it yet: it is listed
    /// with its deadlines and announcements, but its modules and materials are still missing
    /// (not empty). The next full sync reads them.
    pub structure_pending: bool,
}

/// A material as listed in views (no text; use `read_material` for text).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct MaterialView {
    pub id: String,
    pub course_id: String,
    pub title: String,
    pub kind: MaterialKind,
    pub module_id: Option<String>,
    pub module_name: Option<String>,
    pub week_hint: Option<u32>,
    pub published_at: Option<Timestamp>,
    /// Where the student can open the original (LMS URL or `file://` URL).
    pub url: Option<String>,
    pub text_status: TextStatus,
    pub text_error: Option<String>,
    /// Why a `NotDownloaded` file cannot be downloaded on request (locked in the LMS, too
    /// large); `None` when a download may work.
    pub download_blocked: Option<DownloadBlock>,
    /// Number of text chunks (pages/slides/sections) available via `read_material`.
    pub chunk_count: u32,
    /// Why there is no text to read, in a word the app can show; `None` when the text is
    /// there or was never tried (`pending`, `unsupported`, `not_downloaded`).
    pub text_problem: Option<TextProblem>,
}

/// Why a material's text can't be read (`MaterialView::text_problem`). It is worked out when
/// the view is built, from `text_status`, the chunk count, `text_error_kind` and the
/// extractor's message, so it also covers failures that earlier versions recorded.
/// `text_error` keeps the full message for the CLI, logs and MCP.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextProblem {
    /// Read, but there is no text in it (e.g. a scanned PDF).
    NoText,
    /// Over a size, page or part limit.
    TooLarge,
    /// A PDF that needs a password to open.
    PasswordProtected,
    /// Damaged, not the format its name says, or something the reader can't handle.
    Malformed,
    /// The extraction worker was still running at its time limit.
    TimedOut,
    /// The extraction worker used up its CPU-time budget.
    CpuLimit,
    /// The extraction worker went past its memory cap.
    MemoryLimit,
    /// The extraction worker died without an answer.
    Crashed,
    /// The extraction worker answered something unreadable.
    BadOutput,
    /// The extraction worker could not be started (e.g. blocked by antivirus).
    SpawnFailed,
    /// An extraction worker from another version answered.
    ProtocolMismatch,
    /// Any other failure; `text_error` says what.
    Other,
}

impl TextProblem {
    /// The problem with `material`'s text, which has `chunk_count` chunks.
    pub fn of(material: &Material, chunk_count: u32) -> Option<TextProblem> {
        match material.text_status {
            TextStatus::Ok if chunk_count == 0 => Some(TextProblem::NoText),
            TextStatus::Error => Some(match material.text_error_kind {
                Some(kind) => TextProblem::from(kind),
                None => match material
                    .text_error
                    .as_deref()
                    .and_then(pagelamp_extract::failure_kind)
                {
                    Some(FailureKind::TooLarge) => TextProblem::TooLarge,
                    Some(FailureKind::PasswordProtected) => TextProblem::PasswordProtected,
                    Some(FailureKind::Malformed) => TextProblem::Malformed,
                    None => TextProblem::Other,
                },
            }),
            TextStatus::Ok
            | TextStatus::Pending
            | TextStatus::Unsupported
            | TextStatus::NotDownloaded => None,
        }
    }
}

impl From<TextErrorKind> for TextProblem {
    fn from(kind: TextErrorKind) -> Self {
        match kind {
            TextErrorKind::TimedOut => TextProblem::TimedOut,
            TextErrorKind::CpuLimit => TextProblem::CpuLimit,
            TextErrorKind::MemoryLimit => TextProblem::MemoryLimit,
            TextErrorKind::Crashed => TextProblem::Crashed,
            TextErrorKind::BadOutput => TextProblem::BadOutput,
            TextErrorKind::SpawnFailed => TextProblem::SpawnFailed,
            TextErrorKind::ProtocolMismatch => TextProblem::ProtocolMismatch,
        }
    }
}

/// Everything needed to answer "what's going on in this course right now".
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct CourseOverview {
    pub course: Course,
    /// Effective AI access to this course's material text (`Course::ai_materials`).
    pub ai_materials: AiMaterialsState,
    /// Why a folder sync turned AI access off (`CourseSummary`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ai_access_off_for: Vec<String>,
    pub timeline: CourseTimeline,
    pub lifecycle: CourseLifecycle,
    pub current_modules: Vec<Module>,
    /// Materials published in the last `RECENT_DAYS` days, newest first (announcements excluded).
    pub recent_materials: Vec<MaterialView>,
    /// Deadlines due in the next `UPCOMING_DAYS` days, soonest first, done ones too (`done`).
    pub upcoming_deadlines: Vec<Deadline>,
    /// Announcements posted in the last `RECENT_DAYS` days, newest first (titles + ids only).
    pub recent_announcements: Vec<MaterialView>,
    pub source_label: String,
    /// When the course's source last synced in full (modules and materials).
    pub last_synced_at: Option<Timestamp>,
    /// Files a "download this course's files" action would fetch: kind `file`, text status
    /// `not_downloaded`, no `download_blocked` reason, and not one Canvas no longer has (all
    /// weeks).
    pub downloadable_files: u32,
    /// When its deadlines and announcements were last read (`CourseSummary`).
    pub deadlines_synced_at: Option<Timestamp>,
    /// Its modules and materials haven't been read yet (`CourseSummary`).
    pub structure_pending: bool,
    /// What PageLamp read of a Canvas course and what it didn't (`coverage`). `None`: no full
    /// sync has recorded it yet, or the course isn't from Canvas.
    pub coverage: Option<CoverageView>,
}

/// Materials of one teaching week.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct WeekMaterials {
    pub course: Course,
    /// Effective AI access to this course's material text (`Course::ai_materials`).
    pub ai_materials: AiMaterialsState,
    /// The week actually shown (None when no week could be determined; see `note`).
    pub week: Option<u32>,
    /// The week the caller asked for (None = "current week").
    pub requested_week: Option<u32>,
    pub timeline: CourseTimeline,
    /// Modules belonging to this week.
    pub modules: Vec<Module>,
    pub materials: Vec<MaterialView>,
    /// Every week that has at least one module or material (plus the current week), ascending —
    /// drives the ‹ Week › switcher.
    pub available_weeks: Vec<u32>,
    /// Explains any fallback, e.g. "current week unknown — showing materials of the last 14 days".
    pub note: Option<String>,
    /// Machine-readable class of `note` (UIs localise from this; `note` stays English).
    pub note_kind: Option<WeekNoteKind>,
}

/// Why `WeekMaterials.note` is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WeekNoteKind {
    /// No week requested and the current week could not be inferred — showing the materials
    /// of the last `RECENT_DAYS` days instead (`week` is None).
    CurrentWeekUnknown,
    /// Today is before the term start or after the term end; or the course is over, inactive
    /// or not started by its lifecycle, whatever its dates (`note` then says so).
    OutsideTerm,
    /// The week is known but has no modules or materials.
    NoMaterialsThisWeek,
    /// No week requested and the course is in its exam period (no teaching week): showing the
    /// materials of the last `RECENT_DAYS` days (`week` is None).
    ExamPeriod,
    /// No week requested and the course is in a break: showing the week before it.
    Break,
}

/// A window of a material's text chunks (pagination via `next_chunk`).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct MaterialText {
    pub material: MaterialView,
    pub course_code: Option<String>,
    /// Effective AI access for the material's course. When not `readable`, `chunks` is empty
    /// (docs/ARCHITECTURE.md §3 rule 8).
    pub ai_materials: AiMaterialsState,
    pub chunks: Vec<Chunk>,
    pub from_chunk: u32,
    /// Pass as `from_chunk` to continue; None when the end was reached.
    pub next_chunk: Option<u32>,
    pub total_chunks: u32,
    /// True when the single chunk returned was longer than the limit and was cut.
    pub truncated: bool,
    /// Why there is no text, when the course's coverage record says
    /// (`CourseCoverage::why_no_text`): a page PageLamp didn't read by a rule or after a
    /// failed request, or a file Canvas no longer has. `None` for a material that has text.
    #[serde(default)]
    pub not_read: Option<CoverageReason>,
}

/// An announcement with its text.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Announcement {
    pub material: MaterialView,
    /// Effective AI access for the course. When not `readable`, `text` is empty.
    pub ai_materials: AiMaterialsState,
    pub text: String,
    /// True when `text` was cut to the caller's limit.
    pub truncated: bool,
}

/// Search results for an AI client: only courses whose material text is readable
/// (docs/ARCHITECTURE.md §3 rule 8).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AiSearchResults {
    pub hits: Vec<SearchHit>,
    /// State of the requested course (only when a course filter was given). When it is not
    /// `readable`, `hits` is empty.
    pub course_ai_materials: Option<AiMaterialsState>,
    /// Codes (or names, when a course has no code) of visible courses left out because their
    /// material text is not readable (only when no course filter was given).
    pub excluded_courses: Vec<String>,
}

/// A source with a freshness verdict.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SourceStatus {
    #[serde(flatten)]
    pub source: SourceRecord,
    /// Never synced, last successful sync older than the stale threshold (24 hours, or more
    /// when the automatic sync's interval asks for it), or the last sync failed.
    pub stale: bool,
    /// When the source's deadlines and announcements were last read: its last full sync
    /// (`last_synced_at`, which is what `stale` is about), or a later automatic sync that read
    /// only those.
    pub deadlines_synced_at: Option<Timestamp>,
    /// `deadlines_synced_at` is older than the stale threshold too (or there is none). False
    /// with `stale` true: the modules and materials are old, the deadlines and announcements
    /// aren't.
    pub deadlines_stale: bool,
    /// A calendar feed last read by an older version of PageLamp's feed reader: a sync reads its
    /// entries anew (`auto_sync::FeedReads`). False for a feed whose last sync failed.
    pub read_with_older_version: bool,
}

/// Data freshness overview (MCP `sync_status`, desktop status screen).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SyncStatus {
    pub sources: Vec<SourceStatus>,
    pub counts: StoreCounts,
    /// Most recent successful sync over all sources.
    pub last_synced_at: Option<Timestamp>,
    /// True when there are no sources or any source is stale / failing.
    pub stale: bool,
    /// How often PageLamp syncs by itself while it runs (`Off`: only when the student starts
    /// a sync).
    pub auto_sync: AutoSync,
    /// When an automatic sync last ended with every source it could sync synced.
    pub last_automatic_sync_at: Option<Timestamp>,
}

/// Bounds for `read_material`'s `max_chars` (smaller/larger requests are clamped).
pub const MIN_READ_CHARS: usize = 200;
pub const MAX_READ_CHARS: usize = 50_000;

// ---------------------------------------------------------------------------------------------
// View functions
// ---------------------------------------------------------------------------------------------

/// All courses (hidden ones included when `include_hidden`; the desktop app shows them with a
/// toggle, the MCP server never does), ordered like `Store::list_courses`.
pub fn list_courses(store: &Store, include_hidden: bool, at: AsOf) -> Result<Vec<CourseSummary>> {
    let sources = SourceIndex::load(store)?;
    let marks = store.done_marks()?;
    let upcoming: Vec<Event> = store
        .list_events(at.now, at.days_ahead(UPCOMING_DAYS), None)?
        .into_iter()
        .filter(|event| !marks.contains_key(&event.id))
        .collect();
    let mut term_data = store.all_course_term_data()?;
    let confirmed = confirmed_courses(store)?;
    let copied = copied_courses(store)?;
    // Hidden courses lend their dates too, so all are loaded; the hidden ones are listed only
    // when asked for.
    let mut courses = Vec::new();
    for course in store.list_courses(true)? {
        let data = CourseData::load_with(
            store,
            &course,
            term_data.remove(&course.id).unwrap_or_default(),
            &confirmed,
            &copied,
        )?;
        courses.push((course, data));
    }
    let lends = SessionLends::of(&courses, at, include_hidden);
    let closed_text = store.closed_text_record()?;
    let mut summaries = Vec::new();
    for (course, data) in courses {
        if course.hidden && !include_hidden {
            continue;
        }
        let lend = lends.for_course(&course);
        let (_, timeline, lifecycle) = data.state(&course, at, lend.as_ref(), include_hidden);
        let ai_materials = course.ai_materials();
        let course_deadlines: Vec<&Event> = upcoming
            .iter()
            .filter(|event| event.course_id.as_deref() == Some(course.id.as_str()))
            .collect();
        let indexed = data
            .materials
            .iter()
            .filter(|m| m.text_status == TextStatus::Ok && data.chunks_of(&m.id) > 0)
            .count();
        let counts = CourseCounts {
            modules: count_u32(data.modules.len()),
            materials: count_u32(data.materials.len()),
            indexed_materials: if ai_materials.is_readable() {
                count_u32(indexed)
            } else {
                0
            },
            upcoming_deadlines: count_u32(course_deadlines.len()),
        };
        let next_deadline = course_deadlines
            .first()
            .map(|event| deadline(event, Some(&course), &marks));
        let synced = sources.info(&course);
        summaries.push(CourseSummary {
            ai_materials,
            ai_access_off_for: if include_hidden {
                store.closed_for_names(&course, &closed_text)?
            } else {
                Vec::new()
            },
            timeline,
            lifecycle,
            counts,
            next_deadline,
            source_label: synced.label,
            last_synced_at: synced.last_synced_at,
            deadlines_synced_at: synced.deadlines_synced_at,
            structure_pending: synced.structure_pending,
            course,
        });
    }
    Ok(summaries)
}

/// One course of a session, as `session_courses` lists it.
#[derive(Clone, Debug)]
pub struct SessionCourseView {
    pub course: Course,
    /// The student's own first and last day of classes as saved (0.1 dates included; with a
    /// calendar in force, its span as mirrored there).
    pub student_start: Option<NaiveDate>,
    pub student_end: Option<NaiveDate>,
    /// It counts its weeks from a calendar of its own (accepted from its syllabus or saved with
    /// the dates form), not from `student_*`.
    pub own_calendar: bool,
    /// The dates that count its weeks now, lent ones included.
    pub term: TermResolution,
}

/// A course's session and the other courses in it (`session_courses`).
#[derive(Clone, Debug)]
pub struct SessionCoursesView {
    /// The session code its code or name ends in; `None` without one (or on another school's
    /// host, where such codes mean nothing).
    pub session: Option<String>,
    /// The campus digit of its course code; without one there is no session key, so no other
    /// course.
    pub campus: Option<u8>,
    /// The other courses of the session (removed ones left out, hidden ones in), each with the
    /// dates it counts its weeks from now.
    pub courses: Vec<SessionCourseView>,
}

/// The other courses of `course`'s session, for "apply these dates to my other courses this
/// term" (`same_session`).
pub fn session_courses(store: &Store, course: &Course, at: AsOf) -> Result<SessionCoursesView> {
    let term_data = store.course_term_data(&course.id)?.unwrap_or_default();
    let hint = session_hint(course, term_data.institution.as_deref());
    let mut view = SessionCoursesView {
        session: hint.as_ref().map(|h| h.session.clone()),
        campus: hint.as_ref().and_then(|h| h.campus),
        courses: Vec::new(),
    };
    let Some(key) = hint.and_then(|h| h.key()) else {
        return Ok(view);
    };
    let lends = SessionLends::load(store, at, true, Some(&key))?;
    for id in lends.courses_of(&key) {
        if *id == course.id {
            continue;
        }
        let Some(other) = store.get_course(id)? else {
            continue;
        };
        let data = CourseData::load(store, &other)?;
        let lend = lends.for_course(&other);
        let (resolved, _) = data.timeline(&other, at, lend.as_ref(), true);
        view.courses.push(SessionCourseView {
            student_start: data.term_data.user_term_start,
            student_end: data.term_data.user_term_end,
            own_calendar: data.calendar.is_some(),
            term: resolved.resolution,
            course: other,
        });
    }
    Ok(view)
}

/// Timeline of one course: its resolved dates, phase and week (see `timeline`), without a
/// week when the course's lifecycle leaves the week-based views (`CourseData::state`).
pub fn course_timeline(store: &Store, course: &Course, at: AsOf) -> Result<CourseTimeline> {
    Ok(course_timeline_and_length(store, course, at)?.0)
}

/// `course_timeline`, and whether the course runs the full year (`ResolvedTerm::full_year`).
pub fn course_timeline_and_length(
    store: &Store,
    course: &Course,
    at: AsOf,
) -> Result<(CourseTimeline, bool)> {
    let data = CourseData::load(store, course)?;
    let lend = data.session_lend(store, course, at, true)?;
    let (resolved, timeline, _) = data.state(course, at, lend.as_ref(), true);
    Ok((timeline, resolved.full_year))
}

/// Whether the dates the course counts its weeks from start later than its term
/// (`ResolvedTerm::joined_late`): they say nothing about when another course started.
pub fn starts_late(store: &Store, course: &Course, at: AsOf) -> Result<bool> {
    let data = CourseData::load(store, course)?;
    let lend = data.session_lend(store, course, at, true)?;
    Ok(data.timeline(course, at, lend.as_ref(), true).0.joined_late)
}

/// `course_timeline`, with what the course's session lends read once by the caller
/// (`SessionLends::of_session`, hidden lenders shown), for a reader that also lists some of the
/// course's weeks (`week_materials_with`).
pub fn course_timeline_with(
    store: &Store,
    course: &Course,
    at: AsOf,
    lends: &SessionLends,
) -> Result<CourseTimeline> {
    let data = CourseData::load(store, course)?;
    Ok(data
        .state(course, at, lends.for_course(course).as_ref(), true)
        .1)
}

/// "What's going on in this course right now". `course` is resolved with
/// `Store::resolve_course_with(course, include_hidden)`: the desktop app passes `true` (a
/// hidden course's page still works), the MCP server `false`.
pub fn course_overview(
    store: &Store,
    course: &str,
    include_hidden: bool,
    at: AsOf,
) -> Result<CourseOverview> {
    let course = store.resolve_course_with(course, include_hidden)?;
    let data = CourseData::load(store, &course)?;
    let lend = data.session_lend(store, &course, at, include_hidden)?;
    let (_, timeline, lifecycle) = data.state(&course, at, lend.as_ref(), include_hidden);
    let current_modules = data
        .modules
        .iter()
        .filter(|module| timeline.current_module_ids.contains(&module.id))
        .cloned()
        .collect();
    let since = sub_days(at.now, RECENT_DAYS);
    let recent = |announcements: bool| -> Vec<MaterialView> {
        let mut recent: Vec<&Material> = data
            .materials
            .iter()
            .filter(|m| (m.kind == MaterialKind::Announcement) == announcements)
            .filter(|m| m.published_at.is_some_and(|p| p >= since && p <= at.now))
            .collect();
        recent.sort_by(|a, b| {
            b.published_at
                .cmp(&a.published_at)
                .then(a.title.cmp(&b.title))
        });
        recent.into_iter().map(|m| data.view(m)).collect()
    };
    let marks = store.done_marks()?;
    let upcoming_deadlines = store
        .list_events(at.now, at.days_ahead(UPCOMING_DAYS), Some(&course.id))?
        .iter()
        .map(|event| deadline(event, Some(&course), &marks))
        .collect();
    let synced = SourceIndex::load(store)?.info(&course);
    let record = coverage::read(store, &course.id)?;
    // (A file Canvas no longer has can't be downloaded: a download would fetch nothing.)
    let downloadable_files = data
        .materials
        .iter()
        .filter(|m| {
            m.kind == MaterialKind::File
                && m.text_status == TextStatus::NotDownloaded
                && m.download_blocked.is_none()
                && !record.as_ref().is_some_and(|record| record.is_gone(&m.id))
        })
        .count();
    Ok(CourseOverview {
        ai_materials: course.ai_materials(),
        ai_access_off_for: if include_hidden {
            store.closed_for_names(&course, &store.closed_text_record()?)?
        } else {
            Vec::new()
        },
        timeline,
        lifecycle,
        current_modules,
        recent_materials: recent(false),
        upcoming_deadlines,
        recent_announcements: recent(true),
        source_label: synced.label,
        last_synced_at: synced.last_synced_at,
        deadlines_synced_at: synced.deadlines_synced_at,
        structure_pending: synced.structure_pending,
        downloadable_files: u32::try_from(downloadable_files).unwrap_or(u32::MAX),
        coverage: record
            .as_ref()
            .map(|record| coverage::view_of(record, &data.materials)),
        course,
    })
}

/// Materials of `week` (default: the inferred current week). A material belongs to week N
/// when its `week_hint` is N; or it has no week_hint and its module's week_hint is N; or it
/// has neither and the course term start is known and it was published during week N.
/// Announcements are not week materials (see `course_overview` / `announcements`).
///
/// `course` is resolved with `include_hidden` like `course_overview`. When no week is given
/// and the current week is unknown, the materials of the last `RECENT_DAYS` days are shown
/// instead (`note_kind = CurrentWeekUnknown`; `OutsideTerm` for a course that is over, inactive
/// or hasn't started, which has no current week).
pub fn week_materials(
    store: &Store,
    course: &str,
    week: Option<u32>,
    include_hidden: bool,
    at: AsOf,
) -> Result<WeekMaterials> {
    week_materials_with(store, course, week, include_hidden, at, None)
}

/// `week_materials`, with what the sessions lend worked out once by the caller (a loop over
/// many courses or many weeks of one, `SessionLends::of_session`), or `None` to work it out for
/// this course's session alone.
pub fn week_materials_with(
    store: &Store,
    course: &str,
    week: Option<u32>,
    include_hidden: bool,
    at: AsOf,
    lends: Option<&SessionLends>,
) -> Result<WeekMaterials> {
    let course = store.resolve_course_with(course, include_hidden)?;
    let data = CourseData::load(store, &course)?;
    let lend = match lends {
        Some(lends) => lends.for_course(&course),
        None => data.session_lend(store, &course, at, include_hidden)?,
    };
    let (resolved, timeline, lifecycle) = data.state(&course, at, lend.as_ref(), include_hidden);
    let no_current_week = has_no_current_week(&timeline, &lifecycle);
    let content: Vec<&Material> = data
        .materials
        .iter()
        .filter(|m| m.kind != MaterialKind::Announcement)
        .collect();

    let mut weeks: BTreeSet<u32> = data.modules.iter().filter_map(|m| m.week_hint).collect();
    weeks.extend(content.iter().filter_map(|m| data.week_of(&resolved, m)));
    weeks.extend(timeline.current_week);
    weeks.extend(timeline.default_week);
    let available_weeks: Vec<u32> = weeks.into_iter().collect();

    let (shown_week, modules, materials, note_kind) = match week.or(timeline.default_week) {
        Some(n) => {
            let modules: Vec<Module> = data
                .modules
                .iter()
                .filter(|m| m.week_hint == Some(n))
                .cloned()
                .collect();
            let materials: Vec<MaterialView> = content
                .iter()
                .filter(|m| data.week_of(&resolved, m) == Some(n))
                .map(|m| data.view(m))
                .collect();
            let note_kind = if modules.is_empty() && materials.is_empty() {
                Some(WeekNoteKind::NoMaterialsThisWeek)
            } else if week.is_none() && timeline.phase == CoursePhase::Break {
                Some(WeekNoteKind::Break)
            } else if week.is_none() && timeline.outside_term {
                Some(WeekNoteKind::OutsideTerm)
            } else {
                None
            };
            (Some(n), modules, materials, note_kind)
        }
        None => {
            let since = sub_days(at.now, RECENT_DAYS);
            let mut recent: Vec<&&Material> = content
                .iter()
                .filter(|m| m.published_at.is_some_and(|p| p >= since && p <= at.now))
                .collect();
            recent.sort_by(|a, b| {
                b.published_at
                    .cmp(&a.published_at)
                    .then(a.title.cmp(&b.title))
            });
            let materials = recent.into_iter().map(|m| data.view(m)).collect();
            let note_kind = match timeline.phase {
                _ if no_current_week => WeekNoteKind::OutsideTerm,
                CoursePhase::ExamPeriod => WeekNoteKind::ExamPeriod,
                CoursePhase::NotStarted | CoursePhase::Ended => WeekNoteKind::OutsideTerm,
                _ => WeekNoteKind::CurrentWeekUnknown,
            };
            (None, Vec::new(), materials, Some(note_kind))
        }
    };
    let note = note_kind.map(|kind| match kind {
        _ if course.folder_not_found() => folder_not_found_note(),
        // The real reason: such a course may be inside its term dates, or have none.
        WeekNoteKind::OutsideTerm if no_current_week => no_current_week_note(),
        _ => week_note_text(kind, shown_week),
    });
    Ok(WeekMaterials {
        ai_materials: course.ai_materials(),
        week: shown_week,
        requested_week: week,
        timeline,
        modules,
        materials,
        available_weeks,
        note,
        note_kind,
        course,
    })
}

/// Whether the course's lifecycle leaves it without a current week (`CourseData::state`): Ended,
/// Inactive and Upcoming courses, with one exception. The student's own dates are the highest
/// authority: when they put the course in a teaching or break week, it keeps that week even if
/// its lifecycle is Upcoming, which only a session code naming a later term can make it (rule
/// 5). Its lifecycle isn't changed here: that would regroup the course, which is a larger change
/// than the week this rule is about.
fn has_no_current_week(timeline: &CourseTimeline, lifecycle: &CourseLifecycle) -> bool {
    let own_dates_say_teaching = lifecycle.state == LifecycleState::Upcoming
        && timeline.term.anchor == TermAnchorSource::StudentConfirmed
        && matches!(timeline.phase, CoursePhase::Teaching | CoursePhase::Break);
    !lifecycle.state.in_week_views() && !own_dates_say_teaching
}

/// Events from now to the end of the student's day `days_ahead` days from today (0: today), and
/// with `days_back` those since the start of the day that many days ago; soonest first,
/// optionally for one course. Without a course filter, events of hidden and removed courses are excluded;
/// events not linked to any course are kept, except a feed's events naming a removed course
/// (`model::hint_names_code`, calendar design §8.3). With a filter, `course` is resolved with
/// `include_hidden` (desktop: `true`, MCP: `false`).
pub fn deadlines(
    store: &Store,
    course: Option<&str>,
    days_ahead: u32,
    days_back: u32,
    include_hidden: bool,
    at: AsOf,
) -> Result<Vec<Deadline>> {
    let from = at.days_back(days_back);
    let to = at.days_ahead(days_ahead);
    if let Some(course) = course {
        let course = store.resolve_course_with(course, include_hidden)?;
        let events = store.list_events(from, to, Some(&course.id))?;
        let marks = store.done_marks()?;
        return Ok(events
            .iter()
            .map(|e| deadline(e, Some(&course), &marks))
            .collect());
    }
    deadlines_between(store, from, to)
}

/// One event as the deadline lists give it, with its course (hidden or not). `NotFound` for an
/// unknown event and for one of a course that waits for removal.
pub fn one_deadline(store: &Store, event_id: &str) -> Result<Deadline> {
    let not_found = || Error::NotFound(format!("deadline '{event_id}'"));
    let event = store.get_event(event_id)?.ok_or_else(not_found)?;
    let course = match &event.course_id {
        Some(id) => Some(store.get_course(id)?.ok_or_else(not_found)?),
        None => None,
    };
    if let Some(course) = &course
        && store.tombstone(&course.id)?.is_some()
    {
        return Err(not_found());
    }
    Ok(deadline(&event, course.as_ref(), &store.done_marks()?))
}

/// Events with `when()` in [`from`, `to`], soonest first, of every visible course that isn't
/// removed, whatever its lifecycle (deadline reminders, calendar design §8.1), plus events not
/// linked to any course except a feed's events naming a removed course's code (§8.3).
pub fn deadlines_between(store: &Store, from: Timestamp, to: Timestamp) -> Result<Vec<Deadline>> {
    let courses: HashMap<String, Course> = store
        .list_courses(true)?
        .into_iter()
        .map(|c| (c.id.clone(), c))
        .collect();
    let removed_codes: Vec<String> = store
        .tombstones()?
        .into_iter()
        .filter_map(|t| t.code)
        .collect();
    let marks = store.done_marks()?;
    let mut result = Vec::new();
    for event in store.list_events(from, to, None)? {
        let course = match &event.course_id {
            // A course that isn't listed was removed.
            Some(id) => match courses.get(id) {
                Some(course) if !course.hidden => Some(course),
                _ => continue,
            },
            None => {
                let names_removed = event.course_hint.as_deref().is_some_and(|hint| {
                    removed_codes.iter().any(|code| hint_names_code(hint, code))
                });
                if names_removed {
                    continue;
                }
                None
            }
        };
        result.push(deadline(&event, course, &marks));
    }
    Ok(result)
}

/// Announcements of the last `days` days, newest first; each text capped at `max_chars`
/// characters. `course` is resolved with `Store::resolve_course` (hidden excluded — this view
/// serves the MCP server). For a course whose material text is not readable (rule 8) the
/// announcements are listed with EMPTY text.
pub fn announcements(
    store: &Store,
    course: &str,
    days: u32,
    max_chars: usize,
    at: AsOf,
) -> Result<Vec<Announcement>> {
    Ok(announcements_page(store, course, days, 0, usize::MAX, max_chars, at)?.items)
}

/// Some of a course's announcements (`announcements_page`).
#[derive(Clone, Debug)]
pub struct AnnouncementPage {
    /// How many announcements the period holds.
    pub total: u32,
    /// How many newer ones come before `items`.
    pub offset: u32,
    pub items: Vec<Announcement>,
}

/// Like `announcements`, from the `offset`-th newest on and at most `limit` of them: only
/// their texts are read.
pub fn announcements_page(
    store: &Store,
    course: &str,
    days: u32,
    offset: u32,
    limit: usize,
    max_chars: usize,
    at: AsOf,
) -> Result<AnnouncementPage> {
    let course = store.resolve_course(course)?;
    let ai_materials = course.ai_materials();
    let data = CourseData::load(store, &course)?;
    let since = sub_days(at.now, days);
    let mut items: Vec<&Material> = data
        .materials
        .iter()
        .filter(|m| m.kind == MaterialKind::Announcement)
        .filter(|m| m.published_at.is_some_and(|p| p >= since && p <= at.now))
        .collect();
    items.sort_by(|a, b| {
        b.published_at
            .cmp(&a.published_at)
            .then(a.title.cmp(&b.title))
    });
    let total = u32::try_from(items.len()).unwrap_or(u32::MAX);
    let mut result = Vec::new();
    for item in items.into_iter().skip(offset as usize).take(limit) {
        let (text, truncated) = if ai_materials.is_readable() {
            let full: Vec<String> = store
                .get_chunks(&item.id, 0, None)?
                .into_iter()
                .map(|c| c.text)
                .collect();
            truncate_chars(&full.join("\n\n"), max_chars)
        } else {
            (String::new(), false)
        };
        result.push(Announcement {
            material: data.view(item),
            ai_materials,
            text,
            truncated,
        });
    }
    Ok(AnnouncementPage {
        total,
        offset: offset.min(total),
        items: result,
    })
}

/// How many materials `list_materials` gives at a time.
pub const MATERIALS_PER_PAGE: usize = 50;

/// Some of a course's materials (`list_materials`).
#[derive(Clone, Debug)]
pub struct MaterialList {
    pub course: Course,
    /// Effective AI access to this course's material text (`Course::ai_materials`).
    pub ai_materials: AiMaterialsState,
    /// How many materials the course has (of `kind`, when one was asked for).
    pub total: u32,
    /// How many come before `materials`.
    pub offset: u32,
    pub materials: Vec<MaterialView>,
    /// By material id, for those of `materials` that have no text: why, when the course's
    /// coverage record says (`CourseCoverage::why_no_text`).
    pub not_read: HashMap<String, CoverageReason>,
}

/// Every material of a course, `MATERIALS_PER_PAGE` at a time from the `offset`-th on: files,
/// pages, the syllabus, links and announcements, each with its kind, week, date and whether
/// its text can be read. Never assignments (they are deadlines). In a fixed order: by week
/// (materials without one last), then title, then id. `course` is resolved with
/// `Store::resolve_course` (hidden excluded — this view serves the MCP server). It holds
/// structure only, so it is given for a course whose text is withheld too (rule 8).
pub fn list_materials(
    store: &Store,
    course: &str,
    kind: Option<MaterialKind>,
    offset: u32,
) -> Result<MaterialList> {
    let course = store.resolve_course(course)?;
    let data = CourseData::load(store, &course)?;
    let mut views: Vec<MaterialView> = data
        .materials
        .iter()
        .filter(|material| kind.is_none_or(|kind| material.kind == kind))
        .map(|material| data.view(material))
        .collect();
    views.sort_by(|a, b| {
        (a.week_hint.is_none(), a.week_hint)
            .cmp(&(b.week_hint.is_none(), b.week_hint))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    let total = u32::try_from(views.len()).unwrap_or(u32::MAX);
    let materials: Vec<MaterialView> = views
        .into_iter()
        .skip(offset as usize)
        .take(MATERIALS_PER_PAGE)
        .collect();
    let record = coverage::read(store, &course.id)?;
    let not_read = materials
        .iter()
        .filter(|view| view.chunk_count == 0)
        .filter_map(|view| Some((view.id.clone(), record.as_ref()?.why_no_text(&view.id)?)))
        .collect();
    Ok(MaterialList {
        ai_materials: course.ai_materials(),
        total,
        offset: offset.min(total),
        materials,
        not_read,
        course,
    })
}

/// Chunks starting at `from_chunk` until adding the next chunk would exceed `max_chars`
/// (clamped to `MIN_READ_CHARS..=MAX_READ_CHARS`). When the first chunk alone is longer, it
/// is returned cut to `max_chars` characters with `truncated = true`, so the limit always
/// holds. Materials of hidden and removed courses → `NotFound`. For a course whose material text
/// is not readable (rule 8) no chunks are returned.
pub fn read_material(
    store: &Store,
    material_id: &str,
    from_chunk: u32,
    max_chars: usize,
) -> Result<MaterialText> {
    let not_found = || Error::NotFound(format!("material '{material_id}'"));
    let material = store.get_material(material_id)?.ok_or_else(not_found)?;
    // Before the course: a restore's end puts the student's settings back as it deletes this.
    if store.tombstone(&material.course_id)?.is_some() {
        return Err(not_found());
    }
    let course = store
        .get_course(&material.course_id)?
        .filter(|c| !c.hidden)
        .ok_or_else(not_found)?;
    let data = CourseData::load(store, &course)?;
    let ai_materials = course.ai_materials();
    let total_chunks = data.chunks_of(&material.id);
    let not_read = if total_chunks == 0 {
        coverage::read(store, &course.id)?.and_then(|record| record.why_no_text(&material.id))
    } else {
        None
    };
    let mut text = MaterialText {
        material: data.view(&material),
        course_code: course.code.clone(),
        ai_materials,
        chunks: Vec::new(),
        from_chunk,
        next_chunk: None,
        total_chunks,
        truncated: false,
        not_read,
    };
    if !ai_materials.is_readable() {
        return Ok(text);
    }

    let budget = max_chars.clamp(MIN_READ_CHARS, MAX_READ_CHARS);
    let mut used = 0usize;
    let mut next = from_chunk;
    'batches: loop {
        let batch = store.get_chunks(&material.id, next, Some(READ_BATCH))?;
        if batch.is_empty() {
            break;
        }
        for mut chunk in batch {
            let len = chunk.text.chars().count();
            if text.chunks.is_empty() && len > budget {
                chunk.text = truncate_chars(&chunk.text, budget).0;
                text.truncated = true;
            } else if used + len > budget {
                break 'batches;
            }
            used += chunk.text.chars().count();
            next = chunk.ord + 1;
            text.chunks.push(chunk);
            if text.truncated {
                break 'batches;
            }
        }
    }
    text.next_chunk = (next < total_chunks && !text.chunks.is_empty()).then_some(next);
    Ok(text)
}

/// The student's own full-text search (desktop app): every non-hidden course, whatever its
/// AI access. `course` (optional) is resolved with `Store::resolve_course`.
pub fn search(
    store: &Store,
    query: &str,
    course: Option<&str>,
    limit: u32,
) -> Result<Vec<SearchHit>> {
    let course_id = course
        .map(|c| store.resolve_course(c).map(|c| c.id))
        .transpose()?;
    store.search(query, course_id.as_deref(), limit)
}

/// Search for an AI client: only courses whose material text is readable (rule 8). With a
/// course filter on a non-readable course the hits are empty and `course_ai_materials` says
/// why; without a filter, non-readable courses are excluded inside the SQL and listed in
/// `excluded_courses`.
pub fn search_for_ai(
    store: &Store,
    query: &str,
    course: Option<&str>,
    limit: u32,
) -> Result<AiSearchResults> {
    if let Some(course) = course {
        let course = store.resolve_course(course)?;
        let state = course.ai_materials();
        let hits = if state.is_readable() {
            store.search_ai_readable(query, Some(&course.id), limit)?
        } else {
            Vec::new()
        };
        return Ok(AiSearchResults {
            hits,
            course_ai_materials: Some(state),
            excluded_courses: Vec::new(),
        });
    }
    let excluded_courses = store
        .list_courses(false)?
        .into_iter()
        .filter(|c| !c.ai_materials().is_readable())
        .map(|c| c.code.unwrap_or(c.name))
        .collect();
    Ok(AiSearchResults {
        hits: store.search_ai_readable(query, None, limit)?,
        course_ai_materials: None,
        excluded_courses,
    })
}

/// Sources with freshness verdicts, store counts and the latest successful sync.
pub fn sync_status(store: &Store, at: AsOf) -> Result<SyncStatus> {
    let auto_sync = auto_sync::auto_sync(store)?;
    let stale_before = at.now - auto_sync.stale_after();
    let light = auto_sync::light_sync(store)?;
    let reads = auto_sync::feed_reads(store)?;
    let sources: Vec<SourceStatus> = store
        .list_sources()?
        .into_iter()
        .map(|source| {
            let deadlines_synced_at = light.deadlines_synced_at(&source);
            // (A time after now tells nothing: the clock was set forward when it was recorded.
            // Each clock is checked before the newer of the two is taken.)
            let stale_at = |synced: Option<Timestamp>| synced.is_none_or(|at| at < stale_before);
            SourceStatus {
                stale: source.last_error.is_some()
                    || stale_at(auto_sync::known(source.last_synced_at, at.now)),
                deadlines_stale: stale_at(light.deadlines_synced_at_by(&source, at.now)),
                deadlines_synced_at,
                read_with_older_version: reads.says_read_with_older(&source),
                source,
            }
        })
        .collect();
    let last_synced_at = sources.iter().filter_map(|s| s.source.last_synced_at).max();
    let stale = sources.is_empty() || sources.iter().any(|s| s.stale);
    Ok(SyncStatus {
        counts: store.counts()?,
        sources,
        last_synced_at,
        stale,
        auto_sync,
        last_automatic_sync_at: auto_sync::attempts(store)?.last_ok_at,
    })
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// Chunks fetched per query by `read_material`.
const READ_BATCH: u32 = 64;

/// Everything one course view needs, loaded once.
/// One course's rows, loaded once for its views (and the calendar's candidates).
pub(crate) struct CourseData {
    pub(crate) modules: Vec<Module>,
    pub(crate) materials: Vec<Material>,
    /// Every event of the course (deadlines, class events), any date.
    pub(crate) events: Vec<Event>,
    pub(crate) term_data: CourseTermData,
    dates_confirmed: bool,
    /// The course the student's dates were copied from, while they are the copied ones
    /// (`COPIED_DATES_KEY`): its code or name, and whether it is hidden.
    copied_from: Option<(String, bool)>,
    module_names: HashMap<String, String>,
    module_weeks: HashMap<String, u32>,
    chunk_counts: HashMap<String, u32>,
    /// The course's accepted calendar (schema v4), the resolver's first anchor.
    calendar: Option<CalendarInForce>,
    /// What the Timeline tab says about calendars: in force (stale or not), proposed, none.
    calendar_status: CalendarStatus,
}

/// The course's calendar in force (accepted from its syllabus or saved with the dates form), as
/// the resolver reads it: `None` without one, and for a 0.1 override the v4 data step carried
/// over (`user_term_*` hold that one).
pub fn calendar_of(store: &Store, course_id: &str) -> Result<Option<CalendarInForce>> {
    Ok(calendar_in_force(store, course_id)?.0)
}

/// Whether the course's calendar in force may miss a reading week that the school has
/// (`CalendarInForce::may_miss_a_break`): the timeline says then that breaks aren't known.
pub fn calendar_may_miss_a_break(store: &Store, course: &Course, at: AsOf) -> Result<bool> {
    let data = CourseData::load(store, course)?;
    let Some(in_force) = data.calendar.as_ref() else {
        return Ok(false);
    };
    let lend = data.session_lend(store, course, at, true)?;
    let resolved = resolve_term(&data.input(course, at, lend.as_ref(), true));
    Ok(in_force.may_miss_a_break(resolved.institution.as_ref()))
}

/// The course's calendar in force and its status (§7.8: stale when a quote is gone from a
/// changed material; proposed when only proposals wait).
fn calendar_in_force(
    store: &Store,
    course_id: &str,
) -> Result<(Option<CalendarInForce>, CalendarStatus)> {
    let Some(row) = store.accepted_calendar(course_id)? else {
        let status = if store.calendar_proposals(course_id)?.is_empty() {
            CalendarStatus::NoCalendar
        } else {
            CalendarStatus::Proposed
        };
        return Ok((None, status));
    };
    // A 0.1 override carried over by the v4 data step: `user_term_*` still hold it, and the
    // resolver reads them as before (plausibility checks, a borrowed end).
    if row.fingerprint == MIGRATED_FINGERPRINT {
        return Ok((None, CalendarStatus::Accepted));
    }
    let stale = store.calendar_staleness(&row)?.stale;
    let copied = row.is_copy();
    let ai_label = row.provenance.as_ref().map(|p| AiLabel {
        backend_label: p.backend_label.clone(),
        model: p.model.clone(),
        created_at: row.created_at,
        on_device: p.on_device,
    });
    let status = if stale {
        CalendarStatus::AcceptedStale
    } else {
        CalendarStatus::Accepted
    };
    Ok((
        Some(CalendarInForce {
            calendar: row.calendar,
            origin: row.origin,
            ai_label,
            disagrees_with_notes: row.checks.disagrees_with_notes,
            not_shown: !row.checks.not_shown.is_empty(),
            stale,
            copied,
            saved: row.checks.saved,
            school_weeks_known: row.checks.school_weeks_known,
        }),
        status,
    ))
}

/// The courses whose student dates are confirmed (`CONFIRMED_DATES_KEY`). A value that
/// doesn't parse counts as none; a failed read is an error.
fn confirmed_courses(store: &Store) -> Result<BTreeSet<String>> {
    Ok(store
        .setting_or_absent::<BTreeSet<String>>(CONFIRMED_DATES_KEY)?
        .unwrap_or_default())
}

/// The courses whose student dates were copied from another course (`COPIED_DATES_KEY`): {course
/// id: from course id}. A value that doesn't parse counts as none; a failed read is an error.
fn copied_courses(store: &Store) -> Result<BTreeMap<String, String>> {
    Ok(store
        .setting_or_absent::<BTreeMap<String, String>>(COPIED_DATES_KEY)?
        .unwrap_or_default())
}

/// The course's session key (`same_session`), when it has one.
fn session_key(course: &Course, data: &CourseTermData) -> Option<SessionKey> {
    session_hint(course, data.institution.as_deref())?.key()
}

/// What `course` lends the other courses of its session, from its own rows with nothing lent to
/// it (`same_session::donor`; no chains).
#[allow(clippy::too_many_arguments)]
fn donor_of(
    course: &Course,
    term_data: &CourseTermData,
    dates_confirmed: bool,
    calendar: Option<&CalendarInForce>,
    modules: &[Module],
    materials: &[Material],
    events: &[Event],
    at: AsOf,
) -> Option<Donor> {
    let input = TermInput {
        fallback_tz: at.tz,
        course,
        data: term_data,
        dates_confirmed,
        calendar,
        modules,
        materials,
        events,
        today: at.today,
        institution: None,
        same_session: None,
        copied_from: None,
    };
    let resolved = resolve_term(&input);
    same_session::donor(&DonorInput {
        course,
        data: term_data,
        calendar,
        resolved: &resolved,
        modules,
        today: at.today,
    })
}

/// What the courses of each session lend, worked out once per call: every course whose session
/// key it shares with another course, and what it can lend from its own evidence.
pub struct SessionLends {
    /// Course id → its key and what it can lend.
    courses: HashMap<String, (SessionKey, Option<Donor>)>,
    /// Key → its course ids, in the store's order.
    by_key: HashMap<SessionKey, Vec<String>>,
    /// The reader shows hidden courses: a hidden lender may be named.
    show_hidden: bool,
}

impl SessionLends {
    fn new(show_hidden: bool) -> SessionLends {
        SessionLends {
            courses: HashMap::new(),
            by_key: HashMap::new(),
            show_hidden,
        }
    }

    fn add(&mut self, id: &str, key: SessionKey, donor: Option<Donor>) {
        self.by_key
            .entry(key.clone())
            .or_default()
            .push(id.to_string());
        self.courses.insert(id.to_string(), (key, donor));
    }

    /// From courses already loaded in full (`list_courses`).
    fn of(courses: &[(Course, CourseData)], at: AsOf, show_hidden: bool) -> SessionLends {
        let keys: Vec<Option<SessionKey>> = courses
            .iter()
            .map(|(course, data)| session_key(course, &data.term_data))
            .collect();
        let mut sizes: HashMap<&SessionKey, usize> = HashMap::new();
        for key in keys.iter().flatten() {
            *sizes.entry(key).or_default() += 1;
        }
        let mut lends = SessionLends::new(show_hidden);
        for ((course, data), key) in courses.iter().zip(&keys) {
            if let Some(key) = key
                && sizes.get(key).is_some_and(|n| *n > 1)
            {
                lends.add(&course.id, key.clone(), data.donor(course, at));
            }
        }
        lends
    }

    /// From the store: every session (`only`: that one) of two or more courses, each course
    /// loaded with what its offer needs (modules, materials and events; nothing else). Removed
    /// courses neither lend nor borrow.
    pub(crate) fn load(
        store: &Store,
        at: AsOf,
        show_hidden: bool,
        only: Option<&SessionKey>,
    ) -> Result<SessionLends> {
        let mut term_data = store.all_course_term_data()?;
        let confirmed = confirmed_courses(store)?;
        let mut keyed: Vec<(Course, CourseTermData, SessionKey)> = Vec::new();
        for course in store.list_courses(true)? {
            let data = term_data.remove(&course.id).unwrap_or_default();
            if let Some(key) = session_key(&course, &data)
                && only.is_none_or(|only| *only == key)
            {
                keyed.push((course, data, key));
            }
        }
        let mut sizes: HashMap<SessionKey, usize> = HashMap::new();
        for (_, _, key) in &keyed {
            *sizes.entry(key.clone()).or_default() += 1;
        }
        let mut lends = SessionLends::new(show_hidden);
        for (course, data, key) in keyed {
            if sizes.get(&key).is_none_or(|n| *n < 2) {
                continue;
            }
            let modules = store.list_modules(&course.id)?;
            let materials = store.list_materials(&course.id)?;
            let events = store.list_events(
                DateTime::<Utc>::MIN_UTC,
                DateTime::<Utc>::MAX_UTC,
                Some(&course.id),
            )?;
            // A calendar in force lends its own classes and exams (`user_term_*` only mirror
            // its span, the end of exams included).
            let (calendar, _) = calendar_in_force(store, &course.id)?;
            let donor = donor_of(
                &course,
                &data,
                confirmed.contains(&course.id),
                calendar.as_ref(),
                &modules,
                &materials,
                &events,
                at,
            );
            lends.add(&course.id, key, donor);
        }
        Ok(lends)
    }

    /// What the courses of `course`'s session lend, read from the store once for a reader of
    /// that course alone (empty when its code names no session). `show_hidden`: whether the
    /// reader may see a hidden lender's name.
    pub fn of_session(
        store: &Store,
        course: &Course,
        at: AsOf,
        show_hidden: bool,
    ) -> Result<SessionLends> {
        let term_data = store.course_term_data(&course.id)?.unwrap_or_default();
        match session_key(course, &term_data) {
            Some(key) => SessionLends::load(store, at, show_hidden, Some(&key)),
            None => Ok(SessionLends::new(show_hidden)),
        }
    }

    /// What the other courses of `course`'s session lend it.
    pub(crate) fn for_course(&self, course: &Course) -> Option<Lend> {
        let (key, own) = self.courses.get(&course.id)?;
        let others: Vec<Donor> = self
            .courses_of(key)
            .iter()
            .filter(|id| **id != course.id)
            .filter_map(|id| self.courses.get(id)?.1.clone())
            .collect();
        same_session::lend(&key.session, own.as_ref(), &others, self.show_hidden)
    }

    /// The ids of the courses with `key`, in the store's order.
    fn courses_of(&self, key: &SessionKey) -> &[String] {
        self.by_key.get(key).map_or(&[], Vec::as_slice)
    }
}

impl CourseData {
    pub(crate) fn load(store: &Store, course: &Course) -> Result<Self> {
        let term_data = store.course_term_data(&course.id)?.unwrap_or_default();
        Self::load_with(
            store,
            course,
            term_data,
            &confirmed_courses(store)?,
            &copied_courses(store)?,
        )
    }

    fn load_with(
        store: &Store,
        course: &Course,
        term_data: CourseTermData,
        confirmed: &BTreeSet<String>,
        copied: &BTreeMap<String, String>,
    ) -> Result<Self> {
        let copied_from = match copied.get(&course.id) {
            Some(from) => store
                .get_course(from)?
                .map(|from| (same_session::course_label(&from), from.hidden)),
            None => None,
        };
        let modules = store.list_modules(&course.id)?;
        let module_names = modules
            .iter()
            .map(|m| (m.id.clone(), m.name.clone()))
            .collect();
        let module_weeks = modules
            .iter()
            .filter_map(|m| Some((m.id.clone(), m.week_hint?)))
            .collect();
        let (calendar, calendar_status) = calendar_in_force(store, &course.id)?;
        Ok(CourseData {
            calendar,
            calendar_status,
            materials: store.list_materials(&course.id)?,
            events: store.list_events(
                DateTime::<Utc>::MIN_UTC,
                DateTime::<Utc>::MAX_UTC,
                Some(&course.id),
            )?,
            dates_confirmed: confirmed.contains(&course.id),
            copied_from,
            term_data,
            chunk_counts: store.material_chunk_counts(&course.id)?,
            modules,
            module_names,
            module_weeks,
        })
    }

    /// What the other courses of this course's session lend it, read from the store for its
    /// session alone. `show_hidden`: whether the reader may see a hidden lender's name.
    pub(crate) fn session_lend(
        &self,
        store: &Store,
        course: &Course,
        at: AsOf,
        show_hidden: bool,
    ) -> Result<Option<Lend>> {
        let Some(key) = session_key(course, &self.term_data) else {
            return Ok(None);
        };
        Ok(SessionLends::load(store, at, show_hidden, Some(&key))?.for_course(course))
    }

    fn input<'a>(
        &'a self,
        course: &'a Course,
        at: AsOf,
        lend: Option<&'a Lend>,
        show_hidden: bool,
    ) -> TermInput<'a> {
        TermInput {
            fallback_tz: at.tz,
            course,
            data: &self.term_data,
            dates_confirmed: self.dates_confirmed,
            calendar: self.calendar.as_ref(),
            modules: &self.modules,
            materials: &self.materials,
            events: &self.events,
            today: at.today,
            institution: None,
            same_session: lend,
            // A hidden course isn't named to a reader that never shows one.
            copied_from: self
                .copied_from
                .as_ref()
                .filter(|(_, hidden)| show_hidden || !hidden)
                .map(|(label, _)| label.as_str()),
        }
    }

    /// The resolved dates, the timeline and the lifecycle, as every view shows them, with what
    /// the other courses of the session lend (`session_lend`, or `SessionLends` for many
    /// courses). A course that is over, inactive or hasn't started (by its lifecycle) has no
    /// current week, no default week and no current modules, whatever the week signals say
    /// (design §8.2, D43): without usable dates, the week number of a material posted years ago
    /// would otherwise stay "the current week". The signals stay in the evidence, and "I'm
    /// still taking this" (a Current lifecycle) brings the week back.
    pub(crate) fn state(
        &self,
        course: &Course,
        at: AsOf,
        lend: Option<&Lend>,
        show_hidden: bool,
    ) -> (ResolvedTerm, CourseTimeline, CourseLifecycle) {
        let (resolved, mut timeline) = self.timeline(course, at, lend, show_hidden);
        // The lifecycle reads the phase and the dates, never the week.
        let lifecycle = self.lifecycle(course, &resolved, &timeline, at);
        if has_no_current_week(&timeline, &lifecycle) {
            timeline.current_week = None;
            timeline.default_week = None;
            timeline.current_module_ids.clear();
            timeline.confidence = Confidence::Low;
        }
        (resolved, timeline, lifecycle)
    }

    /// The resolved dates and the timeline (`term::resolve_term`, `timeline::infer_timeline`),
    /// before the lifecycle is applied: views use `state`.
    pub(crate) fn timeline(
        &self,
        course: &Course,
        at: AsOf,
        lend: Option<&Lend>,
        show_hidden: bool,
    ) -> (ResolvedTerm, CourseTimeline) {
        let input = self.input(course, at, lend, show_hidden);
        let resolved = resolve_term(&input);
        let mut timeline = timeline::infer_timeline(&input, &resolved);
        timeline.calendar = self.calendar_status;
        (resolved, timeline)
    }

    /// What this course lends the other courses of its session.
    fn donor(&self, course: &Course, at: AsOf) -> Option<Donor> {
        donor_of(
            course,
            &self.term_data,
            self.dates_confirmed,
            self.calendar.as_ref(),
            &self.modules,
            &self.materials,
            &self.events,
            at,
        )
    }

    pub(crate) fn chunks_of(&self, material_id: &str) -> u32 {
        self.chunk_counts.get(material_id).copied().unwrap_or(0)
    }

    /// The course's lifecycle (`lifecycle::course_lifecycle`).
    fn lifecycle(
        &self,
        course: &Course,
        resolved: &ResolvedTerm,
        timeline: &CourseTimeline,
        at: AsOf,
    ) -> CourseLifecycle {
        lifecycle::course_lifecycle(&LifecycleInput {
            course,
            data: &self.term_data,
            resolved,
            timeline,
            events: &self.events,
            today: at.today,
        })
    }

    /// Teaching week of a material per the `week_materials` membership rule: its own week
    /// number, its module's, else the teaching week it was published in by the resolved dates (in
    /// a break, the week before it).
    pub(crate) fn week_of(&self, resolved: &ResolvedTerm, material: &Material) -> Option<u32> {
        material
            .week_hint
            .or_else(|| self.module_weeks.get(material.module_id.as_ref()?).copied())
            .or_else(|| {
                let published = course_date(material.published_at?, resolved.tz);
                materials_week_on(&resolved.resolution, published)
            })
    }

    pub(crate) fn view(&self, material: &Material) -> MaterialView {
        let chunk_count = self.chunks_of(&material.id);
        MaterialView {
            id: material.id.clone(),
            course_id: material.course_id.clone(),
            title: material.title.clone(),
            kind: material.kind,
            module_id: material.module_id.clone(),
            module_name: material
                .module_id
                .as_ref()
                .and_then(|id| self.module_names.get(id).cloned()),
            week_hint: material.week_hint,
            published_at: material.published_at,
            url: material.url.clone(),
            text_status: material.text_status,
            text_error: material.text_error.clone(),
            download_blocked: material.download_blocked,
            chunk_count,
            text_problem: TextProblem::of(material, chunk_count),
        }
    }
}

/// Source labels and sync times by source id, with what the light automatic syncs left.
struct SourceIndex {
    sources: HashMap<String, SourceRecord>,
    light: LightSync,
}

/// A course's source and how fresh the course's data is.
struct SourceInfo {
    label: String,
    last_synced_at: Option<Timestamp>,
    deadlines_synced_at: Option<Timestamp>,
    structure_pending: bool,
}

impl SourceIndex {
    fn load(store: &Store) -> Result<Self> {
        Ok(SourceIndex {
            sources: store
                .list_sources()?
                .into_iter()
                .map(|s| (s.id.clone(), s))
                .collect(),
            light: auto_sync::light_sync(store)?,
        })
    }

    fn info(&self, course: &Course) -> SourceInfo {
        let structure_pending = self.light.structure_pending.contains(&course.id);
        match self.sources.get(&course.source_id) {
            Some(source) => SourceInfo {
                label: source.label.clone(),
                last_synced_at: source.last_synced_at,
                deadlines_synced_at: self.light.deadlines_synced_at(source),
                structure_pending,
            },
            None => SourceInfo {
                label: course.source_id.clone(),
                last_synced_at: None,
                deadlines_synced_at: None,
                structure_pending,
            },
        }
    }
}

fn deadline(event: &Event, course: Option<&Course>, marks: &HashMap<String, DoneMark>) -> Deadline {
    Deadline {
        event: event.clone(),
        course_code: course.and_then(|c| c.code.clone()),
        course_name: course.map(|c| c.name.clone()),
        done: marks.get(&event.id).copied(),
    }
}

/// `n` days as a duration (u32 days always fit).
fn days(n: u32) -> TimeDelta {
    TimeDelta::days(i64::from(n))
}

/// `now - n days`, saturating at the smallest representable instant (the store clamps
/// out-of-range bounds, so huge windows simply mean "everything").
fn sub_days(now: Timestamp, n: u32) -> Timestamp {
    now.checked_sub_signed(days(n))
        .unwrap_or(DateTime::<Utc>::MIN_UTC)
}

fn count_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// First `max_chars` characters of `text` (never splits a UTF-8 character) and whether
/// anything was cut.
fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    match text.char_indices().nth(max_chars) {
        Some((byte, _)) => (text[..byte].to_string(), true),
        None => (text.to_string(), false),
    }
}

/// The note of a course whose lifecycle leaves it without a current week (`OutsideTerm`).
fn no_current_week_note() -> String {
    format!(
        "The course is over, inactive or hasn't started, so it has no current week; showing \
         materials published in the last {RECENT_DAYS} days."
    )
}

/// The note of a course whose folder is missing, whatever week was asked for.
fn folder_not_found_note() -> String {
    "The course's folder can't be found right now, so its materials aren't here. That doesn't \
     mean that the course is over."
        .to_string()
}

/// English text for `WeekMaterials.note` (UIs localise from `note_kind`).
fn week_note_text(kind: WeekNoteKind, week: Option<u32>) -> String {
    match kind {
        WeekNoteKind::CurrentWeekUnknown => format!(
            "The current week could not be determined; showing materials published in the last {RECENT_DAYS} days."
        ),
        WeekNoteKind::OutsideTerm => match week {
            Some(n) => format!("Today is outside the course's term; showing week {n}."),
            None => "Today is outside the course's term.".to_string(),
        },
        WeekNoteKind::NoMaterialsThisWeek => match week {
            Some(n) => format!("No modules or materials are assigned to week {n}."),
            None => "No modules or materials found.".to_string(),
        },
        WeekNoteKind::ExamPeriod => format!(
            "The course is in its exam period; showing materials published in the last {RECENT_DAYS} days."
        ),
        WeekNoteKind::Break => match week {
            Some(n) => format!("The course is on a break; showing week {n}."),
            None => "The course is on a break.".to_string(),
        },
    }
}
