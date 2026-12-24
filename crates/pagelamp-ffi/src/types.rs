//! UniFFI mirrors of every facade type the Swift app sees.
//!
//! `#[uniffi::remote(..)]` mirrors restate the real definitions from `pagelamp-app` /
//! `pagelamp-core` (which do not depend on UniFFI). The generated converters construct and
//! destructure the real types field by field and match every enum variant, so a mirror that
//! drifts from the facade (a field or variant added, removed, renamed or retyped) is a
//! compile error in this crate. `tests::every_schema_type_is_mirrored` additionally fails
//! when the facade's JSON Schema (`pagelamp schema`) gains a type nobody mirrored yet.
//!
//! Types UniFFI cannot carry become custom types (Swift sees the builtin on the right):
//!
//! | Rust (facade)                 | alias here   | Swift                  |
//! |-------------------------------|--------------|------------------------|
//! | `chrono::DateTime<Utc>`       | `Timestamp`  | `Date`                 |
//! | `chrono::NaiveDate`           | `IsoDate`    | `String`, "YYYY-MM-DD" |
//! | `serde_json::Value`           | `JsonString` | `String` (JSON text)   |
//! | `BTreeMap<String, String>`    | `EnvMap`     | `[String: String]`     |
//!
//! `PathBuf`/`&Path` never cross the boundary as such: the exported methods take and return
//! `String`s (see `lib.rs`).

use std::collections::{BTreeMap, HashMap};
use std::time::SystemTime;

use pagelamp_app::ai::{
    AdminVisibility, AiBackendStatus, AiDoctor, AiProviderCheck, AiStatus, BackendKind,
    BackendProblem, BackendRef, BackendState, BudgetStatus, ChatGptPlanType, CodexLogin,
    CodexLoginMethod, CodexLoginState, CodexOutdatedAction, CodexRuntime, CodexRuntimeState,
    CodexSource, CodexStatus, CostBasis, CostEstimate, CostKind, DisclosureFacts, EstimateRequest,
    FeatureRouting, GenEvent, GenNoticeCode, GenStage, GenerationMeta, HeldCourse, LocalServer,
    LocalServerKind, LoginEvent, ModeAUsage, ModelChoice, ModelInfo, ModelProviderRecord,
    PlanLimits, PlanWarning, PlanWarningCode, ProbeReport, ProviderPreset, ProviderWire, Recipient,
    RemoveAiDataReport, RetentionFact, RuntimeEvent, SentData, StructuredOutputTier,
    StudyPlanRequest, SystemCodex, TokenUsage, TrainingFact, UsageRow, UsageSummary,
};
use pagelamp_app::ai::{
    Citation, ExplainOptions, ExplanationMaterial, ExplanationParagraph, ExplanationSection,
    NoteFocus, OutputLanguage, WeeklyExplanation, WeeklyNote, WeeklyNoteOptions,
    WeeklyNoteSettings,
};
use pagelamp_app::diagnostics::{
    CrashReport, DoctorReport, DoctorSource, ExtractWorkerCheck, ExtractWorkerStatus,
    McpClientPresence, ProcessKind, UnreadableFiles,
};
use pagelamp_app::{
    Activity, ActivityItem, ActivityKind, AppErrorKind, AppStatus, ApplyDatesReport,
    ApplySkipReason, AutoSync, AutoSyncTrigger, BackupInfo, BreakInput, CalendarBatchEvent,
    CalendarExport, CalendarExportOptions, CalendarRunOutcome, CourseCalendarView,
    CourseDatesInput, CourseLifecycleEntry, DatesFormBreak, DatesFormDoubt, DatesFormFields,
    DatesFormHalfBreak, DatesFormOthers, DatesFormPlan, DatesFormProblem, DatesFormProposal,
    DatesFormStatus, DayOfWeek, FolderOutcome, GivenDates, InstallKind, LifecycleSummary,
    LocalFileUse, LostAfterPurge, McpClient, McpClientConfig, McpLaunch, McpNoteCode,
    ProposalAnswer, ProposalCard, ProposalNotice, ProposalOption, ProposalPreview,
    ProposalQuestion, PurgeReport, ReadCalendarOptions, Reminder, ReminderKind, ReminderSettings,
    RemovalPreview, RemovalPreviewItem, RemovalReason, RemovalReport, RemoveOptions, RemovedCourse,
    ReplacedDates, RestoreFailure, RestoreOutcome, SegmentInput, SessionCourse, SessionCourses,
    SkippedCourse, SourceFolder, SourceRemoval, SourceRemovalPreview, SourceSyncResult,
    StartupTasks, SyllabusOffer, SyncDue, SyncEvent, SyncPrefs, SyncRequest, SyncSummary,
    TemporaryLocation, TombstoneState, UpdateChannel, UpdateCheckOutcome, UpdateCheckRecord,
    UpdatePrefs, WhatsNew, WhatsNewTopic,
};
use pagelamp_core::ai::{AiFeature, BlockReason, Effort, MaterialSharing, ModelErrorKind};
use pagelamp_core::ai_gate::{ContextCourse, ContextSummary, LeftOutMaterial, LeftOutReason};
use pagelamp_core::calendar::assemble::{
    AlternativeDate, CalendarChange, CalendarConflict, ChangeCode, ConflictCode, DateKind,
    ProposedDate,
};
use pagelamp_core::calendar::candidates::{CalendarCandidate, CandidateLeftOut, CandidateReason};
use pagelamp_core::calendar::proof::{NotShown, NotShownCode};
use pagelamp_core::calendar::proposal::{AcceptedCalendar, CalendarProposal};
use pagelamp_core::calendar::validate::{DateEvidence, DropCount, DropReason};
use pagelamp_core::calendar::{CalendarWeek, CourseCalendar};
use pagelamp_core::coverage::{
    CourseHomeKind, CourseHomeState, CoverageArea, CoverageCounts, CoverageListState,
    CoverageReason, CoverageView, MaterialRef, NotReadable,
};
use pagelamp_core::model::{
    AiLabel, AiMaterialsState, AiPolicy, BreakKind, CalendarBreak, CalendarOrigin, CalendarStatus,
    Confidence, Course, CourseGroup, CourseLifecycle, CoursePhase, CourseTimeline, DateSpan,
    DoneBy, DoneMark, DownloadBlock, Event, EventKind, EvidenceCode, EvidenceItem, EvidenceParam,
    EvidenceSignal, LifecycleState, MaterialKind, Module, PlanOrigin, RejectReason, RejectedDates,
    SearchHit, SnoozeKind, SourceErrorKind, SourceKind, SourceRecord, StoreCounts, StoredStudyPlan,
    StudyPlan, StudyPlanItem, TeachingSegment, TermAnchorSource, TermResolution, TermSource,
    TextErrorKind, TextStatus,
};
use pagelamp_core::planner::{PlanDeadline, UnscheduledReason, UnscheduledTask};
use pagelamp_core::source::{CourseSyncSummary, SyncStage};
use pagelamp_core::views::{
    CourseCounts, CourseOverview, CourseSummary, Deadline, DeadlinePlace, DeadlinePlaces,
    DigestCourse, DigestPlan, ExamAhead, ExamAheadKind, ExamAheadState, KeptDeadline, MaterialView,
    TextProblem, WeekMaterials, WeekNoteKind, WeeklyDigest,
};

use crate::PageLampError;

// ---------------------------------------------------------------------------------------------
// Custom types
// ---------------------------------------------------------------------------------------------

/// A point in time (UTC). Swift: `Date`.
pub type Timestamp = chrono::DateTime<chrono::Utc>;
uniffi::custom_type!(Timestamp, SystemTime, {
    remote,
    lower: |time| SystemTime::from(time),
    try_lift: |time| Ok(Timestamp::from(time)),
});

/// A calendar date without a time zone. Swift: `String`, always "YYYY-MM-DD".
pub type IsoDate = chrono::NaiveDate;
uniffi::custom_type!(IsoDate, String, {
    remote,
    lower: |date| iso_date_to_string(date),
    try_lift: |text| Ok(iso_date_from_string(&text)?),
});

/// Free-form JSON (`SourceRecord.config`). Swift: `String` holding JSON text.
pub type JsonString = serde_json::Value;
uniffi::custom_type!(JsonString, String, {
    remote,
    lower: |value| value.to_string(),
    try_lift: |text| Ok(json_from_string(&text)?),
});

/// Environment variables (`McpLaunch.env`). Swift: `[String: String]`. UniFFI has no ordered
/// map; the order of environment variables carries no meaning.
pub type EnvMap = BTreeMap<String, String>;
uniffi::custom_type!(EnvMap, HashMap<String, String>, {
    remote,
    lower: |map| map.into_iter().collect(),
    try_lift: |map| Ok(map.into_iter().collect()),
});

/// Times by source id (`AppStatus.deadlines_synced_at`). Swift: `[String: Date]`.
pub type SyncTimes = BTreeMap<String, Timestamp>;
uniffi::custom_type!(SyncTimes, HashMap<String, Timestamp>, {
    remote,
    lower: |map| map.into_iter().collect(),
    try_lift: |map| Ok(map.into_iter().collect()),
});

/// "YYYY-MM-DD".
pub(crate) fn iso_date_to_string(date: IsoDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

/// Parses exactly "YYYY-MM-DD" (surrounding whitespace ignored); anything else is `Invalid`,
/// so a bad date from Swift throws `PageLampError.invalid`, not an internal error.
pub(crate) fn iso_date_from_string(text: &str) -> Result<IsoDate, PageLampError> {
    let trimmed = text.trim();
    let shaped = trimmed.len() == 10
        && trimmed.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    shaped
        .then(|| IsoDate::parse_from_str(trimmed, "%Y-%m-%d").ok())
        .flatten()
        .ok_or_else(|| PageLampError::Invalid {
            message: format!("'{text}' is not a date (expected YYYY-MM-DD)"),
            folders: Vec::new(),
        })
}

pub(crate) fn json_from_string(text: &str) -> Result<JsonString, PageLampError> {
    serde_json::from_str(text).map_err(|err| PageLampError::Invalid {
        message: format!("not valid JSON: {err}"),
        folders: Vec::new(),
    })
}

// ---------------------------------------------------------------------------------------------
// pagelamp-core: model
// ---------------------------------------------------------------------------------------------

#[uniffi::remote(Enum)]
pub enum SourceKind {
    Canvas,
    Folder,
    Ical,
}

/// Why a source's last sync failed; UIs branch on this, never on the message.
#[uniffi::remote(Enum)]
pub enum SourceErrorKind {
    AuthExpiredOrRevoked,
    Network,
    NotFound,
    RateLimited,
    Other,
}

/// A configured source. `config` is JSON text: Canvas `{base_url, account_name}`, folder
/// `{path, term_start?}`, iCal `{}`.
#[uniffi::remote(Record)]
pub struct SourceRecord {
    pub id: String,
    pub kind: SourceKind,
    pub label: String,
    pub config: JsonString,
    pub last_synced_at: Option<Timestamp>,
    pub last_error: Option<String>,
    pub last_error_kind: Option<SourceErrorKind>,
}

#[uniffi::remote(Enum)]
pub enum AiPolicy {
    Unknown,
    Prohibited,
    LearningAid,
    AllowedWithCitation,
    Unrestricted,
}

#[uniffi::remote(Record)]
pub struct Course {
    pub id: String,
    pub source_id: String,
    pub external_id: String,
    pub code: Option<String>,
    pub name: String,
    pub term_start: Option<IsoDate>,
    pub term_end: Option<IsoDate>,
    pub term_source: TermSource,
    pub url: Option<String>,
    pub ai_policy: AiPolicy,
    pub ai_policy_note: Option<String>,
    pub ai_access: bool,
    pub material_sharing: MaterialSharing,
    pub hidden: bool,
    pub enrollment_active: bool,
    pub updated_at: Timestamp,
}

#[uniffi::remote(Enum)]
pub enum TermSource {
    User,
    Synced,
    None,
}

#[uniffi::remote(Enum)]
pub enum AiMaterialsState {
    Readable,
    TurnedOff,
    WithheldByPolicy,
}

#[uniffi::remote(Record)]
pub struct Module {
    pub id: String,
    pub course_id: String,
    pub name: String,
    pub position: Option<i64>,
    pub unlock_at: Option<Timestamp>,
    pub week_hint: Option<u32>,
}

#[uniffi::remote(Enum)]
pub enum MaterialKind {
    File,
    Page,
    Announcement,
    Syllabus,
    ExternalLink,
}

#[uniffi::remote(Enum)]
pub enum TextStatus {
    Pending,
    Ok,
    Unsupported,
    NotDownloaded,
    Error,
}

#[uniffi::remote(Enum)]
pub enum DownloadBlock {
    Locked,
    TooLarge,
}

/// Why the extraction worker could not read a file.
#[uniffi::remote(Enum)]
pub enum TextErrorKind {
    TimedOut,
    CpuLimit,
    MemoryLimit,
    Crashed,
    BadOutput,
    SpawnFailed,
    ProtocolMismatch,
}

#[uniffi::remote(Enum)]
pub enum EventKind {
    AssignmentDue,
    QuizDue,
    Exam,
    ClassEvent,
    PlannerItem,
    Other,
}

/// `course_hint` is what a calendar feed calls the course: never shown, only given back
/// (`is_listed_deadline`).
#[uniffi::remote(Record)]
pub struct Event {
    pub id: String,
    pub source_id: String,
    pub course_id: Option<String>,
    pub kind: EventKind,
    pub title: String,
    pub starts_at: Option<Timestamp>,
    pub ends_at: Option<Timestamp>,
    pub due_at: Option<Timestamp>,
    pub url: Option<String>,
    pub updated_at: Timestamp,
    pub course_hint: Option<String>,
}

#[uniffi::remote(Record)]
pub struct SearchHit {
    pub material_id: String,
    pub material_title: String,
    pub course_id: String,
    pub course_code: Option<String>,
    pub chunk_ord: u32,
    pub locator: Option<String>,
    pub snippet: String,
    pub url: Option<String>,
    pub week_hint: Option<u32>,
    pub score: f64,
}

#[uniffi::remote(Enum)]
pub enum Confidence {
    High,
    Medium,
    Low,
}

#[uniffi::remote(Record)]
pub struct CourseTimeline {
    pub as_of: IsoDate,
    pub current_week: Option<u32>,
    pub confidence: Confidence,
    pub evidence: Vec<String>,
    pub current_module_ids: Vec<String>,
    pub outside_term: bool,
    pub phase: CoursePhase,
    pub phase_confidence: Confidence,
    pub starts_on: Option<IsoDate>,
    pub default_week: Option<u32>,
    pub break_after_week: Option<u32>,
    pub last_teaching_week: Option<u32>,
    pub current_break_kind: Option<BreakKind>,
    pub notes_week: Option<u32>,
    pub term: TermResolution,
    pub calendar: CalendarStatus,
    pub evidence_items: Vec<EvidenceItem>,
}

// ----- course calendar (pagelamp-core term) -----

#[uniffi::remote(Enum)]
pub enum CoursePhase {
    NotStarted,
    Teaching,
    Break,
    ExamPeriod,
    Ended,
    Unknown,
}

#[uniffi::remote(Enum)]
pub enum TermAnchorSource {
    StudentConfirmed,
    LmsCourseDates,
    LmsTerm,
    FolderConfig,
    InstitutionCalendar,
    SameSession,
    PublishedWeekLabels,
    NoAnchor,
}

#[uniffi::remote(Enum)]
pub enum RejectReason {
    LongerThanTeachingTerm,
    ShorterThanTeachingTerm,
    StartsLongBeforeActivity,
    StartsBeforeSessionWindow,
    EndOutsideSessionWindow,
    EndsSoonAfterStart,
    StartsAfterEnd,
    ConflictsWithStrongerSource,
}

#[uniffi::remote(Record)]
pub struct RejectedDates {
    pub source: TermAnchorSource,
    pub start: Option<IsoDate>,
    pub end: Option<IsoDate>,
    pub reason: RejectReason,
    pub end_only: bool,
}

#[uniffi::remote(Enum)]
pub enum BreakKind {
    ReadingWeek,
    Holiday,
    WinterBreak,
    Other,
}

#[uniffi::remote(Enum)]
pub enum CalendarOrigin {
    User,
    Legacy,
    Scan,
    Ai,
    AiApp,
    Restored,
}

#[uniffi::remote(Record)]
pub struct AiLabel {
    pub backend_label: String,
    pub model: String,
    pub created_at: Timestamp,
    #[uniffi(default)]
    pub on_device: bool,
}

#[uniffi::remote(Record)]
pub struct TeachingSegment {
    pub first_class: IsoDate,
    pub last_class: Option<IsoDate>,
    pub first_week_number: u32,
}

#[uniffi::remote(Record)]
pub struct DateSpan {
    pub start: IsoDate,
    pub end: IsoDate,
}

#[uniffi::remote(Record)]
pub struct CalendarBreak {
    pub kind: BreakKind,
    pub span: DateSpan,
    pub numbered: bool,
    pub label: String,
}

#[uniffi::remote(Enum)]
pub enum CalendarStatus {
    NoCalendar,
    Proposed,
    Accepted,
    AcceptedStale,
}

#[uniffi::remote(Record)]
pub struct TermResolution {
    pub week_one_monday: Option<IsoDate>,
    pub teaching: Vec<TeachingSegment>,
    pub breaks: Vec<CalendarBreak>,
    pub exams_end: Option<IsoDate>,
    #[uniffi(default = None)]
    pub final_exam_on: Option<IsoDate>,
    pub anchor: TermAnchorSource,
    pub anchor_confidence: Confidence,
    pub anchor_origin: Option<CalendarOrigin>,
    pub ai_label: Option<AiLabel>,
    pub outer_frame: Option<DateSpan>,
    pub not_used: Vec<RejectedDates>,
    pub student_start: Option<IsoDate>,
    pub student_end: Option<IsoDate>,
    #[uniffi(default = true)]
    pub student_dates_confirmed: bool,
    #[uniffi(default = false)]
    pub own_calendar: bool,
    #[uniffi(default = false)]
    pub copied_calendar: bool,
}

#[uniffi::remote(Record)]
pub struct EvidenceParam {
    pub key: String,
    pub value: String,
}

#[uniffi::remote(Record)]
pub struct EvidenceItem {
    pub code: String,
    pub params: Vec<EvidenceParam>,
}

/// Every `EvidenceItem.code` (the item carries the code as a string; this enum lets Swift check
/// its translations are complete).
#[uniffi::remote(Enum)]
pub enum EvidenceCode {
    StudentDates,
    LegacyDates,
    StudentEndUsed,
    FirstHalfEnd,
    LastClassFrom,
    StartInBreak,
    LmsCourseDates,
    LmsTermDates,
    FolderDates,
    InstitutionCalendar,
    InstitutionBreaks,
    SameSessionAnchor,
    SameSessionUnlocks,
    DatesCopiedFrom,
    WeekLabelsFit,
    NoCourseDates,
    TermLooksLikeEnrollmentWindow,
    DatesNotUsed,
    EndNotUsed,
    DatesAgree,
    SameSessionDisagrees,
    SameSessionSplit,
    SameSessionUnlent,
    PostedAfterEnd,
    DatesMayBeWrong,
    SessionWindow,
    InstitutionCalendarMissing,
    WeekFromDates,
    WeekFromSecondHalf,
    WeekFromModuleUnlock,
    WeekFromRecentMaterials,
    WeekFromLatestMaterial,
    SignalAgrees,
    SignalDisagrees,
    ModulesReleasedTogether,
    UnlockTooOld,
    UnlockWithoutWeek,
    BulkPublish,
    NotesAhead,
    CalendarDisagreesWithNotes,
    NumberingOffset,
    BreakNumbered,
    SecondHalfNumbering,
    FirstWeekNumbered,
    BreaksUnknown,
    NoWeekSignal,
    StartsOn,
    InBreak,
    NoClassToday,
    ExamPeriod,
    ExamPeriodEstimated,
    EndedOn,
    StartTooOld,
    KeptCurrent,
    LmsConcluded,
    LmsCompleted,
    NoLongerListed,
    FolderNotFound,
    ExamsOver,
    ClassesEnded,
    CourseEndPassed,
    DatesEnded,
    StaysUntil,
    TermEndPassed,
    SessionEnded,
    QuietSince,
    NoActivity,
    RecentActivity,
    NextEvent,
    SessionStarts,
    NoDatesInactive,
    MayHaveEnded,
    RemovalSnoozed,
    RemovalKept,
}

#[uniffi::remote(Enum)]
pub enum EvidenceSignal {
    ModuleUnlock,
    Dates,
    RecentMaterials,
    LatestMaterial,
}

// ----- course lifecycle (pagelamp-core lifecycle) -----

#[uniffi::remote(Enum)]
pub enum LifecycleState {
    Upcoming,
    Current,
    Finishing,
    Ended,
    Inactive,
    Unknown,
}

#[uniffi::remote(Enum)]
pub enum CourseGroup {
    Current,
    Upcoming,
    Past,
}

#[uniffi::remote(Enum)]
pub enum SnoozeKind {
    NotNow,
    Keep,
}

#[uniffi::remote(Record)]
pub struct CourseLifecycle {
    pub state: LifecycleState,
    pub group: CourseGroup,
    pub confidence: Confidence,
    pub since: Option<IsoDate>,
    pub starts_on: Option<IsoDate>,
    pub last_activity: Option<IsoDate>,
    pub next_event: Option<IsoDate>,
    pub evidence_items: Vec<EvidenceItem>,
    pub suggest_removal: bool,
    pub kept_current_until: Option<IsoDate>,
    #[uniffi(default)]
    pub is_active: bool,
}

#[uniffi::remote(Record)]
pub struct StoreCounts {
    pub courses: u32,
    pub hidden_courses: u32,
    pub modules: u32,
    pub materials: u32,
    pub indexed_materials: u32,
    pub chunks: u32,
    pub events: u32,
    pub study_plans: u32,
    #[uniffi(default)]
    pub removed_courses: u32,
}

#[uniffi::remote(Record)]
pub struct StudyPlanItem {
    pub date: IsoDate,
    pub course_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub material_ids: Vec<String>,
    pub minutes: Option<u32>,
    pub done: bool,
}

#[uniffi::remote(Record)]
pub struct StudyPlan {
    pub horizon_start: IsoDate,
    pub horizon_end: IsoDate,
    pub items: Vec<StudyPlanItem>,
    pub notes: Option<String>,
}

#[uniffi::remote(Enum)]
pub enum PlanOrigin {
    AiApp,
    PageLamp,
}

#[uniffi::remote(Record)]
pub struct StoredStudyPlan {
    pub id: i64,
    pub created_at: Timestamp,
    pub plan: StudyPlan,
    pub origin: PlanOrigin,
    #[uniffi(default)]
    pub generation_id: Option<String>,
    #[uniffi(default)]
    pub ai_label: Option<AiLabel>,
}

// ---------------------------------------------------------------------------------------------
// pagelamp-core: views and source
// ---------------------------------------------------------------------------------------------

/// Who says a deadline is done: the student, or its course's site, and how.
#[uniffi::remote(Enum)]
pub enum DoneBy {
    Student,
    Submitted,
    Excused,
    MarkedComplete,
}

/// A deadline that is done; `at` only for the student's own tick.
#[uniffi::remote(Record)]
pub struct DoneMark {
    pub by: DoneBy,
    #[uniffi(default = None)]
    pub at: Option<Timestamp>,
}

/// A deadline: the event (flattened in JSON, nested here) plus its course's code and name, and
/// whether it is done (absent: open).
#[uniffi::remote(Record)]
pub struct Deadline {
    pub event: Event,
    pub course_code: Option<String>,
    pub course_name: Option<String>,
    #[uniffi(default = None)]
    pub done: Option<DoneMark>,
}

/// A row the student ticked or unticked in the list that is open, and whether it stood among the
/// done ones before: it keeps that place until the list is opened again.
#[uniffi::remote(Record)]
pub struct KeptDeadline {
    pub event_id: String,
    pub done: bool,
}

/// What a list needs to know of one row (`place_deadlines`).
#[uniffi::remote(Record)]
pub struct DeadlinePlace {
    /// When it is due, or an event starts; nil: undated, in no list.
    pub at: Option<Timestamp>,
    /// Calendar days from today to that day: 0 today, 1 tomorrow, -1 yesterday.
    pub day: Option<i64>,
    /// It can be ticked: work that is due, an exam or a to-do, no class and no other event.
    pub can_be_done: bool,
    /// Work is over from the next day on (due earlier today it is still to do), a class once it
    /// has begun.
    pub over: bool,
    /// It stands among the done ones (a row ticked just now: where it stood before).
    pub shown_done: bool,
}

/// Where a list puts its rows: one place for each row in the order given, and the lists of the
/// Deadlines page as positions in the rows.
#[uniffi::remote(Record)]
pub struct DeadlinePlaces {
    pub rows: Vec<DeadlinePlace>,
    /// Open, from the start of today on, soonest first.
    pub open: Vec<u32>,
    /// Due before today and still open, latest first.
    pub past: Vec<u32>,
    /// Done, latest first, whenever it was due.
    pub done: Vec<u32>,
    /// How many are still to do, from the start of today on (one ticked just now doesn't count).
    pub to_do: u32,
}

/// What a row of exams ahead is.
#[uniffi::remote(Enum)]
pub enum ExamAheadKind {
    FinalExam,
    ExamPeriod,
    ExamsEnd,
}

/// Where today is for a row of exams ahead.
#[uniffi::remote(Enum)]
pub enum ExamAheadState {
    Upcoming,
    Today,
    Running,
}

/// A course's final exam day, exam period or end of exams, from today on
/// (`App::exams_ahead`).
#[uniffi::remote(Record)]
pub struct ExamAhead {
    pub course_id: String,
    pub course_code: Option<String>,
    pub course_name: String,
    pub kind: ExamAheadKind,
    pub starts_on: IsoDate,
    pub ends_on: IsoDate,
    pub days_left: u32,
    pub state: ExamAheadState,
    pub in_doubt: bool,
}

#[uniffi::remote(Record)]
pub struct CourseCounts {
    pub modules: u32,
    pub materials: u32,
    pub indexed_materials: u32,
    pub upcoming_deadlines: u32,
}

#[uniffi::remote(Record)]
pub struct CourseSummary {
    pub course: Course,
    pub ai_materials: AiMaterialsState,
    pub timeline: CourseTimeline,
    pub lifecycle: CourseLifecycle,
    pub counts: CourseCounts,
    pub next_deadline: Option<Deadline>,
    pub source_label: String,
    pub last_synced_at: Option<Timestamp>,
    #[uniffi(default = None)]
    pub deadlines_synced_at: Option<Timestamp>,
    #[uniffi(default)]
    pub structure_pending: bool,
    #[uniffi(default)]
    pub ai_access_off_for: Vec<String>,
}

#[uniffi::remote(Record)]
pub struct MaterialView {
    pub id: String,
    pub course_id: String,
    pub title: String,
    pub kind: MaterialKind,
    pub module_id: Option<String>,
    pub module_name: Option<String>,
    pub week_hint: Option<u32>,
    pub published_at: Option<Timestamp>,
    pub url: Option<String>,
    pub text_status: TextStatus,
    pub text_error: Option<String>,
    pub download_blocked: Option<DownloadBlock>,
    pub chunk_count: u32,
    #[uniffi(default)]
    pub text_problem: Option<TextProblem>,
}

/// Why a material's text can't be read.
#[uniffi::remote(Enum)]
pub enum TextProblem {
    NoText,
    TooLarge,
    PasswordProtected,
    Malformed,
    TimedOut,
    CpuLimit,
    MemoryLimit,
    Crashed,
    BadOutput,
    SpawnFailed,
    ProtocolMismatch,
    Other,
}

#[uniffi::remote(Record)]
pub struct CourseOverview {
    pub course: Course,
    pub ai_materials: AiMaterialsState,
    pub timeline: CourseTimeline,
    pub lifecycle: CourseLifecycle,
    pub current_modules: Vec<Module>,
    pub recent_materials: Vec<MaterialView>,
    pub upcoming_deadlines: Vec<Deadline>,
    pub recent_announcements: Vec<MaterialView>,
    pub source_label: String,
    pub last_synced_at: Option<Timestamp>,
    pub downloadable_files: u32,
    #[uniffi(default = None)]
    pub deadlines_synced_at: Option<Timestamp>,
    #[uniffi(default)]
    pub structure_pending: bool,
    #[uniffi(default = None)]
    pub coverage: Option<CoverageView>,
    #[uniffi(default)]
    pub ai_access_off_for: Vec<String>,
}

// ----- what a sync read of a Canvas course, and what it didn't --------------------------------

#[uniffi::remote(Enum)]
pub enum CoverageReason {
    IndexHidden,
    NeedsDownload,
    TooLarge,
    Locked,
    WouldMarkViewed,
    ByRule,
    OutsideCanvas,
    NotRead,
    OtherCourse,
    Capped,
    FailedThisSync,
    NoLongerInCanvas,
    Other,
}

#[uniffi::remote(Enum)]
pub enum CoverageArea {
    Home,
    Syllabus,
    Modules,
    Pages,
    Files,
    Announcements,
    Assignments,
    Quizzes,
    Discussions,
    Grades,
    People,
    ExternalTool,
    Other,
}

#[uniffi::remote(Enum)]
pub enum CourseHomeKind {
    Page,
    Modules,
    Syllabus,
    Assignments,
    Activity,
    Unknown,
}

#[uniffi::remote(Enum)]
pub enum CourseHomeState {
    Read,
    Locked,
    NotAPage,
    Missing,
    Failed,
    Unknown,
}

#[uniffi::remote(Enum)]
pub enum CoverageListState {
    Read,
    Hidden,
    Failed,
    Unknown,
}

#[uniffi::remote(Record)]
pub struct MaterialRef {
    pub id: String,
    pub title: String,
}

#[uniffi::remote(Record)]
pub struct NotReadable {
    pub area: CoverageArea,
    pub reason: CoverageReason,
    pub title: Option<String>,
    pub url: Option<String>,
    pub count: u32,
}

#[uniffi::remote(Record)]
pub struct CoverageCounts {
    pub pages: u32,
    pub linked_pages: u32,
    pub files: u32,
    pub linked_files: u32,
    pub capped: u32,
    pub off_site_links: u32,
}

#[uniffi::remote(Record)]
pub struct CoverageView {
    pub home_kind: CourseHomeKind,
    pub home_state: CourseHomeState,
    pub home: Option<MaterialRef>,
    pub syllabus: Option<MaterialRef>,
    pub pages_list: CoverageListState,
    pub files_list: CoverageListState,
    pub not_readable: Vec<NotReadable>,
    pub not_readable_more: u32,
    pub announcements_synced: u32,
    pub counts: CoverageCounts,
    pub written_at: Option<Timestamp>,
}

#[uniffi::remote(Enum)]
pub enum WeekNoteKind {
    CurrentWeekUnknown,
    OutsideTerm,
    NoMaterialsThisWeek,
    ExamPeriod,
    Break,
}

#[uniffi::remote(Record)]
pub struct WeekMaterials {
    pub course: Course,
    pub ai_materials: AiMaterialsState,
    pub week: Option<u32>,
    pub requested_week: Option<u32>,
    pub timeline: CourseTimeline,
    pub modules: Vec<Module>,
    pub materials: Vec<MaterialView>,
    pub available_weeks: Vec<u32>,
    pub note: Option<String>,
    pub note_kind: Option<WeekNoteKind>,
}

#[uniffi::remote(Record)]
pub struct CourseSyncSummary {
    pub course: String,
    pub modules: u32,
    pub pages: u32,
    pub files: u32,
    pub events: u32,
    pub warnings: u32,
    #[uniffi(default)]
    pub linked_pages: u32,
    #[uniffi(default)]
    pub linked_files: u32,
    #[uniffi(default)]
    pub not_read: u32,
    #[uniffi(default)]
    pub pages_hidden: bool,
    #[uniffi(default)]
    pub files_hidden: bool,
}

// ---------------------------------------------------------------------------------------------
// pagelamp-app: status, sync, "connect your AI app"
// ---------------------------------------------------------------------------------------------

#[uniffi::remote(Record)]
pub struct AppStatus {
    pub version: String,
    pub data_dir: String,
    pub db_path: String,
    pub sources: Vec<SourceRecord>,
    pub counts: StoreCounts,
    pub last_synced_at: Option<Timestamp>,
    pub sync_in_progress: bool,
    pub auto_sync: AutoSync,
    pub deadlines_synced_at: SyncTimes,
    #[uniffi(default)]
    pub backup_deletion_failed: bool,
    #[uniffi(default)]
    pub read_with_older_version: Vec<String>,
    #[uniffi(default)]
    pub waits_for_keychain: Vec<String>,
}

/// How often PageLamp syncs by itself while it runs.
#[uniffi::remote(Enum)]
pub enum AutoSync {
    Off,
    Daily,
    TwiceDaily,
}

/// The student's sync settings.
#[uniffi::remote(Record)]
pub struct SyncPrefs {
    pub auto_sync: AutoSync,
}

/// Why PageLamp starts a sync by itself.
#[uniffi::remote(Enum)]
pub enum AutoSyncTrigger {
    Unattended,
    Attended,
}

/// Whether an automatic sync is due, by trigger.
#[uniffi::remote(Record)]
pub struct SyncDue {
    pub unattended: bool,
    pub attended: bool,
}

/// Options for a sync run; `SyncRequest()` in Swift equals the facade's `SyncRequest::default()`
/// (checked by `tests::sync_request_defaults_match_the_facade` and, through the generated
/// initialiser, by the Swift tests against `defaultSyncRequest()`).
#[uniffi::remote(Record)]
pub struct SyncRequest {
    #[uniffi(default)]
    pub download_files: bool,
    #[uniffi(default = 50)]
    pub max_file_mb: u32,
    #[uniffi(default)]
    pub only_courses: Vec<String>,
    #[uniffi(default = None)]
    pub automatic: Option<AutoSyncTrigger>,
}

/// What a sync step is doing (translate it; `SyncEvent.progress`'s message is English).
#[uniffi::remote(Enum)]
pub enum SyncStage {
    CheckingAccess,
    ListingCourses,
    ReadingCourse,
    DownloadingFiles,
    ScanningFiles,
    IndexingFiles,
    DownloadingFeed,
    SavingEvents,
}

/// Progress of a sync run, delivered to `SyncObserver.on_event`.
#[uniffi::remote(Enum)]
pub enum SyncEvent {
    SourceStarted {
        source_id: String,
        label: String,
    },
    Progress {
        source_id: String,
        message: String,
        current: Option<u32>,
        total: Option<u32>,
        stage: Option<SyncStage>,
        course: Option<String>,
    },
    Warning {
        source_id: String,
        message: String,
    },
    SourceFinished {
        source_id: String,
        ok: bool,
        error: Option<String>,
        error_kind: Option<SourceErrorKind>,
    },
}

#[uniffi::remote(Record)]
pub struct SourceSyncResult {
    pub source_id: String,
    pub label: String,
    pub kind: SourceKind,
    pub ok: bool,
    pub error: Option<String>,
    pub error_kind: Option<SourceErrorKind>,
    pub started_at: Timestamp,
    pub finished_at: Timestamp,
    pub courses: u32,
    pub modules: u32,
    pub materials: u32,
    pub files_downloaded: u32,
    pub files_indexed: u32,
    pub events: u32,
    pub warnings: Vec<String>,
    pub course_summaries: Vec<CourseSyncSummary>,
    pub requests: Option<u32>,
}

#[uniffi::remote(Record)]
pub struct SyncSummary {
    pub started_at: Timestamp,
    pub finished_at: Timestamp,
    pub ok: bool,
    pub results: Vec<SourceSyncResult>,
}

#[uniffi::remote(Enum)]
pub enum McpClient {
    ClaudeDesktop,
    ClaudeCode,
    Codex,
    Generic,
}

#[uniffi::remote(Enum)]
pub enum InstallKind {
    JsonSnippet,
    ShellCommand,
    TomlSnippet,
}

#[uniffi::remote(Record)]
pub struct McpLaunch {
    pub command: String,
    pub args: Vec<String>,
    pub env: EnvMap,
    pub temporary_location: Option<TemporaryLocation>,
}

#[uniffi::remote(Enum)]
pub enum TemporaryLocation {
    DiskImage,
    Translocated,
    AppImage,
}

#[uniffi::remote(Record)]
pub struct McpClientConfig {
    pub client: McpClient,
    pub title: String,
    pub install_kind: InstallKind,
    pub config_path_hint: Option<String>,
    pub content: String,
    pub notes: Vec<String>,
    pub note_codes: Vec<McpNoteCode>,
    pub launch: McpLaunch,
}

#[uniffi::remote(Enum)]
pub enum McpNoteCode {
    WorksOnAllClaudePlans,
    AdminsMayDisableExtensions,
    NeedsPaidClaudePlan,
    CodexConfigSharedWithChatgptDesktop,
    CodexPlusAndEduDocumented,
    FreeGoUndocumented,
    RestartClientAfterChange,
    QuitBeforeEditing,
    CustomDataDir,
    GenericStdioClient,
    RunFromTemporaryLocation,
}

// ---------------------------------------------------------------------------------------------
// pagelamp-app: diagnostics
// ---------------------------------------------------------------------------------------------

#[uniffi::remote(Enum)]
pub enum ProcessKind {
    App,
    Mcp,
}

#[uniffi::remote(Record)]
pub struct CrashReport {
    pub time: Timestamp,
    pub version: String,
    pub process: ProcessKind,
    pub message: String,
    pub location: Option<String>,
}

#[uniffi::remote(Record)]
pub struct DoctorSource {
    pub kind: SourceKind,
    pub ok: bool,
    pub last_synced_at: Option<Timestamp>,
    pub last_error_kind: Option<SourceErrorKind>,
}

#[uniffi::remote(Record)]
pub struct McpClientPresence {
    pub claude_desktop: bool,
    pub claude_code: bool,
    pub codex: bool,
}

#[uniffi::remote(Record)]
pub struct DoctorReport {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub data_dir: String,
    pub logs_dir: String,
    pub schema_version: Option<i64>,
    pub database_error: Option<String>,
    pub keychain_available: bool,
    pub keychain_error: Option<String>,
    pub sources: Vec<DoctorSource>,
    pub courses: u32,
    pub hidden_courses: u32,
    pub materials: u32,
    pub events: u32,
    pub mcp_clients: McpClientPresence,
    pub last_crash: Option<CrashReport>,
    pub extract_worker: ExtractWorkerCheck,
    pub unreadable_files: Vec<UnreadableFiles>,
    #[uniffi(default)]
    pub ai: AiDoctor,
    #[uniffi(default)]
    pub enrollment_window_terms: u32,
    #[uniffi(default)]
    pub removals_waiting: u32,
}

/// Whether the extraction worker works (`spawn_failed`: blocked by antivirus or Smart App
/// Control, or missing).
#[uniffi::remote(Enum)]
pub enum ExtractWorkerStatus {
    Ok,
    NotSet,
    SpawnFailed,
    ProtocolMismatch,
    Failed,
}

#[uniffi::remote(Record)]
pub struct ExtractWorkerCheck {
    pub status: ExtractWorkerStatus,
    pub spawn_ms: Option<u32>,
}

#[uniffi::remote(Record)]
pub struct UnreadableFiles {
    pub kind: TextErrorKind,
    pub count: u32,
}

/// `AiDoctor()` in Swift is the empty report (every field has a default).
#[uniffi::remote(Record)]
pub struct AiDoctor {
    #[uniffi(default)]
    pub providers: Vec<AiProviderCheck>,
    #[uniffi(default)]
    pub local_servers: Vec<LocalServer>,
}

#[uniffi::remote(Record)]
pub struct AiProviderCheck {
    pub preset: String,
    pub on_device: bool,
    pub key_present: Option<bool>,
    pub reachable: Option<bool>,
}

// ----- updates and activity (v0.3 M0.4; `PageLamp::startup_tasks` and friends) ----------------

#[uniffi::remote(Enum)]
pub enum UpdateChannel {
    Stable,
    Beta,
}

#[uniffi::remote(Record)]
pub struct UpdatePrefs {
    pub auto_check: bool,
    pub channel: Option<UpdateChannel>,
}

#[uniffi::remote(Enum)]
pub enum WhatsNewTopic {
    UpdateCheck,
    CourseWeeks,
    AutoSync,
    CanvasCoverage,
    CourseRemoval,
    TermDates,
    SyllabusReading,
    Deadlines,
    AiWriting,
    Reminders,
}

#[uniffi::remote(Record)]
pub struct WhatsNew {
    pub since: Option<String>,
    pub topics: Vec<WhatsNewTopic>,
}

#[uniffi::remote(Record)]
pub struct StartupTasks {
    pub whats_new: Option<WhatsNew>,
    pub update_check_due: bool,
    pub updated_from: Option<String>,
    pub sync_due: SyncDue,
    #[uniffi(default)]
    pub due_reminders: Vec<Reminder>,
    #[uniffi(default)]
    pub purge_due: bool,
    #[uniffi(default)]
    pub removed_files_waiting: u32,
    #[uniffi(default)]
    pub calendar_offers: Vec<SyllabusOffer>,
    #[uniffi(default)]
    pub calendar_offers_total: u32,
    #[uniffi(default)]
    pub removal_suggestions: Vec<String>,
    #[uniffi(default)]
    pub removal_suggestions_total: u32,
    #[uniffi(default)]
    pub prepare_weekly_note: bool,
}

// ----- reminders and the weekly digest (v0.3 M3) ----------------------------------------------

#[uniffi::remote(Enum)]
pub enum ReminderKind {
    DeadlineSoon,
    WeeklyDigest,
    PlanToday,
}

#[uniffi::remote(Enum)]
pub enum DayOfWeek {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

#[uniffi::remote(Record)]
pub struct ReminderSettings {
    pub deadline_soon: bool,
    pub weekly_digest: bool,
    pub digest_day: DayOfWeek,
    pub digest_time: String,
    pub plan_today: bool,
    pub plan_today_time: String,
    pub run_in_background: bool,
}

#[uniffi::remote(Record)]
pub struct Reminder {
    pub id: String,
    pub kind: ReminderKind,
    pub local_time: String,
    pub time_zone: String,
    pub fire_at: Timestamp,
    pub title: Option<String>,
    pub course_id: Option<String>,
    pub course_code: Option<String>,
    pub course_name: Option<String>,
    pub due_at: Option<Timestamp>,
    pub hours_before: Option<u32>,
    pub count: Option<u32>,
}

#[uniffi::remote(Record)]
pub struct DigestCourse {
    pub course_id: String,
    pub code: Option<String>,
    pub name: String,
    pub active: bool,
    pub week: Option<u32>,
    pub confidence: Confidence,
    pub phase: CoursePhase,
    #[uniffi(default)]
    pub current_break_kind: Option<BreakKind>,
    #[uniffi(default)]
    pub last_teaching_week: Option<u32>,
    pub material_count: u32,
    pub material_titles: Vec<String>,
    pub deadlines: Vec<Deadline>,
}

#[uniffi::remote(Record)]
pub struct DigestPlan {
    pub last_week_planned: u32,
    pub last_week_done: u32,
    pub today: Vec<StudyPlanItem>,
}

#[uniffi::remote(Record)]
pub struct WeeklyDigest {
    pub generated_at: Timestamp,
    pub courses: Vec<DigestCourse>,
    #[uniffi(default)]
    pub unlinked_deadlines: Vec<Deadline>,
    pub plan: Option<DigestPlan>,
}

// ----- study plans (v0.3 M3) ---------------------------------------------------------------------

#[uniffi::remote(Record)]
pub struct PlanLimits {
    pub min_horizon_days: u32,
    pub max_horizon_days: u32,
    pub default_horizon_days: u32,
    pub min_hours_per_week: u32,
    pub max_hours_per_week: u32,
    pub default_hours_per_week: u32,
    pub student_note_max_chars: u32,
}

#[uniffi::remote(Record)]
pub struct StudyPlanRequest {
    #[uniffi(default)]
    pub horizon_days: Option<u32>,
    #[uniffi(default)]
    pub hours_per_week: Option<u32>,
    #[uniffi(default)]
    pub days_off: Vec<DayOfWeek>,
    #[uniffi(default)]
    pub courses: Vec<String>,
    #[uniffi(default)]
    pub note: Option<String>,
    #[uniffi(default)]
    pub ui_language: Option<String>,
    #[uniffi(default)]
    pub override_budget: bool,
}

#[uniffi::remote(Enum)]
pub enum UnscheduledReason {
    OutsideHorizon,
    NoStudyDays,
    NoTimeBeforeLatest,
    TooManyItems,
}

#[uniffi::remote(Record)]
pub struct UnscheduledTask {
    pub title: String,
    pub course_id: Option<String>,
    pub reason: UnscheduledReason,
}

#[uniffi::remote(Record)]
pub struct PlanDeadline {
    pub course_id: Option<String>,
    pub title: String,
    pub kind: EventKind,
    pub due: IsoDate,
}

#[uniffi::remote(Enum)]
pub enum PlanWarningCode {
    GradedWorkLeftOut,
    GradedNotesLeftOut,
    UnknownMaterialsDropped,
}

#[uniffi::remote(Record)]
pub struct PlanWarning {
    pub code: PlanWarningCode,
    pub count: u32,
}

/// The facade's draft without the three lists only the evaluation of the prompts reads: a remote
/// mirror has to carry every field. The conversion names them all, so a new one is a compile
/// error here too.
#[derive(Clone, Debug, uniffi::Record)]
pub struct GeneratedStudyPlan {
    pub meta: GenerationMeta,
    pub plan: StudyPlan,
    pub unscheduled: Vec<UnscheduledTask>,
    pub without_a_task: Vec<PlanDeadline>,
    pub warnings: Vec<PlanWarning>,
}

impl From<pagelamp_app::ai::GeneratedStudyPlan> for GeneratedStudyPlan {
    fn from(draft: pagelamp_app::ai::GeneratedStudyPlan) -> Self {
        let pagelamp_app::ai::GeneratedStudyPlan {
            meta,
            plan,
            unscheduled,
            without_a_task,
            warnings,
            proposed: _,
            graded_left_out: _,
            graded_notes_left_out: _,
        } = draft;
        GeneratedStudyPlan {
            meta,
            plan,
            unscheduled,
            without_a_task,
            warnings,
        }
    }
}

// ----- weekly explanations (v0.3 M3) -------------------------------------------------------------

#[uniffi::remote(Enum)]
pub enum OutputLanguage {
    Ui,
    Course,
}

#[uniffi::remote(Record)]
pub struct ExplainOptions {
    #[uniffi(default)]
    pub include: Vec<String>,
    #[uniffi(default)]
    pub ui_language: Option<String>,
    #[uniffi(default)]
    pub override_budget: bool,
}

#[uniffi::remote(Record)]
pub struct ExplanationMaterial {
    pub material_id: String,
    pub title: String,
    pub url: Option<String>,
    pub in_part: bool,
}

#[uniffi::remote(Record)]
pub struct Citation {
    pub handle: String,
    pub material_id: String,
    pub title: String,
    pub locator: Option<String>,
    pub url: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ExplanationParagraph {
    pub text: String,
    pub citations: Vec<Citation>,
}

#[uniffi::remote(Record)]
pub struct ExplanationSection {
    pub heading: String,
    pub paragraphs: Vec<ExplanationParagraph>,
}

#[uniffi::remote(Record)]
pub struct WeeklyExplanation {
    pub meta: GenerationMeta,
    pub course_id: String,
    pub week: Option<u32>,
    pub sections: Vec<ExplanationSection>,
    pub check_questions: Vec<String>,
    pub left_out: Vec<LeftOutMaterial>,
    pub stale: bool,
    pub dropped_citations: u32,
    #[uniffi(default)]
    pub dropped_paragraphs: u32,
    pub cite_ai_use: bool,
}

// ----- the weekly note (beta.2) ------------------------------------------------------------------

#[uniffi::remote(Record)]
pub struct WeeklyNoteOptions {
    #[uniffi(default)]
    pub ui_language: Option<String>,
    #[uniffi(default)]
    pub override_budget: bool,
    #[uniffi(default)]
    pub automatic: bool,
}

#[uniffi::remote(Record)]
pub struct NoteFocus {
    pub text: String,
    pub course_id: Option<String>,
}

#[uniffi::remote(Record)]
pub struct WeeklyNote {
    pub meta: GenerationMeta,
    pub from: IsoDate,
    pub to: IsoDate,
    pub text: String,
    pub focus: Vec<NoteFocus>,
    pub automatic: bool,
    pub graded_work_left_out: u32,
}

#[uniffi::remote(Record)]
pub struct WeeklyNoteSettings {
    pub prepare_on_monday: bool,
    pub prepare_on_monday_allowed: bool,
    #[uniffi(default = None)]
    pub cut_off_on: Option<IsoDate>,
}

#[uniffi::remote(Enum)]
pub enum UpdateCheckOutcome {
    UpToDate,
    Available { version: String },
    Error { code: String },
}

#[uniffi::remote(Record)]
pub struct UpdateCheckRecord {
    pub at: Timestamp,
    pub channel: UpdateChannel,
    pub outcome: UpdateCheckOutcome,
}

#[uniffi::remote(Enum)]
pub enum ActivityKind {
    Sync,
    Download,
    CodexInstall,
    Generation,
}

#[uniffi::remote(Record)]
pub struct ActivityItem {
    pub kind: ActivityKind,
    pub source_id: Option<String>,
    #[uniffi(default)]
    pub generation_id: Option<String>,
    pub started_at: Timestamp,
}

#[uniffi::remote(Record)]
pub struct Activity {
    pub items: Vec<ActivityItem>,
    pub other_process_syncing: bool,
}

// ----- AI (v0.3 M1) ---------------------------------------------------------------------------

#[uniffi::remote(Enum)]
pub enum AiFeature {
    StudyPlan,
    WeeklyExplanation,
    WeeklyNote,
    CourseCalendar,
}

/// Why a model call was refused before anything was sent.
#[uniffi::remote(Enum)]
pub enum BlockReason {
    CoursePolicyProhibited,
    CourseAiTurnedOff,
    CourseHidden,
    NoReadableMaterials,
    MaterialSharingUnanswered,
    MaterialSharingNotSure,
    MaterialSharingNotAllowed,
    SourceChoicesUnreadable,
    CodingPlanKey,
    DisclosureNotAcknowledged,
    NoModelChosen,
    BudgetReached,
    PriceUnknownNotAcknowledged,
    WeeklyRunCapReached,
    BackendDisabledInThisBuild,
    NothingToWrite,
    NoCourseToPlan,
    KeychainAsks,
}

/// Why a model call failed.
#[uniffi::remote(Enum)]
pub enum ModelErrorKind {
    NotSignedIn,
    AuthRejected,
    KeyNeedsWorkspace,
    BillingOrQuota,
    UsageLimit,
    RateLimited,
    Overloaded,
    InvalidRequest,
    ModelNotFound,
    ContextTooLong,
    Refused,
    ContentFiltered,
    CutOff,
    Network,
    Timeout,
    BadOutput,
    RuntimeMissing,
    RuntimeVerifyFailed,
    RuntimeOutdated,
    Unsupported,
}

#[uniffi::remote(Enum)]
pub enum Effort {
    Lowest,
    Low,
    Medium,
    High,
}

#[uniffi::remote(Enum)]
pub enum MaterialSharing {
    Unanswered,
    Allowed,
    NotSure,
    NotAllowed,
}

#[uniffi::remote(Enum)]
pub enum BackendRef {
    Codex,
    ClaudeCode,
    Provider { provider_id: String },
}

#[uniffi::remote(Record)]
pub struct ModelChoice {
    pub backend: BackendRef,
    pub model: String,
    pub effort: Effort,
}

#[uniffi::remote(Record)]
pub struct FeatureRouting {
    pub feature: AiFeature,
    pub choice: Option<ModelChoice>,
}

#[uniffi::remote(Enum)]
pub enum BackendKind {
    ApiKey,
    Local,
    Codex,
    ClaudeCode,
}

#[uniffi::remote(Enum)]
pub enum BackendState {
    Ready,
    NeedsSetup,
    NeedsDisclosure,
    Unavailable,
}

#[uniffi::remote(Enum)]
pub enum BackendProblem {
    KeyMissing,
    KeychainAsks,
    ServerNotRunning,
    ModelMissing,
    DisclosureChanged,
    NotSignedIn,
    RuntimeMissing,
}

#[uniffi::remote(Record)]
pub struct AiBackendStatus {
    pub backend: BackendRef,
    pub label: String,
    pub kind: BackendKind,
    pub state: BackendState,
    pub problems: Vec<BackendProblem>,
    pub disclosure: DisclosureFacts,
    pub disclosure_acknowledged: Option<u32>,
    #[uniffi(default = None)]
    pub cloud_disclosure: Option<DisclosureFacts>,
    #[uniffi(default = None)]
    pub cloud_disclosure_acknowledged: Option<u32>,
}

#[uniffi::remote(Record)]
pub struct AiStatus {
    pub backends: Vec<AiBackendStatus>,
    pub providers: Vec<ModelProviderRecord>,
    pub features: Vec<FeatureRouting>,
    pub budget: BudgetStatus,
    #[uniffi(default)]
    pub chatgpt_plan_offered: bool,
}

#[uniffi::remote(Record)]
pub struct BudgetStatus {
    pub monthly_micro_usd: Option<u64>,
    pub spent_micro_usd: u64,
    pub warn_at_percent: u8,
}

#[uniffi::remote(Record)]
pub struct DisclosureFacts {
    pub version: u32,
    pub sends: Vec<SentData>,
    pub recipient: Recipient,
    pub training: TrainingFact,
    pub retention: RetentionFact,
    pub admin_visibility: AdminVisibility,
    pub min_age: Option<u8>,
    pub guardian_permission: bool,
    pub cost: CostKind,
    pub on_device: bool,
    pub location: Option<String>,
}

#[uniffi::remote(Enum)]
pub enum AdminVisibility {
    No,
    Unknown,
    Yes,
}

#[uniffi::remote(Enum)]
pub enum SentData {
    Structure,
    MaterialText,
}

#[uniffi::remote(Record)]
pub struct Recipient {
    pub name: String,
    pub terms_url: Option<String>,
}

#[uniffi::remote(Enum)]
pub enum TrainingFact {
    NoTraining,
    MayTrain { how_to_turn_off_url: Option<String> },
    MayTrainFreeTier,
    Unknown,
}

#[uniffi::remote(Enum)]
pub enum RetentionFact {
    NotStored,
    StoredDays { days: u32 },
    ProviderTerms,
    OnDevice,
}

#[uniffi::remote(Enum)]
pub enum CostKind {
    ApiBilling,
    PlanCredits,
    FreeOnDevice,
    CloudViaLocal,
    SelfHosted,
}

#[uniffi::remote(Enum)]
pub enum ProviderWire {
    OpenaiResponses,
    OpenaiChat,
    AnthropicMessages,
    OllamaNative,
}

#[uniffi::remote(Record)]
pub struct ProviderPreset {
    pub id: String,
    pub label: String,
    pub wire: ProviderWire,
    pub default_base_url: Option<String>,
    pub needs_key: bool,
    pub base_url_editable: bool,
    pub local: bool,
    pub data_policy: DisclosureFacts,
}

#[uniffi::remote(Record)]
pub struct ModelProviderRecord {
    pub provider_id: String,
    pub preset: String,
    pub label: String,
    pub wire: ProviderWire,
    pub base_url: String,
    pub key_last4: Option<String>,
    pub on_device: bool,
    pub created_at: Timestamp,
}

#[uniffi::remote(Enum)]
pub enum LocalServerKind {
    Ollama,
    LmStudio,
}

#[uniffi::remote(Record)]
pub struct LocalServer {
    pub kind: LocalServerKind,
    #[uniffi(default)]
    pub preset: String,
    pub base_url: String,
    pub running: bool,
    #[uniffi(default)]
    pub provider_id: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ModelInfo {
    pub id: String,
    pub label: Option<String>,
    pub on_device: bool,
    pub runs_in_cloud: bool,
    pub price_known: bool,
    pub context_window: Option<u32>,
    pub reasoning_always_on: bool,
    pub suggested_for: Vec<AiFeature>,
}

#[uniffi::remote(Enum)]
pub enum StructuredOutputTier {
    NativeSchema,
    JsonObject,
    PromptOnly,
}

#[uniffi::remote(Record)]
pub struct ProbeReport {
    pub ok: bool,
    pub latency_ms: u32,
    pub structured_output_tier: Option<StructuredOutputTier>,
    pub thinking_always_on: bool,
    pub error: Option<ModelErrorKind>,
}

#[uniffi::remote(Enum)]
pub enum EstimateRequest {
    StudyPlan {
        horizon_days: Option<u32>,
        courses: Vec<String>,
        #[uniffi(default)]
        note: Option<String>,
    },
    WeeklyExplanation {
        course: String,
        week: Option<u32>,
        #[uniffi(default)]
        include: Vec<String>,
    },
    WeeklyNote,
    CourseCalendar {
        courses: Vec<String>,
    },
}

#[uniffi::remote(Record)]
pub struct CostEstimate {
    pub micro_usd_upper: Option<u64>,
    pub input_tokens: u64,
    pub max_output_tokens: u64,
    pub reasoning_allowance: u64,
    pub repair_possible: bool,
    pub price_known: bool,
    pub would_block: Option<BlockReason>,
    #[uniffi(default = 0)]
    pub courses: u32,
    #[uniffi(default)]
    pub held: Vec<HeldCourse>,
    #[uniffi(default = 0)]
    pub awaiting_answer: u32,
}

#[uniffi::remote(Record)]
pub struct HeldCourse {
    pub course_id: String,
    pub reason: BlockReason,
}

#[uniffi::remote(Record)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: Option<u64>,
}

#[uniffi::remote(Enum)]
pub enum CostBasis {
    Priced,
    FreeOnDevice,
    Unpriced,
    Plan,
}

#[uniffi::remote(Record)]
pub struct UsageRow {
    pub backend_label: String,
    pub model: String,
    pub feature: AiFeature,
    pub runs: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub cost_basis: CostBasis,
    pub micro_usd: Option<u64>,
    pub estimated: bool,
}

#[uniffi::remote(Record)]
pub struct UsageSummary {
    pub month: IsoDate,
    pub rows: Vec<UsageRow>,
    pub total_micro_usd: u64,
    pub budget: BudgetStatus,
    #[uniffi(default)]
    pub mode_a: Option<ModeAUsage>,
}

#[uniffi::remote(Record)]
pub struct ModeAUsage {
    pub runs_this_week: u32,
    pub weekly_cap: Option<u32>,
}

#[uniffi::remote(Record)]
pub struct RemoveAiDataReport {
    pub providers_removed: u32,
    pub generations_removed: u32,
    pub usage_rows_removed: u32,
    pub backup_removed: bool,
}

#[uniffi::remote(Enum)]
pub enum GenStage {
    BuildingContext,
    WaitingForModel,
    Validating,
    Repairing,
    Scheduling,
}

#[uniffi::remote(Enum)]
pub enum GenNoticeCode {
    ContextTrimmed,
    ThinkingAlwaysOn,
    JsonFallback,
    CoursesStructureOnly,
    MaterialsLeftOut,
    ApiKeyBilling,
}

#[uniffi::remote(Enum)]
pub enum GenEvent {
    Started {
        generation_id: String,
        backend_label: String,
        model: String,
        on_device: bool,
    },
    Stage {
        stage: GenStage,
    },
    Context {
        summary: ContextSummary,
        input_tokens: Option<u64>,
    },
    TextDelta {
        text: String,
    },
    Notice {
        code: GenNoticeCode,
    },
    Usage {
        usage: TokenUsage,
    },
    Finished {
        ok: bool,
    },
}

#[uniffi::remote(Record)]
pub struct GenerationMeta {
    pub generation_id: String,
    pub feature: AiFeature,
    pub backend_label: String,
    pub model: String,
    #[uniffi(default)]
    pub on_device: bool,
    pub created_at: Timestamp,
    pub usage: TokenUsage,
    pub est_cost_micro_usd: Option<u64>,
    pub estimated: bool,
    pub context: ContextSummary,
    pub prompt_version: u32,
}

#[uniffi::remote(Record)]
pub struct ContextSummary {
    pub courses: Vec<ContextCourse>,
    pub materials_included: u32,
    pub materials_trimmed: u32,
    pub left_out: Vec<LeftOutMaterial>,
}

#[uniffi::remote(Record)]
pub struct ContextCourse {
    pub course_id: String,
    pub state: AiMaterialsState,
    pub text_included: bool,
}

#[uniffi::remote(Record)]
pub struct LeftOutMaterial {
    pub material_id: String,
    pub title: String,
    pub reason: LeftOutReason,
    #[uniffi(default)]
    pub includable: bool,
}

#[uniffi::remote(Enum)]
pub enum LeftOutReason {
    LooksLikeAssessment,
    ExternalLink,
    NoText,
    OverBudget,
}

// ---------------------------------------------------------------------------------------------
// pagelamp-app: course lifecycle
// ---------------------------------------------------------------------------------------------

#[uniffi::remote(Record)]
pub struct LifecycleSummary {
    pub courses: Vec<CourseLifecycleEntry>,
    pub suggested: Vec<String>,
    pub show_banner: bool,
    pub banner_snoozed_until: Option<IsoDate>,
}

#[uniffi::remote(Record)]
pub struct CourseLifecycleEntry {
    pub course_id: String,
    pub code: Option<String>,
    pub name: String,
    pub hidden: bool,
    pub lifecycle: CourseLifecycle,
}

// ---------------------------------------------------------------------------------------------
// pagelamp-app: removing courses, the dates form v2 (alpha.2 types)
// ---------------------------------------------------------------------------------------------

#[uniffi::remote(Enum)]
pub enum RemovalReason {
    Ended,
    Inactive,
    NotMine,
    Other,
}

#[uniffi::remote(Enum)]
pub enum LostAfterPurge {
    OldAnnouncements,
    LockedFiles,
    WholeCourse,
    RedownloadCountsAsViewing,
}

#[uniffi::remote(Record)]
pub struct BackupInfo {
    pub age_days: u32,
    pub delete_by_default: bool,
    pub reason_code: String,
}

#[uniffi::remote(Record)]
pub struct RemovalPreviewItem {
    pub course_id: String,
    pub code: Option<String>,
    pub name: String,
    pub source_kind: SourceKind,
    pub lifecycle: CourseLifecycle,
    pub materials: u32,
    pub downloaded_files: u32,
    pub downloaded_bytes: u64,
    #[uniffi(default)]
    pub uncounted_folders: Vec<String>,
    #[uniffi(default)]
    pub shared_folders: Vec<String>,
    pub deadlines: u32,
    pub generated_items: u32,
    pub custom_settings: bool,
    pub own_folder_untouched: bool,
    pub cannot_sync_again: bool,
    pub lost_after_purge: Vec<LostAfterPurge>,
}

#[uniffi::remote(Record)]
pub struct RemovalPreview {
    pub items: Vec<RemovalPreviewItem>,
    pub backup: Option<BackupInfo>,
}

#[uniffi::remote(Enum)]
pub enum FolderOutcome {
    InTrash,
    Kept,
    NotMoved,
    Unreadable,
    Link,
    Shared,
    NotCopied,
}

#[uniffi::remote(Record)]
pub struct SourceFolder {
    pub name: String,
    pub outcome: FolderOutcome,
    pub path: Option<String>,
}

#[uniffi::remote(Record)]
pub struct SourceRemoval {
    pub folders: Vec<SourceFolder>,
    #[uniffi(default)]
    pub secret_left: bool,
    #[uniffi(default)]
    pub backup_left: bool,
}

#[uniffi::remote(Record)]
pub struct SourceRemovalPreview {
    pub downloaded_files: u32,
    pub downloaded_bytes: u64,
    #[uniffi(default)]
    pub uncounted_folders: Vec<String>,
    pub shared_folders: Vec<String>,
    pub linked_folders: Vec<String>,
}

#[uniffi::remote(Record)]
pub struct RemoveOptions {
    pub reason: Option<RemovalReason>,
    pub keep_downloaded_files: bool,
    pub purge_now: bool,
    pub delete_pre_update_backup: bool,
}

#[uniffi::remote(Enum)]
pub enum TombstoneState {
    Pending,
    Purged,
    Restoring,
}

#[uniffi::remote(Record)]
pub struct RemovedCourse {
    pub removed_id: String,
    pub source_id: String,
    pub source_kind: SourceKind,
    pub external_id: String,
    pub course_id: String,
    pub code: Option<String>,
    pub name: String,
    pub reason: RemovalReason,
    pub state: TombstoneState,
    pub removed_at: Timestamp,
    pub purge_after: Option<Timestamp>,
    pub purged_at: Option<Timestamp>,
    pub purge_in_days: Option<u32>,
    pub keep_files: bool,
    pub files_pending: bool,
}

#[uniffi::remote(Record)]
pub struct RemovalReport {
    pub removed: Vec<RemovedCourse>,
    pub purged_now: bool,
    #[uniffi(default)]
    pub not_set_aside: Vec<String>,
    #[uniffi(default)]
    pub failed: Vec<String>,
    pub backup_deleted: bool,
    #[uniffi(default)]
    pub backup_failed: bool,
}

#[uniffi::remote(Enum)]
pub enum RestoreFailure {
    NotListed,
    AccessRestricted,
    Offline,
    FilesNotMoved,
    Other,
}

#[uniffi::remote(Record)]
pub struct RestoreOutcome {
    pub restored: bool,
    pub course_id: Option<String>,
    #[uniffi(default)]
    pub warnings: Vec<String>,
    pub failure: Option<RestoreFailure>,
    #[uniffi(default)]
    pub files_kept: bool,
}

#[uniffi::remote(Record)]
pub struct PurgeReport {
    pub purged: Vec<String>,
    pub files_pending: Vec<String>,
    #[uniffi(default)]
    pub not_set_aside: Vec<String>,
    #[uniffi(default)]
    pub failed: Vec<String>,
    #[uniffi(default)]
    pub deleted_permanently: Vec<String>,
    #[uniffi(default)]
    pub moved_to_trash: Vec<String>,
    #[uniffi(default)]
    pub backup_deleted: bool,
    #[uniffi(default)]
    pub backup_failed: bool,
}

#[uniffi::remote(Record)]
pub struct CourseDatesInput {
    pub first_class: Option<IsoDate>,
    #[uniffi(default = None)]
    pub first_week_number: Option<u32>,
    pub last_class: Option<IsoDate>,
    pub exams_end: Option<IsoDate>,
    #[uniffi(default = None)]
    pub final_exam_on: Option<IsoDate>,
    #[uniffi(default = false)]
    pub no_final_exam: bool,
    pub breaks: Vec<BreakInput>,
    pub second_segment: Option<SegmentInput>,
}

#[uniffi::remote(Record)]
pub struct BreakInput {
    pub kind: BreakKind,
    pub start: IsoDate,
    pub end: IsoDate,
    pub numbered: bool,
    pub label: Option<String>,
}

#[uniffi::remote(Record)]
pub struct SegmentInput {
    pub first_class: IsoDate,
    pub last_class: Option<IsoDate>,
    pub restart_numbering: bool,
    #[uniffi(default = None)]
    pub first_week_number: Option<u32>,
}

// ----- the course dates form's rules (`dates_form_*` in lib.rs) -------------------------------

#[uniffi::remote(Record)]
pub struct DatesFormFields {
    #[uniffi(default = None)]
    pub first_class: Option<IsoDate>,
    #[uniffi(default = 1)]
    pub first_week_number: u32,
    #[uniffi(default = None)]
    pub last_class: Option<IsoDate>,
    #[uniffi(default = None)]
    pub exams_end: Option<IsoDate>,
    #[uniffi(default = None)]
    pub final_exam_on: Option<IsoDate>,
    #[uniffi(default = [])]
    pub breaks: Vec<DatesFormBreak>,
    #[uniffi(default = false)]
    pub has_second_part: bool,
    #[uniffi(default = None)]
    pub second_first_class: Option<IsoDate>,
    #[uniffi(default = None)]
    pub second_last_class: Option<IsoDate>,
    #[uniffi(default = false)]
    pub restart_numbering: bool,
    #[uniffi(default = None)]
    pub second_week_number: Option<u32>,
}

#[uniffi::remote(Record)]
pub struct DatesFormBreak {
    pub kind: BreakKind,
    #[uniffi(default = None)]
    pub start: Option<IsoDate>,
    #[uniffi(default = None)]
    pub end: Option<IsoDate>,
    #[uniffi(default = false)]
    pub numbered: bool,
    #[uniffi(default = "")]
    pub label: String,
}

#[uniffi::remote(Record)]
pub struct DatesFormProposal {
    pub term: TermResolution,
    #[uniffi(default = [])]
    pub exam_days: Vec<IsoDate>,
    #[uniffi(default = false)]
    pub recount_second: bool,
}

// ----- a calendar proposal's card (`proposal_card` in lib.rs) -----------------------------------

#[uniffi::remote(Record)]
pub struct ProposalOption {
    pub date: IsoDate,
    #[uniffi(default = None)]
    pub end: Option<IsoDate>,
    #[uniffi(default = "")]
    pub label: String,
    #[uniffi(default = [])]
    pub evidence: Vec<DateEvidence>,
    #[uniffi(default = None)]
    pub numbered: Option<bool>,
    #[uniffi(default = None)]
    pub first_week_number: Option<u32>,
    #[uniffi(default = [])]
    pub sources: Vec<ConflictCode>,
    pub answer: String,
}

#[uniffi::remote(Record)]
pub struct ProposalQuestion {
    pub key: String,
    pub kind: DateKind,
    #[uniffi(default = 0)]
    pub segment: u32,
    #[uniffi(default = false)]
    pub materials_differ: bool,
    #[uniffi(default = [])]
    pub codes: Vec<ConflictCode>,
    #[uniffi(default = [])]
    pub options: Vec<ProposalOption>,
    #[uniffi(default = false)]
    pub required: bool,
    #[uniffi(default = false)]
    pub or_none: bool,
    #[uniffi(default = None)]
    pub now: Option<String>,
    #[uniffi(default = [])]
    pub answers: Vec<String>,
}

#[uniffi::remote(Record)]
pub struct ProposalNotice {
    pub key: String,
    pub kind: DateKind,
    #[uniffi(default = 0)]
    pub segment: u32,
    #[uniffi(default = None)]
    pub code: Option<ConflictCode>,
    #[uniffi(default = [])]
    pub options: Vec<AlternativeDate>,
}

#[uniffi::remote(Record)]
pub struct ProposalAnswer {
    pub key: String,
    pub answer: String,
    // No default: an answer to a question without one counts only with every answer it took then,
    // so leaving this out would drop the student's choice without a word.
    pub among: Vec<String>,
}

#[uniffi::remote(Record)]
pub struct ProposalCard {
    #[uniffi(default = [])]
    pub questions: Vec<ProposalQuestion>,
    #[uniffi(default = [])]
    pub values: Vec<Option<String>>,
    #[uniffi(default = [])]
    pub notices: Vec<ProposalNotice>,
    #[uniffi(default = [])]
    pub shown: Vec<ProposedDate>,
    #[uniffi(default = false)]
    pub unanswered: bool,
    #[uniffi(default = false)]
    pub chose: bool,
    #[uniffi(default = false)]
    pub open_exam: bool,
    #[uniffi(default = None)]
    pub edits: Option<CourseDatesInput>,
    pub form: DatesFormProposal,
}

#[uniffi::remote(Record)]
pub struct DatesFormOthers {
    #[uniffi(default = 0)]
    pub ticked: u32,
    #[uniffi(default = false)]
    pub copy_refused: bool,
}

#[uniffi::remote(Enum)]
pub enum DatesFormDoubt {
    InDoubt,
    CopyInDoubt,
    BreaksUnknown,
}

#[uniffi::remote(Record)]
pub struct DatesFormStatus {
    #[uniffi(default = false)]
    pub can_save: bool,
    #[uniffi(default = false)]
    pub changed: bool,
    #[uniffi(default = false)]
    pub saves_dates: bool,
    #[uniffi(default = false)]
    pub applies: bool,
    #[uniffi(default = false)]
    pub own_dates: bool,
    #[uniffi(default = false)]
    pub filled_in: bool,
    #[uniffi(default = None)]
    pub doubt: Option<DatesFormDoubt>,
    #[uniffi(default = true)]
    pub gives_calendar: bool,
    #[uniffi(default = 1)]
    pub restart_week_number: u32,
    #[uniffi(default = None)]
    pub exams_from: Option<IsoDate>,
}

#[uniffi::remote(Enum)]
pub enum DatesFormProblem {
    NeedsFirst,
    NeedsFirstLast,
    NeedsSecondFirst,
    NeedsLast,
    NeedsFinalExam,
    NeedsBreakDates,
    Invalid,
    BreaksOverlap,
}

#[uniffi::remote(Record)]
pub struct DatesFormHalfBreak {
    pub index: u32,
    pub start_missing: bool,
}

#[uniffi::remote(Record)]
pub struct DatesFormPlan {
    #[uniffi(default = None)]
    pub problem: Option<DatesFormProblem>,
    #[uniffi(default = None)]
    pub half_break: Option<DatesFormHalfBreak>,
    #[uniffi(default = None)]
    pub dates: Option<CourseDatesInput>,
    #[uniffi(default = false)]
    pub confirm: bool,
    #[uniffi(default = false)]
    pub apply: bool,
}

// ----- mode A: the ChatGPT plan through official Codex (M2) ------------------------------------

#[uniffi::remote(Enum)]
pub enum CodexRuntimeState {
    NotInstalled,
    Installed,
    UnsupportedPlatform,
}

#[uniffi::remote(Enum)]
pub enum CodexSource {
    Managed,
    System,
}

#[uniffi::remote(Record)]
pub struct CodexRuntime {
    pub state: CodexRuntimeState,
    pub source: CodexSource,
    pub installed_version: Option<String>,
    pub pinned_version: String,
    pub download_bytes: u64,
    pub untested_platform: bool,
}

#[uniffi::remote(Enum)]
pub enum CodexOutdatedAction {
    None,
    InstallPin,
    UpdatePagelamp,
}

#[uniffi::remote(Enum)]
pub enum CodexLoginState {
    SignedOut,
    Chatgpt,
    ApiKey,
}

#[uniffi::remote(Enum)]
pub enum ChatGptPlanType {
    Free,
    Go,
    Plus,
    Pro,
    Business,
    Edu,
    Enterprise,
    Unknown,
}

#[uniffi::remote(Record)]
pub struct CodexLogin {
    pub state: CodexLoginState,
    pub plan_type: Option<ChatGptPlanType>,
}

#[uniffi::remote(Record)]
pub struct SystemCodex {
    pub version: String,
    pub in_tested_range: bool,
}

#[uniffi::remote(Record)]
pub struct CodexStatus {
    pub runtime: CodexRuntime,
    pub outdated_action: CodexOutdatedAction,
    pub login: CodexLogin,
    pub exec_available: Option<bool>,
    pub weekly_cap: Option<u32>,
    pub runs_this_week: u32,
    pub system_codex: Option<SystemCodex>,
    #[uniffi(default)]
    pub chatgpt_plan_offered: bool,
}

#[uniffi::remote(Enum)]
pub enum RuntimeEvent {
    DownloadStarted {
        total_bytes: u64,
    },
    Progress {
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Verifying,
    Installing,
    Done {
        version: String,
    },
}

#[uniffi::remote(Enum)]
pub enum CodexLoginMethod {
    Browser,
    DeviceCode,
}

#[uniffi::remote(Enum)]
pub enum LoginEvent {
    BrowserOpened {
        url: Option<String>,
    },
    DeviceCode {
        verification_url: String,
        user_code: String,
        expires_in_secs: Option<u32>,
    },
    Waiting,
    Done,
}

/// What a shell will do with a material's local file (`material_local_file`).
#[uniffi::remote(Enum)]
pub enum LocalFileUse {
    Open,
    Reveal,
}

// ----- the courses of one session ("apply these dates to my other courses") ------------------

#[uniffi::remote(Record)]
pub struct SessionCourses {
    pub session: Option<String>,
    pub campus: Option<u8>,
    pub courses: Vec<SessionCourse>,
    #[uniffi(default = false)]
    pub copy_refused: bool,
    #[uniffi(default = false)]
    pub starts_late: bool,
    #[uniffi(default = false)]
    pub copy_in_doubt: bool,
}

#[uniffi::remote(Record)]
pub struct SessionCourse {
    pub course_id: String,
    pub name: String,
    pub code: Option<String>,
    pub hidden: bool,
    pub own_dates: bool,
    pub student_start: Option<IsoDate>,
    pub student_end: Option<IsoDate>,
    #[uniffi(default = false)]
    pub own_calendar: bool,
    pub week_one_monday: Option<IsoDate>,
    pub anchor: TermAnchorSource,
}

#[uniffi::remote(Enum)]
pub enum ApplySkipReason {
    NotSameSession,
    FromCourse,
    NoDates,
    StartsLate,
    DatesNotConfirmed,
    OwnCalendar,
    UnknownCourse,
}

#[uniffi::remote(Record)]
pub struct SkippedCourse {
    pub course_id: String,
    pub reason: ApplySkipReason,
}

#[uniffi::remote(Record)]
pub struct ReplacedDates {
    pub course_id: String,
    pub start: Option<IsoDate>,
    pub end: Option<IsoDate>,
    pub legacy: bool,
    pub copied_from: Option<String>,
    #[uniffi(default = None)]
    pub calendar_id: Option<i64>,
    #[uniffi(default = None)]
    pub given: Option<GivenDates>,
}

#[uniffi::remote(Record)]
pub struct GivenDates {
    pub from: String,
    pub start: Option<IsoDate>,
    pub end: Option<IsoDate>,
    pub calendar_id: Option<i64>,
}

#[uniffi::remote(Record)]
pub struct ApplyDatesReport {
    pub applied: Vec<String>,
    pub skipped: Vec<SkippedCourse>,
    pub replaced: Vec<ReplacedDates>,
}

// ---------------------------------------------------------------------------------------------
// Course calendar proposals (v0.3 F3; calendar design §4, §7)
// ---------------------------------------------------------------------------------------------

/// The kind of a facade error, where a record carries one (`CalendarRunOutcome.error`); errors
/// themselves arrive as `PageLampError`.
#[uniffi::remote(Enum)]
pub enum AppErrorKind {
    Auth,
    Network,
    Invalid,
    NotFound,
    Ambiguous,
    Busy,
    SchemaTooNew,
    SchemaTooOld,
    Blocked,
    Model,
    Cancelled,
    Internal,
}

#[uniffi::remote(Record)]
pub struct CourseCalendar {
    pub segments: Vec<TeachingSegment>,
    pub breaks: Vec<CalendarBreak>,
    pub exam_period: Option<DateSpan>,
    pub final_exam_on: Option<IsoDate>,
    pub weeks: Vec<CalendarWeek>,
}

#[uniffi::remote(Record)]
pub struct CalendarWeek {
    pub number: u32,
    pub starts_on: IsoDate,
    pub topic: Option<String>,
}

#[uniffi::remote(Enum)]
pub enum DateKind {
    FirstClass,
    LastClass,
    BreakSpan,
    ExamPeriod,
    FinalExam,
    WeekStart,
}

#[uniffi::remote(Record)]
pub struct DateEvidence {
    pub material_id: String,
    pub title: String,
    pub locator: Option<String>,
    pub quote: Option<String>,
    pub url: Option<String>,
    pub derived: bool,
}

#[uniffi::remote(Record)]
pub struct AlternativeDate {
    pub date: IsoDate,
    pub end: Option<IsoDate>,
    pub label: String,
    pub evidence: Vec<DateEvidence>,
    #[uniffi(default)]
    pub numbered: Option<bool>,
    #[uniffi(default)]
    pub first_week_number: Option<u32>,
}

#[uniffi::remote(Record)]
pub struct ProposedDate {
    pub kind: DateKind,
    pub segment: u32,
    pub date: IsoDate,
    pub end: Option<IsoDate>,
    pub label: String,
    pub evidence: Vec<DateEvidence>,
    pub alternatives: Vec<AlternativeDate>,
    pub week: Option<u32>,
    pub break_kind: Option<BreakKind>,
    pub numbered: Option<bool>,
    #[uniffi(default)]
    pub from_institution: bool,
}

#[uniffi::remote(Enum)]
pub enum ConflictCode {
    SyllabusFromAnotherYear,
    Inconsistent,
    DisagreesWithNotes,
    DisagreesWithLmsDates,
    DisagreesWithClassEvent,
    DiffersFromInstitutionCalendar,
}

#[uniffi::remote(Record)]
pub struct CalendarConflict {
    pub code: ConflictCode,
    pub kind: DateKind,
    pub segment: u32,
    pub options: Vec<AlternativeDate>,
}

#[uniffi::remote(Enum)]
pub enum NotShownCode {
    AnotherYear,
    Year,
    FirstClass,
    LastClass,
    FinalExam,
    WeekNumbers,
    WeekAfterBreak,
    SecondHalfNumber,
    BreakNotStated,
    DaysOff,
    WeekDoesNotFit,
    ClassInReadingWeek,
    UnreadDate,
    DatesDontFit,
    NotesDisagree,
}

#[uniffi::remote(Record)]
pub struct NotShown {
    pub code: NotShownCode,
    pub segment: u32,
    pub date: Option<IsoDate>,
    pub end: Option<IsoDate>,
    pub week: Option<u32>,
    pub evidence: Vec<DateEvidence>,
}

#[uniffi::remote(Enum)]
pub enum DropReason {
    UnknownSource,
    UnsupportedQuote,
    DateNotInQuote,
    AmbiguousYear,
    OutsideFrame,
    Inconsistent,
    TableDropped,
}

#[uniffi::remote(Record)]
pub struct DropCount {
    pub reason: DropReason,
    pub count: u32,
}

#[uniffi::remote(Enum)]
pub enum ChangeCode {
    NewCalendar,
    FirstClassMoved,
    LastClassMoved,
    BreakAdded,
    BreakRemoved,
    ExamsEndMoved,
    ExamsRemoved,
    FinalExamMoved,
    FinalExamRemoved,
    FinalExamAdded,
    WeekTodayChanges,
    PhaseChanges,
}

#[uniffi::remote(Record)]
pub struct CalendarChange {
    pub code: ChangeCode,
    pub params: Vec<EvidenceParam>,
}

#[uniffi::remote(Record)]
pub struct CalendarProposal {
    pub id: i64,
    pub course_id: String,
    pub origin: CalendarOrigin,
    pub calendar: CourseCalendar,
    pub dates: Vec<ProposedDate>,
    pub conflicts: Vec<CalendarConflict>,
    #[uniffi(default)]
    pub not_shown: Vec<NotShown>,
    #[uniffi(default)]
    pub no_final_exam: Vec<DateEvidence>,
    pub dropped: Vec<DropCount>,
    pub low_quality: bool,
    pub passing: bool,
    #[uniffi(default)]
    pub lost_quotes_in: Vec<String>,
    pub ai_label: Option<AiLabel>,
    pub resulting_week_today: Option<u32>,
    pub resulting_phase: CoursePhase,
    pub changes: Vec<CalendarChange>,
    pub created_at: Timestamp,
}

#[uniffi::remote(Record)]
pub struct AcceptedCalendar {
    pub id: i64,
    pub origin: CalendarOrigin,
    pub calendar: CourseCalendar,
    pub dates: Vec<ProposedDate>,
    pub ai_label: Option<AiLabel>,
    pub accepted_at: Timestamp,
    pub stale: bool,
    pub stale_since: Option<IsoDate>,
    pub changed_materials: Vec<String>,
    #[uniffi(default)]
    pub lost_quotes_in: Vec<String>,
    #[uniffi(default)]
    pub in_doubt: bool,
}

#[uniffi::remote(Enum)]
pub enum CandidateReason {
    Syllabus,
    LinkedFromSyllabus,
    TitleOutline,
    TitleSchedule,
    TitleInfo,
    FrontPage,
    StartModule,
    Announcement,
    NamedInCourseToml,
    StudentAdded,
    DatedParts,
}

#[uniffi::remote(Enum)]
pub enum CandidateLeftOut {
    NoText,
    Scanned,
    OverBudget,
    ExcludedByStudent,
}

#[uniffi::remote(Record)]
pub struct CalendarCandidate {
    pub material_id: String,
    pub title: String,
    pub kind: MaterialKind,
    pub reason: CandidateReason,
    pub included: bool,
    pub student_choice: Option<bool>,
    pub has_text: bool,
    pub downloadable: bool,
    pub left_out: Option<CandidateLeftOut>,
    pub url: Option<String>,
}

#[uniffi::remote(Record)]
pub struct CourseCalendarView {
    pub course_id: String,
    pub accepted: Option<AcceptedCalendar>,
    pub proposals: Vec<CalendarProposal>,
    pub status: CalendarStatus,
    pub candidates: Vec<CalendarCandidate>,
    pub blocked: Option<BlockReason>,
    #[uniffi(default)]
    pub sources_unreadable: bool,
}

#[uniffi::remote(Record)]
pub struct SyllabusOffer {
    pub course_id: String,
    pub reason_code: String,
    pub candidates: u32,
    pub has_text: bool,
}

/// What goes into a calendar file (`App::calendar_ics`); each field has its default.
#[uniffi::remote(Record)]
pub struct CalendarExportOptions {
    #[uniffi(default = true)]
    pub deadlines: bool,
    #[uniffi(default = true)]
    pub exams: bool,
    #[uniffi(default = true)]
    pub plan_tasks: bool,
    #[uniffi(default = false)]
    pub include_done: bool,
    #[uniffi(default = false)]
    pub include_feed_entries: bool,
    /// "en" or "zh-CN": the language of the fixed words.
    #[uniffi(default = "en")]
    pub locale: String,
}

#[uniffi::remote(Record)]
pub struct CalendarExport {
    pub ics: String,
    pub deadlines: u32,
    pub exams: u32,
    pub plan_tasks: u32,
    #[uniffi(default)]
    pub feed_deadlines_left_out: u32,
}

#[uniffi::remote(Record)]
pub struct ReadCalendarOptions {
    #[uniffi(default)]
    pub override_budget: bool,
}

#[uniffi::remote(Record)]
pub struct CalendarRunOutcome {
    pub course_id: String,
    pub proposal_id: Option<i64>,
    pub passing: bool,
    pub blocked: Option<BlockReason>,
    pub error: Option<AppErrorKind>,
    #[uniffi(default)]
    pub model_error: Option<ModelErrorKind>,
    #[uniffi(default)]
    pub retry_after_secs: Option<u32>,
    #[uniffi(default)]
    pub not_tried: bool,
}

#[uniffi::remote(Record)]
pub struct ProposalPreview {
    pub calendar: CourseCalendar,
    pub resulting_week_today: Option<u32>,
    pub resulting_phase: CoursePhase,
    pub changes: Vec<CalendarChange>,
}

#[uniffi::remote(Enum)]
pub enum CalendarBatchEvent {
    CourseStarted {
        course_id: String,
        index: u32,
        total: u32,
    },
    Gen {
        course_id: String,
        event: GenEvent,
    },
    CourseFinished {
        outcome: CalendarRunOutcome,
    },
}
