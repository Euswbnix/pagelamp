//! Store methods of course calendars (schema 4, `course_calendars`; docs/design/
//! v0.3-course-calendar.md §3.2, §7.10): proposals, the calendar in force, and what the
//! student's accept, dismiss or dates form does to them.
//!
//! - One accepted row per course (the calendar in force) and at most one proposed row per
//!   course and origin: a newer proposal from the same reader replaces the older one.
//! - Accepting (or the dates form) supersedes the calendar in force and mirrors the first class
//!   and the end of exams (else the last day of classes) into `user_term_start/end`, so v3
//!   readers still see the right span (§3.2 "Version skew").
//! - A calendar copied from another course of the session (§14) is the student's own (`user`)
//!   and known by its fingerprint (`COPIED_FINGERPRINT`): it holds dates and no material text,
//!   another copy may replace it, and undoing the copy puts back the calendar it replaced.
//! - Retention: the latest 3 superseded rows per course (for undo), the last superseded one of
//!   the scan and of an AI, and dismissed rows for 30 days (what they told isn't proposed again
//!   meanwhile, `calendar::answered`).
//!
//! Rows hold material text (labels, topics, quotes): local display only (§7.11).

use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};
use std::iter;

use chrono::{Duration, NaiveDate};
use rusqlite::{Row, params};
use serde::{Deserialize, Serialize};

use super::migrate_v4::MIGRATED_FINGERPRINT;
use super::{Store, TextValue, expect_changed, get_opt_value, get_value, opt_date_text, ts_text};
use crate::Result;
use crate::ai_gate::ManifestEntry;
use crate::calendar::answered::{counts_other_weeks, names_another_day, says_a_day_again};
use crate::calendar::assemble::{CalendarChange, CalendarConflict, DateKind, ProposedDate};
use crate::calendar::candidates::{CandidateSignals, content_key, is_content_key};
use crate::calendar::proof::NotShown;
use crate::calendar::schedule::{OffWhenRead, Schedule};
use crate::calendar::text::{calendar_parts, find_quote};
use crate::calendar::validate::{DateEvidence, DropCount};
use crate::calendar::{CalendarInForce, CourseCalendar};
use crate::model::Timestamp;
use crate::removal::dates_only;
use crate::term::{CalendarOrigin, CoursePhase};

/// Superseded rows kept per course (for undo).
pub const KEEP_SUPERSEDED: usize = 3;
/// Days a dismissed row is kept.
pub const KEEP_DISMISSED_DAYS: i64 = 30;

/// The fingerprint of the student's own dates (no materials were read).
const USER_FINGERPRINT: &str = "user";

/// The fingerprint of a calendar copied from another course of the session. Never one of a
/// reading (those hash the course's materials), so a scan of the course's own syllabus still
/// proposes what it says; and it tells a copy from a calendar the course has of its own.
const COPIED_FINGERPRINT: &str = "copied";
/// The fingerprint of a scan's proposal that was withdrawn: the student never decided about it.
const WITHDRAWN_FINGERPRINT: &str = "withdrawn";

/// Where a row is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CalendarState {
    Proposed,
    /// The calendar in force.
    Accepted,
    Dismissed,
    /// Was in force; replaced by a later accept or dates form.
    Superseded,
}

impl CalendarState {
    pub fn as_str(self) -> &'static str {
        match self {
            CalendarState::Proposed => "proposed",
            CalendarState::Accepted => "accepted",
            CalendarState::Dismissed => "dismissed",
            CalendarState::Superseded => "superseded",
        }
    }
}

impl TextValue for CalendarState {
    fn parse_text(text: &str) -> Option<Self> {
        [
            CalendarState::Proposed,
            CalendarState::Accepted,
            CalendarState::Dismissed,
            CalendarState::Superseded,
        ]
        .into_iter()
        .find(|state| state.as_str() == text)
    }
}

impl TextValue for CalendarOrigin {
    fn parse_text(text: &str) -> Option<Self> {
        [
            CalendarOrigin::User,
            CalendarOrigin::Legacy,
            CalendarOrigin::Scan,
            CalendarOrigin::Ai,
            CalendarOrigin::AiApp,
            CalendarOrigin::Restored,
        ]
        .into_iter()
        .find(|origin| origin.as_str() == text)
    }
}

/// What the checks found, stored with a row (`checks_json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarChecks {
    pub conflicts: Vec<CalendarConflict>,
    /// What the materials don't show. Once accepted, the calendar counts weeks at Medium. A row
    /// stored without it (by an earlier version) keeps its `passing` and its confidence.
    pub not_shown: Vec<NotShown>,
    pub dropped: Vec<DropCount>,
    pub low_quality: bool,
    pub passing: bool,
    /// V8 found disagreement: once accepted, the calendar counts weeks at Medium. Of a copy
    /// (`Store::copy_calendar`): the calendar it was copied from was in doubt.
    pub disagrees_with_notes: bool,
    /// The student saved the dates of the proposal in its form, or changed them.
    pub saved: bool,
    /// The school's reading weeks were known when the proposal was made: it has them, or its
    /// materials say otherwise.
    pub school_weeks_known: bool,
    /// The announcements that were there and had no place among those read (§7.1): what one of
    /// them says isn't new when it gets a place after the answer. Also any other material that had
    /// none and gave a date in force which the proposal keeps. Those that gave one are in the
    /// manifest too (`CalendarRow::read_for_it`). Empty in a row that was stored without it.
    pub passed_over: Vec<ManifestEntry>,
    /// Today's week and phase once accepted, and what accepting changes, as computed when the
    /// proposal was made.
    pub resulting_week_today: Option<u32>,
    pub resulting_phase: Option<CoursePhase>,
    pub changes: Vec<CalendarChange>,
    /// What the rows of the weeks said of days off when an AI read them: no news when the material
    /// changes.
    pub off_when_read: Vec<OffWhenRead>,
    /// The announcements by which the course has no final exam, where it had a day for one.
    pub no_final_exam: Vec<DateEvidence>,
}

/// Where an AI-read calendar came from (the "AI-generated · backend · model · date" label).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarProvenance {
    pub generation_id: Option<String>,
    /// As the label shows it ("ChatGPT plan (through OpenAI Codex)").
    pub backend_label: String,
    pub model: String,
    pub prompt_version: u32,
    /// The model ran on this computer (stored in `checks_json`, next to the checks).
    pub on_device: bool,
}

/// A row to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCalendarRow {
    pub course_id: String,
    pub origin: CalendarOrigin,
    pub calendar: CourseCalendar,
    /// The dates with their quotes (`evidence_json`); empty for the student's own dates.
    pub dates: Vec<ProposedDate>,
    pub checks: CalendarChecks,
    pub manifest: Vec<ManifestEntry>,
    pub fingerprint: String,
    pub provenance: Option<CalendarProvenance>,
}

/// A stored row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarRow {
    pub id: i64,
    pub course_id: String,
    pub origin: CalendarOrigin,
    pub state: CalendarState,
    pub calendar: CourseCalendar,
    pub dates: Vec<ProposedDate>,
    pub checks: CalendarChecks,
    pub manifest: Vec<ManifestEntry>,
    pub fingerprint: String,
    pub provenance: Option<CalendarProvenance>,
    pub created_at: Timestamp,
    pub decided_at: Option<Timestamp>,
}

impl CalendarRow {
    /// Copied from another course of the session (`Store::copy_calendar`).
    pub fn is_copy(&self) -> bool {
        self.fingerprint == COPIED_FINGERPRINT
    }

    /// The student's own dates (`Store::set_student_calendar`).
    pub fn is_students_own(&self) -> bool {
        self.fingerprint == USER_FINGERPRINT
    }

    /// Whether PageLamp doubts this calendar (`CalendarInForce::in_doubt`).
    pub fn in_doubt(&self, staleness: &Staleness) -> bool {
        self.checks.disagrees_with_notes || !self.checks.not_shown.is_empty() || staleness.stale
    }

    /// Its words went from the materials before the student decided
    /// (`Store::withdraw_scan_proposal`).
    pub fn is_withdrawn(&self) -> bool {
        self.fingerprint == WITHDRAWN_FINGERPRINT
    }

    /// The materials that were read for it. Its manifest also has those that only gave a date in
    /// force which it keeps: they had no place (`CalendarChecks::passed_over`).
    pub fn read_for_it(&self) -> impl Iterator<Item = &ManifestEntry> {
        let had_no_place = |entry: &&ManifestEntry| {
            let mut others = self.checks.passed_over.iter();
            others.any(|other| other.material_id == entry.material_id)
        };
        self.manifest
            .iter()
            .filter(move |entry| !had_no_place(entry))
    }

    /// Whether accepting a proposal of the same dates settles something about this calendar in
    /// force: a quote that is gone from the materials, or a doubt that a `passing` one takes away.
    pub fn is_settled_by(&self, staleness: &Staleness, passing: bool) -> bool {
        staleness.stale || passing && self.in_doubt(staleness)
    }

    /// Whether a proposal of `calendar` has nothing to ask while this one is in force: it has the
    /// same dates, and accepting it settles nothing (`is_settled_by`). A copy isn't the course's
    /// own answer, and its undo leaves the course's proposals as they were. Nor is the row made of
    /// 0.1's dates: the student's dates may have changed since without it. `dates` are the
    /// proposal's: one may put the final exam on another day.
    pub fn leaves_nothing_to_ask(
        &self,
        staleness: &Staleness,
        calendar: &CourseCalendar,
        dates: &[ProposedDate],
        passing: bool,
    ) -> bool {
        !self.is_copy()
            && self.fingerprint != MIGRATED_FINGERPRINT
            && calendar.same_dates(&self.calendar)
            && !self.final_exam_moves(dates)
            && !self.is_settled_by(staleness, passing)
    }

    /// Whether a proposal's `dates` have the first day of a final exam, or the two days that the
    /// materials give: neither this calendar nor what it was made from has one.
    pub fn has_no_exam_of(&self, dates: &[ProposedDate]) -> bool {
        let has_exam = |dates: &[ProposedDate]| dates.iter().any(|d| d.kind == DateKind::FinalExam);
        self.calendar.final_exam_on.is_none() && !has_exam(&self.dates) && has_exam(dates)
    }

    /// Whether a proposal's `dates` have a final exam on another day than this calendar. Also as
    /// one of two readings: the proposal's own calendar has none then.
    fn final_exam_moves(&self, dates: &[ProposedDate]) -> bool {
        let Some(day) = self.calendar.final_exam_on else {
            return false;
        };
        let exams = dates.iter().filter(|date| date.kind == DateKind::FinalExam);
        exams
            .flat_map(|exam| {
                let others = exam.alternatives.iter().map(|other| other.date);
                others.chain([exam.date])
            })
            .any(|other| other != day)
    }
}

const CALENDAR_COLUMNS: &str = "id, course_id, origin, state, calendar_json, evidence_json, \
     checks_json, manifest_json, fingerprint, generation_id, backend, model, prompt_version, \
     created_at, decided_at";

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("calendar rows serialise")
}

/// `json`, without access parameters in its strings (`pagelamp_extract::scrub`): a quote or a
/// label can hold a link's address, and what an AI app proposes can hold one it copied from
/// an earlier answer. Cleaned by its string values, not as text (`scrub_json` says why). The
/// fields keep their declared order unless a string was cleaned.
fn clean_json<T: Serialize>(value: &T) -> String {
    let mut cleaned = serde_json::to_value(value).expect("calendar rows serialise");
    if pagelamp_extract::scrub::scrub_json(&mut cleaned) {
        cleaned.to_string()
    } else {
        json(value)
    }
}

/// A JSON column, or a conversion error naming it (never a panic on a bad row).
fn from_json<T: serde::de::DeserializeOwned>(row: &Row<'_>, column: &str) -> rusqlite::Result<T> {
    let text: String = row.get(column)?;
    serde_json::from_str(&text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("bad {column}: {error}").into(),
        )
    })
}

/// `checks_json` as stored: the checks, plus whether the reading model ran on this computer.
#[derive(Serialize, Deserialize)]
struct StoredChecks {
    #[serde(flatten)]
    checks: CalendarChecks,
    #[serde(default)]
    on_device: bool,
}

fn calendar_from_row(row: &Row<'_>) -> rusqlite::Result<CalendarRow> {
    let backend: Option<String> = row.get("backend")?;
    let model: Option<String> = row.get("model")?;
    let stored: StoredChecks = from_json(row, "checks_json")?;
    let provenance = match (backend, model) {
        (Some(backend_label), Some(model)) => Some(CalendarProvenance {
            generation_id: row.get("generation_id")?,
            backend_label,
            model,
            prompt_version: row
                .get::<_, Option<u32>>("prompt_version")?
                .unwrap_or_default(),
            on_device: stored.on_device,
        }),
        _ => None,
    };
    Ok(CalendarRow {
        id: row.get("id")?,
        course_id: row.get("course_id")?,
        origin: get_value(row, "origin")?,
        state: get_value(row, "state")?,
        calendar: from_json(row, "calendar_json")?,
        dates: from_json(row, "evidence_json")?,
        checks: stored.checks,
        manifest: from_json(row, "manifest_json")?,
        fingerprint: row.get("fingerprint")?,
        provenance,
        created_at: get_value(row, "created_at")?,
        decided_at: get_opt_value(row, "decided_at")?,
    })
}

/// The span a calendar mirrors into `user_term_start/end`: the first class, and the end of
/// exams, else the last segment's last day of classes.
fn mirrored_span(
    calendar: &CourseCalendar,
) -> (Option<chrono::NaiveDate>, Option<chrono::NaiveDate>) {
    let start = calendar.segments.first().map(|s| s.first_class);
    let end = calendar
        .exam_period
        .map(|span| span.end)
        .or_else(|| calendar.segments.last().and_then(|s| s.last_class));
    (start, end)
}

/// What another course of the session gets of a calendar: the dates both share (the segments
/// with their week numbers, the breaks, the exam period). Not the schedule table's rows and the
/// day of the final exam, which are the course's own, nor any break label: whoever saved the
/// calendar last, a label can be words of that course's materials (§7.11), which would outlive
/// them here. The kind names the break.
fn copied_dates(source: &CalendarInForce) -> CourseCalendar {
    CourseCalendar {
        final_exam_on: None,
        weeks: Vec::new(),
        ..dates_only(source.calendar.clone())
    }
}

/// What `Store::copy_calendar` wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalendarCopy {
    /// The copied calendar, now in force.
    pub id: i64,
    /// The calendar it put out of force, if any.
    pub replaced: Option<i64>,
}

/// Whether an accepted calendar's quotes are still in its materials (§7.8; computed when read,
/// never stored).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Staleness {
    /// A quoted material changed and some quote is no longer in it (or it is gone). The
    /// calendar stays in force: it is still the best evidence.
    pub stale: bool,
    /// Some quote is gone, and not only called off by what its row says behind it.
    pub lost_words: bool,
    /// The quoted materials whose text changed, whether or not their quotes are still there.
    pub changed_materials: Vec<String>,
    /// Titles of those a quote is gone from; of a material that is gone, the title it was quoted
    /// with.
    pub lost_quotes_in: Vec<String>,
    /// The ids of those that are gone or say something else now.
    pub lost_words_of: Vec<String>,
}

/// What the student has said with the dates that they put in force.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Said {
    AllDates,
    AllButTheExam,
}

impl Store {
    /// §7.8 for `row`: a quoted material whose content hash changed is searched again for each
    /// of its quotes, and for a week's row by its number and its day. A calendar without quotes
    /// (the student's own, a legacy one) never goes stale, nor does one while its course's folder
    /// is missing: the materials went with the folder, which says nothing about the syllabus
    /// (§5.1). A proposal that waits, or that was dismissed, has also the words of a material that
    /// has another id now (a file that was renamed, or uploaded again as it was). The calendar in
    /// force hasn't: a scan offers it the new words.
    pub fn calendar_staleness(&self, row: &CalendarRow) -> Result<Staleness> {
        let mut staleness = Staleness::default();
        let course = self.get_course(&row.course_id)?;
        if course.is_some_and(|course| course.folder_not_found()) {
            return Ok(staleness);
        }
        for entry in &row.manifest {
            let current = self.get_material(&entry.material_id)?;
            if current.is_none()
                && matches!(
                    row.state,
                    CalendarState::Proposed | CalendarState::Dismissed
                )
                && self.has_same_text(&row.course_id, entry)?
            {
                continue;
            }
            if current.as_ref().map(|m| &m.content_hash) == Some(&entry.content_hash) {
                continue;
            }
            staleness.changed_materials.push(entry.material_id.clone());
            // (Of two days for the final exam the words of the one that the student chose.)
            let chosen = row.calendar.final_exam_on.filter(|_| {
                !matches!(
                    row.state,
                    CalendarState::Proposed | CalendarState::Dismissed
                )
            });
            let of_dates = row.dates.iter().flat_map(|date| {
                let others = date
                    .alternatives
                    .iter()
                    .map(|alt| (alt.date, &alt.evidence));
                let options = iter::once((date.date, &date.evidence)).chain(others);
                let is_its = move |on| {
                    date.kind != DateKind::FinalExam || chosen.is_none_or(|chosen| chosen == on)
                };
                let options = options.filter(move |(on, _)| is_its(*on));
                options
                    .flat_map(move |(_, words)| words.iter().map(move |words| (Some(date), words)))
            });
            // Who dismissed a question has answered it as it was: with all its options. (One that is
            // the row of a week is looked for as that week. Not where the question was about a
            // break: "Reading week" is the topic of such a row.)
            let is_dismissed = row.state == CalendarState::Dismissed;
            let questions = row.checks.conflicts.iter();
            let questions = questions.filter(|c| is_dismissed && c.is_choice());
            let weeks = row.dates.iter().filter(|d| d.kind == DateKind::WeekStart);
            let of_weeks: Vec<&DateEvidence> = weeks.flat_map(|week| &week.evidence).collect();
            let options = questions.flat_map(|c| {
                let (is_break, of_weeks) = (c.kind == DateKind::BreakSpan, &of_weeks);
                let words = c.options.iter().flat_map(|o| &o.evidence);
                words.filter(move |words| is_break || !of_weeks.contains(words))
            });
            let quoted: Vec<(Option<&ProposedDate>, &DateEvidence)> = of_dates
                .chain(options.map(|words| (None, words)))
                .filter(|(_, words)| words.material_id == entry.material_id)
                .filter(|(_, words)| words.quote.is_some())
                .collect();
            let Some((_, first)) = quoted.first() else {
                continue;
            };
            let parts = match &current {
                Some(_) => calendar_parts(&self.get_chunks(&entry.material_id, 0, None)?),
                None => Vec::new(),
            };
            let schedule = LazyCell::new(|| Schedule::of(&parts));
            // A week is there as long as a row gives it the same day, whatever its topic is now.
            // One that these dates have off can say so now. (A dismissed proposal is answered as
            // it was: the dates in force can have classes in that week.)
            let is_off = |day: NaiveDate| {
                let mut breaks = row.calendar.breaks.iter();
                !is_dismissed && breaks.any(|b| b.span.start <= day && day <= b.span.end)
            };
            // Whether a quote still counts, and whether its words are still there.
            let stands = |(date, words): &(Option<&ProposedDate>, &DateEvidence)| {
                let quote = words.quote.as_deref().unwrap_or_default();
                let is_quoted = find_quote(&parts, quote).is_some();
                let of_week = date.filter(|date| date.kind == DateKind::WeekStart);
                let Some((week, day)) = of_week.and_then(|date| Some((date.week?, date.date)))
                else {
                    return (is_quoted, is_quoted);
                };
                let was_off = is_off(day);
                // Where it is known what the row said when it was read, that tells what is new, and
                // not the quote.
                let is_this = |read: &&OffWhenRead| {
                    (&read.material_id, read.week, read.day) == (&entry.material_id, week, day)
                };
                let read = row.checks.off_when_read.iter().find(is_this);
                let is_off_since = |read| schedule.calls_off_since(read, words, is_quoted);
                if !was_off && read.is_some_and(is_off_since) {
                    return (false, is_quoted);
                }
                let is_known = was_off || read.is_some();
                let counts = match is_quoted {
                    true => !schedule.calls_off(week, day, words, is_known),
                    false => schedule.gives_week(week, day, words, is_known),
                };
                (counts, is_quoted)
            };
            let mut lost = quoted.iter().map(stands).filter(|(counts, _)| !counts);
            if let Some((_, is_quoted)) = lost.next() {
                staleness.stale = true;
                staleness.lost_words |= !is_quoted || lost.any(|(_, is_quoted)| !is_quoted);
                let title = match &current {
                    Some(material) => Some(material.title.clone()),
                    None => Some(first.title.clone()),
                };
                staleness.lost_quotes_in.extend(title);
                staleness.lost_words_of.push(entry.material_id.clone());
            }
        }
        Ok(staleness)
    }

    /// Whether a material of the course has this text, and the student hasn't taken it out of the
    /// readings.
    fn has_same_text(&self, course_id: &str, entry: &ManifestEntry) -> Result<bool> {
        let Some(hash) = entry.content_hash.as_deref() else {
            return Ok(false);
        };
        let ids: Vec<String> = self.query_list(
            "SELECT id FROM materials
             WHERE course_id = ?1 AND content_hash = ?2 AND text_status = 'ok'",
            params![course_id, hash],
            |row| row.get(0),
        )?;
        if ids.is_empty() {
            return Ok(false);
        }
        let signals = self.calendar_signals(course_id)?;
        let is_read = |id: &String| signals.choice(id, Some(hash)) != Some(false);
        Ok(ids.iter().any(is_read))
    }

    /// The candidate signals schema 4 stores for a course: files the syllabus links to, the
    /// front page, the outline a folder's `course.toml` names (all sync-written) and the
    /// student's own adds and removes.
    pub fn calendar_signals(&self, course_id: &str) -> Result<CandidateSignals> {
        let mut signals = CandidateSignals::default();
        let flagged: Vec<(String, bool, bool, bool)> = self.query_list(
            "SELECT id, linked_from_syllabus, is_front_page, named_outline FROM materials
             WHERE course_id = ?1
               AND (linked_from_syllabus = 1 OR is_front_page = 1 OR named_outline = 1)",
            [course_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        for (id, linked, front, named) in flagged {
            if linked {
                signals.linked_from_syllabus.insert(id.clone());
            }
            if front {
                signals.front_page.insert(id.clone());
            }
            if named {
                signals.named_in_course_toml.insert(id);
            }
        }
        let stored: Option<String> = self
            .query_opt(
                "SELECT calendar_sources FROM courses WHERE id = ?1",
                [course_id],
                |row| row.get(0),
            )?
            .flatten();
        if let Some(text) = stored {
            // Not "no choices": what the student removed would be read again.
            match serde_json::from_str(&text) {
                Ok(choices) => signals.choices = choices,
                Err(_) => signals.choices_unreadable = true,
            }
        }
        self.forget_removals_of_present_files(course_id, &mut signals.choices)?;
        Ok(signals)
    }

    /// A removal by content is for a material that is gone (`keep_removals_by_content`). While all
    /// that the student removed are there, under their ids, their own entries say it, and another
    /// file with the same content keeps its own tick: after a rename of the course folder, or when
    /// a missing folder is back. Once one is gone, every removal by content counts: they don't say
    /// whose they are, and rather a tick is lost than a removed file read.
    fn forget_removals_of_present_files(
        &self,
        course_id: &str,
        choices: &mut BTreeMap<String, bool>,
    ) -> Result<()> {
        if !choices.keys().any(|key| is_content_key(key)) {
            return Ok(());
        }
        let present: BTreeSet<String> = self
            .query_list(
                "SELECT id FROM materials WHERE course_id = ?1",
                [course_id],
                |row| row.get(0),
            )?
            .into_iter()
            .collect();
        let gone = |(key, included): (&String, &bool)| {
            !included && !is_content_key(key) && !present.contains(key)
        };
        if !choices.iter().any(gone) {
            choices.retain(|key, _| !is_content_key(key));
        }
        Ok(())
    }

    /// The sync's calendar signals for a course's materials (S4, S5): the files its syllabus
    /// links to, and its front page. `None` leaves that flag as it is (the sync couldn't tell);
    /// `Some(None)` for the front page: there is none.
    pub fn set_calendar_links(
        &self,
        course_id: &str,
        linked_from_syllabus: Option<&std::collections::BTreeSet<String>>,
        front_page: Option<Option<&str>>,
    ) -> Result<()> {
        if let Some(linked) = linked_from_syllabus {
            let ids = serde_json::to_string(linked).expect("ids serialise");
            self.conn.execute(
                "UPDATE materials SET linked_from_syllabus =
                     (id IN (SELECT value FROM json_each(?2)))
                 WHERE course_id = ?1",
                params![course_id, ids],
            )?;
        }
        if let Some(front) = front_page {
            self.conn.execute(
                "UPDATE materials SET is_front_page = (id IS ?2) WHERE course_id = ?1",
                params![course_id, front],
            )?;
        }
        Ok(())
    }

    /// The student's adds (`true`) and removes (`false`) of candidate materials, as in
    /// `CandidateSignals::choices`.
    pub fn set_calendar_sources(
        &self,
        course_id: &str,
        choices: &std::collections::BTreeMap<String, bool>,
    ) -> Result<()> {
        let value = (!choices.is_empty()).then(|| json(choices));
        let changed = self.conn.execute(
            "UPDATE courses SET calendar_sources = ?2 WHERE id = ?1",
            params![course_id, value],
        )?;
        expect_changed(changed, "course", course_id)
    }

    /// Before materials not in `keep_json` go: the ones the student removed from the readings
    /// are remembered by content too. The same file under a new id (renamed, moved, uploaded
    /// twice) would be read again otherwise.
    pub(crate) fn keep_removals_by_content(&self, course_id: &str, keep_json: &str) -> Result<()> {
        let mut choices = self.calendar_signals(course_id)?.choices;
        if !choices.values().any(|included| !included) {
            return Ok(());
        }
        let going: Vec<(String, String)> = self.query_list(
            "SELECT id, content_hash FROM materials
             WHERE course_id = ?1 AND content_hash IS NOT NULL
               AND id NOT IN (SELECT value FROM json_each(?2))",
            [course_id, keep_json],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let before = choices.len();
        for (id, hash) in going {
            if choices.get(&id) == Some(&false) {
                choices.insert(content_key(&hash), false);
            }
        }
        if choices.len() != before {
            self.set_calendar_sources(course_id, &choices)?;
        }
        Ok(())
    }

    /// Store a proposal (state `proposed`); a proposal from the same origin for the course is
    /// replaced. Returns its id.
    pub fn insert_calendar_proposal(&self, row: &NewCalendarRow, now: Timestamp) -> Result<i64> {
        self.atomic(|| {
            // The older one goes after the new one is in: its number isn't given to other dates,
            // which a card still on the screen would then accept unseen.
            self.conn.execute(
                "UPDATE course_calendars SET state = 'replaced'
                 WHERE course_id = ?1 AND origin = ?2 AND state = 'proposed'",
                params![row.course_id, row.origin.as_str()],
            )?;
            let id = self.insert_calendar_row(row, CalendarState::Proposed, now, None)?;
            self.conn
                .execute("DELETE FROM course_calendars WHERE state = 'replaced'", [])?;
            // An earlier one that went with its words (`withdraw_scan_proposal`) is answered with
            // this one.
            self.conn.execute(
                "DELETE FROM course_calendars
                 WHERE course_id = ?1 AND origin = ?2 AND state = 'superseded'
                   AND fingerprint = ?3 AND id < ?4",
                params![
                    row.course_id,
                    row.origin.as_str(),
                    WITHDRAWN_FINGERPRINT,
                    id
                ],
            )?;
            self.prune_dismissed_calendars(now)?;
            Ok(id)
        })
    }

    fn insert_calendar_row(
        &self,
        row: &NewCalendarRow,
        state: CalendarState,
        now: Timestamp,
        decided_at: Option<Timestamp>,
    ) -> Result<i64> {
        let provenance = row.provenance.as_ref();
        self.conn.execute(
            "INSERT INTO course_calendars
                 (course_id, origin, state, calendar_json, evidence_json, checks_json,
                  manifest_json, fingerprint, generation_id, backend, model, prompt_version,
                  created_at, decided_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                row.course_id,
                row.origin.as_str(),
                state.as_str(),
                clean_json(&row.calendar),
                clean_json(&row.dates),
                json(&StoredChecks {
                    checks: row.checks.clone(),
                    on_device: provenance.is_some_and(|p| p.on_device),
                }),
                json(&row.manifest),
                row.fingerprint,
                provenance.and_then(|p| p.generation_id.as_deref()),
                provenance.map(|p| p.backend_label.as_str()),
                provenance.map(|p| p.model.as_str()),
                provenance.map(|p| p.prompt_version),
                ts_text(now),
                decided_at.map(ts_text),
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Proposals of the course that have nothing to ask next to the calendar in force
    /// (`CalendarRow::leaves_nothing_to_ask`) count as accepted with it: superseded, so a sync
    /// doesn't propose the same again once the student changes the dates. This one runs before a
    /// scan, for what was left waiting: one that names another day to choose from, says one again,
    /// counts the weeks in another way, or has the first day of a final exam goes on waiting.
    /// Returns how many.
    pub fn settle_calendar_proposals(&self, course_id: &str, now: Timestamp) -> Result<usize> {
        self.settle_proposals(course_id, None, now)
    }

    /// `settle_calendar_proposals`, also when the student has just put a calendar in force: that
    /// answers what the proposals of the same dates asked. Not what one says about the final exam,
    /// if they haven't said anything about it.
    fn settle_proposals(
        &self,
        course_id: &str,
        by_student: Option<Said>,
        now: Timestamp,
    ) -> Result<usize> {
        self.atomic(|| {
            let Some(in_force) = self.accepted_calendar(course_id)? else {
                return Ok(0);
            };
            let staleness = self.calendar_staleness(&in_force)?;
            // (The student's dates are saved also where an older row can't be read.)
            let answered = match by_student {
                Some(_) => Vec::new(),
                None => self.answered_calendars(course_id)?,
            };
            let asks_exam = |row: &CalendarRow| {
                in_force.has_no_exam_of(&row.dates)
                    || in_force.calendar.final_exam_on.is_some()
                        && !row.checks.no_final_exam.is_empty()
            };
            let asks = |row: &CalendarRow| {
                let (dates, conflicts) = (&row.dates, &row.checks.conflicts);
                let (manifest, not_shown) = (&row.manifest, &row.checks.not_shown);
                let own = &in_force.calendar;
                names_another_day(dates, conflicts, own, [&in_force], &answered)
                    || says_a_day_again(dates, conflicts, manifest, Some(own), &answered)
                    || counts_other_weeks(not_shown, manifest, &answered)
            };
            let goes_on = |row: &CalendarRow| match by_student {
                Some(Said::AllDates) => false,
                Some(Said::AllButTheExam) => asks_exam(row),
                None => asks_exam(row) || asks(row),
            };
            let mut settled = 0;
            for row in self.calendar_proposals(course_id)? {
                let (calendar, passing) = (&row.calendar, row.checks.passing);
                if in_force.leaves_nothing_to_ask(&staleness, calendar, &row.dates, passing)
                    && !goes_on(&row)
                {
                    self.settle_calendar_proposal(row.id, now)?;
                    settled += 1;
                }
            }
            if settled > 0 {
                self.prune_superseded(course_id)?;
            }
            Ok(settled)
        })
    }

    /// A proposal counts as accepted with the calendar in force.
    fn settle_calendar_proposal(&self, id: i64, now: Timestamp) -> Result<()> {
        self.conn.execute(
            "UPDATE course_calendars SET state = 'superseded', decided_at = ?2 WHERE id = ?1",
            params![id, ts_text(now)],
        )?;
        Ok(())
    }

    /// The scan has nothing to ask: a proposal of it that still waits comes from words that are
    /// gone, or from an earlier version of the scan, so it goes. Its number isn't given again
    /// while its card may be on screen, and its materials don't count as accepted.
    pub fn withdraw_scan_proposal(&self, course_id: &str, now: Timestamp) -> Result<()> {
        self.atomic(|| {
            let withdrawn = self.conn.execute(
                "UPDATE course_calendars
                 SET state = 'superseded', decided_at = ?2, fingerprint = ?3
                 WHERE course_id = ?1 AND origin = 'scan' AND state = 'proposed'",
                params![course_id, ts_text(now), WITHDRAWN_FINGERPRINT],
            )?;
            if withdrawn > 0 {
                self.prune_superseded(course_id)?;
            }
            Ok(())
        })
    }

    /// What is known now about the dates of a proposal that waits: the words that give them, the
    /// checks, and the materials read. The dates themselves and its number stay.
    pub fn renew_calendar_proposal(&self, row: &CalendarRow) -> Result<()> {
        let on_device = row.provenance.as_ref().is_some_and(|p| p.on_device);
        let checks = StoredChecks {
            checks: row.checks.clone(),
            on_device,
        };
        self.conn.execute(
            "UPDATE course_calendars
             SET evidence_json = ?2, checks_json = ?3, manifest_json = ?4, fingerprint = ?5
             WHERE id = ?1 AND state = 'proposed'",
            params![
                row.id,
                clean_json(&row.dates),
                json(&checks),
                json(&row.manifest),
                row.fingerprint
            ],
        )?;
        Ok(())
    }

    /// What is known about row `id`'s dates now; the dates themselves stay.
    pub fn set_calendar_checks(&self, id: i64, checks: &CalendarChecks) -> Result<()> {
        let row = self
            .calendar_row(id)?
            .ok_or_else(|| crate::Error::NotFound(format!("calendar {id}")))?;
        let stored = StoredChecks {
            checks: checks.clone(),
            on_device: row.provenance.is_some_and(|p| p.on_device),
        };
        self.conn.execute(
            "UPDATE course_calendars SET checks_json = ?2 WHERE id = ?1",
            params![id, json(&stored)],
        )?;
        Ok(())
    }

    /// One row by id, in any state.
    pub fn calendar_row(&self, id: i64) -> Result<Option<CalendarRow>> {
        self.query_opt(
            &format!("SELECT {CALENDAR_COLUMNS} FROM course_calendars WHERE id = ?1"),
            [id],
            calendar_from_row,
        )
    }

    /// The course's pending proposals, newest first.
    pub fn calendar_proposals(&self, course_id: &str) -> Result<Vec<CalendarRow>> {
        self.query_list(
            &format!(
                "SELECT {CALENDAR_COLUMNS} FROM course_calendars
                 WHERE course_id = ?1 AND state = 'proposed'
                 ORDER BY created_at DESC, id DESC"
            ),
            [course_id],
            calendar_from_row,
        )
    }

    /// The course's calendars that one reader made, in any state, newest first: what the student
    /// has decided about, with the materials it came from. (Dismissed ones are kept for 30 days,
    /// superseded ones as `prune_superseded` says.)
    pub fn calendars_from(
        &self,
        course_id: &str,
        origin: CalendarOrigin,
    ) -> Result<Vec<CalendarRow>> {
        self.query_list(
            &format!(
                "SELECT {CALENDAR_COLUMNS} FROM course_calendars
                 WHERE course_id = ?1 AND origin = ?2 ORDER BY id DESC"
            ),
            params![course_id, origin.as_str()],
            calendar_from_row,
        )
    }

    /// The course's calendars that the student has answered, whoever made them, newest first: the
    /// one in force, and those that were accepted, dismissed or closed with such an answer. Not a
    /// proposal whose words went before they decided.
    pub fn answered_calendars(&self, course_id: &str) -> Result<Vec<CalendarRow>> {
        self.query_list(
            &format!(
                "SELECT {CALENDAR_COLUMNS} FROM course_calendars
                 WHERE course_id = ?1 AND state <> 'proposed' AND fingerprint <> ?2
                 ORDER BY id DESC"
            ),
            params![course_id, WITHDRAWN_FINGERPRINT],
            calendar_from_row,
        )
    }

    /// The course's calendar in force.
    pub fn accepted_calendar(&self, course_id: &str) -> Result<Option<CalendarRow>> {
        self.query_opt(
            &format!(
                "SELECT {CALENDAR_COLUMNS} FROM course_calendars
                 WHERE course_id = ?1 AND state = 'accepted'"
            ),
            [course_id],
            calendar_from_row,
        )
    }

    /// Accept proposal `id`, optionally with the student's edits (a new calendar and its
    /// dates): the calendar in force becomes superseded, and the span is mirrored into
    /// `user_term_*`. Another reader's proposal of the dates the student changed is answered
    /// with them. `NotFound` unless `id` is a pending proposal.
    pub fn accept_calendar_proposal(
        &self,
        id: i64,
        edited: Option<(CourseCalendar, Vec<ProposedDate>)>,
        now: Timestamp,
    ) -> Result<CalendarRow> {
        self.atomic(|| {
            let row = self
                .calendar_row(id)?
                .filter(|row| row.state == CalendarState::Proposed)
                .ok_or_else(|| crate::Error::NotFound(format!("calendar proposal '{id}'")))?;
            self.supersede_calendar(&row.course_id, now)?;
            let now_text = ts_text(now);
            if edited.is_some() {
                for other in self.calendar_proposals(&row.course_id)? {
                    if other.id != id && other.calendar.same_dates(&row.calendar) {
                        self.settle_calendar_proposal(other.id, now)?;
                    }
                }
            }
            match edited {
                Some((calendar, dates)) => self.conn.execute(
                    "UPDATE course_calendars
                     SET state = 'accepted', decided_at = ?2, calendar_json = ?3,
                         evidence_json = ?4
                     WHERE id = ?1",
                    params![id, now_text, json(&calendar), json(&dates)],
                )?,
                None => self.conn.execute(
                    "UPDATE course_calendars SET state = 'accepted', decided_at = ?2 WHERE id = ?1",
                    params![id, now_text],
                )?,
            };
            let accepted = self
                .calendar_row(id)?
                .ok_or_else(|| crate::Error::NotFound(format!("calendar proposal '{id}'")))?;
            self.mirror_calendar(&accepted.course_id, Some(&accepted.calendar))?;
            self.prune_superseded(&accepted.course_id)?;
            self.settle_proposals(&accepted.course_id, Some(Said::AllDates), now)?;
            Ok(accepted)
        })
    }

    /// The student's own dates (the dates form): `Some` puts a `user` calendar in force, `None`
    /// clears the calendar in force and `user_term_*` ("Undo"). Returns the new row.
    pub fn set_student_calendar(
        &self,
        course_id: &str,
        calendar: Option<&CourseCalendar>,
        now: Timestamp,
    ) -> Result<Option<CalendarRow>> {
        self.put_student_calendar(course_id, calendar, Said::AllDates, now)
    }

    /// `set_student_calendar` with dates about whose final exam the student hasn't said anything: a
    /// proposal that adds one, or takes it away, goes on waiting.
    pub fn confirm_student_calendar(
        &self,
        course_id: &str,
        calendar: &CourseCalendar,
        now: Timestamp,
    ) -> Result<Option<CalendarRow>> {
        self.put_student_calendar(course_id, Some(calendar), Said::AllButTheExam, now)
    }

    fn put_student_calendar(
        &self,
        course_id: &str,
        calendar: Option<&CourseCalendar>,
        said: Said,
        now: Timestamp,
    ) -> Result<Option<CalendarRow>> {
        self.atomic(|| {
            self.supersede_calendar(course_id, now)?;
            self.mirror_calendar(course_id, calendar)?;
            let Some(calendar) = calendar else {
                return Ok(None);
            };
            let id = self.insert_calendar_row(
                &NewCalendarRow {
                    course_id: course_id.to_string(),
                    origin: CalendarOrigin::User,
                    calendar: calendar.clone(),
                    dates: Vec::new(),
                    checks: CalendarChecks {
                        passing: true,
                        ..CalendarChecks::default()
                    },
                    manifest: Vec::new(),
                    fingerprint: USER_FINGERPRINT.to_string(),
                    provenance: None,
                },
                CalendarState::Accepted,
                now,
                Some(now),
            )?;
            self.prune_superseded(course_id)?;
            self.settle_proposals(course_id, Some(said), now)?;
            self.calendar_row(id)
        })
    }

    /// Put a copy of `source`, the calendar in force of another course of the session, in force
    /// for `course_id`: `copied_dates` as the student's own calendar, without quotes or a
    /// model's label. A doubt about `source` goes along as it is now (`in_doubt`:
    /// `CalendarInForce::in_doubt`, or a reading week it may miss): the copy counts weeks at
    /// Medium too, until the student saves the dates there. The calendar in force becomes
    /// superseded.
    pub fn copy_calendar(
        &self,
        course_id: &str,
        source: &CalendarInForce,
        in_doubt: bool,
        now: Timestamp,
    ) -> Result<CalendarCopy> {
        self.atomic(|| {
            let replaced = self.accepted_calendar(course_id)?.map(|row| row.id);
            self.supersede_calendar(course_id, now)?;
            let calendar = copied_dates(source);
            self.mirror_calendar(course_id, Some(&calendar))?;
            let id = self.insert_calendar_row(
                &NewCalendarRow {
                    course_id: course_id.to_string(),
                    origin: CalendarOrigin::User,
                    calendar,
                    dates: Vec::new(),
                    checks: CalendarChecks {
                        passing: true,
                        disagrees_with_notes: in_doubt,
                        ..CalendarChecks::default()
                    },
                    manifest: Vec::new(),
                    fingerprint: COPIED_FINGERPRINT.to_string(),
                    provenance: None,
                },
                CalendarState::Accepted,
                now,
                Some(now),
            )?;
            self.prune_superseded(course_id)?;
            Ok(CalendarCopy { id, replaced })
        })
    }

    /// Whether PageLamp doubts the course's calendar in force (`CalendarInForce::in_doubt`), for
    /// the record a removal keeps: one that can't be read whole is in doubt.
    pub(super) fn calendar_in_doubt(&self, course_id: &str) -> Result<bool> {
        Ok(match self.accepted_calendar(course_id) {
            Ok(Some(row)) => row.in_doubt(&self.calendar_staleness(&row)?),
            Ok(None) => false,
            Err(_) => true,
        })
    }

    /// Whether the student saved the course's calendar in force (`CalendarInForce::saved`), for
    /// the same record: one that can't be read whole isn't known to be saved.
    pub(super) fn calendar_saved(&self, course_id: &str) -> bool {
        let row = self.accepted_calendar(course_id).ok().flatten();
        row.is_some_and(|row| row.checks.saved)
    }

    /// The course's calendar in force, if it is a copy of another course's: its id.
    pub fn copied_calendar(&self, course_id: &str) -> Result<Option<i64>> {
        self.query_opt(
            "SELECT id FROM course_calendars
             WHERE course_id = ?1 AND state = 'accepted' AND fingerprint = ?2",
            params![course_id, COPIED_FINGERPRINT],
            |row| row.get(0),
        )
    }

    /// A copied calendar in force becomes superseded: plain term dates (saved, cleared or
    /// copied) take its place. Returns its id; a calendar of the course's own stays in force.
    /// `user_term_*` are the caller's.
    pub fn end_copied_calendar(&self, course_id: &str, now: Timestamp) -> Result<Option<i64>> {
        self.atomic(|| {
            let copied = self.copied_calendar(course_id)?;
            if copied.is_some() {
                self.supersede_calendar(course_id, now)?;
                self.prune_superseded(course_id)?;
            }
            Ok(copied)
        })
    }

    /// Undo a copy of dates: `copy`, the copied calendar (`None`: plain dates were copied), goes,
    /// and calendar `replaced`, which the copy put out of force, is in force again as it was.
    /// `user_term_*` are the caller's, and so is whether plain dates copied are still there.
    /// `false`, with nothing changed, when that can't be done: another calendar is in force by
    /// now (the course's own, or a later copy), `copy` isn't any more, or `replaced` is no
    /// longer kept.
    pub fn undo_calendar_copy(
        &self,
        course_id: &str,
        copy: Option<i64>,
        replaced: Option<i64>,
    ) -> Result<bool> {
        self.atomic(|| {
            let in_force = self.accepted_calendar(course_id)?;
            let held = match (&in_force, copy) {
                (Some(row), Some(id)) => row.id == id && row.is_copy(),
                (None, Some(_)) => false,
                // Copied dates leave the v4 data step's row in force, and replace it only with
                // a calendar.
                (Some(row), None) => row.fingerprint == MIGRATED_FINGERPRINT && replaced.is_none(),
                (None, None) => true,
            };
            if !held {
                return Ok(false);
            }
            if let Some(id) = replaced {
                // A copy replaces an earlier copy or the v4 data step's row, nothing else.
                let kept = self.calendar_row(id)?.is_some_and(|row| {
                    row.course_id == course_id
                        && row.state == CalendarState::Superseded
                        && (row.is_copy() || row.fingerprint == MIGRATED_FINGERPRINT)
                });
                if !kept {
                    return Ok(false);
                }
            }
            if let Some(id) = copy {
                self.conn
                    .execute("DELETE FROM course_calendars WHERE id = ?1", [id])?;
            }
            if let Some(id) = replaced {
                // Both kinds are written in force, so they were decided when they were made.
                self.conn.execute(
                    "UPDATE course_calendars SET state = 'accepted', decided_at = created_at
                     WHERE id = ?1",
                    [id],
                )?;
            }
            Ok(true)
        })
    }

    /// Dismiss proposal `id` (kept 30 days, so its materials aren't proposed again).
    pub fn dismiss_calendar_proposal(&self, id: i64, now: Timestamp) -> Result<()> {
        self.atomic(|| {
            let changed = self.conn.execute(
                "UPDATE course_calendars SET state = 'dismissed', decided_at = ?2
                 WHERE id = ?1 AND state = 'proposed'",
                params![id, ts_text(now)],
            )?;
            expect_changed(changed, "calendar proposal", &id.to_string())?;
            self.prune_dismissed_calendars(now)?;
            Ok(())
        })
    }

    /// Delete dismissed rows older than 30 days, and the runs that wrote them (unless another
    /// row still points to one). Runs when a proposal is made or dismissed, and at each sync.
    pub fn prune_dismissed_calendars(&self, now: Timestamp) -> Result<usize> {
        let cutoff = ts_text(now - Duration::days(KEEP_DISMISSED_DAYS));
        self.atomic(|| {
            self.conn.execute(
                "DELETE FROM generations
                 WHERE id IN (SELECT generation_id FROM course_calendars
                              WHERE state = 'dismissed' AND decided_at < ?1)
                   AND id NOT IN (SELECT generation_id FROM course_calendars
                                  WHERE generation_id IS NOT NULL
                                    AND NOT (state = 'dismissed' AND decided_at < ?1))",
                [&cutoff],
            )?;
            Ok(self.conn.execute(
                "DELETE FROM course_calendars WHERE state = 'dismissed' AND decided_at < ?1",
                [&cutoff],
            )?)
        })
    }

    /// The calendar in force becomes superseded.
    fn supersede_calendar(&self, course_id: &str, now: Timestamp) -> Result<()> {
        self.conn.execute(
            "UPDATE course_calendars SET state = 'superseded', decided_at = ?2
             WHERE course_id = ?1 AND state = 'accepted'",
            params![course_id, ts_text(now)],
        )?;
        Ok(())
    }

    /// Mirror `calendar`'s span into `user_term_*` (`None` clears them).
    fn mirror_calendar(&self, course_id: &str, calendar: Option<&CourseCalendar>) -> Result<()> {
        let (start, end) = calendar.map(mirrored_span).unwrap_or((None, None));
        let changed = self.conn.execute(
            "UPDATE courses SET user_term_start = ?2, user_term_end = ?3 WHERE id = ?1",
            params![course_id, opt_date_text(start), opt_date_text(end)],
        )?;
        expect_changed(changed, "course", course_id)
    }

    /// Keep the latest 3 superseded rows of the course, and the last one that the scan and an AI
    /// made: they say what the student has decided about (`calendars_from`), however often they
    /// change their own dates afterwards.
    fn prune_superseded(&self, course_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM course_calendars
             WHERE course_id = ?1 AND state = 'superseded' AND id NOT IN (
                 SELECT id FROM course_calendars
                 WHERE course_id = ?1 AND state = 'superseded'
                 ORDER BY decided_at DESC, id DESC LIMIT ?2)
               AND id NOT IN (
                 SELECT id FROM course_calendars
                 WHERE course_id = ?1 AND state = 'superseded' AND origin = 'scan'
                   AND fingerprint <> ?3
                 ORDER BY id DESC LIMIT 1)
               AND id NOT IN (
                 SELECT id FROM course_calendars
                 WHERE course_id = ?1 AND state = 'superseded' AND origin IN ('ai', 'ai_app')
                 ORDER BY id DESC LIMIT 1)",
            params![course_id, KEEP_SUPERSEDED as i64, WITHDRAWN_FINGERPRINT],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, NaiveDate, Utc};
    use serde_json::json;

    use super::*;
    use crate::calendar::{CalendarWeek, legacy_calendar};
    use crate::model::{CourseUpsert, SourceKind, SourceRecord};
    use crate::term::{BreakKind, CalendarBreak, DateSpan};

    const COURSE: &str = "canvas:lms.example.edu/course/101";

    fn date(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(&format!("{text}T12:00:00Z"))
            .unwrap()
            .with_timezone(&Utc)
    }

    /// Whether a calendar of `origin` from these materials is in force, or was.
    fn was_accepted(store: &Store, origin: CalendarOrigin, fingerprint: &str) -> bool {
        let rows = store.calendars_from(COURSE, origin).unwrap();
        let mut decided = rows.iter().filter(|row| {
            matches!(
                row.state,
                CalendarState::Accepted | CalendarState::Superseded
            )
        });
        decided.any(|row| row.fingerprint == fingerprint)
    }

    fn demo_store() -> Store {
        let store = Store::open_in_memory().unwrap();
        store
            .upsert_source(&SourceRecord {
                id: "canvas:lms.example.edu".into(),
                kind: SourceKind::Canvas,
                label: "Demo LMS".into(),
                config: json!({}),
                last_synced_at: None,
                last_error: None,
                last_error_kind: None,
            })
            .unwrap();
        store
            .upsert_course(&CourseUpsert {
                id: COURSE.into(),
                source_id: "canvas:lms.example.edu".into(),
                external_id: "101".into(),
                code: Some("DEMO101".into()),
                name: "Intro to Demo Studies".into(),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        store
    }

    fn proposal(origin: CalendarOrigin, first_class: &str, fingerprint: &str) -> NewCalendarRow {
        let mut calendar = legacy_calendar(date(first_class), Some(date("2026-12-08")));
        calendar.exam_period = Some(DateSpan {
            start: date("2026-12-10"),
            end: date("2026-12-21"),
        });
        NewCalendarRow {
            course_id: COURSE.into(),
            origin,
            calendar,
            dates: Vec::new(),
            checks: CalendarChecks {
                passing: true,
                ..CalendarChecks::default()
            },
            manifest: vec![ManifestEntry {
                material_id: "m1".into(),
                content_hash: Some("h1".into()),
                chunk_ords: vec![0, 1],
            }],
            fingerprint: fingerprint.into(),
            provenance: (origin == CalendarOrigin::Ai).then(|| CalendarProvenance {
                generation_id: None,
                backend_label: "ChatGPT plan (through OpenAI Codex)".into(),
                model: "gpt-6-luna".into(),
                prompt_version: 1,
                on_device: false,
            }),
        }
    }

    fn user_term(store: &Store) -> (Option<NaiveDate>, Option<NaiveDate>) {
        let data = store.course_term_data(COURSE).unwrap().unwrap();
        (data.user_term_start, data.user_term_end)
    }

    /// A quote, a label or a link in a proposal can hold an address with a parameter that
    /// gives access to a file. The stored row holds none: not in the dates with their quotes,
    /// and not in the calendar itself.
    #[test]
    fn a_proposal_is_stored_without_access_parameters() {
        use crate::calendar::assemble::{DateKind, ProposedDate};
        use crate::calendar::validate::DateEvidence;

        let store = demo_store();
        let mut row = proposal(CalendarOrigin::Ai, "2026-09-08", "f1");
        row.dates = vec![ProposedDate {
            kind: DateKind::FirstClass,
            segment: 0,
            date: date("2026-09-08"),
            end: None,
            label: "First class (see https://lms.example.edu/courses/101/pages/1?sf_verifier=SECRET&x=1)"
                .into(),
            evidence: vec![DateEvidence {
                material_id: "m1".into(),
                title: "Course outline".into(),
                locator: Some("p. 1".into()),
                quote: Some(
                    "Classes begin September 8.\nverifier=SECRET is in the outline \
                     (https://lms.example.edu/courses/101/files/7/download?verifier=SECRET&wrap=1)"
                        .into(),
                ),
                url: Some("https://lms.example.edu/courses/101/files/7?verifier=SECRET".into()),
                derived: false,
            }],
            alternatives: Vec::new(),
            week: None,
            break_kind: None,
            numbered: None,
            from_institution: false,
        }];
        let id = store
            .insert_calendar_proposal(&row, at("2026-09-20"))
            .unwrap();

        let (calendar_json, evidence_json): (String, String) = store
            .conn()
            .query_row(
                "SELECT calendar_json, evidence_json FROM course_calendars WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        for stored in [&calendar_json, &evidence_json] {
            assert!(!stored.contains("SECRET"), "{stored}");
            assert!(!stored.contains("verifier"), "{stored}");
        }
        let stored = store.calendar_row(id).unwrap().unwrap();
        assert_eq!(stored.calendar, row.calendar, "the dates are untouched");
        assert_eq!(
            stored.dates[0].label,
            "First class (see https://lms.example.edu/courses/101/pages/1?x=1)"
        );
        let evidence = &stored.dates[0].evidence[0];
        assert_eq!(
            evidence.quote.as_deref(),
            Some(
                "Classes begin September 8.\n is in the outline \
                 (https://lms.example.edu/courses/101/files/7/download)"
            )
        );
        assert_eq!(
            evidence.url.as_deref(),
            Some("https://lms.example.edu/courses/101/files/7")
        );
        // A proposal with nothing to clean is stored in the order its fields are declared.
        let plain = proposal(CalendarOrigin::Scan, "2026-09-08", "f2");
        let plain_id = store
            .insert_calendar_proposal(&plain, at("2026-09-20"))
            .unwrap();
        let text: String = store
            .conn()
            .query_row(
                "SELECT calendar_json FROM course_calendars WHERE id = ?1",
                [plain_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(text, serde_json::to_string(&plain.calendar).unwrap());
    }

    #[test]
    fn a_newer_proposal_replaces_the_same_readers_older_one() {
        let store = demo_store();
        let scan = store
            .insert_calendar_proposal(
                &proposal(CalendarOrigin::Scan, "2026-09-08", "f1"),
                at("2026-09-20"),
            )
            .unwrap();
        let ai = store
            .insert_calendar_proposal(
                &proposal(CalendarOrigin::Ai, "2026-09-09", "f1"),
                at("2026-09-21"),
            )
            .unwrap();
        let rescan = store
            .insert_calendar_proposal(
                &proposal(CalendarOrigin::Scan, "2026-09-10", "f2"),
                at("2026-09-22"),
            )
            .unwrap();
        let ids: Vec<i64> = store
            .calendar_proposals(COURSE)
            .unwrap()
            .iter()
            .map(|row| row.id)
            .collect();
        assert_eq!(ids, [rescan, ai]);
        assert!(store.calendar_row(scan).unwrap().is_none());
        let ai = store.calendar_row(ai).unwrap().unwrap();
        assert_eq!(ai.state, CalendarState::Proposed);
        assert_eq!(ai.provenance.unwrap().model, "gpt-6-luna");
        assert_eq!(ai.manifest[0].chunk_ords, [0, 1]);
        assert!(store.accepted_calendar(COURSE).unwrap().is_none());
    }

    #[test]
    fn accepting_puts_one_calendar_in_force_and_mirrors_its_span() {
        let store = demo_store();
        let first = store
            .insert_calendar_proposal(
                &proposal(CalendarOrigin::Scan, "2026-09-08", "f1"),
                at("2026-09-20"),
            )
            .unwrap();
        let second = store
            .insert_calendar_proposal(
                &proposal(CalendarOrigin::Ai, "2026-09-09", "f1"),
                at("2026-09-20"),
            )
            .unwrap();
        let accepted = store
            .accept_calendar_proposal(first, None, at("2026-09-21"))
            .unwrap();
        assert_eq!(accepted.state, CalendarState::Accepted);
        assert_eq!(accepted.decided_at, Some(at("2026-09-21")));
        // v3 readers see the first class and the end of exams.
        assert_eq!(
            user_term(&store),
            (Some(date("2026-09-08")), Some(date("2026-12-21")))
        );
        // The other proposal stays until the student decides; accepting it (edited) replaces
        // the calendar in force.
        let mut edited = store.calendar_row(second).unwrap().unwrap().calendar;
        edited.exam_period = None;
        let second = store
            .accept_calendar_proposal(second, Some((edited, Vec::new())), at("2026-09-22"))
            .unwrap();
        assert_eq!(
            store.accepted_calendar(COURSE).unwrap().unwrap().id,
            second.id
        );
        assert_eq!(second.calendar.exam_period, None);
        assert_eq!(
            user_term(&store),
            (Some(date("2026-09-09")), Some(date("2026-12-08")))
        );
        assert_eq!(
            store.calendar_row(first).unwrap().unwrap().state,
            CalendarState::Superseded
        );
        // Only pending proposals can be accepted.
        assert!(matches!(
            store.accept_calendar_proposal(first, None, at("2026-09-23")),
            Err(crate::Error::NotFound(_))
        ));
    }

    #[test]
    fn the_dates_form_and_undo() {
        let store = demo_store();
        let calendar = legacy_calendar(date("2026-09-08"), Some(date("2026-12-08")));
        let row = store
            .set_student_calendar(COURSE, Some(&calendar), at("2026-09-21"))
            .unwrap()
            .unwrap();
        assert_eq!(
            (row.origin, row.state),
            (CalendarOrigin::User, CalendarState::Accepted)
        );
        assert_eq!(
            user_term(&store),
            (Some(date("2026-09-08")), Some(date("2026-12-08")))
        );
        assert!(
            store
                .set_student_calendar(COURSE, None, at("2026-09-22"))
                .unwrap()
                .is_none()
        );
        assert!(store.accepted_calendar(COURSE).unwrap().is_none());
        assert_eq!(user_term(&store), (None, None));
        assert_eq!(
            store.calendar_row(row.id).unwrap().unwrap().state,
            CalendarState::Superseded
        );
    }

    /// A calendar as a reading leaves it: a break label and weekly topics from the materials.
    fn read_calendar(origin: CalendarOrigin) -> CalendarInForce {
        let mut calendar = legacy_calendar(date("2026-09-08"), Some(date("2026-12-08")));
        calendar.segments[0].first_week_number = 0;
        calendar.exam_period = Some(DateSpan {
            start: date("2026-12-10"),
            end: date("2026-12-21"),
        });
        calendar.final_exam_on = Some(date("2026-12-15"));
        calendar.breaks = vec![CalendarBreak {
            kind: BreakKind::ReadingWeek,
            span: DateSpan {
                start: date("2026-10-26"),
                end: date("2026-10-30"),
            },
            numbered: false,
            label: "Demo break, no lab".into(),
        }];
        calendar.weeks = vec![CalendarWeek {
            number: 1,
            starts_on: date("2026-09-14"),
            topic: Some("Demo topic".into()),
        }];
        CalendarInForce {
            calendar,
            origin,
            ai_label: None,
            disagrees_with_notes: true,
            not_shown: false,
            stale: true,
            copied: false,
            saved: false,
            school_weeks_known: false,
        }
    }

    /// A copy holds the dates two courses share, as the student's own: never the final exam or
    /// the weekly topics, and no label, whoever saved the other course's calendar last (the
    /// dates form keeps the words a reader took from its materials).
    #[test]
    fn a_copied_calendar_holds_the_shared_dates_only() {
        let store = demo_store();
        let source = read_calendar(CalendarOrigin::Ai);
        let copy = store
            .copy_calendar(COURSE, &source, false, at("2026-09-21"))
            .unwrap();
        assert_eq!(copy.replaced, None);
        let row = store.accepted_calendar(COURSE).unwrap().unwrap();
        assert_eq!(row.origin, CalendarOrigin::User);
        assert_eq!(row.calendar.segments, source.calendar.segments);
        assert_eq!(row.calendar.exam_period, source.calendar.exam_period);
        assert_eq!(row.calendar.breaks[0].span, source.calendar.breaks[0].span);
        assert_eq!(row.calendar.breaks[0].label, "");
        assert_eq!(row.calendar.final_exam_on, None);
        assert!(row.calendar.weeks.is_empty());
        assert!(row.dates.is_empty() && row.manifest.is_empty() && row.provenance.is_none());
        assert_eq!(
            user_term(&store),
            (Some(date("2026-09-08")), Some(date("2026-12-21"))),
            "the span, as every calendar mirrors it"
        );
        assert_eq!(store.copied_calendar(COURSE).unwrap(), Some(row.id));
        assert_eq!(copy.id, row.id);

        // The dates form gives a label back as it got it, so the student's own calendar can
        // hold the materials' words too.
        let own = read_calendar(CalendarOrigin::User);
        let copy = store
            .copy_calendar(COURSE, &own, false, at("2026-09-22"))
            .unwrap();
        assert_eq!(copy.replaced, Some(row.id));
        let again = store.accepted_calendar(COURSE).unwrap().unwrap();
        assert_eq!(again.calendar.breaks[0].label, "");
    }

    /// A doubt about the copied calendar goes along: disputed or stale at its own course, the
    /// copy counts weeks at Medium too, and so does a copy of that copy.
    #[test]
    fn a_copy_of_a_calendar_in_doubt_is_in_doubt() {
        let store = demo_store();
        for doubt in 0..4 {
            let source = CalendarInForce {
                disagrees_with_notes: doubt == 1,
                stale: doubt == 2,
                not_shown: doubt == 3,
                ..read_calendar(CalendarOrigin::Scan)
            };
            store
                .copy_calendar(COURSE, &source, source.in_doubt(), at("2026-09-21"))
                .unwrap();
            let copy = crate::views::calendar_of(&store, COURSE).unwrap().unwrap();
            assert!(copy.copied);
            assert_eq!(copy.in_doubt(), doubt > 0);
            store
                .copy_calendar(COURSE, &copy, copy.in_doubt(), at("2026-09-22"))
                .unwrap();
            let again = crate::views::calendar_of(&store, COURSE).unwrap().unwrap();
            assert_eq!(again.in_doubt(), doubt > 0);
        }
        // Or one that its course only knows to miss a break.
        let source = CalendarInForce {
            disagrees_with_notes: false,
            stale: false,
            ..read_calendar(CalendarOrigin::Scan)
        };
        store
            .copy_calendar(COURSE, &source, true, at("2026-09-22"))
            .unwrap();
        let copy = crate::views::calendar_of(&store, COURSE).unwrap().unwrap();
        assert!(!source.in_doubt() && copy.in_doubt());
        // Saved in the course itself, it is the student's word.
        let calendar = read_calendar(CalendarOrigin::User).calendar;
        store
            .set_student_calendar(COURSE, Some(&calendar), at("2026-09-23"))
            .unwrap();
        let saved = crate::views::calendar_of(&store, COURSE).unwrap().unwrap();
        assert!(!saved.in_doubt() && !saved.copied);
    }

    /// Undoing a copy brings back only the calendar it replaced, as it was; with another
    /// calendar since (the course's own, or a later copy), or the earlier one gone, nothing
    /// changes.
    #[test]
    fn undoing_a_copy_puts_back_the_calendar_it_replaced() {
        let store = demo_store();
        let source = read_calendar(CalendarOrigin::User);
        let copy = |day: &str| {
            store
                .copy_calendar(COURSE, &source, false, at(day))
                .unwrap()
        };
        let undo = |id: Option<i64>, replaced: Option<i64>| {
            store.undo_calendar_copy(COURSE, id, replaced).unwrap()
        };
        let in_force = || store.accepted_calendar(COURSE).unwrap();
        let first = copy("2026-09-21");
        let first_row = in_force().unwrap();
        let second = copy("2026-09-22");
        assert_eq!(second.replaced, Some(first.id));
        // The first copy isn't what the course holds any more.
        let now = in_force();
        assert!(!undo(Some(first.id), None));
        assert!(!undo(None, None));
        assert_eq!(in_force(), now);
        assert!(undo(Some(second.id), second.replaced));
        assert_eq!(in_force(), Some(first_row));
        assert!(store.calendar_row(second.id).unwrap().is_none());
        assert!(undo(Some(first.id), first.replaced));
        assert!(in_force().is_none());

        // Gone already, and an id that names no calendar a copy replaced.
        assert!(!undo(Some(first.id), None));
        assert!(!undo(None, Some(second.id)));
        // A calendar of the course's own since stays, whatever the copy had replaced.
        let copied = copy("2026-09-23");
        let own = store
            .set_student_calendar(COURSE, Some(&source.calendar), at("2026-09-24"))
            .unwrap();
        for (id, replaced) in [
            (None, None),
            (Some(copied.id), None),
            (Some(copied.id), Some(copied.id)),
        ] {
            assert!(!undo(id, replaced));
            assert_eq!(in_force(), own);
        }
    }

    /// What tells the student's own dates and an accepted proposal from a new one, and the checks
    /// that a second reading of the same dates brings.
    #[test]
    fn what_is_known_about_a_calendar() {
        let store = demo_store();
        let (scan, now) = (CalendarOrigin::Scan, at("2026-09-28"));
        let id = store
            .insert_calendar_proposal(&proposal(scan, "2026-09-08", "fp"), now)
            .unwrap();
        let accepted = |origin, of| was_accepted(&store, origin, of);
        assert!(!accepted(scan, "fp"), "a proposal isn't accepted yet");
        let before = store.calendar_row(id).unwrap().unwrap();
        let checks = CalendarChecks {
            disagrees_with_notes: true,
            ..before.checks.clone()
        };
        store.set_calendar_checks(id, &checks).unwrap();
        let after = store.calendar_row(id).unwrap().unwrap();
        assert!(after.checks.disagrees_with_notes);
        assert_eq!(after.calendar, before.calendar);
        assert_eq!(after.provenance, before.provenance);
        assert!(store.set_calendar_checks(999, &checks).is_err());

        store.accept_calendar_proposal(id, None, now).unwrap();
        assert!(accepted(scan, "fp"));
        assert!(!accepted(scan, "other"));
        assert!(!accepted(CalendarOrigin::Ai, "fp"));
        let row = store.accepted_calendar(COURSE).unwrap().unwrap();
        let fresh = Staleness::default();
        assert!(row.in_doubt(&fresh) && !row.is_students_own());
        let calendar = row.calendar.clone();
        let own = store.set_student_calendar(COURSE, Some(&calendar), now);
        let own = own.unwrap().unwrap();
        assert!(own.is_students_own() && !own.in_doubt(&fresh));
        let stale = Staleness {
            stale: true,
            ..fresh
        };
        assert!(own.in_doubt(&stale));
        assert!(accepted(scan, "fp"), "still, after it was replaced");
    }

    /// The AI's dates and the scan's are often the same: accepting one, or saving the same dates
    /// by hand, leaves no second card that asks for them again.
    #[test]
    fn a_proposal_with_the_dates_in_force_has_nothing_left_to_ask() {
        let now = at("2026-09-28");
        let (scan, ai) = (CalendarOrigin::Scan, CalendarOrigin::Ai);
        let waiting = |store: &Store| -> Vec<CalendarOrigin> {
            let rows = store.calendar_proposals(COURSE).unwrap();
            rows.into_iter().map(|row| row.origin).collect()
        };
        // Two readers: other words for a break, topics and a final exam from one only.
        let mut read = proposal(ai, "2026-09-08", "fp");
        read.calendar.breaks = vec![CalendarBreak {
            kind: BreakKind::ReadingWeek,
            span: DateSpan {
                start: date("2026-10-26"),
                end: date("2026-10-30"),
            },
            numbered: false,
            label: "Reading week".into(),
        }];
        read.calendar.final_exam_on = Some(date("2026-12-15"));
        let mut scanned = proposal(scan, "2026-09-08", "fp");
        scanned.calendar.breaks = read.calendar.breaks.clone();
        scanned.calendar.breaks[0].kind = BreakKind::Other;
        scanned.calendar.breaks[0].label = "No classes".into();
        let put =
            |store: &Store, row: &NewCalendarRow| store.insert_calendar_proposal(row, now).unwrap();

        let store = demo_store();
        let (other, id) = (put(&store, &scanned), put(&store, &read));
        store.accept_calendar_proposal(id, None, now).unwrap();
        assert!(waiting(&store).is_empty());
        let settled = store.calendar_row(other).unwrap().unwrap();
        assert_eq!(settled.state, CalendarState::Superseded);
        assert!(
            was_accepted(&store, scan, "fp"),
            "so a sync doesn't offer it again"
        );

        // The dates form doesn't know the first day of exams.
        let mut typed = scanned.calendar.clone();
        typed.exam_period = Some(DateSpan {
            start: date("2026-12-09"),
            end: date("2026-12-21"),
        });
        let store = demo_store();
        put(&store, &scanned);
        put(&store, &read);
        store
            .set_student_calendar(COURSE, Some(&typed), now)
            .unwrap();
        assert!(waiting(&store).is_empty());

        // Anything else is a question still.
        type Change = fn(&mut CourseCalendar);
        let changes: [Change; 7] = [
            |c| c.segments[0].first_class = date("2026-09-09"),
            |c| c.segments[0].last_class = None,
            |c| c.segments[0].first_week_number = 0,
            |c| c.breaks.clear(),
            |c| c.breaks[0].numbered = true,
            |c| c.exam_period = None,
            |c| c.final_exam_on = Some(date("2026-12-16")),
        ];
        for (n, change) in changes.into_iter().enumerate() {
            let store = demo_store();
            let mut different = scanned.clone();
            change(&mut different.calendar);
            let id = put(&store, &read);
            put(&store, &different);
            store.accept_calendar_proposal(id, None, now).unwrap();
            assert_eq!(waiting(&store), [scan], "change {n}");
        }

        // Nor is one settled that takes a doubt away, or that stands on the materials as they
        // are now.
        let doubted = CalendarChecks {
            disagrees_with_notes: true,
            passing: false,
            ..CalendarChecks::default()
        };
        for (checks, passing, left) in [
            (doubted.clone(), true, 1),
            (doubted, false, 0),
            (CalendarChecks::default(), true, 0),
        ] {
            let store = demo_store();
            let id = put(
                &store,
                &NewCalendarRow {
                    checks,
                    ..read.clone()
                },
            );
            let mut again = scanned.clone();
            again.checks.passing = passing;
            put(&store, &again);
            store.accept_calendar_proposal(id, None, now).unwrap();
            assert_eq!(waiting(&store).len(), left);
        }

        // Nor against 0.1's dates, which the student may have changed since or never confirmed.
        let store = demo_store();
        let id = put(&store, &read);
        store.accept_calendar_proposal(id, None, now).unwrap();
        let of_0_1 = "UPDATE course_calendars SET fingerprint = ?2 WHERE id = ?1";
        let changed = store
            .conn
            .execute(of_0_1, params![id, MIGRATED_FINGERPRINT]);
        assert_eq!(changed.unwrap(), 1);
        put(&store, &scanned);
        store.settle_calendar_proposals(COURSE, now).unwrap();
        assert_eq!(waiting(&store), [scan]);
    }

    #[test]
    fn three_superseded_calendars_are_kept_for_undo() {
        let store = demo_store();
        let mut ids = Vec::new();
        for day in 10..16 {
            let calendar = legacy_calendar(date(&format!("2026-09-{day}")), None);
            let row = store
                .set_student_calendar(COURSE, Some(&calendar), at(&format!("2026-09-{day}")))
                .unwrap()
                .unwrap();
            ids.push(row.id);
        }
        let kept: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| store.calendar_row(*id).unwrap().is_some())
            .collect();
        // The one in force and the latest 3 before it.
        assert_eq!(kept, ids[2..]);
    }

    /// The scan's fingerprint says which materials the student has decided about, so it stays
    /// however many dates of their own they save later; a withdrawn one says nothing.
    #[test]
    fn the_scans_last_decided_row_outlives_the_students_saves() {
        let store = demo_store();
        let save = |day: &str| {
            let calendar = legacy_calendar(date(day), None);
            store
                .set_student_calendar(COURSE, Some(&calendar), at(day))
                .unwrap();
        };
        let accepted = |fingerprint: &str| was_accepted(&store, CalendarOrigin::Scan, fingerprint);
        let scan = |fingerprint: &str| {
            let row = proposal(CalendarOrigin::Scan, "2026-09-08", fingerprint);
            store
                .insert_calendar_proposal(&row, at("2026-09-09"))
                .unwrap()
        };
        store
            .accept_calendar_proposal(scan("f-1"), None, at("2026-09-09"))
            .unwrap();
        save("2026-09-10");
        let other = scan("f-2");
        store
            .withdraw_scan_proposal(COURSE, at("2026-09-11"))
            .unwrap();
        assert!(store.calendar_proposals(COURSE).unwrap().is_empty());
        // Its number isn't free while its card may still be on screen.
        assert!(scan("f-3") > other);
        for day in 12..18 {
            save(&format!("2026-09-{day}"));
        }
        assert!(accepted("f-1") && !accepted("f-2"));
    }

    /// A dismissed proposal goes 30 days on, with the run that wrote it, when a proposal is
    /// made or dismissed later (the facade also prunes at each sync).
    #[test]
    fn a_dismissed_ai_proposal_goes_with_its_run_after_thirty_days() {
        let store = demo_store();
        let run = |id: &str| {
            store
                .conn()
                .execute(
                    "INSERT INTO generations (id, feature, course_id, backend, model, status,
                                              created_at, prompt_version)
                     VALUES (?1, 'course_calendar', ?2, 'provider:openai', 'gpt-6-luna',
                             'accepted', '2026-09-20T00:00:00Z', 1)",
                    params![id, COURSE],
                )
                .unwrap();
        };
        let read = |generation: &str, fingerprint: &str| {
            let mut row = proposal(CalendarOrigin::Ai, "2026-09-08", fingerprint);
            row.provenance.as_mut().unwrap().generation_id = Some(generation.into());
            row
        };
        let runs = || -> Vec<String> {
            let mut statement = store
                .conn()
                .prepare("SELECT id FROM generations ORDER BY id")
                .unwrap();
            statement
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap()
        };
        run("g1");
        let first = store
            .insert_calendar_proposal(&read("g1", "f1"), at("2026-09-20"))
            .unwrap();
        store
            .dismiss_calendar_proposal(first, at("2026-09-21"))
            .unwrap();
        // Within 30 days a new proposal leaves the dismissed one and its run.
        run("g2");
        let second = store
            .insert_calendar_proposal(&read("g2", "f2"), at("2026-10-20"))
            .unwrap();
        assert!(store.calendar_row(first).unwrap().is_some());
        assert_eq!(runs(), ["g1", "g2"]);
        // A dismissal after that takes them.
        store
            .dismiss_calendar_proposal(second, at("2026-10-22"))
            .unwrap();
        assert!(store.calendar_row(first).unwrap().is_none());
        assert_eq!(runs(), ["g2"]);
        // And so does a proposal.
        run("g3");
        store
            .insert_calendar_proposal(&read("g3", "f3"), at("2026-11-23"))
            .unwrap();
        assert!(store.calendar_row(second).unwrap().is_none());
        assert_eq!(runs(), ["g3"]);
    }

    #[test]
    fn dismissed_materials_are_remembered_for_thirty_days() {
        let store = demo_store();
        let id = store
            .insert_calendar_proposal(
                &proposal(CalendarOrigin::Scan, "2026-09-08", "f1"),
                at("2026-09-20"),
            )
            .unwrap();
        store
            .dismiss_calendar_proposal(id, at("2026-09-21"))
            .unwrap();
        assert!(store.calendar_proposals(COURSE).unwrap().is_empty());
        let dismissed = || store.calendars_from(COURSE, CalendarOrigin::Scan).unwrap();
        assert_eq!(dismissed().len(), 1);
        assert_eq!(dismissed()[0].state, CalendarState::Dismissed);
        assert_eq!(dismissed()[0].fingerprint, "f1");
        assert!(
            store
                .calendars_from(COURSE, CalendarOrigin::Ai)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            store.dismiss_calendar_proposal(id, at("2026-09-21")),
            Err(crate::Error::NotFound(_))
        ));
        assert_eq!(
            store.prune_dismissed_calendars(at("2026-10-20")).unwrap(),
            0
        );
        assert_eq!(
            store.prune_dismissed_calendars(at("2026-10-22")).unwrap(),
            1
        );
        assert!(dismissed().is_empty());
    }

    fn add_material(store: &Store, id: &str, hash: &str, text: &str) {
        store
            .upsert_material(&crate::model::MaterialUpsert {
                id: id.into(),
                course_id: COURSE.into(),
                module_id: None,
                kind: crate::model::MaterialKind::Syllabus,
                title: "Syllabus".into(),
                url: None,
                local_path: None,
                mime: None,
                published_at: None,
                week_hint: None,
            })
            .unwrap();
        store
            .set_text_state(id, crate::model::TextStatus::Ok, None, Some(hash))
            .unwrap();
        store
            .replace_chunks(
                id,
                &[crate::model::Chunk {
                    material_id: id.into(),
                    ord: 0,
                    locator: None,
                    text: text.into(),
                }],
            )
            .unwrap();
    }

    /// A week that was off when it was read is no news. Another week is, and so is the same week
    /// in another material, or the one with its number in the other half of a year.
    #[test]
    fn only_the_week_that_was_off_when_it_was_read_is_no_news() {
        use crate::calendar::assemble::DateKind;
        use crate::calendar::validate::DateEvidence;

        let rows = |week_2: &str, week_3: &str| {
            format!("Week 2 (September 15): Kiln{week_2}\nWeek 3 (September 22): Glass{week_3}\n")
        };
        let off = " - class cancelled";
        let others = vec![
            ("m1", 3, "2026-09-22"),
            ("m2", 2, "2026-09-15"),
            ("m1", 2, "2027-01-19"),
        ];
        for (known, stale) in [(vec![("m1", 2, "2026-09-15")], false), (others, true)] {
            let store = demo_store();
            add_material(&store, "m1", "h1", &rows("", ""));
            let mut row = proposal(CalendarOrigin::Ai, "2026-09-08", "f1");
            row.dates = [
                (2, "2026-09-15", "Week 2 (September 15)"),
                (3, "2026-09-22", "Week 3 (September 22)"),
            ]
            .map(|(week, day, quote)| ProposedDate {
                kind: DateKind::WeekStart,
                segment: 0,
                date: date(day),
                end: None,
                label: String::new(),
                evidence: vec![DateEvidence {
                    material_id: "m1".into(),
                    title: "Syllabus".into(),
                    locator: None,
                    quote: Some(quote.into()),
                    url: None,
                    derived: false,
                }],
                alternatives: Vec::new(),
                week: Some(week),
                break_kind: None,
                numbered: None,
                from_institution: false,
            })
            .into();
            let known = known.into_iter();
            row.checks.off_when_read = known
                .map(|(id, week, day)| OffWhenRead {
                    material_id: id.into(),
                    week,
                    day: date(day),
                    words: vec![format!("week 2 (september 15): kiln{off}")],
                    plainly: false,
                })
                .collect();
            let id = store
                .insert_calendar_proposal(&row, at("2026-09-20"))
                .unwrap();
            let accepted = store
                .accept_calendar_proposal(id, None, at("2026-09-21"))
                .unwrap();
            let is_stale = |hash: &str, text: &str| {
                add_material(&store, "m1", hash, text);
                store.calendar_staleness(&accepted).unwrap().stale
            };
            assert_eq!(is_stale("h2", &rows(off, "")), stale);
            assert!(is_stale("h3", &rows(" - no class", "")));
            assert!(is_stale("h4", &rows(off, off)));
            // (Nor is a week that these dates have off.)
            let mut accepted = accepted;
            accepted.calendar.breaks = vec![CalendarBreak {
                kind: BreakKind::ReadingWeek,
                span: DateSpan {
                    start: date("2026-09-14"),
                    end: date("2026-09-25"),
                },
                numbered: false,
                label: String::new(),
            }];
            assert!(!store.calendar_staleness(&accepted).unwrap().stale);
        }
    }

    #[test]
    fn a_changed_syllabus_makes_the_calendar_stale_only_when_a_quote_is_gone() {
        use crate::calendar::assemble::DateKind;
        use crate::calendar::validate::DateEvidence;

        let store = demo_store();
        add_material(
            &store,
            "m1",
            "h1",
            "Welcome. Classes begin September 8, 2026.",
        );
        let mut row = proposal(CalendarOrigin::Scan, "2026-09-08", "f1");
        row.dates = vec![ProposedDate {
            kind: DateKind::FirstClass,
            segment: 0,
            date: date("2026-09-08"),
            end: None,
            label: String::new(),
            evidence: vec![DateEvidence {
                material_id: "m1".into(),
                title: "Syllabus".into(),
                locator: None,
                quote: Some("Classes begin September 8, 2026.".into()),
                url: None,
                derived: false,
            }],
            alternatives: Vec::new(),
            week: None,
            break_kind: None,
            numbered: None,
            from_institution: false,
        }];
        let id = store
            .insert_calendar_proposal(&row, at("2026-09-20"))
            .unwrap();
        let accepted = store
            .accept_calendar_proposal(id, None, at("2026-09-21"))
            .unwrap();
        assert_eq!(
            store.calendar_staleness(&accepted).unwrap(),
            Staleness::default()
        );

        // The syllabus is edited but still says it: "updated, dates unchanged".
        add_material(
            &store,
            "m1",
            "h2",
            "Welcome back! Classes begin September 8, 2026.",
        );
        let staleness = store.calendar_staleness(&accepted).unwrap();
        assert_eq!(
            (staleness.stale, staleness.changed_materials),
            (false, vec!["m1".to_string()])
        );
        assert!(staleness.lost_quotes_in.is_empty());
        // The words are gone: stale (the calendar stays in force).
        add_material(
            &store,
            "m1",
            "h3",
            "Welcome back! Classes begin September 9, 2026.",
        );
        let staleness = store.calendar_staleness(&accepted).unwrap();
        assert!(staleness.stale);
        let title = store.get_material("m1").unwrap().unwrap().title;
        assert_eq!(staleness.lost_quotes_in, [title]);
        assert!(store.calendar_in_doubt(COURSE).unwrap());

        // In a course folder that can't be found there are no materials at all, which says
        // nothing about the syllabus: nothing is in doubt, nor in a copy or a removal's record.
        store
            .upsert_source(&SourceRecord {
                id: "folder:demo".into(),
                kind: SourceKind::Folder,
                label: "Courses".into(),
                config: json!({}),
                last_synced_at: None,
                last_error: None,
                last_error_kind: None,
            })
            .unwrap();
        for (missing, stale) in [(true, false), (false, true)] {
            store
                .conn
                .execute(
                    "UPDATE courses SET source_id = 'folder:demo', enrollment_active = ?1",
                    [!missing],
                )
                .unwrap();
            assert_eq!(store.calendar_staleness(&accepted).unwrap().stale, stale);
            assert_eq!(store.calendar_in_doubt(COURSE).unwrap(), stale);
        }
        // So are they when the material is: it is named as it was quoted.
        store.prune_materials(COURSE, &[]).unwrap();
        let staleness = store.calendar_staleness(&accepted).unwrap();
        assert!(staleness.stale);
        assert_eq!(staleness.lost_quotes_in, ["Syllabus"]);

        // The student's own dates carry no quotes and never go stale.
        let user = store
            .set_student_calendar(COURSE, Some(&accepted.calendar), at("2026-09-22"))
            .unwrap()
            .unwrap();
        assert_eq!(
            store.calendar_staleness(&user).unwrap(),
            Staleness::default()
        );
    }

    /// The question (b) reminder of earlier builds: what they stored about it is ignored.
    #[test]
    fn a_proposal_stored_with_the_old_sharing_reminder_reads_back() {
        let store = demo_store();
        let row = proposal(CalendarOrigin::Ai, "2026-09-08", "print-1");
        let id = store
            .insert_calendar_proposal(&row, at("2026-09-21"))
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE course_calendars
                 SET checks_json = json_set(checks_json, '$.sharing_reminder', json('true'))",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO reminders_shown (id, shown_at) VALUES (?1, ?2)",
                params![
                    format!("material_sharing:{COURSE}"),
                    ts_text(at("2026-09-21"))
                ],
            )
            .unwrap();
        let stored = store.calendar_row(id).unwrap().unwrap();
        assert_eq!(stored.checks, row.checks);
        assert_eq!(
            store.get_course(COURSE).unwrap().unwrap().material_sharing,
            crate::ai::MaterialSharing::Unanswered,
            "a reminder shown is no answer"
        );
    }

    #[test]
    fn a_legacy_row_from_the_v4_migration_reads_back() {
        let store = demo_store();
        store
            .conn
            .execute(
                "INSERT INTO course_calendars
                     (course_id, origin, state, calendar_json, evidence_json, checks_json,
                      manifest_json, fingerprint, created_at, decided_at)
                 VALUES (?1, 'legacy', 'accepted', ?2, '[]', '{}', '[]', 'legacy', ?3, ?3)",
                params![
                    COURSE,
                    json(&legacy_calendar(date("2026-09-08"), None)),
                    ts_text(at("2026-09-01"))
                ],
            )
            .unwrap();
        let row = store.accepted_calendar(COURSE).unwrap().unwrap();
        assert_eq!(row.origin, CalendarOrigin::Legacy);
        assert_eq!(row.checks, CalendarChecks::default());
        assert!(row.provenance.is_none() && row.dates.is_empty());
    }
}
