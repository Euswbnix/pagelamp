//! Which of a course's materials a syllabus reading uses (docs/design/v0.3-course-calendar.md
//! §7.1). Computed at read time from kinds, titles, modules and posting dates; never stored.
//!
//! | Signal | Score |
//! |---|---|
//! | the LMS syllabus, with at least 200 characters of text | 100 |
//! | named as the outline in a folder's `course.toml` | 95 |
//! | a file linked from the syllabus | 90 |
//! | title: syllabus / course outline / module guide / plan de cours / Seminarplan / 教学大纲 … (`TITLE_OUTLINE`) | 80 |
//! | title: schedule / course calendar / important dates / calendrier du cours / Terminplan / 课程安排 … (`TITLE_SCHEDULE`) | 70 |
//! | title: the course's own (`course_title`), or one that an outline may have and much else too (`TITLE_LIKELY`, "Learning guide"), with the course's dates in the text (`needs_dates`) | 60 |
//! | title: course information / info sheet / course overview (`TITLE_INFO`) | 50 |
//! | the LMS front page | 40 |
//! | inside a "Start here" / "Course information" style module | +20 (20 alone) |
//! | an announcement: up to 4 of those that count (below) | 30 |
//!
//! - External links and assessment-looking titles (D34, `ai_gate`'s title rule; announcements
//!   too: one titled "Midterm" takes no place) are never candidates, unless the title names the
//!   calendar itself ("Exam schedule") or the student adds them.
//! - At most 4 candidates with text are read, and the announcements beside them: the student's own
//!   adds first, then by score.
//!   Further ones are listed as `over_budget`. A scanned file (read, no text in it) and a file
//!   without text are listed with that reason and take no place; a file not downloaded yet is
//!   `downloadable` (D46), except in a hidden course or one that is over or inactive
//!   (`may_download`).
//! - An announcement counts if it is from the 21 days before teaching starts, from the 120 days
//!   before it and names a reading week, midterm, exam, schedule or week number, or from the 120
//!   days after it (or later, until the course ends) and gives a date (`gives_date`). Read are the
//!   newest with each kind of date that the scan finds, those that the calendar in force or a
//!   waiting proposal quotes for a date, and the 2 closest to the start (`announcement_ids`). They
//!   take none of the 4 places of the others, and which ones a calendar quotes doesn't change which
//!   is the newest of a kind. At most 4 are read. One that the student removed takes no place.
//! - At equal scores, a material whose title names an earlier year than the course's comes last
//!   ("Syllabus Fall 2025"), the latest year first. Only 2 of them are read by their score, and
//!   further ones after everything else.
//! - Inside a candidate, chunks are chosen by date density and calendar words until its share
//!   of the budget is full, then kept in their original order (`select_chunks`), so a schedule
//!   on the last pages of a long outline isn't cut off.
//! - Next to the candidates that are read, an AI reading gets up to 8 chunks of other materials
//!   that hold both a date and a calendar word (`dated_parts`). Those materials are listed too
//!   (reason `dated_parts`, no place of the 4) and the student can remove them like any other.
//!   The 8 are chosen before that, so a removal brings no other material in. Never among them:
//!   a copy (same content hash) of a material that is listed or removed.
//! - A removal counts for the material, and by its content once a sync no longer finds it
//!   (`content_key`).
//!
//! The syllabus links, the front page and the student's choices come from schema v4
//! (`CandidateSignals`); before that they are empty.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate};
use regex::{Captures, Regex};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use super::answered::quoted_materials;
use super::scan::{self, FoundDate};
use super::text::{TextPart, calendar_parts, without_addresses};
use crate::ai_gate::has_an_assessment_word;
use crate::dates::parse::{PartialDate, find_dates, numeric_order};
use crate::dates::{Tz, course_date, days_between};
use crate::lifecycle::{CourseGroup, CourseLifecycle};
use crate::model::{AiMaterialsState, Chunk, Course, Material, MaterialKind, TextStatus};
use crate::store::{CalendarRow, Store};
use crate::term::{ResolvedTerm, TermResolution};
use crate::views::{AsOf, CourseData};

/// Candidates with text that a reading uses beside the announcements (the student's adds may go
/// past it).
pub const MAX_CANDIDATES_WITH_TEXT: usize = 4;
/// Announcements that can be candidates, the quoted ones included.
pub const MAX_ANNOUNCEMENTS: usize = 4;
/// Of those, the ones closest to the start of teaching.
const CLOSEST_ANNOUNCEMENTS: usize = 2;
/// The kinds of dates, in the order in which the newest announcements with them get a place. There
/// is no calendar without a first class, and only the last three kinds stay in a proposal while
/// their words aren't read (`ReadingInputs::kept`).
const KINDS: [&[FoundDate]; 3] = [
    &[FoundDate::FirstClass, FoundDate::LastClass],
    &[
        FoundDate::WeekOff,
        FoundDate::ExamPeriod,
        FoundDate::FinalExam,
    ],
    &[FoundDate::DayOff, FoundDate::Other],
];
/// Materials whose titles name a year before the course's that are read by their score, the latest
/// years': further ones come after everything else.
const MAX_EARLIER_YEARS: usize = 2;
/// Chunks of materials that are no candidates that an AI reading gets (`dated_parts`).
pub const MAX_EXTRA_CHUNKS: usize = 8;
/// A text has the course's schedule with this many dated weeks,
const MIN_DATED_WEEKS: usize = 4;
/// or with this many lines that begin with a date of their own.
const MIN_DATED_LINES: usize = 6;
/// Such a line has its date within this many characters ("3. Sitzung (Mi, 28.10.): …").
const LINE_START_CHARS: usize = 30;
/// This many materials with the same title ("Module overview") are parts of the course, not its
/// outline.
const REPEATED_TITLES: usize = 3;
/// An LMS syllabus shorter than this is usually "see the outline PDF".
const MIN_SYLLABUS_CHARS: usize = 200;
/// Announcements posted this many days before teaching starts are candidates.
const ANNOUNCEMENT_LEAD_DAYS: i64 = 21;
/// Announcements this many days from the start are candidates when they name a calendar word;
/// after it only with a date, and until the course's last day (`last_day`) if that is later.
const ANNOUNCEMENT_REACH_DAYS: i64 = 120;

/// A school year that names two years ends before this month.
const SCHOOL_YEAR_FROM: u32 = 8;
/// A day in a title from this many days before the start on is when the file was saved.
const SAVED_DAYS: i64 = 60;

const SCORE_SYLLABUS: u32 = 100;
const SCORE_NAMED: u32 = 95;
const SCORE_LINKED: u32 = 90;
/// A syllabus or a course outline;
const SCORE_OUTLINE: u32 = 80;
/// the other names an outline may have come after them.
const SCORE_OUTLINE_NAME: u32 = 78;
const SCORE_SCHEDULE: u32 = 70;
const SCORE_DATED_TITLE: u32 = 60;
const SCORE_INFO: u32 = 50;
const SCORE_FRONT_PAGE: u32 = 40;
const SCORE_ANNOUNCEMENT: u32 = 30;
const SCORE_START_MODULE: u32 = 20;

/// Why a material is a candidate.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CandidateReason {
    /// The LMS syllabus.
    Syllabus,
    /// A file the syllabus links to.
    LinkedFromSyllabus,
    /// The title names a syllabus or outline, or is the course's own ("DEMO101 F26.pdf").
    TitleOutline,
    /// The title names a schedule or course calendar.
    TitleSchedule,
    /// The title names course information.
    TitleInfo,
    /// The LMS front page.
    FrontPage,
    /// Inside a "Start here" style module.
    StartModule,
    Announcement,
    /// A folder's `course.toml` names it as the outline.
    NamedInCourseToml,
    /// The student added it.
    StudentAdded,
    /// No candidate by itself: an AI reading gets only its short parts that hold a date and a
    /// calendar word (a schedule on the first lecture's slides). The scan doesn't read it.
    DatedParts,
}

/// Why a candidate is not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CandidateLeftOut {
    /// No text yet: not downloaded, not read yet, or reading it failed.
    NoText,
    /// Read, but there is no text in it (a scanned file).
    Scanned,
    /// Past the 4 candidates a reading uses.
    OverBudget,
    /// The student removed it.
    ExcludedByStudent,
}

/// A material a syllabus reading would use, and whether it does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CalendarCandidate {
    pub material_id: String,
    pub title: String,
    pub kind: MaterialKind,
    pub reason: CandidateReason,
    /// Read by the scan and the AI (after the student's own choice, if any); for
    /// `dated_parts`, the AI gets its dated parts.
    pub included: bool,
    /// The student's add (true) or remove (false), if they chose.
    pub student_choice: Option<bool>,
    pub has_text: bool,
    /// A file not downloaded yet that can be ("Download (counts as viewing in Canvas)").
    pub downloadable: bool,
    pub left_out: Option<CandidateLeftOut>,
    pub url: Option<String>,
}

/// Candidate signals that schema v4 stores (empty before it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CandidateSignals {
    /// Materials the syllabus links to (sync, S5).
    pub linked_from_syllabus: BTreeSet<String>,
    /// The LMS front page (sync, S4).
    pub front_page: BTreeSet<String>,
    /// The outline a folder's `course.toml` names.
    pub named_in_course_toml: BTreeSet<String>,
    /// The student's add (true) or remove (false), by material id; and a removal (false) by
    /// content (`content_key`), for one whose material is gone.
    pub choices: BTreeMap<String, bool>,
    /// The stored choices couldn't be read: every material counts as removed, and no model
    /// reads any (`BlockReason::SourceChoicesUnreadable`), until the student picks again.
    pub choices_unreadable: bool,
}

impl CandidateSignals {
    /// The student's add (true) or remove (false) of the material, if they chose: for the
    /// material itself, else for its content.
    pub fn choice(&self, material_id: &str, content_hash: Option<&str>) -> Option<bool> {
        if self.choices_unreadable {
            return Some(false);
        }
        let by_content = || self.choices.get(&content_key(content_hash?)).copied();
        self.choices.get(material_id).copied().or_else(by_content)
    }

    /// `choice` of `material`.
    pub fn choice_of(&self, material: &Material) -> Option<bool> {
        self.choice(&material.id, material.content_hash.as_deref())
    }
}

/// The key of a removal by content in `CandidateSignals::choices` (no material id starts like
/// this: they start with their source's).
pub fn content_key(content_hash: &str) -> String {
    format!("{CONTENT_KEY}{content_hash}")
}

const CONTENT_KEY: &str = "content:";

/// Whether `key` is one of `content_key`.
pub(crate) fn is_content_key(key: &str) -> bool {
    key.starts_with(CONTENT_KEY)
}

/// One material as scoring sees it.
#[derive(Clone, Debug)]
pub struct CandidateMaterial<'a> {
    pub material: &'a Material,
    pub module_name: Option<&'a str>,
    pub chunk_count: u32,
    /// Characters of text (only needed for the LMS syllabus).
    pub text_chars: usize,
    /// The text names a calendar word (only needed for announcements).
    pub names_calendar: bool,
    /// The text gives one of the course's dates, or may (`gives_date`; only needed for
    /// announcements).
    pub gives_date: bool,
    /// The kinds of dates that the scan finds in it (only needed for announcements).
    pub(super) scanned: BTreeSet<FoundDate>,
    /// The calendar in force or a waiting proposal quotes it for a date.
    pub quoted: bool,
    /// It gave a date in force, and those words aren't in it any more.
    pub edited: bool,
    /// How many years before the course the title names; 0 if none, or the course's own, and for
    /// an announcement.
    pub years_before: usize,
    /// What the title names by itself, with its score.
    pub title_names: Option<(CandidateReason, u32)>,
    /// The title alone doesn't say that this is the outline (it is the course's own, or one that
    /// much else has too), and the text has the course's dates.
    pub dated_title: bool,
    /// The title is that of graded work (D34).
    pub graded: bool,
}

/// A candidate with its score (higher first).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScoredCandidate {
    pub candidate: CalendarCandidate,
    pub score: u32,
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid candidate regex")
}

/// The names that say it outright: they come first, they count in a series too ("Week 1 -
/// Syllabus"), and no word for graded work beside them keeps them out.
static TITLE_SYLLABUS: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)syllab(?:us|i)(?:\d|(?-u:\b))|course\s*outline(?-u:\b)|(?:课程|教学)大纲|(?:課程|教學)大綱",
    )
});

/// Names of an outline. A title is matched as `plain_title` writes it.
static TITLE_OUTLINE: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)syllab(?:us|i)(?:\d|(?-u:\b))|course\s*outline(?-u:\b)|(?-u:\b)(?:outline",
        r"|(?:course|module|unit|subject|seminar)\s*(?:guide|handbook|booklet|descriptor|specification|profile)",
        r"|module\s+document|(?:course|module|seminar|teaching)\s+plan|(?:course|module|teaching)\s+programme",
        r"|(?:lehrveranstaltungs|veranstaltungs|vorlesungs|(?:pro|haupt|ober|block)?seminar|kurs)\s?(?:plan|programm|beschreibung|[üu]e?bersicht|gliederung|konzept|ablauf)",
        r"|modul\s?beschreibung|semester\s?programm",
        r")(?-u:\b)",
        // "demo101outline.pdf"; "essay2outline" is a piece of work's.
        r"|\d{3}outline(?-u:\b)",
        // "Plan de cours", "Livret du cours"; "Plan du cours 3" is a lecture's.
        r"|(?-u:\b)(?:plan\s?de\s?cours|(?:plan|livret|guide|fiche|brochure|descripti(?:f|on)|fiche\s+descriptive|programme|pr[ée]sentation|organisation)",
        r"(?:\s+(?:d[ée]taill[ée]e?|g[ée]n[ée]rale?|d'accueil))?\s+(?:d[eu]\s+(?:cours|s[ée]minaire|module|trimestre)|(?:de\s+l'|d')(?:enseignement|ue)))(?:\s*$|\s*[^\s\d]|\s*\d{4})",
        // "Programm des Seminars", "Plan der Vorlesung".
        r"|(?:(?-u:\b)(?:plan|programm|ablauf|gliederung|ue?bersicht|beschreibung)|übersicht)\s+(?:des|der|zum|zur)\s+(?:seminars?|kurse?s?|vorlesung|lehrveranstaltung)(?:\s*$|\s*[^\s\d]|\s*\d{4})",
        r"|(?:课程|教学|授课|开课)(?:大纲|计划|说明|概要|须知|介绍|手册)|(?:課程|教學|授課|開課)(?:大綱|計[畫劃]|說明|概要|須知|介紹|手冊)",
    ))
});

static TITLE_SCHEDULE: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?-u:\b)(?:schedule|course\s+calendar|important\s+dates|key\s+dates|timetable",
        r"|(?:calendrier|planning|horaire|programme|d[ée]roulement)\s+(?:des\s+s[ée]ances|du\s+(?:cours|s[ée]minaire|trimestre|semestre))|calendrier\s+des\s+cours|dates\s+importantes",
        r"|(?:semester|termin|sitzungs)\s?(?:plan|[üu]e?bersicht)|(?:sitzungs|seminar|vorlesungs|kurs)\s?termine)(?-u:\b)",
        r"|(?:课程|教学|授课|上课|学期)(?:安排|日历|进度)|(?:課程|教學|授課|上課|學期)(?:安排|日曆|進度)|日程|时间表|時間表",
    ))
});

static TITLE_INFO: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?-u:\b)(?:(?:course|module|unit|subject)\s+(?:info(?:rmation)?|overview|description|details)|info(?:rmation)?\s+sheet",
        r"|(?:kurs|seminar|vorlesungs)\s?info(?:rmation(?:en)?|s)?|info(?:rmation(?:en|s)?|s)?\s+(?:zum\s+(?:seminar|kurs)|zur\s+(?:vorlesung|lehrveranstaltung)|sur\s+le\s+(?:cours|s[ée]minaire)))(?-u:\b)",
        r"|课程信息|課程資訊|课程简介|課程簡介",
    ))
});

/// Names that an outline may have, and much else too: one counts only with the course's dates in
/// its text (`has_schedule`).
static TITLE_LIKELY: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?-u:\b)(?:(?:learning|study|class|paper|teaching|week\s+by\s+week|weekly)\s+(?:guide|plan|programme|information|overview|handbook)",
        // (A list of the class or of a tutorial is of the people in it.)
        r"|lecture\s+list|(?:seminar|tutorial|lecture|class)\s+(?:programme|plan|information)|programme\s+of\s+(?:lectures|seminars)|course\s+document",
        r"|organisatorisches|modul\s?[üu]e?bersicht|(?:themen|uebungs|ubungs|arbeits|zeit|ablauf)\s?(?:plan|[üu]e?bersicht)|termine",
        r"|fiche\s+(?:ue|de\s+l'ue)|guide\s+p[ée]dagogique|informations\s+(?:pratiques|g[ée]n[ée]rales)|calendrier|planning",
        r")(?-u:\b)|übungs\s?plan(?-u:\b)",
    ))
});

/// The outline of a piece of work or of one lecture: "Essay 1 outline", "Essay 2 - draft outline",
/// "Lecture 3 outline", "Outline of the argument", "Outline - Essay.docx". ("Outline Report
/// Writing" is of a course with such a name.)
static PART_OUTLINE: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        concat!(
            r"(?i)(?-u:\b)(?:(?:essay|report|project|proposal|thesis|dissertation|presentation|speech|argument|chapter|ch|assignment|homework|hw|lab|quiz|test|exam|midterm|case\s+study|literature\s+review|(?:final|term|research)\s+paper)\s*(?:#?\s*\d{{1,2}})?(?:\s+(?:draft|detailed|rough|final|annotated|first|second))*\s+outline",
            r"|(?:lecture|lec|class|topic|unit|module|paper|part)\s*#?\s*\d{{1,2}}\s+outline",
            r"|outline\s+(?:of|for)\s+(?:the|your|my|an?)\s+(?:essay|report|project|proposal|thesis|dissertation|presentation|speech|argument|chapter|paper|lecture|talk)",
            r"|outline\s+(?:(?:of|for)\s+)?(?:essay|report|paper|thesis)\s*(?:\d{{1,2}})?(?:\s+{FILE_TYPE})?\s*$)(?:\W|$)",
        ),
        FILE_TYPE = FILE_TYPE
    ))
});

/// The type of a file at the end of its name.
const FILE_TYPE: &str = "(?:pdf|docx?|html?|md|txt|rtf|odt)";

/// Words for graded work in other languages than English, where they stand before an outline's
/// name: "Devoir 2 - Plan de cours", "作业2 教学计划". After it they are about the course: "Plan de
/// cours et examens", "课程介绍及考试安排". A Chinese one that goes on is another word: 作業系統
/// (operating systems), 作业治疗学 (occupational therapy).
static GRADED_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:^|\W)(?:devoirs?|travail\s*\d{1,2}|examen|corrig[ée]s?|hausarbeit(?:en)?|hausaufgaben?|aufgaben?\s*\d{1,2}|klausur)(?:\W|$)",
        r"|(?:作[业業]|[试試]卷|答案|考[试試]|期[中末])(?:要求)?(?:$|[^\p{Han}]|[一二三四五六七八九十])|期[中末][考作测測]",
    ))
});
/// "教学计划作业.docx"; "课程信息及作业.pdf" is about the course and its homework.
static GRADED_AT_END: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?:^|[^及和与與、\s])\s*作[业業]\s*\d{{0,2}}\s*{FILE_TYPE}?\s*$"
    ))
});
/// More than one piece of graded work: they count where a title names no outline ("Statistics
/// assignments.pdf"; "Statistics outline and assignments.pdf" is the course's).
static GRADED_PLURAL: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:assignments|homeworks|problem\s+sets|psets|quizzes|exams|midterms|tests|lab\s+reports)(?-u:\b)",
    )
});
/// "Course information and exam dates", "… with midterm and exam dates", "… assignment due dates":
/// these are dates of the course.
static GRADED_DATES: LazyLock<Regex> = LazyLock::new(|| {
    let graded = "(?:exam|mid-?\\s?term|quiz|test|assignment|homework)";
    regex(&format!(
        r"(?i)(?-u:\b){graded}(?:\s+(?:and|&)\s+{graded})?\s+(?:due\s+)?dates?(?-u:\b)"
    ))
});
/// "ASSIGNMENT2", "Quiz1"; "TEST101" is a course's code.
static GRADED_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(assignment|homework|quiz|exam|midterm|test|devoir|klausur)(\d{1,2})(?-u:\b)",
    )
});
/// Lists of the people in a course, or of their marks ("Statistics class list.docx"); a lecture
/// list and a reading list are none.
static PEOPLE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:sign\s?-?ups?|groups|participants|students|roster|grades|marks|teilnehmerliste)(?-u:\b)|liste\s+des\s+[ée]tudiant|名[单單]",
    )
});

/// What a title calls a pattern for an outline.
const PATTERN: &str = "(?:template|sample|vorlage|muster|mod[èe]le)";

/// "Sample syllabus", "Muster für den Seminarplan": a pattern's word right before the name. (A
/// course may be about "Sample surveys".)
static PATTERN_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b){PATTERN}\s+(?:(?:of|for|an?|the|de|d'une?|für|den|einen?)\s+)*$"
    ))
});
/// "Syllabus template v2.docx", "Seminar plan template for presenters": a pattern's word after the
/// name, and no name of its own ("Syllabus - Sample Surveys").
static PATTERN_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)^\s*{PATTERN}(?-u:\b)(?P<whose>\s+(?:for|of|für|pour|de)\s)?(?P<rest>.*)$"
    ))
});

/// A week's or a session's number: "Module guide, week 3", "Seminarplan Sitzung 3", "教学计划 第3周".
static PART_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:(?P<session>sessions?)|weeks?|wk|semaines?|sitzung(?:en)?|wochen?)\s*#?\s*(?P<n>\d{1,2})(?-u:\b)|s[ée]ances?\s*(?P<seance>\d{1,2})(?-u:\b)|第\s*(?P<zh>\d{1,2}|[一二三四五六七八九十]{1,3})\s*(?:[周週讲講课課]|次[课課])",
    )
});

static START_MODULE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:start\s+here|getting\s+started|course\s+info(?:rmation)?|course\s+overview|welcome)(?-u:\b)|课程信息|课程简介|开始",
    )
});

/// Calendar words beyond the scan's keyword classes: what makes an announcement or a chunk
/// about the calendar.
static CALENDAR_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:reading\s+week|mid-?terms?|exams?|schedule|week\s*\d{1,2})(?-u:\b)|第\s*\d{1,2}\s*[周週]|期中|期末",
    )
});

/// How many calendar words `text` names (the scan's keyword classes and `CALENDAR_WORDS`).
pub fn calendar_words(text: &str) -> usize {
    CALENDAR_WORDS.find_iter(text).count() + scan::keyword_count(text)
}

/// A course code's letters and digits, without its ending ("DEMO101" of "DEMO101H1").
static CODE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^([a-z]{2,6})(\d{2,5})(?:[a-z]\d?)?$"));
/// A code written in two words ("DEMO 101"), or any other word before a number ("Law 2026").
static SPACED_CODE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)(?-u:\b)([a-z]{2,6})[\s-](\d{2,5}(?:[a-z]\d?)?)(?-u:\b)"));

/// Words of a title beside the course's own name that say nothing about what is in it: its
/// session ("F26", "Fall 2026") and section, a version, the type of a document.
static PLAIN_WORD: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^(?:(?:19|20)\d{2}",
        r"|(?:fall|autumn|winter|spring|summer|automne|hiver|printemps|[ée]t[ée]|wise|sose|fa|wi|sp|su|ws|ss|[fwsyh])(?:(?:20)?[2-4]\d)?",
        r"|[aep](?:20)?[2-4]\d|so|se|wintersemester|sommersemester|michaelmas|hilary|lent|trinity",
        r"|term|semester|trimester|tri|session|section|sec|lec|(?:lec|l)\d{4}",
        r"|[春夏秋冬]季?|学期|學期",
        r"|v\d|draft|updated|revised|the|course|handbook|guide|booklet|descriptor|information|info",
        r"|pdf|docx?|html?|md|txt|rtf|odt)$",
    ))
});

/// The lower-case words of a title. Two that are a code together (`is_code`) are one.
fn title_words(title: &str, is_code: impl Fn(&str) -> bool) -> Vec<String> {
    // "DEMO101Outline", "WritingPlainly"; "DEMO101H1" and "F26" stay whole.
    static JOINED: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(\p{Ll})(\p{Lu})|(\d)(\p{Lu}\p{Ll})"));
    // "DEMO101数字人文导论2026"
    static HAN: LazyLock<Regex> = LazyLock::new(|| regex(r"\p{Han}+"));
    let title: String = title.nfc().collect();
    let title = JOINED.replace_all(&title, "$1$3 $2$4");
    let title = HAN.replace_all(&title, " $0 ");
    let title = title.replace('_', " ").to_lowercase();
    // "Trimester 2" is a session like "Trimester".
    static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?-u:\b)(tri(?:mester)?|term|semester|session|section|sec)\s+\d{1,2}(?-u:\b)")
    });
    let title = NUMBERED.replace_all(&title, "$1");
    let title = SPACED_CODE.replace_all(&title, |found: &Captures<'_>| {
        let code = format!("{}{}", &found[1], &found[2]);
        if is_code(&code) {
            code
        } else {
            found[0].to_string()
        }
    });
    let words = title.split(|c: char| !c.is_alphanumeric());
    words
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// Which of a title's words say nothing about what is in it (`PLAIN_WORD`). "2026-27", "S1
/// 2027": short numbers mean something only beside a year ("26-27" is one).
fn plain_words(words: &[String]) -> impl Fn(&String) -> bool + use<> {
    let is_year = |word: &String| word.len() == 4 && word.starts_with("20");
    let short_year = |pair: &[String]| {
        let year = |word: &String| word.parse().ok().filter(|year| (20..50).contains(year));
        let (first, second): (Option<u32>, Option<u32>) = (year(&pair[0]), year(&pair[1]));
        first.is_some_and(|year| Some(year + 1) == second)
    };
    let has_year = words.iter().any(is_year) || words.windows(2).any(short_year);
    move |word: &String| {
        let beside_a_year = |word: &str| {
            matches!(
                word.as_bytes(),
                [b'2'..=b'4', b'0'..=b'9'] | [b'1'..=b'3'] | [b's' | b't', b'1'..=b'3']
            )
        };
        PLAIN_WORD.is_match(word) || has_year && beside_a_year(word)
    }
}

/// How far a title is the course's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CourseTitle {
    /// Its code, perhaps with its name, and `PLAIN_WORD`s.
    Whole,
    /// It begins with the course's name: a chapter or a textbook may too.
    Begins,
}

/// A course's code as one word, and without its ending.
#[derive(Clone, Debug, PartialEq, Eq)]
struct OwnCode {
    full: String,
    core: String,
}

impl OwnCode {
    /// The first word of `code` that is one; a session may stand before it ("FA26-BIO-101-01").
    fn of(code: &str) -> Option<OwnCode> {
        let words = title_words(code, |_| true);
        words.into_iter().find_map(|full| {
            if PLAIN_WORD.is_match(&full) {
                return None;
            }
            // A code of another form ("6DEMO304") has no ending that could be left out.
            let core = match CODE.captures(&full) {
                Some(found) => format!("{}{}", &found[1], &found[2]),
                None => {
                    let has = |is: fn(&char) -> bool| full.chars().any(|c| is(&c));
                    let is_code = has(char::is_ascii_digit) && has(char::is_ascii_alphabetic);
                    (is_code && full.len() >= 4).then(|| full.clone())?
                }
            };
            Some(OwnCode { full, core })
        })
    }

    /// Whether a word is this code, perhaps with a section's letter or a session after it
    /// ("demo101h1f", "demo101f26"): "demo1010" is another course, "demo101a2" a piece of work.
    fn is(&self, word: &str) -> bool {
        static HALF: LazyLock<Regex> = LazyLock::new(|| regex(r"^[hy]\d[fsy]?$"));
        let says_nothing = |after: &str| {
            !after.starts_with(|c: char| c.is_ascii_digit())
                && (after.len() <= 1 || PLAIN_WORD.is_match(after))
        };
        let without_ending = self.full == self.core;
        word.strip_prefix(&self.full).is_some_and(says_nothing)
            || word
                .strip_prefix(&self.core)
                .is_some_and(|after| says_nothing(after) || without_ending && HALF.is_match(after))
    }
}

/// What a course is called, as titles are compared with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnName {
    code: Option<OwnCode>,
    /// The words of its name without code, section and session.
    words: Vec<String>,
    /// The numbers in its code and its name, each with the word before it: ("hist", "2025"),
    /// ("since", "2001"). They may look like years.
    numbers: Vec<(String, String)>,
}

impl OwnName {
    pub(super) fn of(course: &Course) -> OwnName {
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"(\p{L}*)[^\p{L}\p{N}]*(\p{N}+)"));
        let code = course.code.as_deref().unwrap_or_default();
        let both = format!("{code}; {}", course.name).to_lowercase();
        let numbers = NUMBER.captures_iter(&both);
        let mut own = OwnName {
            code: OwnCode::of(code),
            words: Vec::new(),
            numbers: numbers
                .map(|found| (found[1].to_string(), found[2].to_string()))
                .collect(),
        };
        let words = own.title_words(&course.name);
        let plain = plain_words(&words);
        own.words = own.without_code(words);
        while own.words.last().is_some_and(&plain) {
            own.words.pop();
        }
        own
    }

    fn is_code(&self, word: &str) -> bool {
        self.code.as_ref().is_some_and(|code| code.is(word))
    }

    /// Whether this is the course's code as words write it ("DEMO101", "demo 101"). Its name can have
    /// it too, where it has none of its own.
    pub(super) fn has_code(&self, code: &str) -> bool {
        static CODE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(\p{L}+)[^\p{L}\p{N}]*(\p{N}+)"));
        let code = code.to_lowercase();
        let number = CODE.captures(&code);
        let number = number.map(|found| (found[1].to_string(), found[2].to_string()));
        number.is_some_and(|number| self.numbers.contains(&number))
            || title_words(&code, |_| true)
                .iter()
                .any(|word| self.is_code(word))
    }

    /// (Only its own code is put together: "Contract Law 2026" ends in a year.)
    pub(super) fn title_words(&self, title: &str) -> Vec<String> {
        title_words(title, |word| self.is_code(word))
    }

    /// The words after the code and the section ("DEMO101H1 F LEC0101 Intro to …").
    fn without_code(&self, words: Vec<String>) -> Vec<String> {
        let plain = plain_words(&words);
        let words = words.into_iter().filter(|word| !self.is_code(word));
        words.skip_while(plain).collect()
    }

    /// Whether `title` is the course's own ("DEMO101 Intro to Demo Studies F26.pdf"), and what
    /// else it says.
    fn title(&self, title: &str) -> Option<(CourseTitle, Vec<String>)> {
        let words = self.title_words(title);
        let named = words.iter().any(|word| self.is_code(word));
        let plain = plain_words(&words);
        let mut rest = self.without_code(words);
        let begins = !self.words.is_empty() && rest.starts_with(&self.words);
        if begins {
            rest.drain(..self.words.len());
        }
        if named && rest.iter().all(plain) {
            Some((CourseTitle::Whole, rest))
        } else {
            begins.then_some((CourseTitle::Begins, rest))
        }
    }

    /// Where `title` has the course's whole name.
    fn name_in(&self, title: &str) -> Option<Range<usize>> {
        static WORD: LazyLock<Regex> = LazyLock::new(|| regex(r"[\p{L}\p{N}]+"));
        let words: Vec<_> = WORD.find_iter(title).collect();
        let mut windows = words.windows(self.words.len().max(1));
        let found = windows.find(|window| {
            let lower = window.iter().map(|word| word.as_str().to_lowercase());
            lower.eq(self.words.iter().cloned())
        })?;
        Some(found.first()?.start()..found.last()?.end())
    }

    /// Whether a title has the course's code or its name.
    fn is_in(&self, title: &str) -> bool {
        let words = self.title_words(title);
        words.iter().any(|word| self.is_code(word)) || self.name_in(&plain_title(title)).is_some()
    }
}

/// A title with its words apart, as people write it: file names join them in many ways
/// ("DEMO_Syllabus_F26.pdf", "module-guide.pdf", "CourseOutline2026.pdf"), and on a Mac an accent
/// may be a character of its own.
fn plain_title(title: &str) -> String {
    static JOINED: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(\p{Ll})(\p{Lu}|\d)|(\d)(\p{Lu}\p{Ll})"));
    let title: String = title.nfc().collect();
    let title = title.replace(['_', '-', '+', '.'], " ").replace('’', "'");
    JOINED.replace_all(&title, "$1$3 $2$4").into_owned()
}

/// What a title names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TitleName {
    /// The course's outline, schedule or information, with its score.
    Course(CandidateReason, u32),
    /// The same of a part: of a piece of work, of one week, or a pattern for one.
    Part,
    /// Something that may be the outline.
    Likely,
}

fn title_name(title: &str, own: &OwnName) -> Option<TitleName> {
    let mut title = plain_title(title);
    // "Senior Project Outline" in the course "Senior Project"
    if let Some(name) = own.name_in(&title) {
        title.replace_range(name, " ");
    }
    let title = title.as_str();
    let one_week = || names_one_week(title);
    if let Some(outline) = TITLE_OUTLINE.find(title) {
        let is_syllabus = TITLE_SYLLABUS.is_match(title);
        let is_part = PART_OUTLINE.is_match(title) && !is_syllabus
            || is_pattern(title, outline.range())
            || one_week() && !is_syllabus;
        let score = match is_syllabus {
            true => SCORE_OUTLINE,
            false => SCORE_OUTLINE_NAME,
        };
        return Some(match is_part {
            true => TitleName::Part,
            false => TitleName::Course(CandidateReason::TitleOutline, score),
        });
    }
    // (A schedule of one week counts by its title, as it did before the other names.)
    if TITLE_SCHEDULE.is_match(title) {
        let (reason, score) = (CandidateReason::TitleSchedule, SCORE_SCHEDULE);
        return Some(TitleName::Course(reason, score));
    }
    if TITLE_INFO.is_match(title) {
        return Some(match one_week() {
            true => TitleName::Part,
            false => TitleName::Course(CandidateReason::TitleInfo, SCORE_INFO),
        });
    }
    TITLE_LIKELY.is_match(title).then_some(TitleName::Likely)
}

/// `title` without the marks of a copy, a version, a school year and a section ("(1)", "v2",
/// "Copy of", "2026-27", "Section B", "2班").
fn without_copies(title: &str) -> String {
    static COPY: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)\(\d\)|(?-u:\b)(?:v\s*\d{1,2}|copy(?:\s+of)?|20\d{2}\s*[-/ ]\s*[2-4]\d|sec(?:tion)?[\s-]+[a-z])(?-u:\b)|\d{1,2}\s*班",
        )
    });
    COPY.replace_all(&title.replace('_', " "), " ").into_owned()
}

/// The words of a title that say what it is about: no session, type of a document, version,
/// section or copy.
fn extra_words(text: &str) -> Vec<String> {
    let mut words = title_words(&without_copies(text), |_| false);
    words.retain(|word| !PLAIN_WORD.is_match(word));
    words
}

/// "Sample syllabus", "Syllabus template": `outline` is where the title names it.
fn is_pattern(title: &str, outline: Range<usize>) -> bool {
    let after = PATTERN_AFTER.captures(&title[outline.end..]);
    let is_number = |word: &String| word.chars().all(|c| c.is_ascii_digit());
    let ends_so = after.is_some_and(|found| {
        found.name("whose").is_some() || extra_words(&found["rest"]).iter().all(is_number)
    });
    ends_so || PATTERN_BEFORE.is_match(&title[..outline.start])
}

/// Which parts of the course a title numbers: "DEMO101 Session 3.pdf" is one of a series, and so
/// are "Course guide section 3" and "Section 3 outline". Not the term an outline is for ("Session 1
/// Unit Outline"), nor the section of the class after its name ("Outline Section 2").
fn numbered_parts(title: &str, own: &OwnName) -> Vec<String> {
    static PART: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:tri(?:mester)?|term|semester|session|(?P<section>section|sec))\s*#?\s*(?P<n>\d{1,2})(?-u:\b)",
        )
    });
    static GUIDE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?:guide|handbook|booklet)(?-u:\b)"));
    let names_outline = title_name(title, own).is_some();
    let plain = plain_title(title);
    let follows_outline = |at: usize| {
        let names = [&TITLE_OUTLINE, &TITLE_SCHEDULE, &TITLE_INFO, &TITLE_LIKELY];
        let mut before = names.iter().filter_map(|names| names.find(&plain[..at]));
        before.any(|name| !GUIDE.is_match(name.as_str()))
    };
    let parts = PART.captures_iter(&plain).filter(|found| {
        let is_section = found.name("section").is_some();
        let at = found.get(0).map_or(0, |whole| whole.start());
        !names_outline || is_section && !follows_outline(at)
    });
    parts.map(|found| found["n"].to_string()).collect()
}

/// Whether a title is about one or a few weeks or sessions of the course. ("Weeks 1-12" are all
/// of it; "Summer Session 2", "Session 1, 2026" and "Session 1 Unit Outline" say when it is
/// taught.)
fn names_one_week(title: &str) -> bool {
    static TO: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s*(?:-|–|—|to|through|thru|bis|[àa至到]|/)?\s*(?:(?:weeks?|wk|semaines?|wochen?|sessions?|sitzung(?:en)?|s[ée]ances?)\s*#?\s*|第\s*)?(\d{1,2})(?-u:\b)",
        )
    });
    static TERM: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:^|\D)20\d{2}(?:\D|$)|(?-u:\b)(?:unit|subject|module)\s+outline(?-u:\b)|(?-u:\b)(?:fall|autumn|winter|spring|summer|[ée]t[ée]|hiver|automne|printemps)\W*session",
        )
    });
    let number = |text: &str| text.parse::<u32>().unwrap_or(0);
    let mut range_end = 0;
    PART_NUMBER.captures_iter(title).any(|found| {
        let whole = found.get(0).map_or(0..0, |m| m.range());
        // "Week 13" in "Week 1 to Week 13" ends a range.
        if whole.start < range_end {
            return false;
        }
        let first = ["n", "seance", "zh"]
            .iter()
            .find_map(|name| found.name(name))
            .map(|first| number(first.as_str()));
        let is_term = first.is_some_and(|first| (1..=3).contains(&first)) && TERM.is_match(title);
        if found.name("session").is_some() && is_term {
            return false;
        }
        let to = TO.captures(&title[whole.end..]);
        let last = to.as_ref().and_then(|to| to.get(1));
        if let Some(last) = &last {
            range_end = whole.end + last.end();
        }
        match (first, last) {
            (Some(first), Some(last)) => number(last.as_str()) < first + MIN_DATED_WEEKS as u32,
            _ => true,
        }
    })
}

fn is_document(material: &Material) -> bool {
    matches!(material.kind, MaterialKind::File | MaterialKind::Page)
}

/// What the titles of a series have in common: "Module Guide 3" and "Module Guide 4", "1.0 Module
/// Overview" and "2.0 Module Overview", "Unit overview: maps" and "Unit overview: rivers". One
/// that says no more than the name ("Module guide.pdf", "DEMO101 Unit outline (1).pdf"), or that
/// has the course's own, is in no series with those.
fn title_key(title: &str, own: &OwnName) -> String {
    // A "Unit outline" isn't one of the essays' and lectures' outlines.
    static KIND: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?-u:\b)(?:course|module|unit|subject|seminar|class|paper)\s+$"));
    let mut plain = plain_title(title).to_lowercase();
    if let Some(name) = own.name_in(&plain) {
        plain.replace_range(name, " ");
    }
    let in_series = [&TITLE_OUTLINE, &TITLE_INFO]
        .iter()
        .find_map(|names| names.find(&plain));
    let Some(name) = in_series else {
        let is_small = |word: &&str| word.len() <= 2 && word.parse::<u32>().is_ok();
        let words = plain.split(|c: char| !c.is_alphanumeric());
        return words.filter(|word| !is_small(word)).collect();
    };
    let start = KIND.find(&plain[..name.start()]);
    let start = start.map_or(name.start(), |kind| kind.start());
    let says_more = |text: &str| {
        let words = own.title_words(&without_copies(text));
        let mut others = words.iter().filter(|word| !own.is_code(word));
        others.any(|word| !PLAIN_WORD.is_match(word))
    };
    let alone = !says_more(&plain[..start])
        && !says_more(&plain[name.end()..])
        && numbered_parts(title, own).is_empty();
    let name: Vec<&str> = plain[start..name.end()]
        .split_whitespace()
        .take(2)
        .collect();
    format!("{} {alone} {}", name.join(" "), own.is_in(title))
}

/// How many documents there are of each `title_key`. Copies, versions, sections, years and file
/// types of one document are one ("Outline.pdf", "Outline (1).pdf", "Outline.docx"), but numbered
/// parts of the course (`numbered_parts`) and pages with the very same title are as many as they
/// are: every module has its "Module overview". What is a part's by its title counts for none.
fn count_titles<'a>(
    titles: impl Iterator<Item = &'a str>,
    own: &OwnName,
) -> HashMap<String, usize> {
    let mut same: HashMap<(String, String), HashMap<String, usize>> = HashMap::new();
    for title in titles.filter(|title| title_name(title, own) != Some(TitleName::Part)) {
        let words = [extra_words(title), numbered_parts(title, own)].concat();
        let document = (title_key(title, own), words.join(" "));
        let titles = same.entry(document).or_default();
        *titles.entry(title.to_lowercase()).or_default() += 1;
    }
    let mut counts = HashMap::new();
    for ((key, _), titles) in same {
        *counts.entry(key).or_default() += titles.into_values().max().unwrap_or(0);
    }
    counts
}

/// What the text of a document must have for its title to count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NeedsDates {
    /// A date beside a calendar word.
    Any,
    /// A dated schedule.
    Schedule,
}

/// What a document's title says about it in its course.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TitleSays {
    /// It names the outline, a schedule or course information.
    names: Option<(CandidateReason, u32)>,
    /// It may be the outline's though it doesn't say so: what its text must have then.
    needs: Option<NeedsDates>,
    /// The student sees it listed without its text too (a file not downloaded yet, or a scan).
    lists_without_text: bool,
}

/// What `title` says about a document; `repeated`: others have the same (`title_key`).
fn title_says(title: &str, own: &OwnName, repeated: bool) -> TitleSays {
    let name = title_name(title, own);
    let repeated = repeated && !TITLE_SYLLABUS.is_match(&plain_title(title));
    let names = match name {
        Some(TitleName::Course(reason, score)) if !repeated => Some((reason, score)),
        _ => None,
    };
    let needs = match own.title(title) {
        Some((CourseTitle::Whole, _)) if !repeated => Some(NeedsDates::Any),
        Some((CourseTitle::Begins, rest)) if is_list_of_people(&rest) => None,
        Some(_) => Some(NeedsDates::Schedule),
        None => (names.is_none() && name.is_some()).then_some(NeedsDates::Schedule),
    };
    // "DEMO101 Honours Thesis Outline" may be the course's, and so may be "DEMO101.pdf".
    let part = name == Some(TitleName::Part) && PART_OUTLINE.is_match(&plain_title(title));
    TitleSays {
        names,
        needs,
        lists_without_text: needs == Some(NeedsDates::Any) || part && own.is_in(title),
    }
}

/// Whether the words after the course's name call it a list of people (`PEOPLE`).
fn is_list_of_people(rest: &[String]) -> bool {
    let is_list = |at: usize| {
        let before = at.checked_sub(1).map(|at| rest[at].as_str());
        rest[at] == "list" && !matches!(before, Some("lecture" | "reading"))
    };
    (0..rest.len()).any(is_list) || PEOPLE.is_match(&rest.join(" "))
}

/// Whether the title is that of graded work (D34), the course's own name aside ("Test Design
/// homework" in "Test Design"), and doesn't name the calendar itself ("Exam schedule",
/// "Syllabus", "Unit outline with quiz dates"). A name that an outline shares with other things
/// doesn't count there: "Assignment2_TeachingPlan".
fn is_graded(title: &str, own: &OwnName) -> bool {
    let mut plain = plain_title(title);
    if let Some(name) = own.name_in(&plain) {
        plain.replace_range(name, " ");
    }
    let name = title_name(title, own);
    if matches!(name, Some(TitleName::Course(..))) {
        if TITLE_SYLLABUS.is_match(&plain) || TITLE_SCHEDULE.is_match(&plain) {
            return false;
        }
        plain = GRADED_DATES.replace_all(&plain, " ").into_owned();
    }
    let apart = |found: &Captures<'_>| match own.is_code(&found[0].to_lowercase()) {
        true => found[0].to_string(),
        false => format!("{} {}", &found[1], &found[2]),
    };
    let plain = GRADED_NUMBER.replace_all(&plain, apart);
    let names = [&TITLE_OUTLINE, &TITLE_INFO, &TITLE_LIKELY];
    let outline = names.iter().filter_map(|names| names.find(&plain));
    let before = outline.map(|name| name.start()).min();
    let begins = || matches!(own.title(title), Some((CourseTitle::Begins, _)));
    has_an_assessment_word(&plain)
        || before.is_some_and(|end| GRADED_BEFORE.is_match(&plain[..end]))
        || before.is_some() && GRADED_AT_END.is_match(&plain)
        || name.is_none() && begins() && GRADED_PLURAL.is_match(&plain)
}

/// Whether a text has the course's schedule, in any language whose dates PageLamp reads: dated
/// weeks, or many lines that each begin with a date, over more than one month. Dates of other
/// years than the one the course starts in (`start`) and the next don't count: last year's
/// schedule, a chronology, a reading list.
fn has_schedule(parts: &[TextPart], start: Option<NaiveDate>) -> bool {
    // A date is read without a year that no course has ("Sept 15, 1925").
    static YEAR_AFTER: LazyLock<Regex> = LazyLock::new(|| regex(r"^,?\s*([12]\d{3})(?-u:\b)"));
    let is_near = |year: i32| start.is_none_or(|start| (0..=1).contains(&(year - start.year())));
    let (mut days, mut months) = (BTreeSet::new(), BTreeSet::new());
    for part in parts {
        let order = numeric_order(&part.text);
        for line in part.text.lines() {
            let Some(date) = find_dates(line, order).into_iter().next() else {
                continue;
            };
            let before = line.get(..date.range.start).unwrap_or(line);
            // (A row's other cells don't count: "Week", "A long topic", "Sept 15".)
            let before = before.rsplit('\t').next().unwrap_or_default();
            let after = YEAR_AFTER.captures(line.get(date.range.end..).unwrap_or_default());
            let written = after.and_then(|found| found[1].parse().ok());
            let near = date.start.year.or(written).is_none_or(is_near);
            if near && before.chars().count() <= LINE_START_CHARS {
                days.insert((date.start.month, date.start.day));
                months.insert(date.start.month);
                if days.len() >= MIN_DATED_LINES && months.len() > 1 {
                    return true;
                }
            }
        }
    }
    scan::dated_weeks(parts, is_near) >= MIN_DATED_WEEKS
}

/// The reason and score of one material, if it is a candidate by itself.
fn signal(
    entry: &CandidateMaterial<'_>,
    signals: &CandidateSignals,
    announcement_ok: bool,
) -> Option<(CandidateReason, u32)> {
    let material = entry.material;
    let id = material.id.as_str();
    match material.kind {
        MaterialKind::ExternalLink => return None,
        MaterialKind::Syllabus => {
            return (entry.text_chars >= MIN_SYLLABUS_CHARS)
                .then_some((CandidateReason::Syllabus, SCORE_SYLLABUS));
        }
        MaterialKind::Announcement => {
            return announcement_ok.then_some((CandidateReason::Announcement, SCORE_ANNOUNCEMENT));
        }
        MaterialKind::File | MaterialKind::Page => {}
    }
    if signals.named_in_course_toml.contains(id) {
        return Some((CandidateReason::NamedInCourseToml, SCORE_NAMED));
    }
    if entry.graded {
        return None;
    }
    let base = [
        signals
            .linked_from_syllabus
            .contains(id)
            .then_some((CandidateReason::LinkedFromSyllabus, SCORE_LINKED)),
        entry.title_names,
        entry
            .dated_title
            .then_some((CandidateReason::TitleOutline, SCORE_DATED_TITLE)),
        signals
            .front_page
            .contains(id)
            .then_some((CandidateReason::FrontPage, SCORE_FRONT_PAGE)),
    ]
    .into_iter()
    .flatten()
    .max_by_key(|(_, score)| *score);
    let in_start_module = entry
        .module_name
        .is_some_and(|name| START_MODULE.is_match(name));
    match (base, in_start_module) {
        (Some((reason, score)), true) => Some((reason, score + SCORE_START_MODULE)),
        (Some(base), false) => Some(base),
        (None, true) => Some((CandidateReason::StartModule, SCORE_START_MODULE)),
        (None, false) => None,
    }
}

/// The announcements that are candidates, up to 4 in all, none with an assessment-looking title
/// and none that the student has taken out. In this order:
/// - the newest with each kind of date that the scan finds: first those with a first or a last
///   class, then those with a week off, an exam period or a final exam, then those with a day off
///   or anything else. Between the first two, those that gave a date in force and were edited: with
///   those words gone the date goes, so what they say now has to be read;
/// - those that a calendar quotes for a date, the newest first;
/// - the 2 closest to the start of teaching;
/// - the newest of the others in which the scan finds nothing, for an AI to read. (It comes first
///   while the scan finds nothing in any.)
///
/// The newest of a kind is the same whether a calendar quotes it or not. If a quoted one made room
/// for the one before it, each sync would bring up what is said further back, with nothing new in
/// the course.
///
/// All but the quoted ones are posted from 21 days before the start, within 120 days before it and
/// naming a calendar word, or after it and giving a date: within 120 days, or until `last_day`.
fn announcement_ids(
    materials: &[CandidateMaterial<'_>],
    signals: &CandidateSignals,
    teaching_start: Option<NaiveDate>,
    last_day: Option<NaiveDate>,
    tz: Option<Tz>,
) -> Vec<String> {
    let mut posts: Vec<&CandidateMaterial<'_>> = materials
        .iter()
        .filter(|entry| entry.material.kind == MaterialKind::Announcement && !entry.graded)
        .filter(|entry| signals.choice_of(entry.material) != Some(false))
        .collect();
    posts.sort_by_key(|entry| (Reverse(entry.material.published_at), &entry.material.id));
    // How far from the start of teaching, if it counts there.
    let distance = |entry: &CandidateMaterial<'_>| {
        let posted = course_date(entry.material.published_at?, tz);
        let offset = days_between(teaching_start?, posted);
        let in_reach = offset.abs() <= ANNOUNCEMENT_REACH_DAYS;
        let counts = match offset {
            1.. => entry.gives_date && (in_reach || last_day.is_some_and(|last| posted <= last)),
            _ => offset >= -ANNOUNCEMENT_LEAD_DAYS || in_reach && entry.names_calendar,
        };
        counts.then_some(offset.abs())
    };
    let mut fitting = posts.clone();
    fitting.retain(|entry| distance(entry).is_some());
    let mut closest = fitting.clone();
    closest.sort_by_key(|entry| (distance(entry), &entry.material.id));
    closest.truncate(CLOSEST_ANNOUNCEMENTS);
    let newest_with = |kinds: &[FoundDate]| {
        let mut seen = BTreeSet::new();
        let mut newest = fitting.clone();
        newest.retain(|entry| {
            let found = entry.scanned.iter().filter(|kind| kinds.contains(kind));
            // (Each kind is marked as seen: no `any`.)
            found.filter(|kind| seen.insert(**kind)).count() > 0
        });
        newest
    };
    let [classes, others @ ..] = KINDS;
    let mut read: Vec<&CandidateMaterial<'_>> = newest_with(classes);
    let edited = posts.iter().filter(|entry| entry.edited);
    read.extend(edited.filter(|entry| !entry.scanned.is_empty()));
    read.extend(others.into_iter().flat_map(newest_with));
    if read.is_empty() {
        read.extend(fitting.first());
    }
    read.extend(posts.iter().filter(|entry| entry.quoted));
    read.extend(&closest);
    let is_other = |entry: &&&CandidateMaterial<'_>| {
        let is_close = closest.iter().any(|c| c.material.id == entry.material.id);
        entry.scanned.is_empty() && !entry.quoted && !is_close
    };
    read.extend(fitting.iter().find(is_other));
    let mut ids: Vec<String> = Vec::new();
    for entry in read {
        if ids.len() < MAX_ANNOUNCEMENTS && !ids.contains(&entry.material.id) {
            ids.push(entry.material.id.clone());
        }
    }
    ids
}

/// When the course's classes begin, as far as it is known.
pub(super) fn teaching_start(resolved: &ResolvedTerm) -> Option<NaiveDate> {
    let resolution = &resolved.resolution;
    resolution
        .teaching
        .first()
        .map(|segment| segment.first_class)
        .or(resolution.week_one_monday)
        .or(resolution.outer_frame.map(|frame| frame.start))
}

/// The last day that the course is known to have: of its classes, its exams or its term. A course
/// of a whole school year has notes in its second half too.
fn last_day(resolution: &TermResolution) -> Option<NaiveDate> {
    let classes = resolution.teaching.iter().map(|segment| segment.last_class);
    let term = resolution.outer_frame.map(|frame| frame.end);
    classes.chain([resolution.exams_end, term]).flatten().max()
}

/// A term, a year or a school year that a title names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TitleYear {
    /// The year it counts as. A school year counts by its end: "2025-26" is over for a course that
    /// starts in September 2026, not for one of May.
    pub counts_as: i32,
    /// The first and the last day on which its classes may begin.
    pub from: NaiveDate,
    pub begins_by: NaiveDate,
}

impl TitleYear {
    /// `from` and `to` are months and days; a month over 12 is in the next year.
    fn new(year: i32, from: (u32, u32), to: (u32, u32)) -> TitleYear {
        let day = |(month, day): (u32, u32)| {
            let year = year + i32::from(month > 12);
            NaiveDate::from_ymd_opt(year, (month - 1) % 12 + 1, day).unwrap_or(NaiveDate::MAX)
        };
        TitleYear {
            counts_as: year,
            from: day(from),
            begins_by: day(to),
        }
    }

    /// Whether the title names the year of this day.
    pub fn has(&self, day: NaiveDate) -> bool {
        (self.from.year()..=self.begins_by.year()).contains(&day.year())
    }

    /// Whether a term that begins on this day is the one that the title names, or in it.
    pub fn is_of(&self, start: NaiveDate) -> bool {
        (self.from..=self.begins_by).contains(&start)
    }
}

/// How many years before the one the course starts in a title names, if it names no later one:
/// "Syllabus Fall 2025", "Outline_F25", "Syllabus2025", "Outline 2025-26".
fn years_before(title: &str, own: &OwnName, start: NaiveDate) -> usize {
    let latest = latest_year(title, own, start).map_or(start.year(), |year| year.counts_as);
    (start.year() - latest).try_into().unwrap_or(0)
}

/// The latest year that the title of the course's outline names ("Syllabus_F25.pdf",
/// "DEMO101 Fall2025"). Other titles have years too: "Elections 2025, readings".
pub(super) fn outline_year(title: &str, own: &OwnName, start: NaiveDate) -> Option<TitleYear> {
    let is_outline = matches!(title_name(title, own), Some(TitleName::Course(..)))
        || matches!(own.title(title), Some((CourseTitle::Whole, _)));
    latest_year(title, own, start).filter(|_| is_outline)
}

/// The term of `year` that a word names, for a course that starts on `start`. A letter alone is
/// one too, "a" and "e" (automne, été) only where the year follows directly (`joined`).
fn term_of(word: &str, joined: bool, year: i32, start: NaiveDate) -> Option<TitleYear> {
    let starts = (start.month(), start.day());
    let (from, to) = match word {
        "fall" | "autumn" | "automne" | "fa" | "f" => ((8, 1), (10, 31)),
        "a" if joined => ((8, 1), (10, 31)),
        "wintersemester" | "wise" | "ws" => ((9, 1), (10, 31)),
        // (A course that starts in October may call that its winter.)
        "winter" | "hiver" | "wi" | "w" | "h" if starts >= (10, 1) => ((9, 1), (11, 30)),
        "winter" | "hiver" | "wi" | "w" | "h" => ((1, 1), (2, 28)),
        // (South of the equator the spring begins in July and the summer in November.)
        "spring" | "printemps" | "sp" | "s" if ((7, 16)..(8, 15)).contains(&starts) => {
            ((7, 1), (8, 31))
        }
        "spring" | "printemps" | "sp" => ((1, 1), (5, 31)),
        "summer" | "été" | "ete" | "su" | "ss" | "s" if starts >= (11, 1) => ((11, 1), (12, 31)),
        "s" => ((1, 1), (7, 15)),
        "summer" | "été" | "ete" | "su" | "ss" | "sose" | "sommersemester" => ((4, 1), (7, 15)),
        "e" if joined => ((4, 1), (7, 15)),
        // The whole year.
        "y" => ((8, 1), (10, 31)),
        _ => return None,
    };
    Some(TitleYear::new(year, from, to))
}

/// Whether a number beside this word is a year of the outline: beside an outline's name, a month,
/// another number, the course's own name. "MATH 2025" may be another course, "Room 2025" a room,
/// and "Olympics 2024" is what the outline is about.
fn stands_beside_a_year(word: &str, title: &str, own: &OwnName, joined: bool) -> bool {
    static MONTH_OR_VERSION: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"^(?:jan(?:uary|uar|vier)?|feb(?:ruary|ruar)?|f[ée]v(?:rier)?|mar(?:ch|s)?|m[äa]rz|apr(?:il)?|avr(?:il)?|ma[iy]",
            r"|june?|juni|juin|jul[iy]?|juil(?:let)?|aug(?:ust)?|ao[uû]t|sept?(?:ember|embre)?|o[ck]t(?:ober|obre)?",
            r"|nov(?:ember|embre)?|d[ée][cz](?:ember|embre)?|for|pour|für|final|rev|old|new|copy|plan|cours|dates|year|ay",
            r"|version|archived?|previous|semestre|trimestre|ann[ée]e|jahr|studienjahr|[学學]?年.*)$",
        ))
    });
    let known = [
        &*PLAIN_WORD,
        &*MONTH_OR_VERSION,
        &*TITLE_OUTLINE,
        &*TITLE_SCHEDULE,
        &*TITLE_INFO,
    ];
    if word.contains(|c: char| c.is_ascii_digit()) || known.iter().any(|known| known.is_match(word))
    {
        return true;
    }
    // Of the course's own name, not its small words ("Olympics in 2024"), nor what may be a code
    // there ("MATH 2025" in "Math for Life").
    let letters = word.chars().count();
    let capitals = word.to_uppercase();
    let is_code = letters <= 6 && (joined || capitals != word && title.contains(&capitals));
    let is_last = own.words.last().is_some_and(|last| last == word);
    !is_code && (is_last || letters > 3 && own.words.iter().any(|own| own == word))
}

/// The last term or year that a title names. An outline of an earlier year is left out by it, so
/// such a year counts only where nothing else can be meant: not the number of this or another
/// course, of a section or a room. In doubt the title names no year, and the outline is read.
fn latest_year(title: &str, own: &OwnName, start: NaiveDate) -> Option<TitleYear> {
    static YEAR: LazyLock<Regex> = LazyLock::new(|| regex(r"^(\p{L}*)((?:20)?\d\d)(\p{L}.*)?$"));
    // After these a number counts something else, also a letter with a number ("Section S24").
    static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"^(?:sections?|sect?s?|groups?|gr|grp|gruppen?|groupes?|lec(?:ture)?s?|tut(?:orial)?s?|rooms?|raum|salle",
            r"|units?|modules?|weeks?|wk|chapters?|ch|pages?|pp?|parts?|cohorts?|streams?|n[or]|nos|number)$",
        ))
    });
    static OF_THEM: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:\p{L}?\d.*|\p{L})$"));
    // "Fall and Winter 2026", "Fall semester 2026"
    static BETWEEN: LazyLock<Regex> =
        LazyLock::new(|| regex(r"^(?:and|und|et|to|bis|term|semester|session|trimester|quarter)$"));
    // A day shortly before the start, or in its year, is when the file was saved ("updated
    // 2025-12-18"). Of an older one the year counts.
    let mut text: String = title.nfc().collect::<String>().replace('_', " ");
    for found in find_dates(&text, numeric_order(&text)).into_iter().rev() {
        let PartialDate {
            year, month, day, ..
        } = found.start;
        if let Some(day) = year.and_then(|year| NaiveDate::from_ymd_opt(year, month, day)) {
            let is_saved = days_between(day, start) <= SAVED_DAYS || day.year() == start.year();
            let left = if is_saved {
                " ".into()
            } else {
                format!(" {} ", day.year())
            };
            text.replace_range(found.range, &left);
        }
    }
    // (The terms would be two words each, and the signs none.)
    let text = text.replace("WiSe", "Wise").replace("SoSe", "Sose");
    let text = text.replace(['§', '#'], " section ");
    let words = own.title_words(&text);
    let mut years: Vec<TitleYear> = Vec::new();
    let (mut before, mut numbered) = ("", false);
    let mut seasons: Vec<&str> = Vec::new();
    let mut words = words.iter().map(String::as_str).peekable();
    while let Some(word) = words.next() {
        let Some(found) = YEAR.captures(word) else {
            if term_of(word, false, start.year(), start).is_some() {
                seasons.push(word);
            } else if seasons.is_empty() || !BETWEEN.is_match(word) {
                seasons.clear();
            }
            numbered = NUMBERED.is_match(word)
                || numbered && (OF_THEM.is_match(word) || BETWEEN.is_match(word));
            before = word;
            continue;
        };
        let (letters, number) = (&found[1], &found[2]);
        let is_short = number.len() == 2;
        let number_of = |number: &str| number.parse::<i32>().unwrap_or_default();
        let year = 2000 + number_of(number) % 1000;
        // "2025-26", "2025/6", "26-27v2"
        let follows = |next: &&str| {
            let digits: String = next.chars().take_while(char::is_ascii_digit).collect();
            let rest = match digits.len() {
                1 if !is_short => 10,
                2 => 100,
                // ("F25, 2026" are two.)
                4 if letters.is_empty() => 10_000,
                _ => return false,
            };
            number_of(&digits) == (year + 1) % rest
        };
        let is_school_year = words.next_if(follows).is_some();
        let after = words.peek().copied().unwrap_or_default();
        let joined = !letters.is_empty();
        let word_before = if joined { letters } else { before };
        let term = match joined {
            true => term_of(letters, true, year, start),
            false => {
                let terms = seasons
                    .iter()
                    .filter_map(|season| term_of(season, false, year, start));
                terms.max_by_key(|term| term.begins_by)
            }
        };
        let is_term = term.is_some();
        let named = if is_school_year {
            let is_over = start.month() >= SCHOOL_YEAR_FROM;
            Some(TitleYear {
                counts_as: if is_over { year } else { year + 1 },
                ..TitleYear::new(year, (8, 1), (18, 30))
            })
        } else if is_term {
            term
        } else {
            // "Syllabus 2025" may be the one of a course that begins in the winter after it.
            (!is_short).then(|| TitleYear::new(year, (1, 1), (14, 28)))
        };
        let is_own = own.numbers.iter().any(|(letters, own_number)| {
            let is_code = word_before.chars().count() == 2 || !is_term && !is_school_year;
            own_number == number && (letters == word_before || is_code)
        });
        let is_beside = |word: &str, joined: bool| {
            word.is_empty() || stands_beside_a_year(word, title, own, joined)
        };
        let is_sure = found.get(3).is_none()
            && !numbered
            && !NUMBERED.is_match(word_before)
            && !is_own
            && (is_term || is_beside(word_before, joined) && is_beside(after, false));
        let is_past = |named: &TitleYear| named.counts_as < start.year() || named.begins_by < start;
        let first = if is_short { 2020 } else { 2000 };
        let is_year = (first..=start.year() + 1).contains(&year);
        years.extend(named.filter(|named| is_year && (is_sure || !is_past(named))));
        before = word;
        seasons.clear();
    }
    years.into_iter().max_by_key(|year| year.begins_by)
}

/// Score the course's materials (§7.1): candidates first by whether they are read, then by
/// score, then by title.
pub fn score_candidates(
    materials: &[CandidateMaterial<'_>],
    signals: &CandidateSignals,
    teaching_start: Option<NaiveDate>,
    last_day: Option<NaiveDate>,
    tz: Option<Tz>,
) -> Vec<ScoredCandidate> {
    let announcements = announcement_ids(materials, signals, teaching_start, last_day, tz);
    // Each with its place among those with the same score.
    let mut scored: Vec<(usize, &CandidateMaterial<'_>, ScoredCandidate)> = Vec::new();
    for entry in materials {
        let material = entry.material;
        let choice = signals.choice_of(material);
        let place = announcements.iter().position(|id| *id == material.id);
        // (One that the student took out stays in the list, to be put back.)
        let is_listed = place.is_some() || choice == Some(false);
        let found = signal(entry, signals, is_listed);
        let (reason, score) = match (found, choice) {
            (Some(found), _) => found,
            (None, Some(true)) if material.kind != MaterialKind::ExternalLink => {
                (CandidateReason::StudentAdded, 0)
            }
            _ => continue,
        };
        let has_text = material.text_status == TextStatus::Ok && entry.chunk_count > 0;
        let scanned = material.text_status == TextStatus::Ok && entry.chunk_count == 0;
        let left_out = if choice == Some(false) {
            Some(CandidateLeftOut::ExcludedByStudent)
        } else if scanned {
            Some(CandidateLeftOut::Scanned)
        } else if !has_text {
            Some(CandidateLeftOut::NoText)
        } else {
            None
        };
        let candidate = CalendarCandidate {
            material_id: material.id.clone(),
            title: material.title.clone(),
            kind: material.kind,
            reason,
            included: false,
            student_choice: choice,
            has_text,
            downloadable: material.kind == MaterialKind::File
                && material.text_status == TextStatus::NotDownloaded
                && material.download_blocked.is_none(),
            left_out,
            url: material.url.clone(),
        };
        let place = place.unwrap_or(entry.years_before);
        scored.push((place, entry, ScoredCandidate { candidate, score }));
    }
    // The student's adds first, then by score; the first 4 readable ones are read, and the
    // announcements beside them.
    scored.sort_by(|(place_a, _, a), (place_b, _, b)| {
        let added = |c: &ScoredCandidate| c.candidate.student_choice == Some(true);
        added(b)
            .cmp(&added(a))
            .then(b.score.cmp(&a.score))
            .then(place_a.cmp(place_b))
            .then_with(|| a.candidate.title.cmp(&b.candidate.title))
            .then_with(|| a.candidate.material_id.cmp(&b.candidate.material_id))
    });
    // Of earlier years' the latest two stay where they are; at equal years the score decides.
    let is_earlier = |(_, entry, found): &(usize, &CandidateMaterial<'_>, ScoredCandidate)| {
        let candidate = &found.candidate;
        entry.years_before > 0
            && candidate.left_out.is_none()
            && candidate.student_choice != Some(true)
    };
    let mut earlier: Vec<_> = scored.iter().filter(|entry| is_earlier(entry)).collect();
    earlier.sort_by_key(|(_, entry, _)| entry.years_before);
    let further = earlier.iter().skip(MAX_EARLIER_YEARS);
    let further: BTreeSet<String> = further.map(|found| found.1.material.id.clone()).collect();
    scored.sort_by_key(|found| further.contains(&found.1.material.id));
    let mut places = 0usize;
    for (_, entry, found) in &mut scored {
        let candidate = &mut found.candidate;
        if candidate.left_out.is_some() {
            continue;
        }
        let is_added = candidate.student_choice == Some(true);
        // (Also one that the student added, and that isn't among the announcements read.)
        if entry.material.kind == MaterialKind::Announcement {
            candidate.included = true;
        } else if is_added || places < MAX_CANDIDATES_WITH_TEXT {
            candidate.included = true;
            places += 1;
        } else {
            candidate.left_out = Some(CandidateLeftOut::OverBudget);
        }
    }
    let mut scored: Vec<ScoredCandidate> = scored.into_iter().map(|entry| entry.2).collect();
    scored.sort_by_key(|entry| !entry.candidate.included);
    scored
}

/// The materials that the course's calendar in force or a waiting proposal quotes for a date. (Not
/// one whose date it only keeps: with a place for that one the next scan would find something else,
/// with nothing new in the course.)
fn quoted_ids(rows: &[CalendarRow]) -> BTreeSet<String> {
    let quoted = |row: &CalendarRow| {
        let quoted = quoted_materials(&row.dates, &row.checks.conflicts);
        let is_kept = |id: &&str| {
            let mut others = row.checks.passed_over.iter();
            others.any(|other| other.material_id == **id)
        };
        let ids = quoted.into_iter().filter(|id| !is_kept(id));
        ids.map(str::to_string).collect::<Vec<_>>()
    };
    rows.iter().flat_map(quoted).collect()
}

/// The course's candidates, read from the store (without the `dated_parts` ones, which need
/// every material's text: `course_sources`).
pub fn course_candidates(
    store: &Store,
    course: &Course,
    at: AsOf,
    signals: &CandidateSignals,
) -> crate::Result<Vec<ScoredCandidate>> {
    let data = CourseData::load(store, course)?;
    let lend = data.session_lend(store, course, at, false)?;
    let (resolved, _, lifecycle) = data.state(course, at, lend.as_ref(), false);
    candidates_in(store, course, &data, &resolved, &lifecycle, signals)
}

/// Every material an AI reading sends text of, and the candidates it doesn't read: what the
/// student sees and picks from. The candidates, then the `dated_parts` ones (not in a course AI
/// may not read: nothing else uses them); those that give nothing last.
pub fn course_sources(
    store: &Store,
    course: &Course,
    at: AsOf,
    signals: &CandidateSignals,
) -> crate::Result<Vec<ScoredCandidate>> {
    let data = CourseData::load(store, course)?;
    let lend = data.session_lend(store, course, at, false)?;
    let (resolved, _, lifecycle) = data.state(course, at, lend.as_ref(), false);
    let mut sources = candidates_in(store, course, &data, &resolved, &lifecycle, signals)?;
    if !course.hidden && course.ai_materials() == AiMaterialsState::Readable {
        sources.extend(dated_parts(store, course, &data, &sources, signals)?.listed);
    }
    sources.sort_by_key(|entry| !entry.candidate.included);
    Ok(sources)
}

/// The materials that give a reading of `course` dated parts, or would if the student hadn't
/// removed them, whether or not a candidate is read now.
pub fn dated_part_ids(
    store: &Store,
    course: &Course,
    at: AsOf,
    signals: &CandidateSignals,
) -> crate::Result<BTreeSet<String>> {
    let data = CourseData::load(store, course)?;
    let lend = data.session_lend(store, course, at, false)?;
    let (resolved, _, lifecycle) = data.state(course, at, lend.as_ref(), false);
    let candidates = candidates_in(store, course, &data, &resolved, &lifecycle, signals)?;
    let parts = best_dated_parts(store, course, &data, &candidates, signals)?;
    Ok(parts
        .listed
        .into_iter()
        .map(|entry| entry.candidate.material_id)
        .collect())
}

/// Whether files of `course` may be downloaded for its dates (D46): not for a hidden course, nor
/// for one that is over or inactive (its Past group; "I'm still taking this" brings it back). An
/// upcoming course and one whose state is unknown may: those are read too (§7.3), and an
/// outline is what tells where they are.
fn may_download(course: &Course, lifecycle: &CourseLifecycle) -> bool {
    !course.hidden && lifecycle.group != CourseGroup::Past
}

/// `may_download` for a course read from the store.
pub fn course_may_download(store: &Store, course: &Course, at: AsOf) -> crate::Result<bool> {
    let data = CourseData::load(store, course)?;
    let lend = data.session_lend(store, course, at, false)?;
    let (_, _, lifecycle) = data.state(course, at, lend.as_ref(), false);
    Ok(may_download(course, &lifecycle))
}

/// Whether an announcement gives a date of the course, and the kinds of those that the scan finds.
/// One that only an AI reads may be any date in a text with a calendar word, or a week off by its
/// number ("There is no class in Week 8").
fn gives_date(chunks: &[Chunk]) -> (bool, BTreeSet<FoundDate>) {
    let scanned = scan::found_dates(&calendar_parts(chunks));
    if !scanned.is_empty() {
        return (true, scanned);
    }
    let texts = chunks.iter().map(|chunk| without_addresses(&chunk.text));
    let texts: Vec<Cow<'_, str>> = texts.collect();
    let has_date = |text: &Cow<'_, str>| !find_dates(text, numeric_order(text)).is_empty();
    let has_word = |text: &Cow<'_, str>| calendar_words(text) > 0;
    let has_week_off =
        |text: &Cow<'_, str>| PART_NUMBER.is_match(text) && scan::break_phrase(text).is_some();
    let gives =
        texts.iter().any(has_word) && texts.iter().any(has_date) || texts.iter().any(has_week_off);
    (gives, scanned)
}

/// `course_candidates` over rows already loaded.
pub(crate) fn candidates_in(
    store: &Store,
    course: &Course,
    data: &CourseData,
    resolved: &ResolvedTerm,
    lifecycle: &CourseLifecycle,
    signals: &CandidateSignals,
) -> crate::Result<Vec<ScoredCandidate>> {
    let teaching_start = teaching_start(resolved);
    let module_names: HashMap<&str, &str> = data
        .modules
        .iter()
        .map(|m| (m.id.as_str(), m.name.as_str()))
        .collect();
    let mut rows = store.calendar_proposals(&course.id)?;
    let in_force = store.accepted_calendar(&course.id)?;
    let edited = match &in_force {
        Some(row) => store.calendar_staleness(row)?.lost_words_of,
        None => Vec::new(),
    };
    rows.extend(in_force);
    let quoted = quoted_ids(&rows);
    let own = OwnName::of(course);
    let documents = data.materials.iter().filter(|m| is_document(m));
    let titles = count_titles(documents.map(|m| m.title.as_str()), &own);
    let mut entries = Vec::with_capacity(data.materials.len());
    for material in &data.materials {
        let chunk_count = data.chunks_of(&material.id);
        let needs_text = chunk_count > 0
            && matches!(
                material.kind,
                MaterialKind::Syllabus | MaterialKind::Announcement
            );
        let chunks = match needs_text {
            true => store.get_chunks(&material.id, 0, None)?,
            false => Vec::new(),
        };
        let (gives_date, scanned) = match material.kind {
            MaterialKind::Announcement => gives_date(&chunks),
            _ => (false, BTreeSet::new()),
        };
        let title = &material.title;
        let says = if is_document(material) {
            let same = titles.get(&title_key(title, &own));
            title_says(
                title,
                &own,
                same.is_some_and(|same| *same >= REPEATED_TITLES),
            )
        } else {
            TitleSays::default()
        };
        let graded = is_graded(title, &own);
        // Its text wouldn't change anything.
        let is_named = says
            .names
            .is_some_and(|(_, score)| score > SCORE_DATED_TITLE);
        let dated_title = match says.needs {
            // Not downloaded, or a scan: the student sees what it's called.
            _ if chunk_count == 0 => says.lists_without_text,
            _ if graded || is_named => false,
            Some(needs) => {
                let chunks = store.get_chunks(&material.id, 0, None)?;
                // Lecture notes and readers are named like the course too.
                needs == NeedsDates::Any && !extra_chunks(&chunks).is_empty()
                    || has_schedule(&calendar_parts(&chunks), teaching_start)
            }
            None => false,
        };
        entries.push(CandidateMaterial {
            material,
            module_name: material
                .module_id
                .as_deref()
                .and_then(|id| module_names.get(id).copied()),
            chunk_count,
            text_chars: chunks.iter().map(|c| c.text.chars().count()).sum(),
            names_calendar: chunks.iter().any(|c| CALENDAR_WORDS.is_match(&c.text)),
            gives_date,
            scanned,
            quoted: quoted.contains(&material.id),
            edited: edited.contains(&material.id),
            // ("Changes since 2025" is no outline.)
            years_before: teaching_start
                .filter(|_| material.kind != MaterialKind::Announcement)
                .map_or(0, |start| years_before(title, &own, start)),
            title_names: says.names,
            dated_title,
            graded,
        });
    }
    let mut candidates = score_candidates(
        &entries,
        signals,
        teaching_start,
        last_day(&resolved.resolution),
        resolved.tz,
    );
    if !may_download(course, lifecycle) {
        for scored in &mut candidates {
            scored.candidate.downloadable = false;
        }
    }
    Ok(candidates)
}

/// How much a chunk says about the calendar: its dates and calendar words.
fn chunk_score(chunk: &Chunk) -> usize {
    let text = without_addresses(&chunk.text);
    find_dates(&text, None).len() + 2 * calendar_words(&text)
}

/// Which chunks of one candidate fit its share of `share_chars` characters: the best by
/// `chunk_score` first (earlier ones on ties), then returned in their original order, with
/// the ords skipped.
pub fn select_chunks(chunks: &[Chunk], share_chars: usize) -> ChunkSelection {
    let mut by_score: Vec<(usize, &Chunk)> = chunks.iter().map(|c| (chunk_score(c), c)).collect();
    by_score.sort_by(|(a, x), (b, y)| b.cmp(a).then(x.ord.cmp(&y.ord)));
    let mut left = share_chars;
    let mut chosen = Vec::new();
    let mut skipped = Vec::new();
    for (_, chunk) in by_score {
        let size = chunk.text.chars().count();
        if size <= left {
            left -= size;
            chosen.push(chunk.ord);
        } else {
            skipped.push(chunk.ord);
        }
    }
    chosen.sort_unstable();
    skipped.sort_unstable();
    ChunkSelection { chosen, skipped }
}

/// The chunks of one candidate that a reading uses (ords, in order).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChunkSelection {
    pub chosen: Vec<u32>,
    pub skipped: Vec<u32>,
}

/// The parts of materials that are no candidates that an AI reading gets (§7.1).
#[derive(Clone, Debug, Default)]
pub(crate) struct DatedParts {
    /// The materials they come from, as the student sees them listed, the removed ones too.
    pub listed: Vec<ScoredCandidate>,
    /// The chunks of the ones not removed, best first.
    pub chunks: Vec<Chunk>,
}

/// The dated parts of the course's materials that aren't in `candidates` (`candidates_in`).
/// None when no candidate is read: they only go along with a reading.
pub(crate) fn dated_parts(
    store: &Store,
    course: &Course,
    data: &CourseData,
    candidates: &[ScoredCandidate],
    signals: &CandidateSignals,
) -> crate::Result<DatedParts> {
    if candidates.iter().any(|c| c.candidate.included) {
        best_dated_parts(store, course, data, candidates, signals)
    } else {
        Ok(DatedParts::default())
    }
}

/// The best dated parts of all materials that aren't in `candidates`, then without those of the
/// materials the student removed: a removal takes text away and never brings in a material that
/// wasn't listed, and taking it back gives the same parts again.
///
/// A material with the same content as one that is listed or removed isn't a source of its own:
/// what the student decided for that one would otherwise come back under another id.
fn best_dated_parts(
    store: &Store,
    course: &Course,
    data: &CourseData,
    candidates: &[ScoredCandidate],
    signals: &CandidateSignals,
) -> crate::Result<DatedParts> {
    let listed: BTreeSet<&str> = candidates
        .iter()
        .map(|c| c.candidate.material_id.as_str())
        .collect();
    let removed = |material: &Material| signals.choice_of(material) == Some(false);
    let hashes = |wanted: &dyn Fn(&Material) -> bool| -> BTreeSet<&str> {
        let wanted = data.materials.iter().filter(|m| wanted(m));
        wanted.filter_map(|m| m.content_hash.as_deref()).collect()
    };
    let removed_content = hashes(&removed);
    let own = OwnName::of(course);
    let mut known = hashes(&|m| listed.contains(m.id.as_str()));
    let mut sources = Vec::new();
    let mut chunks = Vec::new();
    for material in &data.materials {
        let usable = !listed.contains(material.id.as_str())
            && material.kind != MaterialKind::ExternalLink
            && material.text_status == TextStatus::Ok
            && data.chunks_of(&material.id) > 0
            && !has_an_assessment_word(&material.title)
            && !is_graded(&material.title, &own);
        if !usable {
            continue;
        }
        if let Some(hash) = material.content_hash.as_deref() {
            // Of several copies, the removed one is the source.
            let copy_of_removed = !removed(material) && removed_content.contains(hash);
            if copy_of_removed || !known.insert(hash) {
                continue;
            }
        }
        chunks.extend(store.get_chunks(&material.id, 0, None)?);
        sources.push(material);
    }
    let mut best: Vec<Chunk> = extra_chunks(&chunks).into_iter().cloned().collect();
    sources.retain(|material| best.iter().any(|chunk| chunk.material_id == material.id));
    let listed = sources
        .iter()
        .map(|material| {
            let removed = removed(material);
            ScoredCandidate {
                candidate: CalendarCandidate {
                    material_id: material.id.clone(),
                    title: material.title.clone(),
                    kind: material.kind,
                    reason: CandidateReason::DatedParts,
                    included: !removed,
                    student_choice: signals.choice_of(material),
                    has_text: true,
                    downloadable: false,
                    left_out: removed.then_some(CandidateLeftOut::ExcludedByStudent),
                    url: material.url.clone(),
                },
                score: 0,
            }
        })
        .collect();
    best.retain(|chunk| {
        sources
            .iter()
            .any(|material| material.id == chunk.material_id && !removed(material))
    });
    Ok(DatedParts {
        listed,
        chunks: best,
    })
}

/// Up to 8 of `chunks` that hold both a date and a calendar word (a schedule on the first
/// lecture's slides), best first.
pub fn extra_chunks<'a>(chunks: impl IntoIterator<Item = &'a Chunk>) -> Vec<&'a Chunk> {
    let mut found: Vec<(usize, &Chunk)> = chunks
        .into_iter()
        .filter_map(|chunk| {
            let text = without_addresses(&chunk.text);
            let words = calendar_words(&text);
            if words == 0 {
                return None;
            }
            let dates = find_dates(&text, None).len();
            (dates > 0).then_some((dates + 2 * words, chunk))
        })
        .collect();
    found.sort_by(|(a, x), (b, y)| {
        b.cmp(a)
            .then_with(|| x.material_id.cmp(&y.material_id))
            .then(x.ord.cmp(&y.ord))
    });
    found
        .into_iter()
        .take(MAX_EXTRA_CHUNKS)
        .map(|(_, chunk)| chunk)
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use chrono::{DateTime, Utc};

    use super::*;
    use crate::model::{CourseUpsert, DownloadBlock, MaterialUpsert, SourceKind, SourceRecord};
    use crate::term::{DateSpan, TeachingSegment};

    fn date(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(&format!("{text}T12:00:00Z"))
            .unwrap()
            .with_timezone(&Utc)
    }

    fn material(id: &str, kind: MaterialKind, title: &str) -> Material {
        Material {
            id: id.into(),
            course_id: "c".into(),
            module_id: None,
            kind,
            title: title.into(),
            url: Some(format!("https://lms.example.edu/{id}")),
            local_path: None,
            mime: None,
            published_at: Some(at("2026-09-01")),
            week_hint: None,
            content_hash: None,
            text_status: TextStatus::Ok,
            text_error: None,
            text_error_kind: None,
            text_error_fingerprint: None,
            download_blocked: None,
            updated_at: at("2026-09-01"),
        }
    }

    /// A course without materials: DEMO101, Writing Plainly.
    fn course_store() -> (Store, Course) {
        store_of_course("Writing Plainly")
    }

    pub(in crate::calendar) fn store_of_course(name: &str) -> (Store, Course) {
        let store = Store::open_in_memory().unwrap();
        store
            .upsert_source(&SourceRecord {
                id: "s".into(),
                kind: SourceKind::Folder,
                label: "Demo".into(),
                config: serde_json::json!({}),
                last_synced_at: None,
                last_error: None,
                last_error_kind: None,
            })
            .unwrap();
        store
            .upsert_course(&CourseUpsert {
                id: "c".into(),
                source_id: "s".into(),
                external_id: "101".into(),
                code: Some("DEMO101".into()),
                name: name.into(),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        let course = store.get_course("c").unwrap().unwrap();
        (store, course)
    }

    fn add_text(store: &Store, id: &str, title: &str, text: &str) {
        store
            .upsert_material(&MaterialUpsert {
                id: id.into(),
                course_id: "c".into(),
                module_id: None,
                kind: MaterialKind::File,
                title: title.into(),
                url: None,
                local_path: None,
                mime: None,
                published_at: None,
                week_hint: None,
            })
            .unwrap();
        store
            .set_text_state(id, TextStatus::Ok, None, Some(id))
            .unwrap();
        let chunk = Chunk {
            material_id: id.into(),
            ord: 0,
            locator: None,
            text: text.into(),
        };
        store.replace_chunks(id, &[chunk]).unwrap();
    }

    /// What a title says in a course without a code or a name.
    fn says(title: &str) -> TitleSays {
        title_says(title, &NO_NAME, false)
    }

    const NO_NAME: OwnName = OwnName {
        code: None,
        words: Vec::new(),
        numbers: Vec::new(),
    };

    fn title_signal(title: &str) -> Option<(CandidateReason, u32)> {
        says(title).names
    }

    /// Whether a title without a signal may be an outline's, if its text has the course's dates.
    fn likely_title(title: &str) -> bool {
        says(title).needs == Some(NeedsDates::Schedule) && !is_graded(title, &NO_NAME)
    }

    fn course_title(title: &str, course: &Course) -> Option<CourseTitle> {
        OwnName::of(course).title(title).map(|(own, _)| own)
    }

    fn entry(material: &Material) -> CandidateMaterial<'_> {
        CandidateMaterial {
            material,
            module_name: None,
            chunk_count: 3,
            text_chars: 1_000,
            names_calendar: false,
            gives_date: false,
            quoted: false,
            edited: false,
            scanned: BTreeSet::new(),
            years_before: 0,
            title_names: title_signal(&material.title),
            dated_title: false,
            graded: is_graded(&material.title, &NO_NAME),
        }
    }

    fn score(
        entries: &[CandidateMaterial<'_>],
        signals: &CandidateSignals,
    ) -> Vec<(String, CandidateReason, u32, bool, Option<CandidateLeftOut>)> {
        score_candidates(entries, signals, Some(date("2026-09-08")), None, None)
            .into_iter()
            .map(|s| {
                (
                    s.candidate.material_id,
                    s.candidate.reason,
                    s.score,
                    s.candidate.included,
                    s.candidate.left_out,
                )
            })
            .collect()
    }

    #[test]
    fn titles_kinds_and_modules_score_as_the_table_says() {
        let syllabus = material("syl", MaterialKind::Syllabus, "Syllabus");
        let short_syllabus = material("syl2", MaterialKind::Syllabus, "Syllabus");
        let outline = material("out", MaterialKind::File, "DEMO101 Course Outline.pdf");
        let schedule = material("sch", MaterialKind::Page, "Lecture schedule");
        let info = material("inf", MaterialKind::File, "Course information sheet");
        let welcome = material("wel", MaterialKind::Page, "Read me first");
        let slides = material("sl", MaterialKind::File, "Week 3 slides");
        let link = material(
            "lnk",
            MaterialKind::ExternalLink,
            "Course outline (website)",
        );
        let mut entries: Vec<CandidateMaterial<'_>> = [
            &syllabus, &outline, &schedule, &info, &welcome, &slides, &link,
        ]
        .into_iter()
        .map(entry)
        .collect();
        entries.push(CandidateMaterial {
            text_chars: 120,
            ..entry(&short_syllabus)
        });
        entries[4].module_name = Some("Start Here");
        entries[2].module_name = Some("Course information");
        let scored = score(&entries, &CandidateSignals::default());
        let reasons: Vec<(&str, CandidateReason, u32)> = scored
            .iter()
            .map(|(id, reason, score, ..)| (id.as_str(), *reason, *score))
            .collect();
        assert_eq!(
            reasons,
            [
                ("syl", CandidateReason::Syllabus, 100),
                ("sch", CandidateReason::TitleSchedule, 90),
                ("out", CandidateReason::TitleOutline, 80),
                ("inf", CandidateReason::TitleInfo, 50),
                ("wel", CandidateReason::StartModule, 20),
            ],
            "a short syllabus, plain slides and external links aren't candidates"
        );
        // Four are read; the fifth is over the limit.
        let read: Vec<bool> = scored.iter().map(|s| s.3).collect();
        assert_eq!(read, [true, true, true, true, false]);
        assert_eq!(scored[4].4, Some(CandidateLeftOut::OverBudget));
    }

    #[test]
    fn underscores_in_a_file_name_count_as_spaces() {
        for (title, reason) in [
            ("DEMO_Syllabus_F26.pdf", CandidateReason::TitleOutline),
            ("demo101_course_outline.docx", CandidateReason::TitleOutline),
            ("DEMO_important_dates.pdf", CandidateReason::TitleSchedule),
            ("DEMO_course_info.pdf", CandidateReason::TitleInfo),
        ] {
            assert_eq!(title_signal(title).map(|s| s.0), Some(reason), "{title}");
        }
        assert_eq!(title_signal("DEMO_slides_3.pdf"), None);
    }

    #[test]
    fn outlines_have_many_names() {
        use CandidateReason::{TitleInfo, TitleOutline, TitleSchedule};
        for (title, reason) in [
            ("Module guide.html", TitleOutline),
            ("DEMO101_Course_Handbook_2026.pdf", TitleOutline),
            ("Unit descriptor", TitleOutline),
            ("Plan de cours.html", TitleOutline),
            ("Plan de cours A2026.pdf", TitleOutline),
            ("DEMO101 - livret du cours.md", TitleOutline),
            ("Programme du séminaire 2026-2027", TitleOutline),
            ("Seminarplan WS 2026.pdf", TitleOutline),
            ("Modulbeschreibung.pdf", TitleOutline),
            ("Kursübersicht", TitleOutline),
            ("DEMO101 课程说明.md", TitleOutline),
            ("課程大綱", TitleOutline),
            ("教学计划2026.docx", TitleOutline),
            ("Calendrier des séances", TitleSchedule),
            ("Terminplan", TitleSchedule),
            ("教学日历.pdf", TitleSchedule),
            ("Week 3 schedule", TitleSchedule),
            ("Module information", TitleInfo),
            ("课程简介", TitleInfo),
            // More of them, and the trimester's.
            ("Module document 2026-27.pdf", TitleOutline),
            ("Teaching programme", TitleOutline),
            ("Subject profile T2 2026", TitleOutline),
            ("Trimester 1 unit outline.pdf", TitleOutline),
            ("Vorlesungsübersicht.pdf", TitleOutline),
            ("Kursuebersicht.pdf", TitleOutline),
            ("Proseminarplan.pdf", TitleOutline),
            ("Programm des Seminars.pdf", TitleOutline),
            ("Übersicht zur Vorlesung", TitleOutline),
            ("Description du cours.pdf", TitleOutline),
            ("Plan détaillé du cours", TitleOutline),
            ("Descriptif de l’enseignement", TitleOutline),
            ("Sitzungstermine", TitleSchedule),
            ("Planning du trimestre", TitleSchedule),
            ("Informationen zur Vorlesung", TitleInfo),
            ("Informations sur le cours", TitleInfo),
            // Words joined by a file's name, and an accent that is a character of its own.
            ("module-guide.pdf", TitleOutline),
            ("ModuleGuide2026.pdf", TitleOutline),
            ("DEMO101Syllabus.pdf", TitleOutline),
            ("PlandecoursDEMO101.pdf", TitleOutline),
            ("course.calendar.pdf", TitleSchedule),
            ("Kursu\u{308}bersicht.pdf", TitleOutline),
            ("Programme du se\u{301}minaire", TitleOutline),
            // Written in one, without a capital that would show where a word begins.
            ("demo101syllabus.pdf", TitleOutline),
            ("DEMO101SYLLABUS.pdf", TitleOutline),
            ("DEMO101SYLLABUS2026.pdf", TitleOutline),
            ("courseoutline.pdf", TitleOutline),
            ("moduleguide.pdf", TitleOutline),
            // A week's number that is none of one week: all of them, or a part of the year.
            ("Week 1 - Syllabus.pdf", TitleOutline),
            ("Weeks 1-12 outline.pdf", TitleOutline),
            ("Summer Session 2 Outline.pdf", TitleOutline),
            ("DEMO101 Summer Session 2026 Outline.pdf", TitleOutline),
            ("Session 1, 2026 unit guide", TitleOutline),
            ("Class 2026 outline", TitleOutline),
            // What the course is about, and no pattern for an outline.
            ("Sample Surveys Syllabus F26.pdf", TitleOutline),
            ("DEMO101 Syllabus - Sample Surveys.pdf", TitleOutline),
        ] {
            assert_eq!(title_signal(title).map(|s| s.0), Some(reason), "{title}");
        }
        for title in [
            "Plan du cours 3.pdf",
            "Student handbook 2026.pdf",
            "Lab handbook",
            "Style guide.pdf",
            "Reading guide week 4",
            "Study guide",
            "Paper guidelines",
            "Marketing plan",
            "Notes de cours.pdf",
            "Modulhandbuch Bachelor.pdf",
            "Planning a course of action",
            "课程论文要求.docx",
            "Coursework guide.pdf",
            "Module 4 overview",
            "Programm der Partei 1925.pdf",
            "Fiche de lecture.docx",
            "课程作业说明.pdf",
            // Of a piece of work, of one lecture, or a pattern for one.
            "Essay outline",
            "Final paper outline.docx",
            "Lecture 3 outline.pdf",
            "Outline of the argument",
            "Syllabus template.docx",
            "Essay 1 outline",
            "Essay #1 Outline",
            "Project 2 outline.docx",
            "Lab 1 outline.pdf",
            "Ch. 5 Outline.docx",
            "Assignment 1 outline.docx",
            "HW2 outline",
            "Midterm outline.docx",
            "Module guide, week 3",
            "Seminar plan - week 6",
            "Seminarplan Sitzung 3",
            "Plan du cours - séance 3.pdf",
            "Plan de cours semaine 5",
            "教学计划 第3周.docx",
            "Week 3 - Module Overview",
            "Outline for weeks 3-4",
            "Lecture 3 outline and schedule",
        ] {
            assert_eq!(title_signal(title), None, "{title}");
        }
    }

    #[test]
    fn some_names_are_only_likely() {
        for title in [
            "Learning guide",
            "Weekly plan.docx",
            "Lecture list Michaelmas 2026",
            "Organisatorisches.pdf",
            "Themenplan",
            "Übungsplan.pdf",
            "Termine und Themen",
            "Fiche UE.pdf",
            "Informations pratiques",
            "Lecture 3 outline.pdf",
            "Sample syllabus",
            "Sample of a course outline",
            "Syllabus template v2.docx",
            "Seminar plan template for presenters.pdf",
            "Essay 1 outline.docx",
            "Project 2 outline.docx",
            "Lab 1 outline.pdf",
            "Module guide, week 3",
            "教学计划 第3周.docx",
            "Tutorial programme",
        ] {
            assert!(
                title_signal(title).is_none() && likely_title(title),
                "{title}"
            );
        }
        for title in [
            "Reading list",
            "Vorlesung 3.pdf",
            "Plan du cours 3.pdf",
            // Lists of people.
            "Class list.pdf",
            "Tutorial list.docx",
            "Seminar list",
            // Assessments stay out whatever is in them.
            "Assignment 1 outline.docx",
            "Midterm outline.docx",
            "HW2 outline",
            "Weekly plan for the midterm",
            "Exam: class information",
        ] {
            assert!(!likely_title(title), "{title}");
        }
    }

    /// Six lines with a date each, over two months.
    fn dated_lines() -> String {
        let days = ["Sept 8", "Sept 15", "Sept 22", "Sept 29", "Oct 6", "Oct 13"];
        let lines = days.iter().enumerate();
        lines
            .map(|(n, day)| format!("{n}. Sitzung, {day}: Thema\n"))
            .collect()
    }

    #[test]
    fn a_schedule_is_many_lines_that_begin_with_a_date() {
        let start = Some(date("2026-09-08"));
        let has = |text: &str, start| {
            let part = TextPart {
                locator: None,
                text: text.to_string(),
            };
            has_schedule(&[part], start)
        };
        let lines = dated_lines();
        assert!(has(&lines, start) && has(&lines, None));
        assert!(has(&lines.replace(',', " (Di, 10-12 Uhr),"), start));
        // A row's other cells don't count, however long they are.
        let cells = lines.replace(". Sitzung, ", ". An essay about an object you chose\t10%\t");
        assert!(has(&cells, start) && !has(&cells.replace('\t', " "), start));
        // Weeks are read by the scan; four are enough.
        let weeks = |last: u32| -> String {
            let week = |n: u32| format!("Week {n} (Sept {}): topic\n", 7 * n - 6);
            (1..=last).map(week).collect()
        };
        assert!(has(&weeks(4), start) && !has(&weeks(3), start));
        // Five lines, one month, dates at the lines' ends, or of other years aren't one.
        let five = lines.replace("Oct 13", "Thema");
        let month = lines.replace("Oct 6", "Sept 2").replace("Oct 13", "Sept 3");
        let far = lines.replace("Sitzung,", "Sitzung mit einem langen Titel, gelesen am");
        let old = lines.replace(':', ", 1925:");
        for text in [five, month, far, old] {
            assert!(!has(&text, start), "{text}");
        }
        // A course that began last fall goes on in the new year.
        for year in [2026, 2027] {
            assert!(
                has(&lines.replace(':', &format!(", {year}:")), start),
                "{year}"
            );
        }
        // Last year's schedule is none of this year's, neither its lines nor its weeks.
        let of = |year: i32| weeks(4).replace(')', &format!(", {year})"));
        assert!(!has(&lines.replace(':', ", 2025:"), start));
        assert!(!has(&of(2025), start) && has(&of(2026), start));
        assert!(has(&of(2025), None));
        // German dates, also where only another line shows which part is the month.
        let days = ["22.09.", "29.09.", "06.10.", "13.10.", "20.10.", "27.10."];
        let german: String = days.iter().map(|day| format!("{day} | Thema\n")).collect();
        let german = format!("Sitzungen im Seminar, jeweils am Dienstag um 10 Uhr\n{german}");
        assert!(has(&german, start));
    }

    #[test]
    fn a_likely_name_counts_with_a_schedule_in_the_text() {
        let (store, _) = course_store();
        let nothing = "Bring a pencil to the session on September 8.".to_string();
        for (id, title, text) in [
            ("a", "Organisatorisches.pdf", dated_lines()),
            ("b", "Learning guide.pdf", nothing.clone()),
            // Pages that every module has, and one of them with the schedule.
            ("c", "Module overview", nothing.clone()),
            ("d", "Module Overview", dated_lines()),
            ("e", "Module overview", nothing.clone()),
            // Two may be the course's.
            ("f", "Module guide", nothing.clone()),
            ("g", "Module guide", nothing),
            ("h", "Reading list", dated_lines()),
            // Parts that only have the course's name.
            ("i", "DEMO101.pdf", "Week 1 begins on September 8.".into()),
            ("j", "demo101.pdf", "Week 2 begins on September 15.".into()),
            ("k", "DEMO101.pdf", "Week 3 begins on September 22.".into()),
        ] {
            add_text(&store, id, title, &text);
        }
        let mut found = candidates_of(&store);
        found.sort();
        let outline = CandidateReason::TitleOutline;
        assert_eq!(
            found,
            [
                ("a".to_string(), outline, 60),
                ("d".to_string(), outline, 60),
                ("f".to_string(), outline, 78),
                ("g".to_string(), outline, 78),
            ]
        );
        // Its text isn't there yet: the title alone says too little.
        store.replace_chunks("a", &[]).unwrap();
        store
            .set_text_state("a", TextStatus::NotDownloaded, None, None)
            .unwrap();
        assert!(candidates_of(&store).iter().all(|(id, ..)| id != "a"));
    }

    /// Adds documents with a schedule in their text and returns the titles that are candidates.
    fn found_with_a_schedule(store: &Store, titles: &[&str]) -> Vec<String> {
        for title in titles {
            add_text(store, title, title, &dated_lines());
        }
        let mut found: Vec<String> = candidates_of(store).into_iter().map(|c| c.0).collect();
        found.sort();
        found
    }

    /// D34: a name that an outline shares with graded work doesn't bring it in, whatever dates are
    /// in its text.
    #[test]
    fn graded_work_is_no_candidate_by_a_name_or_by_its_dates() {
        let (store, _) = course_store();
        let found = found_with_a_schedule(
            &store,
            &[
                "Assignment 2 - Teaching plan.docx",
                "Teaching plan assignment.docx",
                "Assignment 3 - Unit Profile.docx",
                "Quiz 1 Unit Overview",
                "Test 3 - module details.pdf",
                "HW2 Course description.docx",
                "Assignment 1 outline.docx",
                "Midterm outline.docx",
                "Writing Plainly Assignment 2.pdf",
                "DEMO101 Writing Plainly Homework.pdf",
                // These name the calendar.
                "Exam schedule",
                "Syllabus and assignments.pdf",
                "Course outline with quiz dates.pdf",
                "Teaching plan.docx",
            ],
        );
        assert_eq!(
            found,
            [
                "Course outline with quiz dates.pdf",
                "Exam schedule",
                "Syllabus and assignments.pdf",
                "Teaching plan.docx",
            ]
        );
        // The course's own name may have such a word.
        let mut course = store.get_course("c").unwrap().unwrap();
        course.name = "Test Design".into();
        let own = OwnName::of(&course);
        assert!(!is_graded("DEMO101 Test Design.pdf", &own));
        assert!(!is_graded("Test Design - weeks and topics.pdf", &own));
        assert!(is_graded("Test Design homework.pdf", &own));
        course.name = "Ecology".into();
        assert!(is_graded("Ecology lab report.docx", &OwnName::of(&course)));
    }

    /// An announcement about graded work takes no place by a name that an outline may have.
    #[test]
    fn an_announcement_of_graded_work_stays_one() {
        for (title, graded) in [
            ("Quiz 1 Unit Overview", true),
            ("Midterm: course information", true),
            ("Exam schedule", false),
            ("Course information", false),
        ] {
            assert_eq!(is_graded(title, &NO_NAME), graded, "{title}");
        }
    }

    /// Ten guides, one for each week, leave the syllabus and the schedule their places.
    #[test]
    fn a_numbered_series_takes_no_places() {
        for series in ["Module Guide {n}.pdf", "Unit Guide {n}: topic.pdf"] {
            let (store, _) = course_store();
            let nothing = "Read the text before the session on September 8.";
            for n in 1..=10 {
                let title = series.replace("{n}", &n.to_string());
                add_text(&store, &title, &title, nothing);
            }
            for title in [
                "Syllabus.pdf",
                "Course schedule.pdf",
                "Module guide (1).pdf",
                "Module guide v2.pdf",
                // The one with the course's code isn't one of them either.
                "DEMO101 unit guide and module guide.pdf",
            ] {
                add_text(&store, title, title, nothing);
            }
            add_text(&store, "dated", "Module Guide 11.pdf", &dated_lines());
            let found = candidates_of(&store);
            let found: Vec<(&str, u32)> = found.iter().map(|c| (c.0.as_str(), c.2)).collect();
            let expected = [
                ("Syllabus.pdf", 80),
                ("Module guide (1).pdf", 78),
                ("Module guide v2.pdf", 78),
                ("DEMO101 unit guide and module guide.pdf", 78),
                ("Course schedule.pdf", 70),
                ("dated", if series.starts_with("Module") { 60 } else { 78 }),
            ];
            let expected = BTreeSet::from(expected);
            assert_eq!(BTreeSet::from_iter(found), expected, "{series}");
        }
        // The overview page of each module, and the front page.
        for titles in [
            ["Schedule 1.pdf", "Schedule 2.pdf", "Schedule 3.pdf"],
            [
                "1.0 Module Overview",
                "2.0 Module Overview",
                "3.0 Module Overview",
            ],
            [
                "Unit overview: maps",
                "Unit overview: rivers",
                "Unit overview: roads",
            ],
        ] {
            let (store, _) = course_store();
            for title in titles {
                add_text(&store, title, title, "What this module is about.");
            }
            add_text(&store, "front", "Home", "Classes begin on September 8.");
            let signals = CandidateSignals {
                front_page: ["front".to_string()].into(),
                ..CandidateSignals::default()
            };
            let found = candidates_with(&store, &signals);
            assert_eq!(found, [("front".into(), CandidateReason::FrontPage, 40)]);
        }
        // Two overviews, or the same file three times under the syllabus's name, are no series.
        let (store, _) = course_store();
        for title in ["Module overview", "Unit overview: maps"] {
            add_text(&store, title, title, "What this module is about.");
        }
        for title in ["Syllabus.pdf", "Syllabus (1).pdf", "Syllabus (2).pdf"] {
            add_text(&store, title, title, "Classes begin on September 8.");
        }
        assert_eq!(candidates_of(&store).len(), 5);
    }

    const SENTENCES: &str = "Classes begin on September 8, 2026. Reading week is October 26-30. \
                             The last class is on December 4.";

    /// The titles and scores that are found in a course called `name` with these documents, whose
    /// texts give the dates in sentences; `with_text` false: not downloaded yet.
    fn found_in(name: &str, titles: &[&str], with_text: bool) -> Vec<(String, u32)> {
        let (store, _) = store_of_course(name);
        let mut names = HashMap::new();
        for (n, title) in titles.iter().enumerate() {
            let id = format!("m{n}");
            add_text(&store, &id, title, SENTENCES);
            if !with_text {
                store.replace_chunks(&id, &[]).unwrap();
                let state = TextStatus::NotDownloaded;
                store.set_text_state(&id, state, None, None).unwrap();
            }
            names.insert(id, title.to_string());
        }
        let found = candidates_of(&store).into_iter();
        let mut found: Vec<_> = found
            .filter_map(|(id, _, score)| Some((names.get(&id)?.clone(), score)))
            .collect();
        found.sort();
        found
    }

    /// The outline is in no series with the outlines of essays and lectures, nor with guides that
    /// have a number, also before it is downloaded.
    #[test]
    fn the_outline_stays_beside_outlines_of_other_things() {
        let lectures = [
            "DEMO101 Lecture 1 outline.pdf",
            "DEMO101 Lecture 2 outline.pdf",
            "DEMO101 Lecture 3 outline.pdf",
        ];
        let guides: Vec<String> = (1..=10)
            .map(|n| format!("DEMO101 Module guide {n}.pdf"))
            .collect();
        let guides: Vec<&str> = guides.iter().map(String::as_str).collect();
        let essays = [
            "Essay outline.docx",
            "Presentation outline.docx",
            "Report outline.docx",
        ];
        let topics = [
            "Rivers outline.pdf",
            "Maps outline.pdf",
            "Roads outline.pdf",
        ];
        let named = [
            "Writing Plainly Rivers outline.pdf",
            "Writing Plainly Maps outline.pdf",
            "Writing Plainly Roads outline.pdf",
        ];
        for (real, others) in [
            ("Unit outline.pdf", &essays[..]),
            ("Unit_Outline.pdf", &topics),
            ("Subject Outline 2026.pdf", &topics),
            ("Module outline.pdf", &topics),
            ("Paper outline.pdf", &topics),
            ("Seminar Outline Fall 2026.pdf", &topics),
            ("Class Outline.pdf", &topics),
            ("Outline - The City.pdf", &essays),
            ("Writing Plainly Outline.pdf", &named),
            ("DEMO101 Outline.pdf", &lectures),
            ("DEMO101 Writing Plainly Outline.pdf", &lectures),
            ("DEMO101 Module guide.pdf", &guides),
        ] {
            let titles: Vec<&str> = others.iter().copied().chain([real]).collect();
            for with_text in [true, false] {
                let found = found_in("Writing Plainly", &titles, with_text);
                let found: Vec<_> = found.iter().filter(|(title, _)| title == real).collect();
                assert_eq!(found, [&(real.to_string(), 78)], "{real} {with_text}");
            }
            // What is another's outline needs a schedule.
            let found = found_in("Writing Plainly", &titles, true);
            assert_eq!(found.len(), 1, "{found:?}");
        }
        // The page that every module has.
        let mut pages = vec!["Module Outline"; 10];
        pages.push("Syllabus.pdf");
        let syllabus = [("Syllabus.pdf".to_string(), 80)];
        assert_eq!(found_in("Writing Plainly", &pages, true), syllabus);
    }

    /// Copies, versions, sections and years of one outline don't rule each other out.
    #[test]
    fn copies_of_one_outline_are_no_series() {
        for (titles, score) in [
            (
                [
                    "DEMO101 outline.pdf",
                    "DEMO101 outline.docx",
                    "DEMO101 outline (1).pdf",
                ],
                78,
            ),
            (["Outline", "Outline.pdf", "Outline.docx"], 78),
            // A syllabus says it outright, whatever else its title names.
            (
                [
                    "Syllabus - Rivers.pdf",
                    "Syllabus - Coasts.pdf",
                    "Syllabus - Roads.pdf",
                ],
                80,
            ),
            (["Outline v1.pdf", "Outline v2.pdf", "Outline_v3.pdf"], 78),
            (
                ["Outline.pdf", "Copy of Outline.pdf", "Outline copy.pdf"],
                78,
            ),
            (
                [
                    "Module Guide 1.pdf",
                    "Copy of Module Guide 1.pdf",
                    "Module Guide 2.pdf",
                ],
                78,
            ),
            (
                [
                    "DEMO101 Outline Section 1.pdf",
                    "DEMO101 Outline Section 2.pdf",
                    "DEMO101 Outline Section 3.pdf",
                ],
                78,
            ),
            (
                [
                    "Outline Section A.pdf",
                    "Outline Section B.pdf",
                    "Outline-Section-C.pdf",
                ],
                78,
            ),
            (
                [
                    "Outline LEC0101.pdf",
                    "Outline LEC0201.pdf",
                    "Outline LEC5101.pdf",
                ],
                78,
            ),
            (
                [
                    "DEMO101 Outline 2024.pdf",
                    "DEMO101 Outline 2025.pdf",
                    "DEMO101 Outline 2026.pdf",
                ],
                78,
            ),
            (
                [
                    "Unit outline 2024-25.pdf",
                    "Unit outline 2025-26.pdf",
                    "Unit outline 2026-27.pdf",
                ],
                78,
            ),
            (
                ["课程大纲 1班.pdf", "课程大纲 2班.pdf", "课程大纲 3班.pdf"],
                80,
            ),
            (["教学大纲.pdf", "教学大纲(1).pdf", "教学大纲(2).pdf"], 80),
            (
                ["教学计划 1班.pdf", "教学计划 2班.pdf", "教学计划 3班.pdf"],
                78,
            ),
            (
                [
                    "Course schedule.pdf",
                    "Course schedule (1).pdf",
                    "Course schedule (2).pdf",
                ],
                70,
            ),
            (
                [
                    "Course information.pdf",
                    "Course information (1).pdf",
                    "Course information.docx",
                ],
                50,
            ),
        ] {
            for with_text in [true, false] {
                let found = found_in("Writing Plainly", &titles, with_text);
                let mut all = titles.map(|title| (title.to_string(), score));
                all.sort();
                assert_eq!(found, all, "{with_text}");
            }
        }
        for titles in [
            ["Module overview"; 3],
            ["Schedule 1.pdf", "Schedule 2.pdf", "Schedule 3.pdf"],
            ["Outline 1.pdf", "Outline 2.pdf", "Outline 3.pdf"],
        ] {
            assert_eq!(found_in("Writing Plainly", &titles, true), [], "{titles:?}");
        }
    }

    /// 课程大纲 is a syllabus: the other names leave it its place.
    #[test]
    fn a_chinese_syllabus_comes_first() {
        for outline in [
            "课程大纲.pdf",
            "課程大綱.pdf",
            "教學大綱.pdf",
            "教学大纲.pdf",
        ] {
            let titles = [
                "开课说明.pdf",
                "教学计划.docx",
                "授课计划.docx",
                "课程介绍.pdf",
                outline,
            ];
            let (store, _) = course_store();
            for title in titles {
                add_text(&store, title, title, SENTENCES);
            }
            let first = candidates_of(&store).remove(0);
            assert_eq!((first.0.as_str(), first.2), (outline, 80));
        }
    }

    /// Titles of graded work as file names write them, and in other languages.
    #[test]
    fn graded_work_is_known_in_file_names_and_other_languages() {
        let (_, mut course) = course_store();
        for (name, title, graded) in [
            ("Teaching", "Assignment2_TeachingPlan.docx", true),
            ("Teaching", "Homework3 module guide.pdf", true),
            ("Teaching", "Quiz1_UnitOverview.pdf", true),
            ("Teaching", "Midterm1 course overview.pdf", true),
            ("Teaching", "TeachingPlanAssignment.docx", true),
            ("Teaching", "ASSIGNMENT2 TEACHING PLAN.docx", true),
            ("Teaching", "ASSIGNMENT2_TEACHING_PLAN.docx", true),
            ("Teaching", "HOMEWORK3 MODULE GUIDE.pdf", true),
            ("Teaching", "MIDTERM1 COURSE OVERVIEW.pdf", true),
            ("Teaching", "QUIZ1 UNIT OVERVIEW.pdf", true),
            ("Teaching", "DEVOIR2 PLAN DE COURS.docx", true),
            ("Teaching", "assignment2 teaching plan.docx", true),
            // Courses with such a code.
            ("Teaching", "TEST101 Teaching plan.pdf", false),
            ("Teaching", "EXAM204 Module guide.pdf", false),
            ("Statistics", "Statistics Assignment2.pdf", true),
            ("Statistics", "Statistics_Homework2.pdf", true),
            ("Statistics", "Statistics Assignments.pdf", true),
            ("Statistics", "Statistics Quizzes.pdf", true),
            ("Statistics", "DEMO101 Statistics Problem Sets.pdf", true),
            (
                "Statistics",
                "Statistics outline and assignments.pdf",
                false,
            ),
            ("Statistics", "Statistics topics.pdf", false),
            // In French, German and Chinese, before the outline's name.
            ("Teaching", "Devoir 2 - Plan de cours.docx", true),
            ("Teaching", "Corrigé - Plan de cours.docx", true),
            ("Teaching", "Travail 1 - plan de cours.docx", true),
            ("Teaching", "Examen - description du cours.pdf", true),
            ("Teaching", "Klausur Kursübersicht.pdf", true),
            ("Teaching", "Hausarbeit Seminarplan.docx", true),
            ("Teaching", "Aufgabe 3 Seminarplan.docx", true),
            ("Teaching", "作业2 教学计划.docx", true),
            ("Teaching", "作業2 教學計畫.docx", true),
            ("Teaching", "期末作业 课程计划.docx", true),
            ("Teaching", "教学计划作业.docx", true),
            ("Teaching", "教学计划 小组作业.docx", true),
            ("Teaching", "作业教学计划.docx", true),
            ("Teaching", "作业一 教学计划.docx", true),
            ("Teaching", "作业要求 教学计划.docx", true),
            ("Teaching", "作业要求教学计划.docx", true),
            ("Teaching", "第二次作业_教学计划.docx", true),
            ("Teaching", "期末考试课程说明.pdf", true),
            ("Teaching", "期末 教学计划.docx", true),
            ("Teaching", "期末测验 教学计划.docx", true),
            ("Teaching", "试卷 课程介绍.pdf", true),
            ("作业治疗学", "作业治疗学作业2教学计划.docx", true),
            // Not inside another word, whatever the course is called.
            ("作业治疗学", "作业治疗学教学计划.docx", false),
            ("作业治疗学", "DEMO101作业治疗学教学计划2026.docx", false),
            ("作业治疗学", "作业治疗学课程信息.pdf", false),
            ("作業研究", "作業研究課程說明.pdf", false),
            ("作業管理", "作業管理教學計畫.docx", false),
            ("Operating Systems", "作業系統課程說明.pdf", false),
            ("作業系統 Operating Systems", "作業系統 課程說明.pdf", false),
            ("作業系統概論", "作業系統課程資訊.pdf", false),
            ("考试心理学", "考试心理学教学计划.docx", false),
            ("Teaching", "课程信息及作业.pdf", false),
            ("Teaching", "课程信息 和 作业.pdf", false),
            ("Teaching", "課程資訊與作業.pdf", false),
            ("Teaching", "课程说明、作业.pdf", false),
            ("Teaching", "Plan de cours et examens.pdf", false),
            ("Teaching", "Seminarplan und Klausur.pdf", false),
            ("Teaching", "Plan du travail - plan de cours.pdf", false),
            ("Teaching", "课程介绍及考试安排.pdf", false),
            ("Teaching", "考试时间表.pdf", false),
            // The course's name, wherever it stands.
            (
                "Test Design",
                "DEMO101 Unit Outline - Test Design.pdf",
                false,
            ),
            ("Test Design", "Outline - Test Design F26.pdf", false),
            ("Test Design", "Outline Test Design.pdf", false),
            ("Test Design", "Outline - Test Design test 2.pdf", true),
            // Dates of the course.
            ("Teaching", "Course information and exam dates", false),
            ("Teaching", "DEMO101 Outline and quiz dates.pdf", false),
            ("Teaching", "Unit Outline with test dates.pdf", false),
            ("Teaching", "Outline (incl. midterm dates).pdf", false),
            (
                "Teaching",
                "Unit outline with assignment due dates.pdf",
                false,
            ),
            ("Teaching", "Outline with midterm and exam dates.pdf", false),
            ("Teaching", "Outline - quiz & test due dates.pdf", false),
            ("Teaching", "DEMO101 outline - exam info.pdf", true),
            ("Teaching", "Course info + homework policy.pdf", true),
            ("Teaching", "Outline with midterm and exam.pdf", true),
            ("Teaching", "Assignment due dates.pdf", true),
            ("Teaching", "Midterm: course information", true),
            ("Teaching", "Info sheet final exam.pdf", true),
            ("Teaching", "Assignment 2 outline with exam dates.pdf", true),
            ("Teaching", "Outline for quiz 2", true),
            ("Teaching", "Quiz dates.pdf", true),
        ] {
            course.name = name.into();
            assert_eq!(is_graded(title, &OwnName::of(&course)), graded, "{title}");
        }
        for code in ["TEST101", "TEST10"] {
            course.code = Some(code.into());
            let title = format!("{code} TEACHING PLAN.pdf");
            assert!(!is_graded(&title, &OwnName::of(&course)), "{title}");
        }
    }

    /// What is graded or removed gives no dated parts either.
    #[test]
    fn graded_work_gives_no_dated_parts() {
        let (store, _) = course_store();
        add_text(&store, "s", "Syllabus.pdf", SENTENCES);
        let dated = "Week 3: the midterm is on October 20.";
        for title in [
            "Lecture 1.pdf",
            "Assignment2.pdf",
            "Writing Plainly Quizzes.pdf",
            "Devoir 2 - Plan de cours.docx",
        ] {
            add_text(&store, title, title, dated);
        }
        let course = store.get_course("c").unwrap().unwrap();
        let at = AsOf {
            now: at("2026-09-08"),
            today: date("2026-09-08"),
            tz: None,
        };
        let parts = dated_part_ids(&store, &course, at, &CandidateSignals::default()).unwrap();
        assert_eq!(parts, BTreeSet::from(["Lecture 1.pdf".to_string()]));
    }

    /// A list of the people in a course isn't its outline, whatever dates it has.
    #[test]
    fn lists_of_people_are_no_candidates() {
        let (store, _) = store_of_course("Statistics");
        let found = found_with_a_schedule(
            &store,
            &[
                "Statistics class list.docx",
                "DEMO101 Statistics class list.docx",
                "Statistics presentation sign-up.docx",
                "Statistics signup.docx",
                "Statistics tutorial list.docx",
                "Statistics groups.docx",
                "Statistics participants.pdf",
                "Statistics grades.pdf",
                "Statistics Teilnehmerliste.pdf",
                "Statistics - liste des étudiants.pdf",
                "Statistics 名单.pdf",
                "Statistics lecture list.pdf",
                "Statistics reading list.pdf",
                "Statistics weeks.pdf",
            ],
        );
        assert_eq!(
            found,
            [
                "Statistics lecture list.pdf",
                "Statistics reading list.pdf",
                "Statistics weeks.pdf",
            ]
        );
    }

    #[test]
    fn a_session_is_a_term_and_a_range_is_the_whole_course() {
        for title in [
            "DEMO101 Session 1 Unit Outline 2026.pdf",
            "DEMO101 2026 Session 2 outline.pdf",
            "2026 Session 1 outline.pdf",
            "Session 1, 2026 unit guide.pdf",
            "Summer Session 2 Outline.pdf",
            "Session 2 Subject Outline DEMO101.pdf",
            "DEMO101 Unit Outline Session 1.pdf",
            "Outline Week 1 to Week 13.pdf",
            "Outline Weeks 1 to 13.pdf",
            "DEMO101 outline weeks 1 through 12.pdf",
            "Module guide weeks 1-12.pdf",
            "第1周-第16周教学计划.docx",
            "第1周至第16周教学计划.docx",
            // The code joined to the name.
            "demo101outline.pdf",
            "DEMO101OUTLINE.pdf",
        ] {
            let outline = Some((CandidateReason::TitleOutline, 78));
            assert_eq!(title_signal(title), outline, "{title}");
        }
        for title in [
            "Module guide session 3.pdf",
            "Session 12 module guide 2026.pdf",
            "Outline week 1 to week 2.pdf",
            "第3周教学计划.docx",
            "第1周-第2周教学计划.docx",
            "essay2outline.docx",
            "lecture3outline.pdf",
        ] {
            assert_eq!(title_signal(title), None, "{title}");
        }
    }

    /// The slides of numbered sessions or sections take no place of the outline's, though their
    /// titles say no more than the course's own.
    #[test]
    fn numbered_sessions_and_sections_are_a_series() {
        let numbered = |title: &str| -> Vec<String> {
            let titles = (1..=8).map(|number| title.replace('N', &number.to_string()));
            titles.collect()
        };
        for (parts, outline) in [
            ("DEMO101 Session N.pdf", "Course information.pdf"),
            ("DEMO101_Session_N.pdf", "Course information.pdf"),
            ("DEMO101 Session 0N.pdf", "Learning guide.pdf"),
            ("DEMO101 Section N.pdf", "DEMO101 Writing Plainly F26.pdf"),
            (
                "DEMO101 Writing Plainly Session N.pdf",
                "Course information.pdf",
            ),
            ("DEMO101 Semester N.pdf", "Course information.pdf"),
            ("Course guide section N.pdf", "Unit outline.pdf"),
            ("Module handbook - Section N.pdf", "Outline.pdf"),
            ("Section N outline.pdf", "Outline.pdf"),
            ("Section N outline.pdf", "Unit outline.pdf"),
        ] {
            let (store, _) = course_store();
            let parts = numbered(parts);
            for title in &parts {
                add_text(&store, title, title, "Midterm exam: October 20, 2026.");
            }
            add_text(&store, outline, outline, &dated_lines());
            let found = candidates_of(&store);
            let found: Vec<&str> = found.iter().map(|(title, ..)| title.as_str()).collect();
            assert_eq!(found, [outline], "{}", parts[0]);
        }
        // The course's outline is none of them, also without a dated schedule.
        let (store, _) = course_store();
        for title in &numbered("Section N outline.pdf") {
            add_text(&store, title, title, "What this section is about.");
        }
        add_text(
            &store,
            "Outline.pdf",
            "Outline.pdf",
            "Welcome to the course.",
        );
        let found = candidates_of(&store);
        let found: Vec<&str> = found.iter().map(|(title, ..)| title.as_str()).collect();
        assert_eq!(found, ["Outline.pdf"]);
        // Terms and the sections of a class are no parts of the course.
        for title in [
            "DEMO101 Session N Unit Outline 2026.pdf",
            "DEMO101 Outline Section N.pdf",
            "DEMO101 Syllabus Section N.pdf",
            "教学计划 N班.pdf",
        ] {
            let titles = &numbered(title)[..3];
            let own = OwnName::of(&course_store().1);
            let counts = count_titles(titles.iter().map(String::as_str), &own);
            assert_eq!(counts.into_values().collect::<Vec<_>>(), [1], "{title}");
        }
    }

    /// The outline of an essay, as people name their drafts.
    #[test]
    fn a_draft_outline_is_of_a_piece_of_work() {
        for title in [
            "Essay 2 - draft outline.docx",
            "Essay 2 detailed outline.docx",
            "Essay draft outline.docx",
            "Essay rough first outline.docx",
            "Case study 1 outline.docx",
            "Literature review outline.docx",
            "Outline essay 1.docx",
            "Outline - Essay.docx",
            "Outline_essay2.docx",
            "Outline for essay 2.docx",
            "Outline for my essay.docx",
        ] {
            assert_eq!(title_signal(title), None, "{title}");
        }
        for title in [
            "DEMO101 Outline Report Writing F26.pdf",
            "Outline Essay Writing.pdf",
            "Outline of Speech Science.pdf",
            "Draft outline.pdf",
        ] {
            assert!(title_signal(title).is_some(), "{title}");
        }
    }

    /// A course may be called after a piece of work; and a file that isn't downloaded yet is
    /// listed when its title has the course's code.
    #[test]
    fn an_outline_of_a_project_course_is_the_courses() {
        let (_, mut course) = course_store();
        course.name = "Senior Project".into();
        let own = OwnName::of(&course);
        let outline = Some((CandidateReason::TitleOutline, SCORE_OUTLINE_NAME));
        for title in [
            "Senior Project Outline.pdf",
            "DEMO101 Senior Project Outline.pdf",
        ] {
            assert_eq!(title_says(title, &own, false).names, outline, "{title}");
        }
        for (title, listed) in [
            ("DEMO101 Honours Project Outline.pdf", true),
            ("Project outline.docx", false),
            ("DEMO101 Outline week 3.pdf", false),
        ] {
            let says = title_says(title, &own, false);
            assert_eq!(says.names, None, "{title}");
            assert_eq!(says.needs, Some(NeedsDates::Schedule), "{title}");
            assert_eq!(says.lists_without_text, listed, "{title}");
        }
    }

    /// The candidates of `course_store`'s course on its first day: id, reason, score.
    fn candidates_of(store: &Store) -> Vec<(String, CandidateReason, u32)> {
        candidates_with(store, &CandidateSignals::default())
    }

    fn candidates_with(
        store: &Store,
        signals: &CandidateSignals,
    ) -> Vec<(String, CandidateReason, u32)> {
        let course = store.get_course("c").unwrap().unwrap();
        let at = AsOf {
            now: at("2026-09-08"),
            today: date("2026-09-08"),
            tz: None,
        };
        let found = course_candidates(store, &course, at, signals).unwrap();
        let found = found.into_iter();
        found
            .map(|c| (c.candidate.material_id, c.candidate.reason, c.score))
            .collect()
    }

    #[test]
    fn a_title_can_be_the_courses_own() {
        use CourseTitle::{Begins, Whole};
        let (_, mut course) = course_store();
        course.code = Some("DEMO101H1".into());
        course.name = "DEMO101H1 F LEC0101 Writing Plainly".into();
        for (title, expected) in [
            ("DEMO101 Writing Plainly.html", Some(Whole)),
            ("demo_101_writing_plainly_F26.pdf", Some(Whole)),
            ("DEMO101H1 F26.pdf", Some(Whole)),
            ("DEMO101 2026-27.docx", Some(Whole)),
            ("DEMO101 S1 2027.pdf", Some(Whole)),
            ("DEMO101 handbook", Some(Whole)),
            ("DEMO 101", Some(Whole)),
            ("DEMO101 Trimester 2.pdf", Some(Whole)),
            ("DEMO101 WiSe 26-27.pdf", Some(Whole)),
            ("DEMO101 H2027.pdf", Some(Whole)),
            ("DEMO101WritingPlainly.pdf", Some(Whole)),
            // Short words before a year are no code.
            ("DEMO101 guide 2026.pdf", Some(Whole)),
            ("DEMO101 WiSe 2026.pdf", Some(Whole)),
            ("DEMO101 Term 1 2026.pdf", Some(Whole)),
            // The section or the session right after the code.
            ("DEMO101H1F 2026.pdf", Some(Whole)),
            ("DEMO101H1F Writing Plainly.pdf", Some(Whole)),
            ("DEMO101F26.pdf", Some(Whole)),
            ("demo101fall2026.pdf", Some(Whole)),
            // Maybe a textbook, or a chapter: its text decides.
            ("Writing Plainly.pdf", Some(Begins)),
            ("DEMO101 Writing Plainly, lecture 3.pptx", Some(Begins)),
            ("Writing Plainly - weeks and topics.html", Some(Begins)),
            // Something in the course.
            ("DEMO101 Lecture 3.pdf", None),
            ("DEMO101 L03.pdf", None),
            ("DEMO101 W1.pdf", None),
            ("DEMO101 12.pdf", None),
            ("DEMO101 26.pdf", None),
            ("DEMO101 26-28.pdf", None),
            ("DEMO101 T2.pdf", None),
            ("DEMO101 A1.pdf", None),
            ("DEMO101A2.pdf", None),
            ("DEMO101L3.pdf", None),
            ("DEMO101Y1 F26.pdf", None),
            ("DEMO101 slides", None),
            ("DEMO101 final.pdf", None),
            ("DEMO101 midterm 2026.pdf", None),
            ("DEMO1010 F26.pdf", None),
            ("DEMO202 F26.pdf", None),
            ("Plainly.pdf", None),
            ("2026.pdf", None),
        ] {
            assert_eq!(course_title(title, &course), expected, "{title}");
        }
        // An accent may be a character of its own, in the file's name or in the course's.
        course.name = "Écrire la ville".into();
        let title = "DEMO101 E\u{301}crire la ville.pdf";
        assert_eq!(course_title(title, &course), Some(Whole));
        // A code of another form counts as it is written.
        course.code = Some("6DEMO304".into());
        assert_eq!(course_title("6DEMO304 2026-27.pdf", &course), Some(Whole));
        assert_eq!(course_title("6DEMO305 2026-27.pdf", &course), None);
        // A short last word of the name, before a year; and a year in the course's own name.
        course.code = Some("DEMO201".into());
        for name in ["Contract Law", "Contract Law 2026/27"] {
            course.name = name.into();
            for title in [
                "DEMO201 Contract Law 2026.pdf",
                "DEMO201 Contract Law.pdf",
                "DEMO201_Contract_Law_2026.pdf",
            ] {
                assert_eq!(course_title(title, &course), Some(Whole), "{name}: {title}");
            }
        }
        // A number like a year may be the course's.
        course.code = Some("DEMO 2010".into());
        assert_eq!(course_title("DEMO 2010 F26.pdf", &course), Some(Whole));
        assert_eq!(course_title("DEMO 2011 F26.pdf", &course), None);
        // The session may come first.
        course.code = Some("FA26-DEMO-101-01".into());
        assert_eq!(course_title("DEMO101 F26.pdf", &course), Some(Whole));
        assert_eq!(course_title("FA26.pdf", &course), None);
        course.code = Some("DEMO101".into());
        assert_eq!(course_title("DEMO101H1 F26.pdf", &course), Some(Whole));
        // Chinese has no space to show where a word ends.
        course.name = "数字人文导论".into();
        for title in ["DEMO101数字人文导论.pdf", "DEMO101数字人文导论2026秋.pdf"] {
            assert_eq!(course_title(title, &course), Some(Whole), "{title}");
        }
        let title = "数字人文导论2026秋.pdf";
        assert_eq!(course_title(title, &course), Some(Begins));
        // Without a code, or with one that is no code, only the name counts.
        course.code = None;
        course.name = "数字人文导论".into();
        assert_eq!(course_title("数字人文导论.pdf", &course), Some(Begins));
        assert_eq!(course_title("DEMO101 F26.pdf", &course), None);
        course.name = "Fall 2026".into();
        assert_eq!(course_title("Fall 2026.pdf", &course), None);
    }

    #[test]
    fn a_material_named_like_the_course_is_a_candidate_with_dated_weeks() {
        let (store, _) = course_store();
        let rows = |dated: bool| -> String {
            (1..=6)
                .map(|week| match dated {
                    true => format!("Week {week} (Sept {}): topic\n", 1 + 7 * (week - 1)),
                    false => format!("Week {week}: topic\n"),
                })
                .collect()
        };
        for (id, title, text) in [
            ("a", "Writing Plainly - weeks and topics", rows(true)),
            ("b", "Writing Plainly (3rd edition).pdf", rows(false)),
            (
                "c",
                "DEMO101 F26.pdf",
                "Classes begin on September 8.".into(),
            ),
            (
                "e",
                "DEMO101 Writing Plainly.pdf",
                "Chapter 1. Short words, first said on 8 May 1950.".into(),
            ),
            ("d", "DEMO101 Lecture 2.pdf", rows(true)),
            // (50 by its title alone.)
            (
                "h",
                "DEMO101 Course information.pdf",
                "Classes begin on September 8.".into(),
            ),
        ] {
            add_text(&store, id, title, &text);
        }
        // Not downloaded yet: the title is all there is.
        add_text(&store, "f", "DEMO101 outline of 2026.pdf", "");
        add_text(&store, "g", "DEMO101.pdf", "");
        store.replace_chunks("g", &[]).unwrap();
        store
            .set_text_state("g", TextStatus::NotDownloaded, None, None)
            .unwrap();
        let found = candidates_of(&store);
        let found: Vec<(&str, CandidateReason, u32)> = found
            .iter()
            .map(|(id, reason, score)| (id.as_str(), *reason, *score))
            .collect();
        assert_eq!(
            found,
            [
                ("f", CandidateReason::TitleOutline, 78),
                ("h", CandidateReason::TitleOutline, 60),
                ("c", CandidateReason::TitleOutline, 60),
                ("a", CandidateReason::TitleOutline, 60),
                ("g", CandidateReason::TitleOutline, 60),
            ]
        );
    }

    #[test]
    fn assessment_titles_are_left_out_unless_they_name_the_calendar() {
        let quiz = material("q", MaterialKind::File, "Quiz 2");
        let exam_dates = material("e", MaterialKind::Page, "Exam schedule");
        let linked_assignment = material("a", MaterialKind::File, "Assignment 1");
        let entries = [entry(&quiz), entry(&exam_dates), entry(&linked_assignment)];
        let signals = CandidateSignals {
            linked_from_syllabus: ["a".to_string()].into(),
            ..CandidateSignals::default()
        };
        let ids: Vec<String> = score(&entries, &signals).into_iter().map(|s| s.0).collect();
        assert_eq!(ids, ["e"]);
        // The student can still add one.
        let signals = CandidateSignals {
            choices: [("q".to_string(), true)].into(),
            ..signals
        };
        let scored = score(&entries, &signals);
        assert_eq!(scored[0].0, "q");
        assert_eq!(scored[0].1, CandidateReason::StudentAdded);
    }

    #[test]
    fn text_state_and_the_students_choices_decide_what_is_read() {
        let mut scanned = material("scan", MaterialKind::File, "Course outline (scan)");
        scanned.text_status = TextStatus::Ok;
        let mut remote = material("remote", MaterialKind::File, "Course schedule");
        remote.text_status = TextStatus::NotDownloaded;
        let mut locked = material("locked", MaterialKind::File, "Important dates");
        locked.text_status = TextStatus::NotDownloaded;
        locked.download_blocked = Some(DownloadBlock::Locked);
        let removed = material("removed", MaterialKind::File, "Syllabus v1");
        let extra: Vec<Material> = (0..5)
            .map(|i| {
                material(
                    &format!("x{i}"),
                    MaterialKind::File,
                    &format!("Outline part {i}"),
                )
            })
            .collect();
        let mut entries = vec![
            CandidateMaterial {
                chunk_count: 0,
                ..entry(&scanned)
            },
            CandidateMaterial {
                chunk_count: 0,
                ..entry(&remote)
            },
            CandidateMaterial {
                chunk_count: 0,
                ..entry(&locked)
            },
            entry(&removed),
        ];
        entries.extend(extra.iter().map(entry));
        let signals = CandidateSignals {
            choices: [("removed".to_string(), false), ("x4".to_string(), true)].into(),
            ..CandidateSignals::default()
        };
        let scored = score_candidates(&entries, &signals, None, None, None);
        let by_id = |id: &str| {
            scored
                .iter()
                .find(|s| s.candidate.material_id == id)
                .unwrap()
                .candidate
                .clone()
        };
        assert_eq!(by_id("scan").left_out, Some(CandidateLeftOut::Scanned));
        assert!(!by_id("scan").has_text);
        let remote = by_id("remote");
        assert_eq!(remote.left_out, Some(CandidateLeftOut::NoText));
        assert!(remote.downloadable);
        assert!(!by_id("locked").downloadable, "locked in the LMS");
        let removed = by_id("removed");
        assert_eq!(
            (removed.included, removed.left_out, removed.student_choice),
            (
                false,
                Some(CandidateLeftOut::ExcludedByStudent),
                Some(false)
            )
        );
        // The student's add takes a place first; 3 of the other 4 fit.
        let included: Vec<&str> = scored
            .iter()
            .filter(|s| s.candidate.included)
            .map(|s| s.candidate.material_id.as_str())
            .collect();
        assert_eq!(included, ["x4", "x0", "x1", "x2"]);
        assert_eq!(by_id("x3").left_out, Some(CandidateLeftOut::OverBudget));
    }

    /// Announcements by id: when they were posted, and what is in them: `c`alendar words, a `d`ate
    /// next to one, or what the scan finds (the `f`irst or `l`ast class, a `w`eek off, an exam
    /// `p`eriod, the final `e`xam, a day `o`ff, something else (`x`)); `q`uoted by a calendar,
    /// `t`aken out by the student.
    fn read_posts(posts: &[(&str, &str, &str)]) -> Vec<String> {
        let kinds = [
            ('f', FoundDate::FirstClass),
            ('l', FoundDate::LastClass),
            ('w', FoundDate::WeekOff),
            ('p', FoundDate::ExamPeriod),
            ('e', FoundDate::FinalExam),
            ('o', FoundDate::DayOff),
            ('x', FoundDate::Other),
        ];
        let materials: Vec<Material> = posts
            .iter()
            .map(|(id, posted, _)| {
                let mut post = material(id, MaterialKind::Announcement, "Update");
                post.published_at = Some(at(posted));
                post
            })
            .collect();
        let entries: Vec<CandidateMaterial<'_>> = materials
            .iter()
            .zip(posts)
            .map(|(post, (_, _, has))| {
                let scanned = kinds.iter().filter(|(letter, _)| has.contains(*letter));
                let scanned: BTreeSet<FoundDate> = scanned.map(|(_, kind)| *kind).collect();
                let gives_date = has.contains('d') || !scanned.is_empty();
                CandidateMaterial {
                    names_calendar: has.contains('c') || gives_date,
                    gives_date,
                    scanned,
                    quoted: has.contains('q'),
                    edited: has.contains('g'),
                    ..entry(post)
                }
            })
            .collect();
        let taken_out = posts.iter().filter(|(_, _, has)| has.contains('t'));
        let taken_out: Vec<&str> = taken_out.map(|(id, _, _)| *id).collect();
        let signals = CandidateSignals {
            choices: taken_out.iter().map(|id| (id.to_string(), false)).collect(),
            ..CandidateSignals::default()
        };
        // Without a known start only what a calendar quotes is a candidate.
        let unknown = score_candidates(&entries, &signals, None, None, None);
        let unknown = unknown.iter().filter(|found| found.candidate.included);
        let is_quoted = |has: &str| has.contains('q') && !has.contains('t');
        let quoted = posts.iter().filter(|(_, _, has)| is_quoted(has)).count();
        assert_eq!(unknown.count(), quoted.min(MAX_ANNOUNCEMENTS));
        // What the student took out is listed and not read.
        let (read, others): (Vec<_>, Vec<_>) = score(&entries, &signals)
            .into_iter()
            .partition(|found| found.3);
        let others: BTreeSet<String> = others
            .into_iter()
            .map(|found| {
                assert_eq!(found.4, Some(CandidateLeftOut::ExcludedByStudent));
                found.0
            })
            .collect();
        let taken_out = taken_out.into_iter().map(str::to_string);
        assert_eq!(others, taken_out.collect::<BTreeSet<_>>());
        read.into_iter().map(|found| found.0).collect()
    }

    #[test]
    fn an_announcement_counts_near_the_start_or_with_calendar_words_and_after_it_with_a_date() {
        for (posted, has, counts) in [
            ("2026-08-17", "", false),
            ("2026-08-18", "", true),
            ("2026-09-08", "", true),
            // Before the start: a calendar word is enough, for 120 days.
            ("2026-05-11", "c", true),
            ("2026-05-10", "l", false),
            // After it: only with a date.
            ("2026-09-09", "", false),
            ("2026-09-09", "c", false),
            ("2026-09-09", "d", true),
            ("2027-01-06", "d", true),
            ("2027-01-07", "l", false),
        ] {
            let read = read_posts(&[("post", posted, has)]);
            assert_eq!(read.len(), usize::from(counts), "{posted} {has}");
        }
    }

    /// What counts as a date in a note, and what the scan finds of it.
    #[test]
    fn a_note_gives_a_date_by_a_day_or_by_the_number_of_a_week_off() {
        let of = |text: &str| {
            let chunk = Chunk {
                material_id: "post".into(),
                ord: 0,
                locator: None,
                text: text.into(),
            };
            gives_date(&[chunk])
        };
        assert_eq!(
            of("The last day of classes is December 4, 2026."),
            (true, [FoundDate::LastClass].into())
        );
        let nothing = BTreeSet::new;
        assert_eq!(
            of("The midterm review is on October 20."),
            (true, nothing())
        );
        assert_eq!(of("There is no class in Week 8."), (true, nothing()));
        // A week off that nobody can place, and a week with classes.
        assert_eq!(of("Enjoy the reading week!"), (false, nothing()));
        assert_eq!(of("The quiz is in week 7."), (false, nothing()));
        // Only the address of a link has them.
        for text in [
            "The quiz is online (https://example.edu/2026/10/20/quiz).",
            "Read this (https://example.edu/week-8-no-class).",
            "Read this (https://example.edu/last-day-of-classes-december-4-2026).",
        ] {
            assert_eq!(of(text), (false, nothing()), "{text}");
        }
    }

    #[test]
    fn the_newest_announcement_and_the_two_closest_to_the_start_are_read() {
        let before = [("a", "2026-09-02", ""), ("b", "2026-09-05", "")];
        assert_eq!(read_posts(&before), ["b", "a"]);
        let with = |more: &[(&str, &str, &str)]| read_posts(&[&before, more].concat());
        assert_eq!(with(&[("c", "2026-09-30", "d")]), ["c", "b", "a"]);
        // One of the weeks between doesn't come back, nor does one further from the start.
        let more = [
            ("c", "2026-09-30", "d"),
            ("d", "2026-10-07", "d"),
            ("e", "2026-08-30", ""),
        ];
        assert_eq!(with(&more), ["d", "b", "a"]);
        // One with a date that the scan finds comes before a newer one without, which an AI may
        // read if there is room.
        let more = [("c", "2026-09-30", "l"), ("d", "2026-10-07", "d")];
        assert_eq!(with(&more), ["c", "b", "a", "d"]);
        // The newest may be one of the closest: there is a third all the same.
        assert_eq!(with(&[("c", "2026-08-30", "")]), ["b", "a", "c"]);
    }

    /// Two announcements between two syncs, or all of them at a first sync in the middle of a term:
    /// what a newer one doesn't say again is read too.
    #[test]
    fn the_newest_announcement_with_each_kind_of_date_is_read() {
        let before = [("a", "2026-09-02", ""), ("b", "2026-09-05", "")];
        let with = |more: &[(&str, &str, &str)]| read_posts(&[&before, more].concat());
        let (old, week) = (("old", "2026-09-15", "w"), ("week", "2026-09-17", "w"));
        let last = ("last", "2026-09-19", "l");
        assert_eq!(with(&[week, last]), ["last", "week", "b", "a"]);
        assert_eq!(with(&[old, week, last]), ["last", "week", "b", "a"]);
        // A note with two dates is the newest for both.
        let both = ("both", "2026-09-24", "lw");
        assert_eq!(with(&[old, week, last, both]), ["both", "b", "a"]);
        let (exam, both) = (("exam", "2026-09-16", "e"), ("both", "2026-09-24", "we"));
        assert_eq!(with(&[week, exam, both]), ["both", "b", "a"]);
        // A day off doesn't stand for the reading week, and comes after the course's main dates.
        let day = ("day", "2026-10-05", "o");
        assert_eq!(with(&[week, day]), ["week", "day", "b", "a"]);
        let (exam, row) = (("exam", "2026-10-01", "e"), ("row", "2026-10-08", "x"));
        let all = [week, last, day, exam, row];
        assert_eq!(with(&all), ["last", "exam", "week", "row"]);
        // Four in all: of five main dates the first and the last class come first, however old
        // the note is (without a first class there is no calendar).
        let more = [("period", "2026-10-09", "p"), ("first", "2026-09-10", "f")];
        let all = [&all[..], &more].concat();
        assert_eq!(with(&all), ["last", "first", "period", "exam"]);
        // But the date in force that an edited note takes back is told with what it says now, if
        // that is a date.
        let edited = [("week", "2026-09-17", "wqg"), ("none", "2026-09-16", "qg")];
        let all = [&all[1..], &edited].concat();
        assert_eq!(with(&all), ["last", "first", "week", "period"]);
        // The same ones whether a calendar quotes them or not: no older one comes in for them.
        for n in 0..1u32 << 4 {
            let quote = |(at, post): (usize, (&'static str, &'static str, &'static str))| {
                let (id, posted, has) = post;
                let quoted = match has {
                    "w" => "wq",
                    "l" => "lq",
                    "e" => "eq",
                    _ => "oq",
                };
                (id, posted, if n & (1 << at) > 0 { quoted } else { has })
            };
            let notes: Vec<_> = [week, last, exam, day]
                .into_iter()
                .enumerate()
                .map(quote)
                .collect();
            let older = [old, ("older", "2026-09-12", "l")];
            let read = with(&[&older, &notes[..]].concat());
            assert_eq!(read, ["last", "exam", "week", "day"], "{n}");
        }
    }

    #[test]
    fn an_announcement_that_the_student_took_out_takes_no_place() {
        let before = [("a", "2026-09-02", ""), ("b", "2026-09-05", "")];
        let with = |more: &[(&str, &str, &str)]| read_posts(&[&before, more].concat());
        let old = ("old", "2026-09-15", "w");
        // The one before it is the newest with a reading week then.
        assert_eq!(with(&[old, ("new", "2026-09-17", "w")]), ["new", "b", "a"]);
        assert_eq!(with(&[old, ("new", "2026-09-17", "wt")]), ["old", "b", "a"]);
        assert_eq!(
            with(&[old, ("new", "2026-09-17", "wqt")]),
            ["old", "b", "a"]
        );
        let near = [
            ("near", "2026-09-07", "t"),
            ("exam", "2026-10-01", "e"),
            ("day", "2026-10-02", "ot"),
        ];
        assert_eq!(with(&near), ["exam", "b", "a"]);
        assert_eq!(read_posts(&[("only", "2026-09-07", "t")]), [""; 0]);
    }

    #[test]
    fn an_announcement_that_a_calendar_quotes_stays_among_those_read() {
        let before = [("a", "2026-09-02", ""), ("b", "2026-09-05", "")];
        let with = |more: &[(&str, &str, &str)]| read_posts(&[&before, more].concat());
        // After the newest, before the closest, and up to 4 in all.
        let c = ("c", "2026-09-16", "lq");
        let (d, e) = (("d", "2026-09-23", "l"), ("e", "2026-09-30", "l"));
        assert_eq!(with(&[c, d, e]), ["e", "c", "b", "a"]);
        let quoted = |(id, posted, _)| (id, posted, "lq");
        assert_eq!(with(&[c, quoted(d), e]), ["e", "d", "c", "b"]);
        let many = [c, quoted(d), quoted(e), ("f", "2026-10-05", "lq")];
        let more = [&many[..], &[("g", "2026-10-07", "l")]].concat();
        assert_eq!(with(&more), ["g", "f", "e", "d"]);
        // However it was found: long before the start, or without a date of its own.
        assert_eq!(with(&[("c", "2026-03-02", "q")]), ["b", "c", "a"]);
        // Once the newest is quoted, an older one with a date doesn't come in for it: nothing is
        // new. One without a date that the scan finds does, for an AI, and only if there is room.
        assert_eq!(with(&[c, d, quoted(e)]), ["e", "c", "b", "a"]);
        assert_eq!(with(&[d, quoted(e)]), ["e", "b", "a"]);
        let f = ("f", "2026-10-07", "d");
        assert_eq!(with(&[d, quoted(e), f]), ["e", "b", "a", "f"]);
        assert_eq!(with(&[c, quoted(e), f]), ["e", "c", "b", "a"]);
        // Also for a newer one without such a date that an AI's proposal quotes.
        let g = ("g", "2026-10-14", "dq");
        assert_eq!(with(&[f, g]), ["g", "b", "a", "f"]);
    }

    /// The newest announcement isn't left out for older ones that a calendar quotes, even if it is
    /// one of the closest to the start; nor do these take a document's place.
    #[test]
    fn announcements_take_no_place() {
        let mut materials: Vec<Material> = ["1", "2", "3", "4", "5"]
            .map(|id| material(id, MaterialKind::File, "Syllabus.pdf"))
            .into();
        for (id, posted) in [
            ("a", "2026-09-04"),
            ("b", "2026-09-05"),
            ("c", "2026-09-06"),
        ] {
            let mut post = material(id, MaterialKind::Announcement, "Update");
            post.published_at = Some(at(posted));
            materials.push(post);
        }
        let mut new = material("new", MaterialKind::Announcement, "Update");
        new.published_at = Some(at("2026-09-07"));
        materials.push(new);
        let mut start = material("start", MaterialKind::Page, "How this course works");
        start.module_id = Some("m".into());
        materials.insert(0, start);
        let read = |files: usize, quoted: &[&str], signals: &CandidateSignals| -> Vec<String> {
            let entries = materials
                .iter()
                .enumerate()
                .filter(|(n, _)| *n == 0 || *n > 5 - files)
                .map(|(n, material)| CandidateMaterial {
                    quoted: quoted.contains(&material.id.as_str()),
                    module_name: (n == 0).then_some("Start here"),
                    ..entry(material)
                });
            let scored = score(&entries.collect::<Vec<_>>(), signals);
            let mut ids: Vec<String> = scored.into_iter().filter(|s| s.3).map(|s| s.0).collect();
            ids.sort();
            ids
        };
        let none = CandidateSignals::default();
        let all = ["a", "b", "c"];
        assert_eq!(read(1, &all, &none), ["5", "a", "b", "c", "new", "start"]);
        assert_eq!(
            read(3, &all, &none),
            ["3", "4", "5", "a", "b", "c", "new", "start"]
        );
        assert_eq!(
            read(5, &all, &none),
            ["1", "2", "3", "4", "a", "b", "c", "new"]
        );
        // What a calendar quotes changes nothing about the others.
        for quoted in [&[][..], &["new"], &["new", "c"], &["c", "b"]] {
            let mut others = read(3, quoted, &none);
            others.retain(|id| !["a", "b", "c", "new"].contains(&id.as_str()));
            assert_eq!(others, ["3", "4", "5", "start"], "{quoted:?}");
        }
        // (A document that one quotes takes a place like any other.)
        assert_eq!(read(5, &["4", "5"], &none).len(), 7);
        // One that the student removed isn't read, whatever quotes it; taken back it's as before.
        let choice = |add: bool| CandidateSignals {
            choices: [("b".to_string(), add)].into(),
            ..CandidateSignals::default()
        };
        assert_eq!(
            read(1, &all, &choice(false)),
            ["5", "a", "c", "new", "start"]
        );
        assert_eq!(read(5, &all, &choice(true)), read(5, &all, &none));
        // One that the student added is read beside the others, quoted or not.
        let notes = |quoted: &[&str], signals: &CandidateSignals| {
            let (notes, others): (Vec<String>, Vec<String>) = read(5, quoted, signals)
                .into_iter()
                .partition(|id| ["a", "b", "c", "new"].contains(&id.as_str()));
            assert_eq!(others, ["1", "2", "3", "4"], "{quoted:?}");
            notes
        };
        let unquoted = notes(&[], &none);
        let left_out = ["a", "b", "c"]
            .into_iter()
            .find(|id| !unquoted.iter().any(|n| n == id));
        let left_out = left_out.unwrap();
        let added = CandidateSignals {
            choices: [(left_out.to_string(), true)].into(),
            ..CandidateSignals::default()
        };
        assert!(notes(&[], &added).iter().any(|id| id == left_out));
        assert!(notes(&[left_out], &added).iter().any(|id| id == left_out));
    }

    /// The second half of a course of a whole school year lost all its notes.
    #[test]
    fn announcements_are_read_until_the_course_ends() {
        let (store, _) = store_of_course("Intro to Demo Studies");
        for (id, posted) in [
            ("winter", "2027-01-18"),
            ("spring", "2027-04-20"),
            ("after", "2027-05-02"),
        ] {
            add_text(&store, id, "Update", "Our last class is April 6, 2027.");
            let sql = "UPDATE materials SET kind = 'announcement', published_at = ?1 WHERE id = ?2";
            let posted = format!("{posted}T12:00:00Z");
            store.conn().execute(sql, [posted.as_str(), id]).unwrap();
        }
        let read = |start: &str, end: &str| {
            let sql = "UPDATE courses SET term_start = ?1, term_end = ?2";
            store.conn().execute(sql, [start, end]).unwrap();
            let course = store.get_course("c").unwrap().unwrap();
            let at = AsOf {
                now: at("2027-05-03"),
                today: date("2027-05-03"),
                tz: None,
            };
            let found = course_candidates(&store, &course, at, &CandidateSignals::default());
            let found = found.unwrap().into_iter().map(|found| found.candidate);
            let read = found.filter(|candidate| candidate.included);
            read.map(|candidate| candidate.material_id)
                .collect::<BTreeSet<_>>()
        };
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<BTreeSet<_>>();
        assert_eq!(read("2026-09-07", "2027-04-30"), ids(&["winter", "spring"]));
        // A course of the fall, and one that is shorter than 120 days.
        assert_eq!(read("2026-09-07", "2026-12-22"), ids(&[]));
        assert_eq!(
            read("2027-01-04", "2027-02-26"),
            ids(&["winter", "spring", "after"])
        );
    }

    /// The latest of the days that end a course: its term can be over before its classes or exams.
    #[test]
    fn the_last_day_of_a_course_is_the_latest_that_is_known() {
        let last = |classes: Option<&str>, exams: Option<&str>, term: Option<&str>| {
            let start = date("2026-09-08");
            let halves = [Some("2026-12-04"), classes].into_iter().flatten();
            let resolution = TermResolution {
                teaching: halves
                    .map(|last| TeachingSegment {
                        first_class: start,
                        last_class: Some(date(last)),
                        first_week_number: 1,
                    })
                    .collect(),
                exams_end: exams.map(date),
                outer_frame: term.map(|end| DateSpan {
                    start,
                    end: date(end),
                }),
                ..TermResolution::default()
            };
            last_day(&resolution)
        };
        assert_eq!(last(None, None, None), Some(date("2026-12-04")));
        let [april, may] = ["2027-04-09", "2027-05-01"];
        let fall = Some("2026-12-22");
        assert_eq!(last(Some(april), fall, fall), Some(date(april)));
        assert_eq!(last(Some(april), Some(may), fall), Some(date(may)));
        assert_eq!(last(Some(april), fall, Some(may)), Some(date(may)));
    }

    /// Last years' outlines are still in the course, and this year's has another name.
    #[test]
    fn outlines_of_earlier_years_take_two_places_at_most() {
        let start = date("2026-09-08");
        let read = |titles: &[&str], signals: &CandidateSignals| -> Vec<String> {
            let files: Vec<Material> = titles
                .iter()
                .map(|title| material(title, MaterialKind::File, title))
                .collect();
            let entries = files.iter().map(|file| CandidateMaterial {
                years_before: years_before(&file.title, &NO_NAME, start),
                ..entry(file)
            });
            let scored = score(&entries.collect::<Vec<_>>(), signals);
            scored.into_iter().filter(|s| s.3).map(|s| s.0).collect()
        };
        let none = CandidateSignals::default();
        let old = [
            "Syllabus 2022",
            "Syllabus 2023",
            "Syllabus 2024",
            "Syllabus 2025",
        ];
        let with = |title: &str| read(&[&old[..], &[title]].concat(), &none);
        // The latest of them first; before them one of the same score that names no such year.
        for title in ["Syllabus", "Syllabus 2026"] {
            assert_eq!(
                with(title),
                [title, "Syllabus 2025", "Syllabus 2024", "Syllabus 2023"]
            );
        }
        for title in ["Course guide", "Course schedule", "Course information"] {
            assert_eq!(
                with(title),
                ["Syllabus 2025", "Syllabus 2024", title, "Syllabus 2023"]
            );
        }
        // The latest two, whatever they score.
        let mixed = [
            "Syllabus 2022",
            "Syllabus 2023",
            "Course schedule 2025",
            "Course guide",
            "Course information",
        ];
        assert_eq!(
            read(&mixed, &none),
            [
                "Syllabus 2023",
                "Course guide",
                "Course schedule 2025",
                "Course information"
            ]
        );
        // At equal years the score decides.
        let same = [
            "Course schedule 2025",
            "Course outline 2025",
            "Syllabus 2025",
            "Course information",
            "Course schedule",
            "Course guide",
        ];
        assert_eq!(
            read(&same, &none),
            [
                "Course outline 2025",
                "Syllabus 2025",
                "Course guide",
                "Course schedule"
            ]
        );
        // They are read if nothing else takes the places, and one that the student adds is.
        assert_eq!(read(&old, &none).len(), 4);
        assert_eq!(read(&["Syllabus Fall 2025"], &none), ["Syllabus Fall 2025"]);
        // One that can't be read doesn't count.
        let mut files = [&old[..], &["Course guide", "Course schedule"]]
            .concat()
            .iter()
            .map(|title| material(title, MaterialKind::File, title))
            .collect::<Vec<_>>();
        files[3].text_status = TextStatus::NotDownloaded;
        let entries = files.iter().map(|file| CandidateMaterial {
            years_before: years_before(&file.title, &NO_NAME, start),
            ..entry(file)
        });
        let scored = score(&entries.collect::<Vec<_>>(), &none);
        let ids: Vec<String> = scored.into_iter().filter(|s| s.3).map(|s| s.0).collect();
        let expected = [
            "Syllabus 2024",
            "Syllabus 2023",
            "Course guide",
            "Course schedule",
        ];
        assert_eq!(ids, expected);
        let signals = CandidateSignals {
            choices: [("Syllabus 2022".to_string(), true)].into(),
            ..CandidateSignals::default()
        };
        let all = [&old[..], &["Course guide"]].concat();
        let expected = [
            "Syllabus 2022",
            "Syllabus 2025",
            "Syllabus 2024",
            "Course guide",
        ];
        assert_eq!(read(&all, &signals), expected);
    }

    /// Four old outlines take no place of this year's, if it is known when the course is.
    #[test]
    fn this_years_outline_is_read_beside_four_old_ones() {
        let (store, _) = store_of_course("Intro to Demo Studies");
        let titles = [
            "Syllabus Fall 2022.pdf",
            "Syllabus Fall 2023.pdf",
            "Syllabus Fall 2024.pdf",
            "Syllabus Fall 2025.pdf",
            "Course guide.pdf",
            "Course schedule.pdf",
        ];
        for title in titles {
            add_text(&store, title, title, "Bring your books.");
        }
        let read = || {
            let course = store.get_course("c").unwrap().unwrap();
            let at = AsOf {
                now: at("2026-09-08"),
                today: date("2026-09-08"),
                tz: None,
            };
            let found = course_candidates(&store, &course, at, &CandidateSignals::default());
            let found = found.unwrap().into_iter().map(|found| found.candidate);
            let read = found.filter(|candidate| candidate.included);
            read.map(|candidate| candidate.title).collect::<Vec<_>>()
        };
        // Without a known term nothing says which year is the course's.
        assert_eq!(read(), titles[..4]);
        let sql = "UPDATE courses SET term_start = '2026-09-07', term_end = '2026-12-18'";
        store.conn().execute(sql, []).unwrap();
        assert_eq!(read(), [titles[3], titles[2], titles[4], titles[5]]);
    }

    /// The only material with dates was no longer read beside two announcements like these.
    #[test]
    fn an_announcement_is_no_outline_of_an_earlier_year() {
        let (store, _) = store_of_course("Intro to Demo Studies");
        let files = [
            "Syllabus 2024.pdf",
            "Syllabus 2023.pdf",
            "Course guide.pdf",
            "Course schedule.pdf",
            "Course information.pdf",
        ];
        for title in files {
            add_text(&store, title, title, "Bring your books.");
        }
        let posts = ["Changes since 2025", "2025 edition textbook"];
        for title in posts {
            add_text(&store, title, title, "The last class is on December 4.");
        }
        let sql =
            "UPDATE materials SET kind = 'announcement', published_at = '2026-09-07T12:00:00Z'
            WHERE title NOT LIKE '%.pdf'";
        assert_eq!(store.conn().execute(sql, []).unwrap(), 2);
        let sql = "UPDATE courses SET term_start = '2026-09-07', term_end = '2026-12-18'";
        store.conn().execute(sql, []).unwrap();
        let course = store.get_course("c").unwrap().unwrap();
        let at = AsOf {
            now: at("2026-09-08"),
            today: date("2026-09-08"),
            tz: None,
        };
        let found = course_candidates(&store, &course, at, &CandidateSignals::default()).unwrap();
        let read = found.iter().filter(|found| found.candidate.included);
        let read: Vec<&str> = read.map(|found| &*found.candidate.title).collect();
        assert_eq!(read[..4], files[..4], "{read:?}");
        assert_eq!(read.len(), 6);
        assert!(posts.iter().all(|post| read.contains(post)), "{read:?}");
    }

    /// What a title says of a course with this code and name that starts on `start`: "old" if the
    /// term or year is over a month before, "now" if the course is in it, "-" without one.
    fn says_year(code: &str, name: &str, title: &str, start: &str) -> &'static str {
        let (_, mut course) = store_of_course(name);
        course.code = Some(code.into());
        let start: NaiveDate = start.parse().unwrap();
        match latest_year(title, &OwnName::of(&course), start) {
            Some(year) if year.begins_by < crate::dates::add_days(start, -30) => "old",
            Some(year) if year.is_of(start) => "now",
            Some(_) => "other",
            None => "-",
        }
    }

    #[test]
    fn a_title_can_name_a_year_before_the_course() {
        let in_fall = |title: &str| {
            let name = "World Politics since 2001, Fall 2026";
            says_year("DEMO101", name, title, "2026-09-08")
        };
        for title in [
            "Syllabus Fall 2025.pdf",
            "Syllabus_F25.pdf",
            "DEMO 2026 outline fall 25",
            "Outline 2025-26.pdf",
            "Outline 2025/2026.pdf",
            "Outline 2025-6.pdf",
            "Outline 25-26.pdf",
            "25-26 Outline.pdf",
            "Outline 2025-26v2.pdf",
            "Outline draft 2025.pdf",
            "Course outline (2025 version).pdf",
            "Syllabus World Politics 2025.pdf",
            "2025 World Politics syllabus.pdf",
            "2025_Syllabus.pdf",
            "教学大纲2025年.pdf",
            "DEMO101 25-26 Syllabus.pdf",
            "Syllabus 2023, revised 2024",
            "教学大纲2025.pdf",
            "Syllabus Fall 25.pdf",
            "Syllabus_Fall2025.pdf",
            "Syllabus_F2025.pdf",
            "Syllabus2025.pdf",
            "SYLLABUS 2025.PDF",
            "SYLLABUS WORLD POLITICS 2025.PDF",
            "DEMO101_2025_Outline.pdf",
            "Syllabus Sept 2025.pdf",
            "Syllabus 2025, Section 2.pdf",
            "Syllabus Section 2, Fall 2025.pdf",
            "Seminarplan SoSe 25.pdf",
            "Seminarplan_WiSe25.pdf",
            "Seminarplan WS2024-25.pdf",
            "Seminarplan Wintersemester 2025.pdf",
            "Plan de cours H25.pdf",
            "Plan de cours A2025.pdf",
            "Plan de cours été 2025.pdf",
            "World Politics since 2001, Syllabus 2025.pdf",
            // Saved long before this course.
            "Syllabus 2025-09-02.pdf",
        ] {
            let found = in_fall(title);
            let is_old = !title.starts_with("DEMO 2026");
            assert_eq!(found == "old", is_old, "{title}: {found}");
        }
        for title in [
            "Syllabus.pdf",
            "Syllabus Fall 2026.pdf",
            "Syllabus 2026-27.pdf",
            "Syllabus 2025, revised 2026",
            "Syllabus 2025 to 2026.pdf",
            "Syllabus F25, 2026v2.pdf",
            // A week, a part, a version.
            "Course outline, week 25",
            "Course outline, weeks 24-25",
            "Outline 24",
            "Outline v25",
            "Outline 25.6.pdf",
            "Outline, version A 2025.pdf",
            "Outline, version E 2026.pdf",
            "Course outline, weeks 10-11",
            // The course's own name.
            "World Politics since 2001 - Syllabus.pdf",
            // What it is about, or somebody's name.
            "Olympics 2024 outline.pdf",
            "2024 Olympics outline.pdf",
            "Syllabus 2024 Olympics.pdf",
            "Budget 2025 Syllabus.pdf",
            "Budget 2024-25 Syllabus.pdf",
            "Census 2021 course outline.pdf",
            "Syllabus Python 2024.pdf",
            "Syllabus, WORLD 2025.pdf",
            "Syllabus world2025.pdf",
        ] {
            assert_ne!(in_fall(title), "old", "{title}");
        }
        // A course that starts in January or May is in the school year that ends then.
        let says = |title: &str, start: &str| says_year("DEMO101", "Demo", title, start);
        for start in ["2026-01-12", "2026-05-04", "2026-07-06"] {
            for title in [
                "Outline 2025-26.pdf",
                "Outline 2025/6.pdf",
                "Outline_25-26v2.pdf",
            ] {
                assert_ne!(says(title, start), "old", "{title} {start}");
            }
            assert_eq!(says("Outline 2024-25.pdf", start), "old");
        }
        for title in ["Syllabus Fall 2026 - Winter 2027", "Syllabus 2026/27"] {
            assert_eq!(says(title, "2027-01-11"), "now", "{title}");
        }
        assert_eq!(says("Outline Fall 2025.pdf", "2026-01-12"), "old");
        assert_eq!(says("Syllabus, changes since 2025", "2026-09-08"), "-");
        // It may be the year in which the school year began.
        assert_eq!(says("Outline 2025.pdf", "2026-02-02"), "now");
        assert_eq!(says("Outline 2025.pdf", "2026-05-04"), "old");
        // The day a file was saved.
        for title in [
            "Syllabus updated 2025-12-18.pdf",
            "Syllabus_2025-12-18.pdf",
            "Syllabus (December 18, 2025).pdf",
        ] {
            assert_eq!(says(title, "2026-01-12"), "-", "{title}");
        }
        for title in [
            "Syllabus Fall 2025 (2025-12-18).pdf",
            "Syllabus 2025-12-18, Fall 2025.pdf",
            "Syllabus 2024-09-02.pdf",
        ] {
            assert_eq!(says(title, "2026-01-12"), "old", "{title}");
        }
    }

    /// This year's outline was left out without a word where a number looked like a year.
    #[test]
    fn a_number_of_a_course_or_a_section_is_no_year() {
        for (code, title) in [
            ("SE 2025", "SE 2025 Syllabus.pdf"),
            ("SE 2025", "SE2025_Syllabus.pdf"),
            ("FA 2025", "FA 2025 Syllabus.pdf"),
            ("FA 2025", "FA2025-Syllabus.pdf"),
            ("FA 25", "FA 25 Syllabus.pdf"),
            ("SP 2025", "SP_2025_Syllabus.pdf"),
            ("HIST 2025", "HIST 2025 Syllabus.pdf"),
            ("HIST 2025", "History 2025 Syllabus.pdf"),
            ("HIST 2025", "Syllabus 2025.pdf"),
            ("HISTORY2025", "HISTORY2025 Syllabus.pdf"),
            ("HISTORY2025", "history 2025 syllabus.pdf"),
            ("2026F-HIST-2025", "HIST 2025 Syllabus.pdf"),
            ("2026F-HIST-2025", "HIST2025_Syllabus.pdf"),
            ("CS 2024", "CS_2024_A_Syllabus.pdf"),
            ("CS 2024A", "CS 2024A Syllabus.pdf"),
            // Another course's.
            ("STAT 2025", "STAT 2025 / MATH 2025 Syllabus.pdf"),
            ("STAT 2025", "STAT 2025 / SE 2025 Syllabus.pdf"),
            ("STAT 2025", "STAT 2025 / FA 2025 Syllabus.pdf"),
            ("STAT 2030", "STAT 2030 / MATH 2025 Syllabus.pdf"),
            ("STAT 2030", "Stat 2030, Math 2025 Syllabus.pdf"),
            ("STAT 2030", "stat2030_compsci2025_syllabus.pdf"),
            ("STAT 2030", "STAT 2030 and COMPSCI 2025 Syllabus.pdf"),
            // A section's, a group's, a room's, a week's.
            ("DEMO101", "DEMO101 Sections 24-25 Syllabus.pdf"),
            ("DEMO101", "DEMO101 Sections 24, 25 and 26 Syllabus.pdf"),
            ("DEMO101", "DEMO101 Sec. 24-25 Syllabus.pdf"),
            ("DEMO101", "DEMO101 sec24-25 Syllabus.pdf"),
            ("DEMO101", "DEMO101 §24-25 Syllabus.pdf"),
            ("DEMO101", "DEMO101 Section S24 Syllabus.pdf"),
            ("DEMO101", "DEMO101 Sections S24 and S25 Syllabus.pdf"),
            ("DEMO101", "DEMO101 Section A25 Syllabus.pdf"),
            ("DEMO101", "DEMO101 Section W26 Syllabus.pdf"),
            ("DEMO101", "DEMO101 Syllabus, Building 24-25.pdf"),
            ("DEMO101", "DEMO101 Syllabus 2025H.pdf"),
            ("DEMO101", "DEMO101 Group W25 Syllabus.pdf"),
            ("DEMO101", "DEMO101 Gruppe 24-25 Seminarplan.pdf"),
            ("DEMO101", "DEMO101 Syllabus Room 2025.pdf"),
            ("DEMO101", "DEMO101 教学大纲 第24-25周.pdf"),
        ] {
            let (_, mut course) = store_of_course("Demo");
            course.code = Some(code.into());
            for start in ["2026-09-08", "2026-01-12"] {
                assert_ne!(
                    says_year(code, "Demo", title, start),
                    "old",
                    "{code}: {title}"
                );
                // Nor does it come after the others.
                let before = years_before(title, &OwnName::of(&course), date(start));
                assert_eq!(before, 0, "{code}: {title}");
            }
        }
        // A year beside them is one.
        for (code, title) in [
            ("SE 2025", "SE 2025 Syllabus Fall 2025.pdf"),
            ("FA 2025", "FA 2025 Syllabus Fall 2025.pdf"),
            ("HIST 2025", "HIST 2025 Syllabus F25.pdf"),
            ("HIST 2025", "Syllabus 2025-26.pdf"),
            ("HIST 2025", "HIST 2025 Syllabus 2024.pdf"),
            ("STAT 2030", "STAT 2030 / MATH 2025 Syllabus Fall 2025.pdf"),
            ("DEMO101", "DEMO101 Sections 24-25 Syllabus Fall 2025.pdf"),
            ("DEMO101", "DEMO101 Section S24, Syllabus 2025-26.pdf"),
        ] {
            let found = says_year(code, "Demo", title, "2026-09-08");
            assert_eq!(found, "old", "{code}: {title}");
        }
        // A small word of the course's name says nothing.
        let title = "Olympics in 2024 outline.pdf";
        let found = says_year("DEMO101", "Film in Canada", title, "2026-09-08");
        assert_ne!(found, "old");
        // The year that a course's name or code has itself.
        for (code, name, title) in [
            ("DEMO101", "Elections 2025", "Elections 2025 Syllabus.pdf"),
            ("DEMO101", "Demo, Fall 2025", "Syllabus Fall 2025.pdf"),
            ("DEMO101-F25", "Demo", "Syllabus_F25.pdf"),
        ] {
            assert_ne!(says_year(code, name, title, "2026-09-08"), "old", "{title}");
        }
        for (name, title) in [
            ("Elections 2025", "Syllabus Fall 2025.pdf"),
            ("Intro to Film", "Intro to Film 2025.pdf"),
            ("Film in Canada", "Film 2025 Syllabus.pdf"),
            ("Contract Law", "Contract Law 2025.pdf"),
            ("景观设计", "景观设计2025.pdf"),
        ] {
            assert_eq!(
                says_year("DEMO101", name, title, "2026-09-08"),
                "old",
                "{title}"
            );
        }
    }

    #[test]
    fn a_title_with_two_terms_counts_by_the_last() {
        let says = |title: &str, start: &str| says_year("DEMO101", "Demo", title, start);
        for title in [
            "Syllabus Fall 2025 - Winter 2026.pdf",
            "Syllabus Winter 2026, after Fall 2025.pdf",
            "Syllabus_F25_W26.pdf",
            "Plan de cours Automne 2025 - Hiver 2026.pdf",
            "Seminarplan WS 2025/26.pdf",
        ] {
            assert_eq!(says(title, "2026-09-08"), "old", "{title}");
            assert_ne!(says(title, "2026-01-12"), "old", "{title}");
        }
        // The winter, spring or summer of the year in which a course begins in the fall.
        for title in [
            "Syllabus_W26.pdf",
            "Syllabus_W26 (2026-01-05).pdf",
            "Syllabus Winter 2026.pdf",
            "Syllabus Winter Term 2026.pdf",
            "Plan de cours H26.pdf",
            "Plan de cours Hiver 2026.pdf",
            "Syllabus Winter/Spring 2026.pdf",
            "Syllabus Spring 2026.pdf",
            "Syllabus_SP26.pdf",
            "Syllabus_S26.pdf",
            "Syllabus Summer 2026.pdf",
            "Plan de cours E26.pdf",
            "Seminarplan SoSe 2026.pdf",
            "Seminarplan SS26.pdf",
            "Seminarplan Sommersemester 2026.pdf",
        ] {
            for start in ["2026-08-17", "2026-09-08"] {
                assert_eq!(says(title, start), "old", "{title} {start}");
            }
        }
        for title in [
            "Syllabus Fall/Winter 2026.pdf",
            "Syllabus Fall and Winter 2026.pdf",
            "Syllabus Fall 2026 - Winter 2027.pdf",
            "Seminarplan WS 2026.pdf",
            "Seminarplan WiSe 2026.pdf",
            "Syllabus_W26, F26.pdf",
            "Syllabus_F26 (was W26).pdf",
            "Syllabus Winter Sports 2026.pdf",
        ] {
            assert_ne!(says(title, "2026-09-08"), "old", "{title}");
        }
        // Terms that begin at another time elsewhere.
        for (title, start) in [
            ("Syllabus Winter 2026.pdf", "2026-10-12"),
            ("Syllabus Spring 2026.pdf", "2026-08-03"),
            ("Syllabus_S26.pdf", "2026-07-20"),
            ("Syllabus Summer 2026.pdf", "2026-11-30"),
            ("Syllabus Summer 2026.pdf", "2026-07-06"),
            ("Syllabus Spring 2026.pdf", "2026-05-04"),
        ] {
            assert_eq!(says(title, start), "now", "{title} {start}");
        }
    }

    #[test]
    fn an_announcement_with_an_assessment_title_is_no_candidate_and_takes_no_place() {
        let posts: Vec<Material> = [
            ("Midterm", "2026-09-07"),
            ("Quiz 2", "2026-09-06"),
            ("Exam schedule", "2026-09-05"),
            ("Midterm review session", "2026-09-04"),
            ("Update", "2026-09-03"),
        ]
        .into_iter()
        .map(|(title, posted)| {
            let mut post = material(title, MaterialKind::Announcement, title);
            post.published_at = Some(at(posted));
            post
        })
        .collect();
        let entries: Vec<CandidateMaterial<'_>> = posts
            .iter()
            .map(|post| CandidateMaterial {
                names_calendar: true,
                ..entry(post)
            })
            .collect();
        let ids = |signals: &CandidateSignals| -> Vec<(String, CandidateReason)> {
            score(&entries, signals)
                .into_iter()
                .map(|s| (s.0, s.1))
                .collect()
        };
        // The two closest to the start (September 8) are assessments; the next three get in.
        let picked = [
            ("Exam schedule", CandidateReason::Announcement),
            ("Midterm review session", CandidateReason::Announcement),
            ("Update", CandidateReason::Announcement),
        ]
        .map(|(id, reason)| (id.to_string(), reason));
        assert_eq!(ids(&CandidateSignals::default()), picked);
        // The student can still add one.
        let signals = CandidateSignals {
            choices: [("Midterm".to_string(), true)].into(),
            ..CandidateSignals::default()
        };
        let added = ("Midterm".to_string(), CandidateReason::StudentAdded);
        assert_eq!(ids(&signals)[0], added);
    }

    fn chunk(ord: u32, text: &str) -> Chunk {
        Chunk {
            material_id: "m".into(),
            ord,
            locator: Some(format!("p. {}", ord + 1)),
            text: text.into(),
        }
    }

    #[test]
    fn the_schedule_at_the_end_of_a_long_outline_is_kept_in_order() {
        let filler = "Academic integrity matters in this course. ".repeat(10);
        let chunks = vec![
            chunk(0, &filler),
            chunk(1, &filler),
            chunk(2, "Classes begin September 8. Reading week: October 26-30."),
            chunk(3, &filler),
            chunk(
                4,
                "Week 1 (Sept 8) Basics. Week 2 (Sept 15) Methods. Final exam period Dec 9-20.",
            ),
        ];
        let share = chunks[2].text.len() + chunks[4].text.len() + 10;
        let selection = select_chunks(&chunks, share);
        assert_eq!(selection.chosen, [2, 4]);
        assert_eq!(selection.skipped, [0, 1, 3]);
        // With room for everything, everything is kept.
        assert_eq!(select_chunks(&chunks, 100_000).chosen, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn extra_chunks_need_a_date_and_a_calendar_word() {
        let mut chunks = vec![
            chunk(0, "Today we cover stomata (see page 3)."),
            chunk(1, "Midterm on October 14 in class."),
            chunk(2, "Office hours move to Tuesday."),
            chunk(3, "Midterm (https://example.edu/2026/10/14/)"),
        ];
        for ord in 4..16 {
            chunks.push(chunk(ord, "Week 5 starts October 5."));
        }
        let extra = extra_chunks(&chunks);
        assert_eq!(extra.len(), MAX_EXTRA_CHUNKS);
        assert!(extra.iter().all(|chunk| ![0, 2, 3].contains(&chunk.ord)));
        assert!(extra_chunks(&chunks[3..4]).is_empty());
    }
}
