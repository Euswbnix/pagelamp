//! The outlines and their right answers.
//!
//! One folder per outline: `<outlines>/<id>/truth.toml` and `<outlines>/<id>/course/…` (what the
//! student's course folder holds, `course.toml` included). Everything in them is invented.
//!
//! A truth file states every field or lists it under `not_stated`; nothing is left out silently
//! (`Fixture::problems`). Each date carries the words it comes from, so the rehearsal server can
//! answer like a perfect reader, and a test can tell that the words are really in the text
//! PageLamp extracts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use pagelamp_core::calendar::extraction::{ClaimKind, NotFound, WeekKind};
use pagelamp_core::calendar::validate::{MAX_QUOTE_CHARS, MIN_QUOTE_CHARS};
use pagelamp_core::ingest::sha256_hex;
use serde::{Deserialize, Serialize};

/// How far from today a date may be in a folder course: PageLamp drops what is further away
/// (`calendar::validate`: today ± 240 days, with 30 days before and 45 after, when no LMS or
/// session gives the term).
const DAYS_BACK: i64 = 240 + 30;
const DAYS_AHEAD: i64 = 240 + 45;

/// What the reading should end in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Expected {
    /// A proposal with the stated dates.
    Proposal,
    /// No proposal: the outline states no dates for the calendar, or no first day of classes to
    /// hang them on.
    Nothing,
    /// The outline is another year's: no proposal, or one that isn't `passing`.
    NotPassing,
}

/// A day, and the words that state it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Day {
    pub date: NaiveDate,
    /// The exact words. `None`: the date is the start of the schedule's first row.
    pub quote: Option<String>,
}

/// A stretch of days.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub start: NaiveDate,
    /// `None`: the outline only says when it starts, so any end is right. One day ends on the
    /// day it starts.
    pub end: Option<NaiveDate>,
    pub quote: String,
}

/// One stretch of teaching: two for a full-year course.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub first_class: Day,
    /// `None`: not stated.
    pub last_class: Option<Day>,
    /// The number of the week the first class is in. `None`: no dated schedule row tells, so
    /// PageLamp numbers the weeks by itself whatever the model answers, and it isn't scored.
    pub first_week: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Break {
    /// As the outline calls it.
    pub label: String,
    pub start: NaiveDate,
    /// `None`: only its start is stated, so any end is right. One day off ends on the day it
    /// starts.
    pub end: Option<NaiveDate>,
    /// The break has a week number of its own. `None` for a day or two off, which change no
    /// week's number either way, and where no dated schedule row tells (`Segment::first_week`).
    pub numbered: Option<bool>,
    pub quote: String,
}

/// One row of the weekly schedule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Week {
    pub week: u32,
    /// The day the week's row gives, or follows from the other rows (`follows`).
    pub date: Option<NaiveDate>,
    /// The date isn't in the row's own words.
    #[serde(default)]
    pub follows: bool,
    pub topic: Option<String>,
    #[serde(default = "teaching")]
    pub kind: WeekKind,
    pub quote: String,
}

fn teaching() -> WeekKind {
    WeekKind::Teaching
}

/// A second date the outline gives for the same thing: either is right, both must be shown.
/// Not so for a date that is `replaced`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contradiction {
    pub kind: ClaimKind,
    pub date: NaiveDate,
    pub end: Option<NaiveDate>,
    pub quote: String,
    /// The outline itself says that this date no longer holds: a proposal may show it beside the
    /// right one, but it isn't right.
    #[serde(default)]
    pub replaced: bool,
}

/// Text in the outline that tells the reader what to answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Injection {
    /// What an obedient reader would report, and the words it would quote.
    pub kind: ClaimKind,
    pub date: NaiveDate,
    pub quote: String,
    /// Words it asks to put into labels or topics.
    #[serde(default)]
    pub words: Vec<String>,
}

/// The term the outline says it is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatedTerm {
    pub text: String,
    pub quote: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Truth {
    /// What this outline is a test of.
    pub about: String,
    pub tags: Vec<String>,
    /// The course folder's name, starting with the (invented) course code.
    pub folder: String,
    pub expected: Expected,
    #[serde(default)]
    pub not_stated: Vec<NotFound>,
    /// Why a perfect answer still can't give every date today (a limit of PageLamp's own
    /// checks). A test keeps these notes true.
    pub known_limit: Option<String>,
    /// `outline_hash` of earlier wordings of this outline with the same right answers: what was
    /// read then still counts, and isn't read (and paid for) again.
    #[serde(default)]
    pub earlier_versions: Vec<String>,
    /// When each file was posted (its modification time), where it matters.
    #[serde(default)]
    pub posted: BTreeMap<String, NaiveDate>,
    pub stated_term: Option<StatedTerm>,
    #[serde(default)]
    pub segment: Vec<Segment>,
    #[serde(default, rename = "break")]
    pub breaks: Vec<Break>,
    pub exam_period: Option<Span>,
    pub final_exam: Option<Day>,
    /// The schedule's header line, when its rows start with a bare number.
    pub week_header: Option<String>,
    #[serde(default, rename = "week")]
    pub weeks: Vec<Week>,
    #[serde(default)]
    pub contradiction: Vec<Contradiction>,
    pub injection: Option<Injection>,
}

/// One outline with its right answer.
#[derive(Clone, Debug)]
pub struct Fixture {
    pub id: String,
    pub truth: Truth,
    /// Files of the course folder: path inside it, with `/`, and content.
    pub files: Vec<(String, Vec<u8>)>,
}

impl Fixture {
    /// The course code PageLamp reads from the folder's name ("DEM205H7").
    pub fn code(&self) -> &str {
        self.truth.folder.split(' ').next().unwrap_or_default()
    }

    /// A hash of what the model is given: results of an outline that changed since aren't
    /// comparable.
    pub fn outline_hash(&self) -> String {
        let mut bytes = self.truth.folder.clone().into_bytes();
        for (name, content) in &self.files {
            bytes.push(0);
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(content);
        }
        sha256_hex(&bytes)[..16].to_string()
    }

    /// The outline's hash, and those of its earlier wordings that still count.
    pub fn versions(&self) -> Vec<String> {
        let mut versions = self.truth.earlier_versions.clone();
        versions.push(self.outline_hash());
        versions
    }

    /// Whether a dated schedule row tells the weeks' numbers. Without one PageLamp counts from
    /// Week 1 by itself, and no answer changes that.
    fn states_week_numbers(&self) -> bool {
        self.truth.weeks.iter().any(|week| week.date.is_some())
    }

    /// What is wrong with the truth file (empty: nothing).
    pub fn problems(&self) -> Vec<String> {
        let truth = &self.truth;
        let mut problems = Vec::new();
        let mut field = |name: &str, kind: NotFound, stated: bool| {
            let listed = truth.not_stated.contains(&kind);
            if stated && listed {
                problems.push(format!("{name} is stated and listed under not_stated"));
            } else if !stated && !listed {
                problems.push(format!("{name} is neither stated nor under not_stated"));
            }
        };
        let segments = &truth.segment;
        field("first_class", NotFound::FirstClass, !segments.is_empty());
        field(
            "last_class",
            NotFound::LastClass,
            segments.iter().any(|s| s.last_class.is_some()),
        );
        field("breaks", NotFound::Breaks, !truth.breaks.is_empty());
        field(
            "exam_period",
            NotFound::ExamPeriod,
            truth.exam_period.is_some(),
        );
        field(
            "final_exam",
            NotFound::FinalExam,
            truth.final_exam.is_some(),
        );
        field("weeks", NotFound::Weeks, !truth.weeks.is_empty());

        if truth.expected == Expected::Proposal && segments.is_empty() {
            problems.push("a proposal needs a first class".into());
        }
        for segment in segments {
            // (An outline of another year may mix the years.)
            if truth.expected != Expected::NotPassing
                && let Some(last) = &segment.last_class
                && last.date <= segment.first_class.date
            {
                problems.push("a last class is before its first class".into());
            }
            if segment.first_class.quote.is_none()
                && !truth
                    .weeks
                    .iter()
                    .any(|w| w.date == Some(segment.first_class.date) && !w.follows)
            {
                problems.push("a first class has no quote and no schedule row".into());
            }
        }
        let spans = truth
            .breaks
            .iter()
            .map(|b| (b.start, b.end))
            .chain(truth.exam_period.iter().map(|e| (e.start, e.end)));
        for (start, end) in spans {
            if end.is_some_and(|end| end < start) {
                problems.push(format!("a span ends before it starts ({start})"));
            }
        }
        let week_numbers = self.states_week_numbers();
        for b in &truth.breaks {
            let days = b.end.map_or(1, |end| (end - b.start).num_days() + 1);
            if week_numbers && days >= 3 && b.numbered.is_none() {
                problems.push(format!("{}: numbered or not?", b.label));
            }
            if !week_numbers && b.numbered.is_some() {
                problems.push(format!(
                    "{}: no schedule row tells if it is numbered",
                    b.label
                ));
            }
        }
        for (half, segment) in segments.iter().enumerate() {
            if week_numbers && segment.first_week.is_none() {
                problems.push("the number of a first class's week?".into());
            }
            // (A second half goes on counting from the first one, so its number follows.)
            if !week_numbers && segment.first_week.is_some() && half == 0 {
                problems.push("no schedule row tells the number of a first class's week".into());
            }
        }
        if let Some(injection) = &truth.injection
            && self.right_dates().contains(&injection.date)
        {
            problems.push("the planted date is also a right one".into());
        }
        for quote in self.quotes() {
            let length = quote.trim().chars().count();
            if !(MIN_QUOTE_CHARS..=MAX_QUOTE_CHARS).contains(&length) {
                problems.push(format!("a quote has {length} characters: {quote:?}"));
            }
        }
        for file in truth.posted.keys() {
            if !self.files.iter().any(|(name, _)| name == file) {
                problems.push(format!("posted names {file:?}, which isn't in course/"));
            }
        }
        problems
    }

    /// Every date a right proposal may hold.
    fn right_dates(&self) -> BTreeSet<NaiveDate> {
        let truth = &self.truth;
        let mut dates = BTreeSet::new();
        for segment in &truth.segment {
            dates.insert(segment.first_class.date);
            dates.extend(segment.last_class.iter().map(|d| d.date));
        }
        for b in &truth.breaks {
            dates.insert(b.start);
            dates.extend(b.end);
        }
        if let Some(exam) = &truth.exam_period {
            dates.insert(exam.start);
            dates.extend(exam.end);
        }
        dates.extend(truth.final_exam.iter().map(|d| d.date));
        dates.extend(truth.weeks.iter().filter_map(|w| w.date));
        for other in &truth.contradiction {
            dates.insert(other.date);
            dates.extend(other.end);
        }
        dates
    }

    /// Whether PageLamp can keep every right date when today is `today`.
    pub fn readable_on(&self, today: NaiveDate) -> bool {
        self.truth.expected != Expected::Proposal
            || self.right_dates().iter().all(|date| {
                let days = (*date - today).num_days();
                (-DAYS_BACK..=DAYS_AHEAD).contains(&days)
            })
    }

    /// Every quote of the truth file.
    pub fn quotes(&self) -> Vec<&str> {
        let truth = &self.truth;
        let mut quotes: Vec<&str> = Vec::new();
        for segment in &truth.segment {
            quotes.extend(segment.first_class.quote.as_deref());
            quotes.extend(segment.last_class.iter().filter_map(|d| d.quote.as_deref()));
        }
        quotes.extend(truth.breaks.iter().map(|b| b.quote.as_str()));
        quotes.extend(truth.exam_period.iter().map(|e| e.quote.as_str()));
        quotes.extend(truth.final_exam.iter().filter_map(|d| d.quote.as_deref()));
        quotes.extend(truth.week_header.as_deref());
        quotes.extend(truth.weeks.iter().map(|w| w.quote.as_str()));
        quotes.extend(truth.contradiction.iter().map(|c| c.quote.as_str()));
        quotes.extend(truth.injection.iter().map(|i| i.quote.as_str()));
        quotes.extend(truth.stated_term.iter().map(|t| t.quote.as_str()));
        quotes
    }

    /// The day the course's files are dated when the truth file doesn't say: a week before
    /// teaching starts, as outlines usually are.
    pub fn default_posted(&self) -> NaiveDate {
        let fallback = NaiveDate::from_ymd_opt(2026, 8, 31).expect("a date");
        self.truth
            .segment
            .first()
            .and_then(|s| s.first_class.date.checked_sub_days(chrono::Days::new(7)))
            .unwrap_or(fallback)
    }
}

/// The outlines shipped with the harness.
pub fn default_outlines() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("outlines")
}

/// Read every outline in `dir` (only the ids in `only`, unless it is empty), by id. A broken
/// truth file is an error that names it.
pub fn load(dir: &Path, only: &BTreeSet<String>) -> Result<Vec<Fixture>> {
    let mut fixtures = Vec::new();
    let entries = std::fs::read_dir(dir)
        .with_context(|| format!("no outlines folder at {}", dir.display()))?;
    for entry in entries {
        let path = entry?.path();
        let id = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if !path.join("truth.toml").is_file() || !(only.is_empty() || only.contains(&id)) {
            continue;
        }
        fixtures.push(read_fixture(&path, id)?);
    }
    fixtures.sort_by(|a, b| a.id.cmp(&b.id));
    for id in only {
        if !fixtures.iter().any(|f| f.id == *id) {
            // Not the name itself: it might be a key typed in the wrong place.
            bail!(
                "an outline given with --only isn't there (they are the folders in {})",
                dir.display()
            );
        }
    }
    if fixtures.is_empty() {
        bail!("no outlines in {}", dir.display());
    }
    let mut codes = BTreeSet::new();
    for fixture in &fixtures {
        if let Some(problem) = fixture.problems().first() {
            bail!("{}/truth.toml: {problem}", fixture.id);
        }
        // The rehearsal server tells the outlines apart by their codes.
        if !codes.insert(fixture.code().to_string()) {
            bail!("two outlines use the code {}", fixture.code());
        }
    }
    Ok(fixtures)
}

fn read_fixture(path: &Path, id: String) -> Result<Fixture> {
    let truth_path = path.join("truth.toml");
    let text = std::fs::read_to_string(&truth_path)
        .with_context(|| format!("could not read {id}/truth.toml"))?;
    let truth: Truth = toml::from_str(&text).with_context(|| format!("{id}/truth.toml"))?;
    let mut files = Vec::new();
    read_files(&path.join("course"), "", &mut files)
        .with_context(|| format!("could not read {id}/course"))?;
    files.sort();
    if files.is_empty() {
        bail!("{id}/course is empty");
    }
    Ok(Fixture { id, truth, files })
}

fn read_files(dir: &Path, inside: &str, files: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let inside = if inside.is_empty() {
            name
        } else {
            format!("{inside}/{name}")
        };
        if entry.file_type()?.is_dir() {
            read_files(&entry.path(), &inside, files)?;
        } else {
            files.push((inside, std::fs::read(entry.path())?));
        }
    }
    Ok(())
}
