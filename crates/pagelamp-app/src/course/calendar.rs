//! The course calendar in the facade (docs/design/v0.3-course-calendar.md §4, §7): the calendar
//! in force, proposals, candidate materials and reading the syllabus with AI.
//!
//! - Proposals and the calendar in force live in `course_calendars` (schema v4). A proposal
//!   changes nothing until the student accepts it; accepting or the dates form puts one
//!   calendar in force and mirrors it into the student's term dates for older readers.
//! - Readers: the deterministic scan (no model) and "Read the syllabus with AI": gated like
//!   every model run (`ai_gate::calendar_context`, question (b), the disclosure, the budget or
//!   weekly cap), run on the chosen backend, checked against the course's own text and stored
//!   as a proposal with its AI label. A cloud model reads a course only once the student
//!   answered question (b) with "allowed" (D37); what would be sent is listed before that
//!   (`CourseCalendarView::candidates`).
//! - The student can download chosen Canvas files (D46), e.g. a syllabus candidate that isn't
//!   downloaded yet.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use chrono::Utc;
use pagelamp_core::ai::{AiFeature, BlockReason, Destination, ModelErrorKind};
use pagelamp_core::ai_gate::{
    ContextManifest, GateError, GatedContext, assemble, calendar_context, course_block, text_block,
};
use pagelamp_core::calendar::CourseCalendar;
use pagelamp_core::calendar::answered::{
    SaidBefore, Since, as_the_materials_write, counts_other_weeks, has_all_of, is_part_of,
    is_the_same_proposal, names_another_day, quoted_materials, said_before, says_a_day_again,
    says_no_exam_first, told_no_exam,
};
use pagelamp_core::calendar::assemble::{
    Assembled, CalendarChange, ChangeCode, CurrentCalendar, DateKind, ProposedDate, outcome_of,
};
use pagelamp_core::calendar::candidates::{
    CalendarCandidate, CandidateSignals, ScoredCandidate, content_key, course_candidates,
    course_sources, dated_part_ids,
};
use pagelamp_core::calendar::extraction::CalendarExtraction;
use pagelamp_core::calendar::proposal::{AcceptedCalendar, CalendarProposal, asks_final_exam};
use pagelamp_core::calendar::reading::{ReadingInputs, reading_inputs};
use pagelamp_core::model::{
    AiLabel, CalendarOrigin, Course, CourseGroup, CoursePhase, CourseTimeline, Material, TextStatus,
};
use pagelamp_core::store::{
    CalendarChecks, CalendarProvenance, CalendarRow, CalendarState, GenerationRecord,
    GenerationStatus, MIGRATED_FINGERPRINT, NewCalendarRow, Staleness, Store,
};
use pagelamp_core::term::CalendarStatus;
use pagelamp_core::views::{self, AsOf};
use pagelamp_llm::{MaySend, OutputSpec};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::dates::CourseDatesInput;
use crate::ai::prompts::{COURSE_CALENDAR, PROMPT_VERSION};
use crate::ai::run::{RunBackend, RunRequest};
use crate::ai::{GenEvent, GenStage, backend_key, calendar_budget, feature_choice, request_shape};
use crate::{App, AppError, AppErrorKind, Result, SourceSyncResult, SyncEvent};

/// `SyllabusOffer::reason_code` for a course without a calendar in force.
pub const OFFER_NO_CALENDAR: &str = "no_calendar";

/// Everything the Timeline tab shows about a course's calendar.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct CourseCalendarView {
    pub course_id: String,
    /// The calendar in force, if the student accepted or typed one.
    pub accepted: Option<AcceptedCalendar>,
    /// Pending proposals, at most one per origin.
    pub proposals: Vec<CalendarProposal>,
    pub status: CalendarStatus,
    /// The materials a reading would use, and why: read first, then by score; every material an
    /// AI reading sends text of is here.
    pub candidates: Vec<CalendarCandidate>,
    /// Why AI reading can't run for this course now.
    pub blocked: Option<BlockReason>,
    /// What the student added and removed can't be read: every candidate counts as removed, so
    /// neither the scan nor the AI reads any until they pick again. `blocked` may name another
    /// reason that comes first (no model, the course's AI policy).
    pub sources_unreadable: bool,
}

/// A course "Read syllabi for N courses" would read (the facade decides which).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SyllabusOffer {
    pub course_id: String,
    /// Why it is offered: `no_calendar`.
    pub reason_code: String,
    /// How many candidate materials it has (without the `dated_parts` ones).
    pub candidates: u32,
    /// Some candidate has text to read.
    pub has_text: bool,
}

/// Options of an AI reading run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReadCalendarOptions {
    /// The student chose to go over the monthly budget for this run.
    pub override_budget: bool,
}

/// How one course of "Read syllabi for N courses" ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CalendarRunOutcome {
    pub course_id: String,
    /// The proposal the run made; `None` when it was blocked, failed, stopped or found no dates.
    pub proposal_id: Option<i64>,
    /// Its materials show every date, and nothing is left to choose
    /// (`CalendarProposal::passing`): it can be ticked in the list, once the student has compared
    /// its dates with the outline.
    pub passing: bool,
    /// The gate stopped this course (each course is gated on its own).
    pub blocked: Option<BlockReason>,
    /// The run failed, or was stopped (`cancelled`); `busy`: another run was reading this
    /// course's syllabus already, so it wasn't read twice.
    pub error: Option<AppErrorKind>,
    /// Why the model call failed (error `model`).
    #[serde(default)]
    pub model_error: Option<ModelErrorKind>,
    /// How long the provider asked to wait before trying again.
    #[serde(default)]
    pub retry_after_secs: Option<u32>,
    /// Nothing was sent for this course: the batch ended before it, at a failure that every
    /// further course would have met (a refused key, no credit, no connection).
    #[serde(default)]
    pub not_tried: bool,
}

impl CalendarRunOutcome {
    fn new(course_id: &str) -> Self {
        CalendarRunOutcome {
            course_id: course_id.to_string(),
            proposal_id: None,
            passing: false,
            blocked: None,
            error: None,
            model_error: None,
            retry_after_secs: None,
            not_tried: false,
        }
    }
}

/// What accepting a proposal with the student's answers would put in force; nothing is stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProposalPreview {
    pub calendar: CourseCalendar,
    /// Today's week once accepted.
    pub resulting_week_today: Option<u32>,
    pub resulting_phase: CoursePhase,
    /// What accepting would change compared with the calendar in force.
    pub changes: Vec<CalendarChange>,
}

/// Progress of `read_course_calendars`: one course after another, each with its `GenEvent`s.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CalendarBatchEvent {
    CourseStarted {
        course_id: String,
        /// 0-based.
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

impl App {
    /// The calendar in force, pending proposals, the candidates and why AI reading can't run.
    /// Hidden courses are addressable.
    pub fn course_calendar(&self, course: &str) -> Result<CourseCalendarView> {
        let store = self.read_store()?;
        let course = store.resolve_course_with(course, true)?;
        self.calendar_view(&store, &course, AsOf::now_local())
    }

    /// The materials a syllabus reading would use, why, and whether each has text (§7.1).
    pub fn calendar_candidates(&self, course: &str) -> Result<Vec<CalendarCandidate>> {
        let store = self.read_store()?;
        let course = store.resolve_course_with(course, true)?;
        Ok(sources_of(&store, &course, AsOf::now_local())?
            .into_iter()
            .map(|c| c.candidate)
            .collect())
    }

    /// The student's add (`include`) and remove (`exclude`) of candidate materials; a material
    /// in neither list keeps its earlier choice. Ids must be the course's materials. Removing
    /// one stops this app's syllabus readings of the course (`stop_calendar_readings`).
    /// Including a removed `dated_parts` material takes the removal back (its dated parts are
    /// read again, whether or not the list shows it at this moment); any other is added whole.
    pub fn set_calendar_sources(
        &self,
        course: &str,
        include: Vec<String>,
        exclude: Vec<String>,
    ) -> Result<Vec<CalendarCandidate>> {
        let store = self.write_store()?;
        let course = store.resolve_course_with(course, true)?;
        let own: BTreeMap<String, Material> = store
            .list_materials(&course.id)?
            .into_iter()
            .map(|m| (m.id.clone(), m))
            .collect();
        if let Some(stray) = include
            .iter()
            .chain(&exclude)
            .find(|id| !own.contains_key(*id))
        {
            return Err(AppError::new(
                AppErrorKind::Invalid,
                format!("{stray} is not a material of {}.", course.display_name()),
            ));
        }
        // Read, changed and written in one go: another change made meanwhile isn't lost.
        let at = AsOf::now_local();
        let removed = store.in_transaction(|store| {
            let signals = store.calendar_signals(&course.id)?;
            let mut choices: BTreeMap<String, bool> = if signals.choices_unreadable {
                // Listed as all removed: they stay so, but for what the student picks now.
                own.keys().map(|id| (id.clone(), false)).collect()
            } else {
                signals.choices.clone()
            };
            let taken_back = |id: &String| signals.choice_of(&own[id]) == Some(false);
            let dated_parts: BTreeSet<String> = if include.iter().any(taken_back) {
                dated_part_ids(store, &course, at, &signals)?
            } else {
                BTreeSet::new()
            };
            for id in include {
                if let Some(hash) = own[&id].content_hash.as_deref() {
                    choices.remove(&content_key(hash));
                }
                if taken_back(&id) && dated_parts.contains(&id) {
                    choices.remove(&id);
                } else {
                    choices.insert(id, true);
                }
            }
            let mut removed = false;
            for id in exclude {
                removed |= choices.insert(id, false) != Some(false);
            }
            store.set_calendar_sources(&course.id, &choices)?;
            Ok(removed)
        })?;
        if removed {
            self.stop_calendar_readings(&course.id);
        }
        Ok(sources_of(&store, &course, at)?
            .into_iter()
            .map(|c| c.candidate)
            .collect())
    }

    /// Download the chosen files only (it counts as viewing them in Canvas; D46), e.g. the
    /// syllabus candidates marked downloadable. Refused (`Invalid`) where no candidate is: a
    /// hidden course, or one that is over or inactive. Holds the sync lock like any sync.
    pub async fn download_material_files(
        &self,
        course: &str,
        material_ids: Vec<String>,
        on_event: impl Fn(SyncEvent) + Send + Sync,
    ) -> Result<SourceSyncResult> {
        self.download_chosen_files(course, material_ids, on_event)
            .await
    }

    /// The deterministic syllabus scan (no model, §7.2): a proposal from the candidates' own
    /// words, or `None` when they state no first day of classes or the student dismissed a scan
    /// of the same materials.
    pub fn scan_course_calendar(&self, course: &str) -> Result<Option<CalendarProposal>> {
        let store = self.write_store()?;
        let course = store.resolve_course_with(course, true)?;
        scan_course(&store, &course, AsOf::now_local(), false)
    }

    /// S10: after a sync, scan the source's courses (hidden and withheld ones too: the scan
    /// sends nothing anywhere) and propose what changed. Problems never fail the sync, and those
    /// of one course leave the others alone.
    pub(crate) fn scan_after_sync(&self, source_id: &str) {
        let result = (|| -> Result<(usize, usize)> {
            let store = self.write_store()?;
            let at = AsOf::now_local();
            let mut courses = store.list_courses(true)?;
            courses.retain(|course| course.source_id == source_id);
            Ok(scan_each(&courses, |course| {
                // (The text of an earlier version's reader: `read_again`.)
                if store.course_waits(&course.id)? {
                    return Ok(false);
                }
                Ok(scan_course(&store, course, at, true)?.is_some())
            }))
        })();
        match result {
            Ok((proposed, failed)) => tracing::info!(
                target: "pagelamp::calendar",
                "scan after sync: {proposed} proposal(s), {failed} course(s) failed"
            ),
            Err(err) => tracing::warn!(
                target: "pagelamp::calendar",
                "scan after sync failed: {:?}",
                err.kind
            ),
        }
    }

    /// What waits for the student about each of `course_ids` (hidden and withheld courses too) is
    /// checked again, on this computer and without a model: after a calendar feed's read changed
    /// their entries, since a look for their dates before had the old ones; and after a sync read
    /// their text again, which they waited for (`read_again`: they aren't checked while they wait,
    /// as their text is an older reader's). A waiting proposal of the scan is the scan's again
    /// (`scan_course`); one of a reading by AI is assembled again from its stored answer with the
    /// course's materials and entries as they are now, and gets the checks that gives while its
    /// dates stay the same (`assemble_again`). A proposal whose answer is gone stays as it is, and
    /// so do the cards the student answered. Problems never fail the sync, and those of one course
    /// leave the others alone.
    pub(crate) fn check_waiting_again(&self, course_ids: &BTreeSet<String>) {
        if course_ids.is_empty() {
            return;
        }
        let result = (|| -> Result<(usize, usize)> {
            let store = self.write_store()?;
            let at = AsOf::now_local();
            let mut courses = store.list_courses(true)?;
            courses.retain(|course| course_ids.contains(&course.id));
            Ok(scan_each(&courses, |course| {
                // (The text of an earlier version's reader: `read_again`.)
                if store.course_waits(&course.id)? {
                    return Ok(false);
                }
                let waiting = |origin| -> Result<Vec<CalendarRow>> {
                    let mut rows = store.calendars_from(&course.id, origin)?;
                    rows.retain(|row| row.state == CalendarState::Proposed);
                    Ok(rows)
                };
                let mut changed = false;
                if !waiting(CalendarOrigin::Scan)?.is_empty() {
                    changed |= scan_course(&store, course, at, true)?.is_some();
                }
                for row in waiting(CalendarOrigin::Ai)? {
                    changed |= assemble_again(&store, course, &row, at)?;
                }
                Ok(changed)
            }))
        })();
        match result {
            Ok((changed, failed)) => tracing::info!(
                target: "pagelamp::calendar",
                "check of what waits: {changed} course(s) changed, {failed} failed"
            ),
            Err(err) => tracing::warn!(
                target: "pagelamp::calendar",
                "check of what waits failed: {:?}",
                err.kind
            ),
        }
    }

    /// The course dates form: `Some` puts the student's own calendar in force (the week
    /// numbering is computed here), `None` clears it and the student's term dates ("Undo").
    /// Either way the course's dates are no longer ones copied from another course. The day of
    /// the final exam in force stays, unless the dates say another one or that there is none.
    pub fn set_course_dates(
        &self,
        course: &str,
        dates: Option<CourseDatesInput>,
    ) -> Result<CourseCalendarView> {
        let store = self.write_store()?;
        let course = store.resolve_course_with(course, true)?;
        let says_exam = dates.as_ref().is_none_or(CourseDatesInput::says_final_exam);
        let calendar = match dates {
            Some(dates) if !says_exam => {
                let in_force = store.accepted_calendar(&course.id)?;
                let exam = in_force.and_then(|row| row.calendar.final_exam_on);
                Some(dates.or_final_exam(exam).to_calendar()?)
            }
            dates => dates.map(|dates| dates.to_calendar()).transpose()?,
        };
        store.in_transaction(|store| {
            match calendar.as_ref().filter(|_| !says_exam) {
                Some(dates) => store.confirm_student_calendar(&course.id, dates, Utc::now())?,
                None => store.set_student_calendar(&course.id, calendar.as_ref(), Utc::now())?,
            };
            super::session::forget_copied(store, &course.id)?;
            super::set_dates_confirmed(store, &course.id, calendar.is_some())
        })?;
        self.calendar_view(&store, &course, AsOf::now_local())
    }

    /// "These dates are right": the calendar in force, as it is, becomes the student's own, so
    /// its weeks no longer count as an estimate (`AcceptedCalendar::in_doubt`), and the timeline
    /// no longer says that its breaks aren't known. Any other stays as it is; `NotFound` without
    /// one.
    pub fn confirm_course_calendar(&self, course: &str) -> Result<CourseCalendarView> {
        let store = self.write_store()?;
        let course = store.resolve_course_with(course, true)?;
        let Some(row) = store.accepted_calendar(&course.id)? else {
            return Err(AppError::new(
                AppErrorKind::NotFound,
                format!("{} has no calendar to confirm.", course.display_name()),
            ));
        };
        let in_doubt = row.in_doubt(&store.calendar_staleness(&row)?);
        if in_doubt || views::calendar_may_miss_a_break(&store, &course, AsOf::now_local())? {
            store.in_transaction(|store| {
                store.confirm_student_calendar(&course.id, &row.calendar, Utc::now())?;
                super::session::forget_copied(store, &course.id)?;
                super::set_dates_confirmed(store, &course.id, true)
            })?;
        }
        self.calendar_view(&store, &course, AsOf::now_local())
    }

    /// Accept a proposal, optionally with the student's answers to its questions (as the dates
    /// form; the proposal's own dates are the same as none, and a last class it doesn't have may
    /// stay open). What its materials don't show stays in doubt. The calendar in force becomes
    /// superseded, and the course's dates are no longer ones copied from another course.
    /// `Invalid` without an answer to which day the final exam is on, if it asks that
    /// (`CalendarProposal::asks_final_exam`).
    pub fn accept_calendar_proposal(
        &self,
        proposal_id: i64,
        edits: Option<CourseDatesInput>,
    ) -> Result<CourseCalendarView> {
        self.accept(proposal_id, edits, false)
    }

    /// Accept a proposal with the dates the student saved in the form it fills in, changed or
    /// not: they are the student's own, so nothing about them is in doubt.
    pub fn save_proposal_dates(
        &self,
        proposal_id: i64,
        dates: CourseDatesInput,
    ) -> Result<CourseCalendarView> {
        self.accept(proposal_id, Some(dates), true)
    }

    fn accept(
        &self,
        proposal_id: i64,
        edits: Option<CourseDatesInput>,
        own: bool,
    ) -> Result<CourseCalendarView> {
        let store = self.write_store()?;
        let row = pending(&store, proposal_id)?;
        let says_final_exam = edits
            .as_ref()
            .is_some_and(CourseDatesInput::says_final_exam);
        if asks_final_exam(&row.dates) && !says_final_exam {
            return Err(AppError::new(
                AppErrorKind::Invalid,
                "Choose the day of the final exam first: the materials give more than one.",
            ));
        }
        let mut edited = chosen(&row, edits)?.map(|calendar| (calendar, row.dates.clone()));
        // Words that are gone already say nothing against dates that are the student's own, nor do
        // those that the course has under another id.
        let in_force = CalendarRow {
            state: CalendarState::Accepted,
            ..row.clone()
        };
        if own && store.calendar_staleness(&in_force)?.stale {
            let calendar = edited.map_or_else(|| row.calendar.clone(), |(calendar, _)| calendar);
            edited = Some((calendar, Vec::new()));
        }
        let accepted = store.in_transaction(|store| {
            if own || edited.is_some() {
                let mut checks = CalendarChecks {
                    saved: true,
                    ..row.checks.clone()
                };
                if own {
                    checks.not_shown.clear();
                    checks.disagrees_with_notes = false;
                }
                store.set_calendar_checks(proposal_id, &checks)?;
            }
            let accepted = store.accept_calendar_proposal(proposal_id, edited, Utc::now())?;
            super::session::forget_copied(store, &accepted.course_id)?;
            super::set_dates_confirmed(store, &accepted.course_id, true)?;
            Ok(accepted)
        })?;
        let course = store.resolve_course_with(&accepted.course_id, true)?;
        self.calendar_view(&store, &course, AsOf::now_local())
    }

    /// What accepting proposal `proposal_id` with these answers to its questions would put in
    /// force: the calendar, today's week and what changes. Nothing is stored. `Invalid` as
    /// accepting them would be.
    pub fn preview_calendar_proposal(
        &self,
        proposal_id: i64,
        edits: Option<CourseDatesInput>,
    ) -> Result<ProposalPreview> {
        let store = self.read_store()?;
        let row = pending(&store, proposal_id)?;
        let course = store.resolve_course_with(&row.course_id, true)?;
        let says_final_exam = edits
            .as_ref()
            .is_some_and(CourseDatesInput::says_final_exam);
        let calendar = chosen(&row, edits)?.unwrap_or(row.calendar);
        let at = AsOf::now_local();
        let (timeline, full_year) = views::course_timeline_and_length(&store, &course, at)?;
        let in_force = store.accepted_calendar(&course.id)?;
        let current = current_calendar(in_force.as_ref(), &timeline);
        let outcome = outcome_of(&calendar, &current, at.today, full_year);
        Ok(ProposalPreview {
            calendar,
            resulting_week_today: outcome.resulting_week_today,
            resulting_phase: outcome.resulting_phase,
            changes: match says_final_exam {
                true => outcome.changes,
                false => without_open_exam(outcome.changes, &row.dates),
            },
        })
    }

    /// Accept the proposals the student ticked after comparing them with their outlines. Only
    /// ones whose materials show every date (`CalendarProposal::passing`) can be ticked:
    /// `Invalid` (accepting none) if one of them isn't passing, or isn't any more.
    pub fn accept_passing_proposals(
        &self,
        proposal_ids: Vec<i64>,
    ) -> Result<Vec<CourseCalendarView>> {
        {
            let store = self.read_store()?;
            for id in &proposal_ids {
                let row = pending(&store, *id)?;
                if !row.checks.passing || store.calendar_staleness(&row)?.stale {
                    return Err(AppError::new(
                        AppErrorKind::Invalid,
                        "This proposal has to be compared with the outline first.",
                    ));
                }
            }
        }
        proposal_ids
            .into_iter()
            .map(|id| self.accept_calendar_proposal(id, None))
            .collect()
    }

    /// Dismiss a proposal: the same materials aren't proposed again for 30 days.
    pub fn dismiss_calendar_proposal(&self, proposal_id: i64) -> Result<()> {
        let store = self.write_store()?;
        pending(&store, proposal_id)?;
        Ok(store.dismiss_calendar_proposal(proposal_id, Utc::now())?)
    }

    /// The courses "Read syllabi for N courses" would read: current, upcoming or unknown
    /// courses, not hidden, without dates the student confirmed (a calendar in force, or term
    /// dates of their own), whose materials AI may read and that have a candidate to read. One
    /// whose AI proposal waits for the student has been read: the Timeline tab reads it again.
    /// One whose words are gone from the materials doesn't count.
    /// Model setup doesn't matter here (the button then says "Set up AI to read syllabi"). Empty
    /// while "Not now" covers every one of them (`snooze_calendar_offers`); a course offered later
    /// brings all of them back. The Courses page and `startup_tasks().calendar_offers` show the
    /// same offers.
    pub fn syllabus_reading_offers(&self) -> Result<Vec<SyllabusOffer>> {
        self.unsnoozed_calendar_offers()
    }

    /// Every offer, snoozed or not (what "Not now" records).
    pub(crate) fn all_syllabus_reading_offers(&self) -> Result<Vec<SyllabusOffer>> {
        let store = self.read_store()?;
        let at = AsOf::now_local();
        let mut offers = Vec::new();
        for summary in views::list_courses(&store, false, at)? {
            let course = &summary.course;
            let without_calendar = matches!(
                summary.timeline.calendar,
                CalendarStatus::NoCalendar | CalendarStatus::Proposed
            );
            if summary.lifecycle.group == CourseGroup::Past
                || !without_calendar
                || !course.ai_materials().is_readable()
            {
                continue;
            }
            let term = store.course_term_data(&course.id)?;
            if term.is_some_and(|term| term.user_term_start.is_some()) {
                continue;
            }
            let signals = store.calendar_signals(&course.id)?;
            let mut read = false;
            for row in store.calendar_proposals(&course.id)? {
                read |= row.origin == CalendarOrigin::Ai
                    && (!store.calendar_staleness(&row)?.stale
                        || quotes_unreadable(&store, &signals, &row)?);
            }
            if read {
                continue;
            }
            let candidates = course_candidates(&store, course, at, &signals)?;
            if !candidates.iter().any(|c| c.candidate.included) {
                continue;
            }
            offers.push(SyllabusOffer {
                course_id: course.id.clone(),
                reason_code: OFFER_NO_CALENDAR.to_string(),
                candidates: u32::try_from(candidates.len()).unwrap_or(u32::MAX),
                has_text: candidates.iter().any(|c| c.candidate.has_text),
            });
        }
        Ok(offers)
    }

    /// "Read the syllabus with AI" (§7.3): gated like every model run, then read, checked
    /// against the course's own text (§7.5) and stored as a proposal that changes nothing
    /// until the student accepts it.
    pub async fn read_course_calendar(
        &self,
        course: &str,
        generation_id: &str,
        options: ReadCalendarOptions,
        on_event: impl Fn(GenEvent) + Send + Sync,
    ) -> Result<CalendarProposal> {
        let result = self
            .read_one_calendar(course, generation_id, options, None, &on_event)
            .await;
        on_event(GenEvent::Finished { ok: result.is_ok() });
        result
    }

    /// "Read syllabi for N courses": one course after another, each gated on its own. Stopping
    /// the batch (`cancel_generation(batch_id)`) stops the course being read and the rest; a
    /// change to one course's settings or sources stops that course's reading only. A course
    /// that another run is reading ends as `busy`. At a failure that the next course would meet
    /// as well the batch ends: the rest are `not_tried`.
    pub async fn read_course_calendars(
        &self,
        courses: Vec<String>,
        batch_id: &str,
        options: ReadCalendarOptions,
        on_event: impl Fn(CalendarBatchEvent) + Send + Sync,
    ) -> Result<Vec<CalendarRunOutcome>> {
        let resolved = {
            let store = self.read_store()?;
            let mut resolved: Vec<Course> = Vec::with_capacity(courses.len());
            for course in &courses {
                let course = store.resolve_course_with(course, true)?;
                // Named twice, it is read once.
                if !resolved.iter().any(|other| other.id == course.id) {
                    resolved.push(course);
                }
            }
            resolved
        };
        let (_batch, batch_cancel) = self.register_run(batch_id, None)?;
        let ids: Vec<&str> = resolved.iter().map(|course| course.id.as_str()).collect();
        let taken = self.state.runs.claim_calendars(batch_id, &ids);
        let total = u32::try_from(resolved.len()).unwrap_or(u32::MAX);
        let mut outcomes = Vec::with_capacity(resolved.len());
        let mut stumbled = false;
        for (index, course) in resolved.iter().enumerate() {
            if batch_cancel.is_cancelled() {
                break;
            }
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            on_event(CalendarBatchEvent::CourseStarted {
                course_id: course.id.clone(),
                index,
                total,
            });
            let generation_id = format!("{batch_id}-{index}");
            let forward = |event: GenEvent| {
                on_event(CalendarBatchEvent::Gen {
                    course_id: course.id.clone(),
                    event,
                })
            };
            let result = if taken.contains(&course.id) {
                Err(already_read())
            } else {
                self.read_one_calendar(
                    &course.id,
                    &generation_id,
                    options,
                    Some(&batch_cancel),
                    &forward,
                )
                .await
            };
            self.state.runs.release_calendar(batch_id, &course.id);
            forward(GenEvent::Finished { ok: result.is_ok() });
            let new = CalendarRunOutcome::new(&course.id);
            let outcome = match result {
                Ok(proposal) => CalendarRunOutcome {
                    proposal_id: Some(proposal.id),
                    passing: proposal.passing,
                    ..new
                },
                Err(err) => CalendarRunOutcome {
                    blocked: err.blocked,
                    error: (err.kind != AppErrorKind::Blocked).then_some(err.kind),
                    model_error: err.model_error,
                    retry_after_secs: err.retry_after_secs,
                    ..new
                },
            };
            on_event(CalendarBatchEvent::CourseFinished {
                outcome: outcome.clone(),
            });
            let failure = match outcome.model_error {
                Some(kind) => Some(batch_failure(kind)),
                // The keychain, say: once may be this course, twice is the computer.
                None => {
                    (outcome.error == Some(AppErrorKind::Internal)).then_some(BatchFailure::Service)
                }
            };
            outcomes.push(outcome);
            match failure {
                Some(BatchFailure::EveryCourse) => break,
                Some(BatchFailure::Service) if stumbled => break,
                Some(BatchFailure::Service) => stumbled = true,
                // The service answered.
                Some(BatchFailure::ThisCourse) => stumbled = false,
                None => stumbled &= outcomes.last().is_some_and(|o| o.proposal_id.is_none()),
            }
        }
        if !batch_cancel.is_cancelled() {
            for course in &resolved[outcomes.len()..] {
                outcomes.push(CalendarRunOutcome {
                    not_tried: true,
                    ..CalendarRunOutcome::new(&course.id)
                });
            }
        }
        Ok(outcomes)
    }

    /// Stop a running generation or batch by its id; it ends with `cancelled`. Unknown or
    /// finished ids are fine (nothing to stop).
    pub fn cancel_generation(&self, generation_id: &str) -> Result<()> {
        self.cancel_run(generation_id);
        Ok(())
    }

    /// One syllabus reading (see `read_course_calendar`); `parent`: the batch it belongs to.
    async fn read_one_calendar(
        &self,
        course: &str,
        generation_id: &str,
        options: ReadCalendarOptions,
        parent: Option<&pagelamp_llm::CancellationToken>,
        on_event: &(dyn Fn(GenEvent) + Send + Sync),
    ) -> Result<CalendarProposal> {
        // Registered until the proposal is stored: an update waits for the whole reading.
        let (_run, cancel) = self.register_run(generation_id, parent)?;
        on_event(GenEvent::Stage {
            stage: GenStage::BuildingContext,
        });
        let at = AsOf::now_local();
        // Everything read before the model call; the store isn't held across it.
        let (course, choice, backend) = {
            let store = self.read_store()?;
            let course = store.resolve_course_with(course, true)?;
            // A batch took its courses when it began.
            if parent.is_none() {
                let runs = &self.state.runs;
                if !runs
                    .claim_calendars(generation_id, &[&course.id])
                    .is_empty()
                {
                    return Err(already_read());
                }
            }
            // From here a change to the course's AI settings stops this reading; the gate
            // reads them again after that, so no change slips between the two.
            self.run_reads_course(generation_id, &course.id, None);
            // Likewise the materials the student picked, read further down.
            self.state.runs.reads_calendar_sources(generation_id);
            let course = store.resolve_course_with(&course.id, true)?;
            // The gate's order (`reading_block`): the course and what there is to read before
            // the model.
            if let Some(reason) = unreadable(&store, &course, &sources_of(&store, &course, at)?)? {
                return Err(blocked(reason));
            }
            let Some(choice) = feature_choice(&store, AiFeature::CourseCalendar)? else {
                return Err(blocked(BlockReason::NoModelChosen));
            };
            if let Some(reason) = self.backend_block(&choice) {
                return Err(blocked(reason));
            }
            let backend = RunBackend::of(&store, &choice.backend)?;
            (course, choice, backend)
        };
        // Where the model runs, decided by this run now (a model server here is asked for its
        // list), never an estimate's answer; question (b) is checked against it below.
        let destination = self.run_destination(&choice, &cancel).await?;
        let (profile, _) = self.estimate_profile(&choice)?;
        let (course, choice, destination, context, prompt, inputs, by_handle) = {
            let store = self.read_store()?;
            // Before calendar_context reads question (b) (`stop_course_runs`, cloud only).
            self.run_reads_course(generation_id, &course.id, Some(destination));
            let signals = store.calendar_signals(&course.id)?;
            let context = match calendar_context(
                &store,
                &course.id,
                at,
                destination,
                calendar_budget(destination),
                &signals,
            ) {
                Ok(context) => context,
                Err(GateError::Blocked(reason)) => return Err(blocked(reason)),
                Err(GateError::Store(err)) => return Err(err.into()),
            };
            let (prompt, output, max_output) = request_shape(
                AiFeature::CourseCalendar,
                &context,
                &profile,
                &choice.model,
                destination,
            );
            if let Some(reason) = self.run_blocks(
                &store,
                &choice,
                destination,
                &prompt,
                &output,
                max_output,
                options.override_budget,
            )? {
                return Err(blocked(reason));
            }
            let inputs = reading_inputs(&store, &course, at, &signals)?;
            let by_handle = inputs.sources_by_handle(&store, &context)?;
            (
                course,
                choice,
                destination,
                context,
                prompt,
                inputs,
                by_handle,
            )
        };
        let (_, output, max_output) = request_shape(
            AiFeature::CourseCalendar,
            &context,
            &profile,
            &choice.model,
            destination,
        );
        let may_send: MaySend = {
            let (app, course_id) = (self.clone(), course.id.clone());
            let (backend, manifest) = (backend.clone(), context.manifest().clone());
            Arc::new(move || {
                app.may_still_send(&course_id, &backend, destination, &manifest)
                    .unwrap_or_else(|err| {
                        tracing::warn!("a syllabus reading stops, its gate can't be asked: {err}");
                        false
                    })
            })
        };
        let started = Utc::now();
        let run = self
            .run_model(
                RunRequest {
                    generation_id,
                    cancel: &cancel,
                    may_send,
                    first_request: None,
                    feature: AiFeature::CourseCalendar,
                    choice: &choice,
                    backend: &backend,
                    destination,
                    prompt,
                    output,
                    max_output_tokens: max_output,
                    override_budget: options.override_budget,
                },
                on_event,
            )
            .await;
        // Blocked as by the check above: another run took what was left of the budget since.
        if let Err(AppError {
            blocked: Some(reason),
            ..
        }) = run
        {
            return Err(blocked(reason));
        }
        let generation = |status, output_json, error_kind: Option<&str>| GenerationRecord {
            id: generation_id.to_string(),
            feature: AiFeature::CourseCalendar,
            course_id: Some(course.id.clone()),
            week: None,
            backend: backend_key(&choice.backend),
            model: choice.model.clone(),
            status,
            created_at: started,
            prompt_version: PROMPT_VERSION,
            output_json,
            summary_json: serde_json::to_string(&GenerationSummary {
                context: context.summary(),
                manifest: context.manifest(),
            })
            .ok(),
            error_kind: error_kind.map(str::to_string),
            week_starts_on: None,
        };
        if run.is_ok() {
            on_event(GenEvent::Stage {
                stage: GenStage::Validating,
            });
        }
        // One store step, and only while the run's provider is still there (`ai remove`, from
        // this or another process, discards what the run brought back): the run and the
        // proposal. A reading stopped after its answer came, or whose gate has closed since (a
        // setting changed, the sharing answer taken back, a source removed, the course
        // removed), keeps no proposal either.
        let store = self.write_store()?;
        let ending = store.in_transaction(|store| {
            let Some(now) = store.get_course(&course.id)? else {
                // Deleted while the model read: nothing of it is kept.
                return Ok(Ending::Stopped);
            };
            if backend.gone(store)? {
                return Ok(Ending::Discarded);
            }
            let run = match &run {
                Ok(run) => run,
                Err(err) => {
                    let (status, kind) = match err.kind {
                        AppErrorKind::Cancelled => (GenerationStatus::Cancelled, None),
                        _ => (
                            GenerationStatus::Failed,
                            err.model_error.map(|kind| kind.as_str()),
                        ),
                    };
                    store.record_generation(&generation(status, None, kind))?;
                    return Ok(Ending::Failed);
                }
            };
            // A change that stops a reading is stored before the reading is stopped, and by
            // another process perhaps: so what is stored counts too.
            if cancel.is_cancelled()
                || !reading_allowed(store, &now, destination, context.manifest())?
            {
                store.record_generation(&generation(GenerationStatus::Cancelled, None, None))?;
                return Ok(Ending::Stopped);
            }
            let extraction: Option<CalendarExtraction> = run
                .json
                .clone()
                .and_then(|json| serde_json::from_value(json).ok());
            let current = store.accepted_calendar(&course.id)?.map(|row| row.calendar);
            let assembled = extraction.as_ref().and_then(|extraction| {
                inputs
                    .propose(extraction, &by_handle, current.as_ref())
                    .ok()
            });
            let Some(assembled) = assembled else {
                store.record_generation(&generation(
                    GenerationStatus::Failed,
                    None,
                    Some(ModelErrorKind::BadOutput.as_str()),
                ))?;
                return Ok(Ending::BadOutput);
            };
            store.record_generation(&generation(
                GenerationStatus::Accepted,
                serde_json::to_string(&extraction).ok(),
                None,
            ))?;
            let manifest = context.manifest().materials.clone();
            let mut checks = checks_of(&assembled, &inputs);
            // (It also reads the dated parts of materials that have no place.)
            let is_read = |text: &pagelamp_core::ai_gate::ManifestEntry| {
                let mut read = manifest.iter();
                read.any(|read| read.material_id == text.material_id)
            };
            checks.passed_over.retain(|text| !is_read(text));
            let row = NewCalendarRow {
                course_id: course.id.clone(),
                origin: CalendarOrigin::Ai,
                dates: assembled.dates.clone(),
                checks,
                calendar: assembled.calendar,
                manifest,
                fingerprint: inputs.fingerprint(),
                provenance: Some(CalendarProvenance {
                    generation_id: Some(generation_id.to_string()),
                    backend_label: run.backend_label.clone(),
                    model: run.model.clone(),
                    prompt_version: PROMPT_VERSION,
                    on_device: run.on_device,
                }),
            };
            let id = store.insert_calendar_proposal(&row, Utc::now())?;
            Ok(Ending::Proposal(id))
        })?;
        match ending {
            Ending::Discarded => Err(AppError::new(
                AppErrorKind::Cancelled,
                "AI data was removed while the syllabus was read: the model's answer wasn't \
                 kept.",
            )),
            Ending::Stopped => Err(AppError::cancelled()),
            Ending::Failed => match run {
                Err(err) => Err(err),
                Ok(_) => unreachable!("only a failed run ends as Failed"),
            },
            Ending::BadOutput => Err(AppError {
                model_error: Some(ModelErrorKind::BadOutput),
                ..AppError::new(
                    AppErrorKind::Model,
                    "The model's answer had no dates PageLamp could check against the \
                     course's materials. Try again, or set the dates yourself.",
                )
            }),
            Ending::Proposal(id) => store
                .calendar_row(id)?
                .map(proposal_of)
                .ok_or_else(|| no_proposal(id)),
        }
    }

    /// Whether a reading of `course_id` may (still) send the materials of `manifest` to
    /// `destination`: its gate, asked of what is stored now, and its provider not removed.
    fn may_still_send(
        &self,
        course_id: &str,
        backend: &RunBackend,
        destination: Destination,
        manifest: &ContextManifest,
    ) -> Result<bool> {
        let store = self.read_store()?;
        let Some(course) = store.get_course(course_id)? else {
            return Ok(false);
        };
        if backend.gone(&store)? {
            return Ok(false);
        }
        Ok(reading_allowed(&store, &course, destination, manifest)?)
    }

    /// The view of one course's calendars at `at`.
    fn calendar_view(
        &self,
        store: &Store,
        course: &Course,
        at: AsOf,
    ) -> Result<CourseCalendarView> {
        let (timeline, full_year) = views::course_timeline_and_length(store, course, at)?;
        let accepted_row = store.accepted_calendar(&course.id)?;
        // What accepting each proposal would change, against the calendar in force now (another
        // proposal may have been accepted since it was made).
        let current = current_calendar(accepted_row.as_ref(), &timeline);
        let mut proposals = Vec::new();
        for row in store.calendar_proposals(&course.id)? {
            let outcome = outcome_of(&row.calendar, &current, at.today, full_year);
            let staleness = store.calendar_staleness(&row)?;
            proposals.push(CalendarProposal {
                passing: row.checks.passing && !staleness.stale,
                lost_quotes_in: staleness.lost_quotes_in,
                resulting_week_today: outcome.resulting_week_today,
                resulting_phase: outcome.resulting_phase,
                changes: without_open_exam(outcome.changes, &row.dates),
                ..proposal_of(row)
            });
        }
        let status = timeline.calendar;
        let accepted = match accepted_row {
            Some(row) => {
                let staleness = store.calendar_staleness(&row)?;
                Some(accepted_of(row, staleness))
            }
            None => None,
        };
        let candidates = sources_of(store, course, at)?;
        let blocked = self.reading_block(store, course, &candidates)?;
        let sources_unreadable = store.calendar_signals(&course.id)?.choices_unreadable;
        Ok(CourseCalendarView {
            course_id: course.id.clone(),
            accepted,
            proposals,
            status,
            candidates: candidates.into_iter().map(|c| c.candidate).collect(),
            blocked,
            sources_unreadable,
        })
    }

    /// Why AI reading can't run for `course` now, in the order a student can do something about
    /// it (the gate's, and a run's): the course's own state, what there is to read, a model,
    /// question (b) for where that model runs, then the disclosure or the weekly cap.
    /// (A budget only shows in the estimate: it depends on the run's size.)
    fn reading_block(
        &self,
        store: &Store,
        course: &Course,
        sources: &[ScoredCandidate],
    ) -> Result<Option<BlockReason>> {
        if let Some(reason) = unreadable(store, course, sources)? {
            return Ok(Some(reason));
        }
        // Whether question (b) matters depends on the model, so it is asked after there is one.
        let Some(choice) = feature_choice(store, AiFeature::CourseCalendar)? else {
            return Ok(Some(BlockReason::NoModelChosen));
        };
        if let Some(reason) = self.backend_block(&choice) {
            return Ok(Some(reason));
        }
        let (_, destination) = self.estimate_profile(&choice)?;
        if let Some(reason) = text_block(course, destination) {
            return Ok(Some(reason));
        }
        self.run_blocks(
            store,
            &choice,
            destination,
            &assemble(COURSE_CALENDAR, &GatedContext::empty(), None),
            &OutputSpec::Text,
            0,
            true,
        )
    }
}

/// Another run reads this course's syllabus, or a batch will.
fn already_read() -> AppError {
    AppError::new(
        AppErrorKind::Busy,
        "This course's syllabus is being read already: wait for it, or stop it first.",
    )
}

/// Whom a model error concerns, for a batch.
enum BatchFailure {
    /// The key, the plan, the account, the model or the connection: the next course would meet
    /// it as well.
    EveryCourse,
    /// The service stumbled, perhaps over this course's text (a long one, on a slow computer), or
    /// something on this computer did: twice in a row it isn't the course.
    Service,
    ThisCourse,
}

fn batch_failure(kind: ModelErrorKind) -> BatchFailure {
    use ModelErrorKind as Kind;
    match kind {
        Kind::NotSignedIn
        | Kind::AuthRejected
        | Kind::KeyNeedsWorkspace
        | Kind::BillingOrQuota
        | Kind::UsageLimit
        | Kind::RateLimited
        | Kind::ModelNotFound
        | Kind::Network
        | Kind::RuntimeMissing
        | Kind::RuntimeVerifyFailed
        | Kind::RuntimeOutdated
        | Kind::Unsupported => BatchFailure::EveryCourse,
        Kind::Overloaded | Kind::Timeout => BatchFailure::Service,
        Kind::InvalidRequest
        | Kind::ContextTooLong
        | Kind::Refused
        | Kind::ContentFiltered
        | Kind::CutOff
        | Kind::BadOutput => BatchFailure::ThisCourse,
    }
}

/// The calendar proposal `row` becomes with the student's answers; `None`: as it is.
fn chosen(row: &CalendarRow, edits: Option<CourseDatesInput>) -> Result<Option<CourseCalendar>> {
    edits
        .map(|edits| edits.or_final_exam(row.calendar.final_exam_on))
        .filter(|edits| !edits.is_of(&row.calendar))
        .map(|edits| edits.with_choices(&row.calendar))
        .transpose()
}

/// What a proposal with these dates changes, without the final exam while it asks which day that
/// is.
fn without_open_exam(
    mut changes: Vec<CalendarChange>,
    dates: &[ProposedDate],
) -> Vec<CalendarChange> {
    use ChangeCode::{FinalExamAdded, FinalExamMoved, FinalExamRemoved};
    let of_exam = [FinalExamAdded, FinalExamMoved, FinalExamRemoved];
    if asks_final_exam(dates) {
        changes.retain(|change| !of_exam.contains(&change.code));
    }
    changes
}

/// What accepting a proposal is compared with.
fn current_calendar<'a>(
    in_force: Option<&'a CalendarRow>,
    timeline: &CourseTimeline,
) -> CurrentCalendar<'a> {
    CurrentCalendar {
        calendar: in_force.map(|row| &row.calendar),
        week: timeline.current_week,
        phase: timeline.phase,
    }
}

/// Why no model, wherever it runs, can read `course`'s syllabus: its own state, source choices
/// that can't be read, or nothing to read among its `sources` (`sources_of`).
pub(crate) fn unreadable(
    store: &Store,
    course: &Course,
    sources: &[ScoredCandidate],
) -> Result<Option<BlockReason>> {
    if let Some(reason) = course_block(course) {
        return Ok(Some(reason));
    }
    if store.calendar_signals(&course.id)?.choices_unreadable {
        return Ok(Some(BlockReason::SourceChoicesUnreadable));
    }
    let readable = sources.iter().any(|c| c.candidate.included);
    Ok((!readable).then_some(BlockReason::NoReadableMaterials))
}

/// Whether the gate of a running reading would still let it go on: the course's state and its
/// answer to question (b) as they are stored now, for `destination`, and no material of
/// `manifest` removed since. (Adding one leaves the reading as it was.)
fn reading_allowed(
    store: &Store,
    course: &Course,
    destination: Destination,
    manifest: &ContextManifest,
) -> pagelamp_core::Result<bool> {
    if text_block(course, destination).is_some() {
        return Ok(false);
    }
    let signals = store.calendar_signals(&course.id)?;
    Ok(!manifest
        .materials
        .iter()
        .any(|sent| signals.choice(&sent.material_id, sent.content_hash.as_deref()) == Some(false)))
}

/// Scans each course by itself: how many have a new proposal, and how many failed. A panic is
/// one course's failure too (what it had begun to write is rolled back); the log says no more,
/// since its message may quote the text.
fn scan_each<T>(courses: &[T], scan: impl Fn(&T) -> Result<bool>) -> (usize, usize) {
    let (mut proposed, mut failed) = (0, 0);
    for course in courses {
        let result = catch_unwind(AssertUnwindSafe(|| scan(course)));
        let problem = match result {
            Ok(Ok(found)) => {
                proposed += usize::from(found);
                continue;
            }
            Ok(Err(err)) => format!("{:?}", err.kind),
            Err(_) => "panicked".to_string(),
        };
        failed += 1;
        tracing::warn!(target: "pagelamp::calendar", "scan of a course failed: {problem}");
    }
    (proposed, failed)
}

/// The deterministic scan of one course (§7.2). Nothing new → `None`: the student dismissed a
/// scan of these materials, or the calendar in force came from them or says the same. While a
/// scan proposal of the same materials waits, it stays as long as the scan finds the same (the
/// student's own "Scan" returns it again; `automatic`, after a sync, doesn't); what an earlier
/// version of the scan found is replaced.
fn scan_course(
    store: &Store,
    course: &Course,
    at: AsOf,
    automatic: bool,
) -> Result<Option<CalendarProposal>> {
    // A folder that can't be found has no materials here, which says nothing about the syllabus:
    // what waits goes on waiting.
    if course.folder_not_found() {
        return Ok(None);
    }
    if automatic {
        store.settle_calendar_proposals(&course.id, Utc::now())?;
    }
    let signals = store.calendar_signals(&course.id)?;
    // Nothing is known about the materials while the student's choices can't be read.
    if signals.choices_unreadable {
        return Ok(None);
    }
    let rows = store.calendars_from(&course.id, CalendarOrigin::Scan)?;
    let scanned = rows.iter().find(|row| row.state == CalendarState::Proposed);
    let unreadable = match scanned {
        Some(row) => quotes_unreadable(store, &signals, row)?,
        None => false,
    };
    // What an earlier scan proposed isn't in the materials any more, or needs no answer. While
    // the text of one that it quotes is missing, nobody knows: it waits.
    let nothing_to_ask = || -> Result<Option<CalendarProposal>> {
        if !unreadable {
            store.withdraw_scan_proposal(&course.id, Utc::now())?;
        }
        Ok(None)
    };
    let mut current = store.accepted_calendar(&course.id)?;
    let staleness = match &current {
        Some(row) => store.calendar_staleness(row)?,
        None => Staleness::default(),
    };
    let answered = store.answered_calendars(&course.id)?;
    let mut inputs = reading_inputs(store, course, at, &signals)?;
    if automatic {
        if let Some(row) = &current {
            inputs.leave_out_refused(row, &answered);
        }
        inputs.leave_out_unclear_exams(scanned.into_iter().chain(&answered));
    }
    let in_force = current.as_ref().map(|row| &row.calendar);
    let found = inputs.scan(in_force);
    // What a card shows: also the breaks and the exams in force that only aren't read.
    let keeping = inputs
        .keeps_something()
        .then(|| inputs.scan_for_card(in_force));
    let card = keeping.as_ref().unwrap_or(&found).as_ref();
    // The same teaching days are no news to a student who typed them.
    let typed = current.as_mut().filter(|row| row.is_students_own());
    if let (Some(typed), Some(card)) = (typed.filter(|_| automatic), card) {
        typed.calendar = as_the_materials_write(&typed.calendar, &card.calendar);
    }
    let calendar = current.as_ref().map(|row| &row.calendar);
    // After a sync, a day in force is no news next to what the student has answered, and a schedule
    // that fits the dates in force is none for their own scan either. (A copy isn't the course's
    // own answer, nor is the row made of 0.1's dates.)
    let own_answer = current
        .as_ref()
        .filter(|row| !row.is_copy() && row.fingerprint != MIGRATED_FINGERPRINT);
    let in_force = own_answer.filter(|_| automatic);
    // A day that the student has decided about is news when something new says it.
    let again = found.as_ref().is_some_and(|found| {
        let (dates, conflicts) = (&found.dates, &found.conflicts);
        let manifest = &inputs.manifest;
        says_a_day_again(dates, conflicts, manifest, calendar, &answered)
    });
    // A sync doesn't ask about the dates in force because a schedule counts other weeks.
    let counts_other_weeks = !automatic
        && card
            .is_some_and(|card| counts_other_weeks(&card.not_shown, &inputs.manifest, &answered));
    // "There is no final exam in this course", and the dates in force have one.
    let says_no_exam = calendar.zip(card).is_some_and(|(calendar, card)| {
        says_no_exam_first(&card.no_final_exam, calendar, &answered)
    });
    // It is there again when no material says so any more.
    let told_none = current.as_ref();
    let told_none = told_none.and_then(|row| told_no_exam(row, &answered));
    let lost_no_exam = match told_none {
        Some(row) => inputs.lost_no_exam(store, row, !automatic)?,
        None => false,
    };
    // Or an announcement gives it a day since: "The final exam is on December 14 after all".
    let exam_again = match (told_none, &found) {
        (Some(none), Some(found)) => inputs.says_an_exam_again(store, found, none, &answered)?,
        _ => false,
    };
    // (What the student had decided about the exam until then doesn't answer it.)
    let is_exam = |date: &ProposedDate| date.kind == DateKind::FinalExam;
    let has_exam = |card: &Assembled| card.dates.iter().any(is_exam);
    let is_from_before = |row: &CalendarRow| {
        lost_no_exam
            && card.is_some_and(has_exam)
            && told_none.is_some_and(|none| row.decided_at <= none.decided_at)
    };
    // A first final exam is news to a sync if an announcement gives its day, once for each day; if
    // the words are gone by which there was none; or if the scan's proposal that waits has told one
    // (an AI's is asked about once it is accepted). The student's own scan says it.
    let is_new_exam = match &found {
        Some(found) => inputs.has_a_new_exam(store, found, &answered)?,
        None => false,
    };
    let says_exams = !automatic
        || lost_no_exam
        || scanned.is_some_and(|row| row.dates.iter().any(is_exam))
        || is_new_exam;
    let is_by_ai =
        |row: &CalendarRow| matches!(row.origin, CalendarOrigin::Ai | CalendarOrigin::AiApp);
    // What the student has answered: a dismissed proposal, also before the dates in force; one
    // that was accepted once, with the student's own dates in force since; and one that went when
    // they accepted the AI's calendar in force, waiting or in force until then.
    let is_decided = |row: &CalendarRow| match row.state {
        CalendarState::Dismissed => true,
        CalendarState::Superseded => current.as_ref().is_some_and(|current| {
            !row.is_withdrawn()
                && (current.is_students_own()
                    || is_by_ai(current) && row.decided_at >= current.decided_at)
        }),
        _ => false,
    };
    // What the student has answered on another card than `row`: what they dismissed, and what they
    // accepted, unless nothing of it is left in force. Their own scan says it all.
    let said_before = |row: &CalendarRow| {
        let Some(found) = found.as_ref().filter(|_| automatic) else {
            return SaidBefore::default();
        };
        let counts =
            |then: &&CalendarRow| then.state == CalendarState::Dismissed || own_answer.is_some();
        let others: Vec<&CalendarRow> = answered.iter().filter(counts).collect();
        let (dates, conflicts) = (&found.dates, &found.conflicts);
        said_before(dates, conflicts, &inputs.manifest, row, &others)
    };
    let since = |row: &CalendarRow| -> Result<Since> {
        let waits = row.state == CalendarState::Proposed;
        let in_force = in_force.filter(|_| !waits);
        let weeks = own_answer.filter(|_| !waits).map(|row| &row.calendar);
        let before = said_before(row);
        let mut since = inputs.since(store, row, found.as_ref(), in_force, weeks, &before)?;
        // Who has turned these down to keep the dates in force has done so whatever else the
        // outline says: it is another one once it has lost words that gave them, or says itself
        // what only a note had said.
        let is_dismissed = since.outline && row.state == CalendarState::Dismissed;
        let was_in_force = |current: &&CalendarRow| current.decided_at <= row.decided_at;
        if let Some(current) = current
            .as_ref()
            .filter(|_| is_dismissed)
            .filter(was_in_force)
        {
            let current = &current.calendar;
            // (Nor have they answered about the dates in force, when those have lost their words
            // and these are there again in others.)
            let gives_new_words = |card: &Assembled| {
                staleness.lost_words
                    && card.calendar.same_dates(current)
                    && !row.calendar.same_dates(current)
            };
            since.outline = store.calendar_staleness(row)?.stale
                || card.is_some_and(gives_new_words)
                || found
                    .as_ref()
                    .is_some_and(|found| inputs.takes_over_a_day(row, found, current, says_exams));
        }
        let has_none = card.is_some_and(|card| !card.no_final_exam.is_empty());
        since.news |= match waits {
            // (Its final exam is taken away, or there again.)
            true => {
                has_none && row.dates.iter().any(is_exam)
                    || since.exam && inputs.lost_no_exam(store, row, !automatic)?
            }
            false => {
                since.exam && says_exams
                    || again
                    || counts_other_weeks
                    || says_no_exam
                    || exam_again
                    || is_from_before(row)
            }
        };
        Ok(since)
    };
    // Whether what is found still has all of the proposal that waits.
    let mut goes_on = false;
    // A doubt about the dates in force stays while the note that raised it only isn't read.
    let doubt_stays = match &current {
        Some(row) if row.in_doubt(&staleness) => inputs.leaves_out_a_doubt(store, row)?,
        _ => false,
    };
    if let Some(row) = scanned {
        let since = since(row)?;
        goes_on = !since.outline && !since.news && !since.less;
        // An announcement that it quotes isn't read now, and what is read instead isn't news.
        if since.is_only_unread() && (automatic || !since.exam) {
            return Ok((!automatic).then(|| proposal_of(row.clone())));
        }
        // The same dates: the proposal the student may be looking at stays, with what is known
        // about it now.
        if let Some(card) = card.filter(|card| is_the_same_proposal(row, card)) {
            let mut row = row.clone();
            let made_from = inputs.made_from(card);
            if !finds_the_same(&row, card) || row.manifest != made_from {
                (row.dates, row.checks) = (card.dates.clone(), checks_of(card, &inputs));
                (row.manifest, row.fingerprint) = (made_from, inputs.fingerprint());
                store.renew_calendar_proposal(&row)?;
                // (What it asked can be gone, and the dates in force answer it.)
                if automatic {
                    store.settle_calendar_proposals(&course.id, Utc::now())?;
                }
            }
            return Ok((!automatic).then(|| proposal_of(row)));
        }
    }
    // (What the student decided before a proposal was made doesn't answer it.)
    if !goes_on {
        for row in &rows {
            if row.state == CalendarState::Dismissed && since(row)?.is_answered(!automatic) {
                return nothing_to_ask();
            }
        }
    }
    let mut typed_has_all = false;
    if let Some(current) = current.as_ref().filter(|_| !goes_on) {
        let same = card.filter(|card| card.calendar.same_dates(&current.calendar));
        // It has lost a quote: the dates in force get the new words, or what is left of them is
        // asked about. A date that the student corrected isn't, after a sync.
        let now = since(current)?;
        let settles = staleness.stale && (!automatic || now.less || same.is_some());
        // Accepting what the materials show now would end the estimate.
        let ends_estimate = current.in_doubt(&staleness)
            && same.is_some_and(|card| card.passing)
            && !inputs.reads_the_same_as(current);
        if !settles && !ends_estimate {
            // A proposal of the scan that the student hasn't decided about, or one that went with
            // its words, which are back: the calendar that the AI read in these doesn't answer it.
            let back = |row: &CalendarRow| {
                row.is_withdrawn()
                    && card.is_some_and(|card| card.calendar.same_dates(&row.calendar))
            };
            let undecided = scanned.is_some() || rows.first().is_some_and(back);
            // (The student's own scan says what it finds, if those are other dates than the AI's.)
            let counts = current.origin == CalendarOrigin::Scan || automatic && !undecided;
            // What the materials still say stands, also when the outline has changed, unless its
            // schedule now counts the weeks in another way. (After a dismissal, a changed outline
            // is asked about again with what is read.)
            let stands = now.is_only_unread();
            if counts && (now.is_answered(!automatic) || stands) {
                return nothing_to_ask();
            }
            // The same for what was accepted before. Of the dates an AI read that the student has
            // made their own since, only words that aren't read now count: the scan can find others
            // in what the AI read, and nobody has told the student those.
            let is_accepted = |row: &&CalendarRow| {
                automatic && row.state == CalendarState::Superseded && is_decided(row)
            };
            let mut less = false;
            for row in rows.iter().filter(is_accepted) {
                let since = since(row)?;
                if since.is_answered(false) || since.is_only_unread() {
                    return nothing_to_ask();
                }
                less |= since.less;
            }
            let is_typed = automatic && current.is_students_own() && !undecided;
            if is_typed {
                let mut by_ai = store.calendars_from(&course.id, CalendarOrigin::Ai)?;
                by_ai.extend(store.calendars_from(&course.id, CalendarOrigin::AiApp)?);
                for row in by_ai.iter().filter(is_accepted) {
                    let since = since(row)?;
                    if since.is_only_unread() {
                        return nothing_to_ask();
                    }
                    less |= since.less;
                }
            }
            // Typed dates came from no words. A sync finds nothing new next to them if they have
            // all of its dates, unless one is gone from the words of those accepted before.
            let has_all =
                |card: &Assembled| has_all_of(&current.calendar, &card.calendar, &card.class_days);
            typed_has_all = is_typed && !less && card.is_some_and(has_all);
        }
    }
    if let (Some(row), true, None) = (scanned, goes_on, &found) {
        return Ok((!automatic).then(|| proposal_of(row.clone())));
    }
    let Some(card) = card else {
        return nothing_to_ask();
    };
    let is_in_force = current.as_ref().is_some_and(|row| {
        let (calendar, passing) = (&card.calendar, card.passing && !doubt_stays);
        let (dates, conflicts) = (&card.dates, &card.conflicts);
        let told = rows.iter().filter(|row| is_decided(row)).chain([row]);
        let asks = again
            || counts_other_weeks
            || says_no_exam
            || exam_again
            || names_another_day(dates, conflicts, &row.calendar, told, &answered);
        let same = || {
            row.calendar == *calendar
                || typed_has_all
                || (automatic || is_by_ai(row))
                    && row.leaves_nothing_to_ask(&staleness, calendar, dates, passing)
        };
        // (The row made of 0.1's dates stays as it was when the student changed them.)
        row.fingerprint != MIGRATED_FINGERPRINT
            && !row.is_settled_by(&staleness, passing)
            && !(says_exams && row.has_no_exam_of(dates))
            && !asks
            && same()
    });
    if is_in_force {
        return nothing_to_ask();
    }
    // Nor does a sync put some of the dates in the place of all, because the others can't be
    // read now. Another day than the dates in force have is still asked about.
    if automatic {
        let decided = rows.iter().filter(|row| is_decided(row));
        for row in decided.chain(scanned).chain(&current) {
            let waits = row.state == CalendarState::Proposed;
            if (waits || !again)
                && is_part_of(card, row, waits)
                && quotes_unreadable(store, &signals, row)?
            {
                return if goes_on { Ok(None) } else { nothing_to_ask() };
            }
        }
    }
    let row = NewCalendarRow {
        course_id: course.id.clone(),
        origin: CalendarOrigin::Scan,
        dates: card.dates.clone(),
        checks: checks_of(card, &inputs),
        calendar: card.calendar.clone(),
        manifest: inputs.made_from(card),
        fingerprint: inputs.fingerprint(),
        provenance: None,
    };
    let id = store.insert_calendar_proposal(&row, Utc::now())?;
    Ok(store.calendar_row(id)?.map(proposal_of))
}

/// Whether the text of a material that `row` quotes is missing for now: the file is there and
/// changed, or its copy went, and it couldn't be read yet. One that the student removed from
/// the readings doesn't count.
fn quotes_unreadable(store: &Store, signals: &CandidateSignals, row: &CalendarRow) -> Result<bool> {
    for id in quoted_materials(&row.dates, &row.checks.conflicts) {
        let Some(material) = store.get_material(id)? else {
            continue;
        };
        let no_text_yet = matches!(
            material.text_status,
            TextStatus::Error | TextStatus::Pending | TextStatus::NotDownloaded
        );
        if no_text_yet && signals.choice_of(&material) != Some(false) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What a generation row keeps about what was sent (no text).
#[derive(Serialize)]
struct GenerationSummary<'a> {
    context: &'a pagelamp_core::ai_gate::ContextSummary,
    manifest: &'a pagelamp_core::ai_gate::ContextManifest,
}

/// The materials of `course` a reading uses, as the student sees them listed, with the signals
/// stored for it.
pub(crate) fn sources_of(store: &Store, course: &Course, at: AsOf) -> Result<Vec<ScoredCandidate>> {
    let signals = store.calendar_signals(&course.id)?;
    Ok(course_sources(store, course, at, &signals)?)
}

/// A pending proposal row, or `NotFound`.
fn pending(store: &Store, id: i64) -> Result<CalendarRow> {
    store
        .calendar_row(id)?
        .filter(|row| row.state == CalendarState::Proposed)
        .ok_or_else(|| no_proposal(id))
}

/// How a reading's store step ended (`read_one_calendar`).
enum Ending {
    /// The run's provider was removed meanwhile: its answer wasn't kept.
    Discarded,
    /// Stopped after its answer came, or its course is gone: the answer wasn't kept.
    Stopped,
    Failed,
    BadOutput,
    Proposal(i64),
}

/// Whether a scan that found the waiting row's dates says the same about them, in the same words.
/// (Today's week and the changes to the calendar in force differ from day to day.)
fn finds_the_same(row: &CalendarRow, found: &Assembled) -> bool {
    let checks = &row.checks;
    row.dates == found.dates
        && checks.conflicts == found.conflicts
        && checks.not_shown == found.not_shown
        && checks.passing == found.passing
}

/// A waiting proposal of a reading by AI, assembled again from the reading's stored answer with
/// the course's materials and entries as they are now, as the reading did (no model): it gets the
/// checks that gives, as long as the dates stay those of the proposal (not when the student
/// changed them in its form, or the materials now give others). Whether its checks changed. A
/// proposal whose answer is gone ("Remove all AI data") or can't be read stays as it is.
fn assemble_again(store: &Store, course: &Course, row: &CalendarRow, at: AsOf) -> Result<bool> {
    let reading = row.provenance.as_ref();
    let Some(id) = reading.and_then(|reading| reading.generation_id.as_deref()) else {
        return Ok(false);
    };
    let answer = store
        .generation(id)?
        .and_then(|generation| generation.output_json);
    let answer = answer.and_then(|json| serde_json::from_str::<CalendarExtraction>(&json).ok());
    let Some(answer) = answer else {
        return Ok(false);
    };
    let signals = store.calendar_signals(&course.id)?;
    if signals.choices_unreadable {
        return Ok(false);
    }
    let inputs = reading_inputs(store, course, at, &signals)?;
    let by_handle = inputs.sources_by_manifest(store, &row.manifest)?;
    let current = store.accepted_calendar(&course.id)?.map(|row| row.calendar);
    let Ok(assembled) = inputs.propose(&answer, &by_handle, current.as_ref()) else {
        return Ok(false);
    };
    if assembled.calendar != row.calendar {
        return Ok(false);
    }
    let mut checks = checks_of(&assembled, &inputs);
    // As the reading: what it read isn't passed over.
    let is_read = |text: &pagelamp_core::ai_gate::ManifestEntry| {
        let mut read = row.manifest.iter();
        read.any(|read| read.material_id == text.material_id)
    };
    checks.passed_over.retain(|text| !is_read(text));
    checks.saved = row.checks.saved;
    if checks == row.checks {
        return Ok(false);
    }
    store.set_calendar_checks(row.id, &checks)?;
    Ok(true)
}

/// The checks a proposal is stored with.
fn checks_of(assembled: &Assembled, inputs: &ReadingInputs) -> CalendarChecks {
    CalendarChecks {
        conflicts: assembled.conflicts.clone(),
        not_shown: assembled.not_shown.clone(),
        dropped: assembled.dropped.clone(),
        low_quality: assembled.low_quality,
        passing: assembled.passing,
        disagrees_with_notes: assembled.disagrees_with_notes,
        saved: false,
        school_weeks_known: assembled.school_weeks_known,
        passed_over: inputs.passed_over(assembled),
        resulting_week_today: assembled.resulting_week_today,
        resulting_phase: Some(assembled.resulting_phase),
        changes: assembled.changes.clone(),
        off_when_read: assembled.off_when_read.clone(),
        no_final_exam: assembled.no_final_exam.clone(),
    }
}

fn ai_label_of(row: &CalendarRow) -> Option<AiLabel> {
    row.provenance.as_ref().map(|p| AiLabel {
        backend_label: p.backend_label.clone(),
        model: p.model.clone(),
        created_at: row.created_at,
        on_device: p.on_device,
    })
}

/// A stored proposal as the facade shows it.
fn proposal_of(row: CalendarRow) -> CalendarProposal {
    let ai_label = ai_label_of(&row);
    let changes = without_open_exam(row.checks.changes, &row.dates);
    CalendarProposal {
        id: row.id,
        course_id: row.course_id,
        origin: row.origin,
        calendar: row.calendar,
        dates: row.dates,
        conflicts: row.checks.conflicts,
        not_shown: row.checks.not_shown,
        no_final_exam: row.checks.no_final_exam,
        dropped: row.checks.dropped,
        low_quality: row.checks.low_quality,
        passing: row.checks.passing,
        lost_quotes_in: Vec::new(),
        ai_label,
        resulting_week_today: row.checks.resulting_week_today,
        resulting_phase: row.checks.resulting_phase.unwrap_or(CoursePhase::Unknown),
        changes,
        created_at: row.created_at,
    }
}

/// The calendar in force as the facade shows it.
fn accepted_of(row: CalendarRow, staleness: Staleness) -> AcceptedCalendar {
    let ai_label = ai_label_of(&row);
    AcceptedCalendar {
        in_doubt: row.in_doubt(&staleness),
        id: row.id,
        origin: row.origin,
        calendar: row.calendar,
        dates: row.dates,
        ai_label,
        accepted_at: row.decided_at.unwrap_or(row.created_at),
        stale: staleness.stale,
        // materials.updated_at moves with every sync, so no date says when the text changed.
        stale_since: None,
        changed_materials: staleness.changed_materials,
        lost_quotes_in: staleness.lost_quotes_in,
    }
}

fn blocked(reason: BlockReason) -> AppError {
    AppError::blocked(reason, block_message(reason))
}

fn block_message(reason: BlockReason) -> &'static str {
    match reason {
        BlockReason::CourseHidden => "This course is hidden: show it to read its syllabus.",
        BlockReason::CoursePolicyProhibited => {
            "This course's AI policy is \"prohibited\", so its materials aren't sent to a model."
        }
        BlockReason::CourseAiTurnedOff => "AI access is turned off for this course.",
        BlockReason::NoModelChosen => "Choose a model for reading syllabi first.",
        BlockReason::MaterialSharingUnanswered => {
            "Say first whether this course's materials may be shared with an AI service: \
             PageLamp sends none of their text to a cloud model before you allow it."
        }
        BlockReason::MaterialSharingNotSure => {
            "You weren't sure whether this course's materials may be shared with an AI service: \
             PageLamp sends none of their text to a cloud model until you allow it."
        }
        BlockReason::MaterialSharingNotAllowed => {
            "You said this course's materials may not be shared with an AI service."
        }
        BlockReason::SourceChoicesUnreadable => {
            "PageLamp can't read which materials you picked for this course: pick them again."
        }
        BlockReason::NoReadableMaterials => "This course has no syllabus or outline to read.",
        BlockReason::DisclosureNotAcknowledged => "Review what is sent and to whom first.",
        BlockReason::WeeklyRunCapReached => "This week's ChatGPT-plan runs are used up.",
        BlockReason::BudgetReached => "This could go past your monthly AI budget.",
        BlockReason::PriceUnknownNotAcknowledged => {
            "This model has no known price, so your monthly budget can't hold back its runs: \
             confirm to use it."
        }
        _ => "Reading the syllabus with AI isn't available right now.",
    }
}

fn no_proposal(id: i64) -> AppError {
    AppError::new(
        AppErrorKind::NotFound,
        format!("There is no calendar proposal {id}."),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::iter;
    use std::sync::atomic::{AtomicI64, Ordering};

    use chrono::{NaiveDate, TimeDelta};
    use pagelamp_core::ai_gate::ManifestEntry;
    use pagelamp_core::calendar::assemble::{AlternativeDate, CalendarConflict, ChangeCode};
    use pagelamp_core::calendar::extraction::{
        ClaimKind, ExtractedClaim, ExtractedWeek, StatedTerm, WeekKind,
    };
    use pagelamp_core::calendar::proof::{NotShown, NotShownCode};
    use pagelamp_core::model::{
        Chunk, CourseUpsert, Event, EventKind, MaterialKind, MaterialUpsert, Module, SourceKind,
        SourceRecord, Timestamp,
    };
    use pagelamp_core::term::{BreakKind, CalendarBreak, DateSpan, TeachingSegment};
    use serde_json::json;

    use super::*;

    const SOURCE: &str = "canvas:lms.example.edu";
    const COURSE: &str = "canvas:lms.example.edu/course/101";
    const OUTLINE: &str = "file/outline";
    const DATES: &str = "Classes begin Tuesday, September 8, 2026.\n\
                         The last day of classes is Tuesday, December 8, 2026.\n\
                         Week 2 (September 15, 2026): Basics\n\
                         Week 13 (December 1, 2026): Review\n";

    fn date(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn noon(text: &str) -> Timestamp {
        date(text).and_hms_opt(12, 0, 0).unwrap().and_utc()
    }

    /// When the student decides something: each time later than before.
    fn later() -> Timestamp {
        static SECONDS: AtomicI64 = AtomicI64::new(0);
        let seconds = SECONDS.fetch_add(1, Ordering::Relaxed);
        Utc::now() - TimeDelta::hours(1) + TimeDelta::seconds(seconds)
    }

    fn at() -> AsOf {
        AsOf {
            now: noon("2026-09-21"),
            today: date("2026-09-21"),
            tz: None,
        }
    }

    fn material(id: &str) -> String {
        format!("{SOURCE}/{id}")
    }

    /// A material with this text, posted on `day`. The same text again changes nothing.
    fn put(store: &Store, id: &str, kind: MaterialKind, title: &str, text: &str, day: &str) {
        let id = material(id);
        store
            .upsert_material(&MaterialUpsert {
                id: id.clone(),
                course_id: COURSE.into(),
                module_id: None,
                kind,
                title: title.into(),
                url: None,
                local_path: None,
                mime: None,
                published_at: Some(noon(day)),
                week_hint: None,
            })
            .unwrap();
        let hash = Some(text).filter(|text| !text.is_empty());
        let status = hash.map_or(TextStatus::Error, |_| TextStatus::Ok);
        store.set_text_state(&id, status, None, hash).unwrap();
        let chunk = |text: &str| Chunk {
            material_id: id.clone(),
            ord: 0,
            locator: Some("p. 1".into()),
            text: text.into(),
        };
        let chunks: Vec<Chunk> = hash.map(chunk).into_iter().collect();
        store.replace_chunks(&id, &chunks).unwrap();
    }

    fn outline(store: &Store, text: &str) {
        let title = "Course outline.pdf";
        put(
            store,
            OUTLINE,
            MaterialKind::File,
            title,
            text,
            "2026-09-01",
        );
    }

    fn announce(store: &Store, id: &str, text: &str, day: &str) {
        let id = format!("announcement/{id}");
        put(store, &id, MaterialKind::Announcement, "News", text, day);
    }

    /// A new version of the file is there, and its text can't be read.
    fn unreadable(store: &Store, id: &str, hash: &str) {
        let id = material(id);
        let status = TextStatus::Error;
        store.set_text_state(&id, status, None, Some(hash)).unwrap();
        store.replace_chunks(&id, &[]).unwrap();
    }

    fn remove(store: &Store, id: &str) {
        let sql = "DELETE FROM materials WHERE id = ?1";
        assert_eq!(store.conn().execute(sql, [material(id)]).unwrap(), 1);
    }

    /// The student ticks a material to read dates from, or takes the tick away.
    fn tick(store: &Store, id: &str, read: bool) {
        let choice = BTreeMap::from([(material(id), read)]);
        store.set_calendar_sources(COURSE, &choice).unwrap();
    }

    fn accept(store: &Store, id: i64) -> CalendarRow {
        store.accept_calendar_proposal(id, None, later()).unwrap()
    }

    fn dismiss(store: &Store, id: i64) {
        store.dismiss_calendar_proposal(id, later()).unwrap();
    }

    /// Accepted with another first class.
    fn correct(store: &Store, row: &CalendarRow, id: i64, day: &str) -> CalendarRow {
        let edited = Some((corrected_to(day, row), row.dates.clone()));
        store.accept_calendar_proposal(id, edited, later()).unwrap()
    }

    /// Announcement `id` has the title of an assessment now, so it isn't read any more. It still
    /// says its dates. (One that a calendar quotes is read however many come after it.)
    fn not_read_any_more(store: &Store, id: &str) {
        let sql = "UPDATE materials SET title = 'Midterm' WHERE id = ?1";
        let id = material(&format!("announcement/{id}"));
        assert_eq!(store.conn().execute(sql, [id]).unwrap(), 1);
    }

    /// Two announcements without a date are read instead of announcement 1.
    fn two_take_its_place(store: &Store, course: &Course) {
        not_read_any_more(store, "1");
        announce(store, "8", "Welcome to the course.", "2026-09-05");
        announce(store, "9", "The room has changed.", "2026-09-06");
        let signals = store.calendar_signals(COURSE).unwrap();
        let inputs = reading_inputs(store, course, at(), &signals).unwrap();
        let is_read = |id: &str| inputs.sources.contains_key(&material(id));
        let read = ["announcement/1", "announcement/8", "announcement/9"].map(is_read);
        assert_eq!(read, [false, true, true]);
    }

    /// The student's calendar has a class of the course on this day, before the outline's first.
    fn class_on(store: &Store, day: &str) {
        let class = Event {
            id: format!("{SOURCE}/event/class"),
            source_id: SOURCE.into(),
            course_id: Some(COURSE.into()),
            kind: EventKind::ClassEvent,
            title: "DEMO101 lecture".into(),
            starts_at: Some(noon(day)),
            ends_at: None,
            due_at: None,
            url: None,
            updated_at: noon(day),
            course_hint: None,
        };
        store.replace_events(SOURCE, &[class]).unwrap();
    }

    /// Without it again.
    fn no_class(store: &Store) {
        store.replace_events(SOURCE, &[]).unwrap();
    }

    fn corrected_to(day: &str, row: &CalendarRow) -> CourseCalendar {
        let mut calendar = row.calendar.clone();
        calendar.segments[0].first_class = date(day);
        calendar
    }

    /// What an AI reading of `row`'s materials proposes: these dates.
    fn read_by_ai(store: &Store, row: &CalendarRow, calendar: CourseCalendar) -> i64 {
        let mut dates = row.dates.clone();
        for date in dates.iter_mut().filter(|d| d.kind == DateKind::FirstClass) {
            date.date = calendar.segments[0].first_class;
            date.week = Some(calendar.segments[0].first_week_number);
        }
        let read = NewCalendarRow {
            course_id: COURSE.into(),
            origin: CalendarOrigin::Ai,
            calendar,
            dates,
            checks: row.checks.clone(),
            manifest: row.manifest.clone(),
            fingerprint: row.fingerprint.clone(),
            provenance: None,
        };
        store.insert_calendar_proposal(&read, later()).unwrap()
    }

    /// The same dates, and a reading week that only the AI found, in these words of the outline.
    fn read_by_ai_with_a_week(store: &Store, row: &CalendarRow, words: &str) -> i64 {
        let span = DateSpan {
            start: date("2026-10-26"),
            end: date("2026-10-30"),
        };
        let mut calendar = row.calendar.clone();
        calendar.breaks.push(CalendarBreak {
            span,
            kind: BreakKind::ReadingWeek,
            label: "Reading week".into(),
            numbered: false,
        });
        let mut week = row.dates[0].clone();
        week.kind = DateKind::BreakSpan;
        (week.date, week.end) = (span.start, Some(span.end));
        (week.week, week.numbered) = (None, Some(false));
        week.evidence.truncate(1);
        week.evidence[0].quote = Some(words.into());
        let mut row = row.clone();
        row.dates.push(week);
        read_by_ai(store, &row, calendar)
    }

    /// DEMO101 with an outline that gives its dates.
    fn demo() -> (Store, Course) {
        let store = Store::open_in_memory().unwrap();
        store
            .upsert_source(&SourceRecord {
                id: SOURCE.into(),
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
                source_id: SOURCE.into(),
                external_id: "101".into(),
                code: Some("DEMO101".into()),
                name: "Intro to Demo Studies".into(),
                term_start: Some(date("2026-09-07")),
                term_end: Some(date("2026-12-22")),
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        outline(&store, DATES);
        let course = store.get_course(COURSE).unwrap().unwrap();
        (store, course)
    }

    /// The same course at a school whose reading week, October 26-30, PageLamp knows.
    fn demo_at_school() -> (Store, Course) {
        let (store, _) = demo();
        store
            .upsert_source(&SourceRecord {
                id: "folder:demo".into(),
                kind: SourceKind::Folder,
                label: "Demo folder".into(),
                config: json!({}),
                last_synced_at: None,
                last_error: None,
                last_error_kind: None,
            })
            .unwrap();
        store
            .upsert_course(&CourseUpsert {
                id: COURSE.into(),
                source_id: "folder:demo".into(),
                external_id: "101".into(),
                code: Some("DEM101H5 F LEC0101 20269".into()),
                name: "Intro to Demo Studies".into(),
                term_start: Some(date("2026-09-07")),
                term_end: Some(date("2026-12-22")),
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        store.set_course_institution(COURSE, Some("uoft")).unwrap();
        outline(&store, BARE);
        let course = store.get_course(COURSE).unwrap().unwrap();
        (store, course)
    }

    /// The proposals that wait after a sync's scan.
    fn after_a_sync(store: &Store, course: &Course) -> Vec<CalendarRow> {
        scan_course(store, course, at(), true).unwrap();
        store.calendar_proposals(COURSE).unwrap()
    }

    fn own_scan(store: &Store, course: &Course) -> Option<CalendarProposal> {
        scan_course(store, course, at(), false).unwrap()
    }

    fn first_class(row: &CalendarRow) -> NaiveDate {
        row.calendar.segments[0].first_class
    }

    /// A new announcement is read in place of another, or beside the outline. If it gives no
    /// date, the student has decided about the dates already.
    #[test]
    fn an_announcement_without_a_date_doesnt_bring_decided_dates_back() {
        let (store, course) = demo();
        announce(&store, "1", "Welcome to the course.", "2026-08-25");
        let first = after_a_sync(&store, &course).remove(0);
        assert_eq!(first.manifest.len(), 2, "{:?}", first.manifest);
        // While it waits, the proposal keeps its number.
        announce(&store, "2", "The schedule is in the outline.", "2026-09-09");
        assert_eq!(after_a_sync(&store, &course)[0].id, first.id);
        store.dismiss_calendar_proposal(first.id, later()).unwrap();
        announce(&store, "3", "Week 2: read the first chapter.", "2026-09-10");
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
        // One that gives a date is news, and so is a changed outline.
        announce(
            &store,
            "4",
            "Reading week: October 26-30, 2026 (no classes).",
            "2026-09-08",
        );
        let news = after_a_sync(&store, &course).remove(0);
        assert_eq!(news.calendar.breaks.len(), 1);
        store.dismiss_calendar_proposal(news.id, later()).unwrap();
        assert!(after_a_sync(&store, &course).is_empty());
        // Edited with the same dates, or with a week of the schedule, it isn't.
        let same = "Reading week: October 26-30, 2026 (no classes). Enjoy it!";
        let week = "\nWeek 3 (September 22, 2026): More basics";
        for text in [same, &format!("{same}{week}")] {
            announce(&store, "4", text, "2026-09-08");
            assert!(after_a_sync(&store, &course).is_empty());
            assert_eq!(own_scan(&store, &course), None);
        }
        outline(&store, &format!("{DATES}Office hours move to Thursdays."));
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// Which announcements are read also follows the first class in force, so the student's
    /// correction of it changes them.
    #[test]
    fn a_corrected_first_class_isnt_asked_about_again() {
        let (store, course) = demo();
        announce(&store, "1", "Welcome to the course.", "2026-09-06");
        announce(&store, "2", "The schedule is in the outline.", "2026-09-13");
        let labs = "The schedule of the labs is online since September 16.";
        announce(&store, "3", labs, "2026-09-17");
        let row = after_a_sync(&store, &course).remove(0);
        let edited = Some((corrected_to("2026-09-14", &row), row.dates.clone()));
        store
            .accept_calendar_proposal(row.id, edited, later())
            .unwrap();
        let signals = store.calendar_signals(COURSE).unwrap();
        let read = reading_inputs(&store, &course, at(), &signals).unwrap();
        assert_ne!(read.manifest, row.manifest, "others are read now");
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
        // The same once the dates in force are the student's own.
        store
            .set_student_calendar(COURSE, Some(&corrected_to("2026-09-15", &row)), later())
            .unwrap();
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// Nor about the number of the first week that the student corrected.
    #[test]
    fn a_corrected_week_number_isnt_asked_about_again() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        let mut calendar = row.calendar.clone();
        calendar.segments[0].first_week_number = 0;
        store
            .accept_calendar_proposal(row.id, Some((calendar, row.dates)), later())
            .unwrap();
        announce(&store, "1", "Welcome to the course.", "2026-09-01");
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// What PageLamp knows besides the materials changes too: a class in the student's calendar
    /// gives another day to choose from. An announcement without a date is no news next to it,
    /// and a proposal that waits isn't answered by an earlier one.
    #[test]
    fn a_class_in_the_calendar_brings_no_decided_dates_back() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        store.dismiss_calendar_proposal(row.id, later()).unwrap();
        class_on(&store, "2026-08-25");
        assert!(after_a_sync(&store, &course).is_empty());
        announce(&store, "1", "Welcome to the course.", "2026-09-01");
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);

        // Nor is an announcement that is edited with the same dates.
        let (store, course) = demo();
        let text = "Reading week: October 26-30, 2026 (no classes).";
        announce(&store, "1", text, "2026-09-02");
        let row = after_a_sync(&store, &course).remove(0);
        dismiss(&store, row.id);
        class_on(&store, "2026-08-25");
        announce(&store, "1", &format!("{text} Enjoy it!"), "2026-09-02");
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);

        // Nor is a scan without the class: no material gave its day.
        let other = demo();
        announce(&other.0, "1", text, "2026-09-02");
        class_on(&other.0, "2026-08-25");
        let row = after_a_sync(&other.0, &other.1).remove(0);
        assert_eq!(row.checks.conflicts.len(), 1);
        dismiss(&other.0, row.id);
        no_class(&other.0);
        announce(&other.0, "1", &format!("{text} Enjoy it!"), "2026-09-02");
        assert!(after_a_sync(&other.0, &other.1).is_empty());
        assert_eq!(own_scan(&other.0, &other.1), None);

        // What is left without it waits for an answer: a week of the schedule is read with it.
        tick(&store, "announcement/1", false);
        assert!(own_scan(&store, &course).is_some());
        let week = "Week 3 (September 22, 2026): More basics";
        announce(&store, "2", week, "2026-09-10");
        let left = after_a_sync(&store, &course).remove(0);
        assert!(left.calendar.breaks.is_empty());
        assert_eq!(left.calendar.weeks.len(), 3);
    }

    /// Nor when an announcement repeats a day that the student has corrected, or adds the day of the
    /// final exam: a sync asks about that one once.
    #[test]
    fn a_later_exam_day_doesnt_bring_a_corrected_first_class_back() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        let edited = Some((corrected_to("2026-09-10", &row), row.dates.clone()));
        store
            .accept_calendar_proposal(row.id, edited, later())
            .unwrap();
        let welcome = "Classes begin Tuesday, September 8, 2026.";
        announce(&store, "1", welcome, "2026-09-02");
        assert!(after_a_sync(&store, &course).is_empty());
        let exam = "Final exam: December 15, 2026.";
        announce(&store, "2", exam, "2026-11-10");
        let asked = after_a_sync(&store, &course).remove(0);
        assert_eq!(asked.calendar.final_exam_on, Some(date("2026-12-15")));
        dismiss(&store, asked.id);
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The student takes an announcement with a wrong date out of the readings: their own scan
    /// says what is left, a sync doesn't ask again.
    #[test]
    fn a_scan_without_the_announcement_the_student_took_out_says_what_is_left() {
        let (store, course) = demo();
        let text = "Reading week: October 26-30, 2026 (no classes).";
        announce(&store, "1", text, "2026-09-02");
        let row = after_a_sync(&store, &course).remove(0);
        assert_eq!(row.calendar.breaks.len(), 1);
        store.dismiss_calendar_proposal(row.id, later()).unwrap();
        tick(&store, "announcement/1", false);
        assert!(after_a_sync(&store, &course).is_empty());
        let left = own_scan(&store, &course).unwrap();
        assert!(left.calendar.breaks.is_empty());
        // It waits for an answer, also after a sync; then it was asked.
        assert_eq!(after_a_sync(&store, &course)[0].id, left.id);
        assert_eq!(own_scan(&store, &course).unwrap().id, left.id);
        store.dismiss_calendar_proposal(left.id, later()).unwrap();
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// The same when the announcement gave another day for one of the outline's dates.
    #[test]
    fn a_scan_without_the_other_day_says_what_is_left() {
        for (own, other) in [
            (
                "Final exam: December 15, 2026.",
                "Final exam: December 16, 2026.",
            ),
            ("", "Classes begin Tuesday, September 15, 2026."),
        ] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}{own}"));
            announce(&store, "1", other, "2026-08-25");
            let row = after_a_sync(&store, &course).remove(0);
            let choices = |dates: &[ProposedDate]| -> usize {
                dates.iter().map(|date| date.alternatives.len()).sum()
            };
            assert_eq!(choices(&row.dates), 1, "{other}");
            store.dismiss_calendar_proposal(row.id, later()).unwrap();
            tick(&store, "announcement/1", false);
            assert!(after_a_sync(&store, &course).is_empty());
            let left = own_scan(&store, &course).unwrap();
            assert_eq!(choices(&left.dates), 0, "{other}");
        }
    }

    /// Two later announcements are read instead of the one that gave the dates, which is still
    /// there: its proposal waits.
    #[test]
    fn a_proposal_waits_while_its_announcement_isnt_read() {
        for with_outline in [true, false] {
            let (store, course) = demo();
            let first = match with_outline {
                true => "Reading week: October 26-30, 2026 (no classes).",
                false => DATES,
            };
            if !with_outline {
                outline(&store, "The dates are announced on the course page.");
            }
            announce(&store, "1", first, "2026-09-02");
            let row = after_a_sync(&store, &course).remove(0);
            two_take_its_place(&store, &course);
            assert_eq!(after_a_sync(&store, &course), std::slice::from_ref(&row));
            assert_eq!(own_scan(&store, &course).unwrap().id, row.id);
            // Also when it is edited, as long as it still says them.
            let edited = format!("{first}\nSee you soon.");
            announce(&store, "1", &edited, "2026-09-02");
            not_read_any_more(&store, "1");
            assert_eq!(after_a_sync(&store, &course), std::slice::from_ref(&row));
            assert_eq!(own_scan(&store, &course).unwrap().id, row.id);
            // Another date is news all the same.
            let news = "Classes begin Wednesday, September 9, 2026.";
            announce(&store, "9", news, "2026-09-06");
            let found = after_a_sync(&store, &course).remove(0);
            assert_ne!(found.id, row.id);
            let first_class = found.dates.iter().find(|d| d.kind == DateKind::FirstClass);
            let first_class = first_class.unwrap();
            let others = first_class.alternatives.iter().map(|other| other.date);
            let mut days = others.chain([first_class.date]);
            assert!(days.any(|day| day == date("2026-09-09")));
        }
    }

    /// An announcement repeats a date of the waiting proposal: it keeps its number and gets the
    /// new quote. Dismissed, the dates don't come back when the announcement is edited, nor when
    /// the same outline is uploaded again.
    #[test]
    fn the_same_dates_in_more_words_are_the_same_proposal() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        let welcome = "Classes begin Tuesday, September 8, 2026.";
        announce(&store, "1", welcome, "2026-09-02");
        let now = after_a_sync(&store, &course).remove(0);
        assert_eq!((now.id, &now.calendar), (row.id, &row.calendar));
        assert_eq!(now.manifest.len(), 2);
        let quoted = quoted_materials(&now.dates, &now.checks.conflicts);
        assert!(quoted.contains(material("announcement/1").as_str()));
        store.dismiss_calendar_proposal(row.id, later()).unwrap();
        announce(&store, "1", &format!("{welcome} Room 12."), "2026-09-02");
        assert!(after_a_sync(&store, &course).is_empty());
        remove(&store, OUTLINE);
        let (kind, title) = (MaterialKind::File, "Course outline (1).pdf");
        put(&store, "file/again", kind, title, DATES, "2026-09-20");
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// The dates in force count as an estimate, as the outline numbers no week. An announcement
    /// shows the numbers: accepting its proposal ends the estimate.
    #[test]
    fn an_announcement_that_shows_what_was_missing_is_offered() {
        let (store, course) = demo();
        let (classes, weeks) = DATES.split_at(DATES.find("Week 2").unwrap());
        outline(&store, classes);
        let row = after_a_sync(&store, &course).remove(0);
        let accept = |id| store.accept_calendar_proposal(id, None, later()).unwrap();
        let in_doubt = |row: &CalendarRow| row.in_doubt(&store.calendar_staleness(row).unwrap());
        assert!(in_doubt(&accept(row.id)));
        assert!(after_a_sync(&store, &course).is_empty());
        announce(&store, "1", weeks, "2026-09-02");
        let shown = after_a_sync(&store, &course).remove(0);
        assert!(shown.checks.passing);
        assert_eq!(after_a_sync(&store, &course)[0].id, shown.id);
        assert!(!in_doubt(&accept(shown.id)));
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The outline and an announcement gave the same first class. Without the announcement the
    /// dates are the ones that the student dismissed.
    #[test]
    fn dismissed_dates_that_lost_one_of_two_quotes_arent_found_again() {
        let (store, course) = demo();
        let text = "Classes begin Tuesday, September 8, 2026.";
        announce(&store, "1", text, "2026-09-02");
        let row = after_a_sync(&store, &course).remove(0);
        let quoted = quoted_materials(&row.dates, &row.checks.conflicts);
        assert!(quoted.contains(material("announcement/1").as_str()));
        store.dismiss_calendar_proposal(row.id, later()).unwrap();
        remove(&store, "announcement/1");
        assert_eq!(own_scan(&store, &course), None);
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// Four materials are read. A file that comes takes the place of the last, but none that was
    /// read changed, and neither did a date.
    #[test]
    fn a_file_that_takes_the_place_of_a_page_is_no_news() {
        for posted_before in [false, true] {
            let (store, course) = demo();
            let module = Module {
                id: material("module/1"),
                course_id: COURSE.into(),
                name: "Welcome".into(),
                position: Some(1),
                unlock_at: None,
                week_hint: None,
            };
            store
                .replace_modules(COURSE, std::slice::from_ref(&module))
                .unwrap();
            let page = |page: &str, text: &str| {
                let (id, title) = (format!("page/{page}"), format!("Page {page}"));
                put(&store, &id, MaterialKind::Page, &title, text, "2026-09-01");
                let sql = "UPDATE materials SET module_id = ?2 WHERE id = ?1";
                let ids = (material(&id), module.id.as_str());
                assert_eq!(store.conn().execute(sql, ids).unwrap(), 1);
            };
            for name in ["a", "b", "c"] {
                page(name, &format!("How to find room {name}."));
            }
            let file = |name: &str, title: &str| {
                let (id, day) = (format!("file/{name}"), "2026-09-05");
                put(
                    &store,
                    &id,
                    MaterialKind::File,
                    title,
                    "Bring your books.",
                    day,
                );
            };
            if posted_before {
                file("1", "Course information.pdf");
            }
            let row = after_a_sync(&store, &course).remove(0);
            let read: Vec<&str> = row.manifest.iter().map(|e| &*e.material_id).collect();
            let last_page = material("page/c");
            assert_eq!(read.len(), 4, "{read:?}");
            assert_eq!(read.contains(&last_page.as_str()), !posted_before);
            store.dismiss_calendar_proposal(row.id, later()).unwrap();
            file("2", "Course overview.pdf");
            assert!(after_a_sync(&store, &course).is_empty());
            // The page that wasn't read has other words, and then comes back without a date.
            if posted_before {
                page("c", "How to find the new room.");
                assert!(after_a_sync(&store, &course).is_empty());
                remove(&store, "file/1");
                remove(&store, "file/2");
                assert!(after_a_sync(&store, &course).is_empty());
                assert_eq!(own_scan(&store, &course), None);
            }
            // With a date it is news.
            page("c", "Reading week: October 26-30, 2026 (no classes).");
            store
                .conn()
                .execute("DELETE FROM materials WHERE id LIKE '%/file/_'", [])
                .unwrap();
            let news = after_a_sync(&store, &course).remove(0);
            assert_eq!(news.calendar.breaks.len(), 1);
        }
    }

    /// An announcement gives no date of its own, but the number of a week after the break. That
    /// is news, and so is that the number goes with it.
    #[test]
    fn an_announcement_that_moves_the_week_numbers_is_news() {
        let (store, course) = demo();
        let accept = |id| store.accept_calendar_proposal(id, None, later()).unwrap();
        let text = "Classes begin Tuesday, September 8, 2026.\n\
                    Reading week: October 26-30, 2026 (no classes).\n\
                    The last day of classes is Tuesday, December 8, 2026.\n";
        outline(&store, text);
        let row = after_a_sync(&store, &course).remove(0);
        assert!(!row.calendar.breaks[0].numbered);
        accept(row.id);
        let half = "The second half of the course starts in week 9 (November 2, 2026).";
        announce(&store, "1", half, "2026-09-04");
        let news = after_a_sync(&store, &course).remove(0);
        assert!(news.calendar.breaks[0].numbered);
        accept(news.id);
        assert!(after_a_sync(&store, &course).is_empty());
        remove(&store, "announcement/1");
        let before = after_a_sync(&store, &course).remove(0);
        assert!(!before.calendar.breaks[0].numbered);

        // Dismissed with that number, and the announcement taken out: the student's own scan
        // says the other one.
        let (store, course) = demo();
        outline(&store, text);
        announce(&store, "1", half, "2026-09-04");
        let row = after_a_sync(&store, &course).remove(0);
        store.dismiss_calendar_proposal(row.id, later()).unwrap();
        tick(&store, "announcement/1", false);
        let left = own_scan(&store, &course).unwrap();
        assert!(!left.calendar.breaks[0].numbered);
    }

    /// The final exam moves, and the materials have both days: that is news, whoever read the
    /// first one. Two first days aren't, but the student's own scan says them.
    #[test]
    fn a_final_exam_on_another_day_is_news() {
        for by_ai in [false, true] {
            let (store, course) = demo();
            let accept = |id| store.accept_calendar_proposal(id, None, later()).unwrap();
            let schedule = |day: &str| {
                let text = format!("Final exam: {day}, 2026.");
                let (kind, title) = (MaterialKind::Page, "Exam schedule");
                put(&store, "page/exams", kind, title, &text, "2026-11-10");
            };
            let first = after_a_sync(&store, &course).remove(0);
            if by_ai {
                accept(read_by_ai(&store, &first, first.calendar.clone()));
            } else {
                accept(first.id);
            }
            schedule("December 15");
            // The page's day is no news by itself. Beside another one of an announcement it is.
            assert!(after_a_sync(&store, &course).is_empty());
            announce(&store, "1", "Final exam: December 16, 2026.", "2026-11-12");
            let both = after_a_sync(&store, &course).remove(0);
            assert_eq!(exam_days(&both).len(), 2);
            assert_eq!(both.calendar.final_exam_on, None);
            store.dismiss_calendar_proposal(both.id, later()).unwrap();
            remove(&store, "announcement/1");
            assert!(after_a_sync(&store, &course).is_empty());
            let exam = own_scan(&store, &course).unwrap();
            assert_eq!(exam.calendar.final_exam_on, Some(date("2026-12-15")));
            accept(exam.id);
            outline(&store, &format!("{DATES}Final exam: December 16, 2026.\n"));
            let both = after_a_sync(&store, &course).remove(0);
            assert_eq!(both.calendar.final_exam_on, Some(date("2026-12-15")));
            assert_eq!(both.dates.iter().flat_map(|d| &d.alternatives).count(), 1);
            assert_eq!(after_a_sync(&store, &course)[0].id, both.id);
            accept(both.id);
            assert!(after_a_sync(&store, &course).is_empty());
        }
    }

    /// The AI found the day of the final exam and the scan's proposal, which the student has
    /// decided about, didn't: another day is news all the same, and the same one isn't.
    #[test]
    fn another_day_than_the_final_exam_that_an_ai_read_is_news() {
        for dismissed in [false, true] {
            for (day, news) in [(15, false), (17, true)] {
                let (store, course) = demo();
                let row = after_a_sync(&store, &course).remove(0);
                let mut calendar = row.calendar.clone();
                calendar.final_exam_on = Some(date("2026-12-15"));
                if dismissed {
                    dismiss(&store, row.id);
                }
                let read = read_by_ai(&store, &row, calendar);
                accept(&store, read);
                assert!(store.calendar_proposals(COURSE).unwrap().is_empty());
                let text = format!("Final exam: December {day}, 2026.");
                announce(&store, "1", &text, "2026-09-10");
                let asked = !after_a_sync(&store, &course).is_empty();
                assert_eq!(asked, news, "{dismissed} {day}");
            }
        }
    }

    /// The same after the dates were dismissed: another day than they had is news, and a first one
    /// that an announcement gives. One of a page isn't.
    #[test]
    fn another_day_for_a_dismissed_final_exam_is_news() {
        let text = "Final exam: December 16, 2026.";
        for (own, by_note, news) in [
            ("Final exam: December 15, 2026.", true, 1),
            ("", true, 1),
            ("", false, 0),
        ] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}{own}"));
            let row = after_a_sync(&store, &course).remove(0);
            store.dismiss_calendar_proposal(row.id, later()).unwrap();
            match by_note {
                true => announce(&store, "1", text, "2026-09-20"),
                false => {
                    let (kind, title) = (MaterialKind::Page, "Exam schedule");
                    put(&store, "page/exams", kind, title, text, "2026-09-20");
                }
            }
            let asked = after_a_sync(&store, &course).len();
            assert_eq!(asked, news, "{own} {by_note}");
        }
    }

    /// The announcement that gave a date is deleted: a waiting proposal goes or loses that date,
    /// and a calendar in force that has it is asked about.
    #[test]
    fn a_date_goes_with_the_announcement_that_gave_it() {
        let (store, course) = demo();
        let text = "Reading week: October 26-30, 2026 (no classes).";
        announce(&store, "1", text, "2026-09-02");
        let row = after_a_sync(&store, &course).remove(0);
        store
            .accept_calendar_proposal(row.id, None, later())
            .unwrap();
        assert!(after_a_sync(&store, &course).is_empty());
        remove(&store, "announcement/1");
        let left = after_a_sync(&store, &course).remove(0);
        assert!(left.calendar.breaks.is_empty());

        // The student takes it out while the proposal waits.
        let (store, course) = demo();
        announce(&store, "1", text, "2026-09-02");
        assert_eq!(after_a_sync(&store, &course)[0].calendar.breaks.len(), 1);
        tick(&store, "announcement/1", false);
        let left = after_a_sync(&store, &course).remove(0);
        assert!(left.calendar.breaks.is_empty());

        // An AI's other dates are in force, which don't have it: what is left of the scan's is
        // still to be decided.
        let (store, course) = demo();
        announce(&store, "1", text, "2026-09-02");
        let mut read = after_a_sync(&store, &course).remove(0);
        read.dates.retain(|date| date.kind != DateKind::BreakSpan);
        read.calendar = corrected_to("2026-09-15", &read);
        read.calendar.breaks.clear();
        let read = read_by_ai(&store, &read, read.calendar.clone());
        store.accept_calendar_proposal(read, None, later()).unwrap();
        assert_eq!(after_a_sync(&store, &course)[0].calendar.breaks.len(), 1);
        remove(&store, "announcement/1");
        let left = after_a_sync(&store, &course).remove(0);
        assert!(left.calendar.breaks.is_empty());
        assert_eq!(first_class(&left), date("2026-09-08"));

        let (store, course) = demo();
        outline(&store, "The dates are announced on the course page.");
        announce(&store, "1", DATES, "2026-09-02");
        assert_eq!(after_a_sync(&store, &course).len(), 1);
        remove(&store, "announcement/1");
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// A day of the outline falls in the week that an announcement gave. Once that is gone, the
    /// outline's words don't keep the whole week.
    #[test]
    fn the_words_of_one_day_dont_keep_a_week() {
        let week = "Reading week: October 26-30, 2026 (no classes).";
        let text = format!("{DATES}No class on Monday, October 26, 2026.\n");
        for change in ["none", "again", "edited"] {
            for accepted in [false, true] {
                let (store, course) = demo();
                outline(&store, &text);
                let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
                let plan = format!("{BARE}Monday, October 26, 2026: no class.\n");
                if change == "edited" {
                    put(&store, "file/plan", kind, title, &plan, "2026-09-01");
                }
                announce(&store, "1", week, "2026-09-02");
                let row = after_a_sync(&store, &course).remove(0);
                let span = |row: &CalendarRow| row.calendar.breaks[0].span;
                assert_eq!(span(&row).end, date("2026-10-30"));
                if accepted {
                    accept(&store, row.id);
                }
                remove(&store, "announcement/1");
                if change == "again" {
                    remove(&store, OUTLINE);
                    let (kind, title) = (MaterialKind::File, "Course outline (1).pdf");
                    put(&store, "file/again", kind, title, &text, "2026-09-01");
                }
                if change == "edited" {
                    outline(&store, &format!("{text}Office hours move."));
                }
                let left = after_a_sync(&store, &course).remove(0);
                assert_eq!(span(&left).end, date("2026-10-26"), "{change} {accepted}");
            }
        }
    }

    /// The AI's calendar of the same materials is in force, and the outline can't be read as
    /// one for a while: the scan's other dates are asked about once more when it is back.
    #[test]
    fn a_proposal_that_went_with_its_words_comes_back_with_them() {
        let (store, course) = demo();
        let found = after_a_sync(&store, &course).remove(0);
        let read = read_by_ai(&store, &found, corrected_to("2026-09-15", &found));
        store.accept_calendar_proposal(read, None, later()).unwrap();
        let only_outline = |read: bool| {
            tick(&store, OUTLINE, read);
        };
        only_outline(false);
        assert!(after_a_sync(&store, &course).is_empty());
        only_outline(true);
        let back = after_a_sync(&store, &course).remove(0);
        assert_eq!(back.calendar, found.calendar);
        // Decided: the AI's calendar answers it for a sync, not for the student's own scan.
        let settled = "UPDATE course_calendars SET state = 'superseded' WHERE id = ?1";
        store.conn().execute(settled, [back.id]).unwrap();
        assert!(after_a_sync(&store, &course).is_empty());
        let asked = own_scan(&store, &course).unwrap();
        assert_eq!(asked.calendar, found.calendar);
        // Their own scan has nothing to say next to the same dates with other topics.
        let mut same = found.calendar.clone();
        same.weeks.clear();
        assert_ne!(same, found.calendar);
        let read = read_by_ai(&store, &found, same);
        store.accept_calendar_proposal(read, None, later()).unwrap();
        assert_eq!(own_scan(&store, &course), None);
    }

    /// The same for one with a week in force that only isn't read.
    #[test]
    fn a_proposal_with_a_kept_week_comes_back_with_its_words() {
        let (store, course) = demo();
        announce(&store, "1", IN_FORCE[0].0, "2026-09-02");
        let found = after_a_sync(&store, &course).remove(0);
        let read = read_by_ai(&store, &found, corrected_to("2026-09-15", &found));
        accept(&store, read);
        two_take_its_place(&store, &course);
        assert_eq!(after_a_sync(&store, &course)[0].calendar, found.calendar);
        tick(&store, OUTLINE, false);
        assert!(after_a_sync(&store, &course).is_empty());
        tick(&store, OUTLINE, true);
        let back = after_a_sync(&store, &course).remove(0);
        assert_eq!(back.calendar, found.calendar);
    }

    /// The same next to the student's own dates: the proposal went before they decided about it.
    #[test]
    fn a_withdrawn_proposal_isnt_an_answer() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        store
            .set_student_calendar(COURSE, Some(&corrected_to("2026-09-15", &row)), later())
            .unwrap();
        for read in [false, true] {
            tick(&store, OUTLINE, read);
            assert_eq!(after_a_sync(&store, &course).len(), usize::from(read));
        }
    }

    /// The outline of the dates in force was uploaded again, or reworded: its new words are
    /// offered, as the old ones are gone.
    #[test]
    fn the_same_dates_with_new_words_settle_a_calendar_that_lost_its_own() {
        for automatic in [true, false] {
            for uploaded_again in [true, false] {
                let (store, course) = demo();
                let row = after_a_sync(&store, &course).remove(0);
                store
                    .accept_calendar_proposal(row.id, None, later())
                    .unwrap();
                assert_eq!(own_scan(&store, &course), None);
                if uploaded_again {
                    remove(&store, OUTLINE);
                    let (kind, title) = (MaterialKind::File, "Course outline (1).pdf");
                    put(&store, "file/again", kind, title, DATES, "2026-09-20");
                } else {
                    outline(&store, &DATES.replace("Classes begin", "Classes start"));
                }
                scan_course(&store, &course, at(), automatic).unwrap();
                let again = store.calendar_proposals(COURSE).unwrap().remove(0);
                assert_eq!(again.calendar, row.calendar);
                let accepted = store.accept_calendar_proposal(again.id, None, later());
                let staleness = store.calendar_staleness(&accepted.unwrap()).unwrap();
                assert!(!staleness.stale);
                scan_course(&store, &course, at(), automatic).unwrap();
                assert!(store.calendar_proposals(COURSE).unwrap().is_empty());
            }
        }
    }

    /// While the changed outline can't be read, nobody knows whether it still gives the dates.
    #[test]
    fn a_proposal_waits_while_its_outline_cant_be_read() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        unreadable(&store, OUTLINE, "another file");
        assert_eq!(after_a_sync(&store, &course)[0].id, row.id);
        assert_eq!(own_scan(&store, &course), None);
        assert_eq!(after_a_sync(&store, &course)[0].id, row.id);
        // One date in an announcement doesn't replace them all.
        let welcome = "Classes begin Tuesday, September 8, 2026.";
        announce(&store, "1", welcome, "2026-09-02");
        assert_eq!(after_a_sync(&store, &course)[0].id, row.id);
        // Nor does another day, alone or with a date that the outline hadn't.
        let later = "Classes begin Wednesday, September 9, 2026.";
        for and in ["", "Final exam: December 15, 2026."] {
            announce(&store, "1", &format!("{later}\n{and}"), "2026-09-02");
            assert_eq!(after_a_sync(&store, &course)[0].id, row.id, "{and}");
        }
        remove(&store, "announcement/1");
        // Nor with the first week of a schedule, where the outline had none.
        let (classes, _) = DATES.split_at(DATES.find("Week 2").unwrap());
        outline(&store, classes);
        let bare = after_a_sync(&store, &course).remove(0);
        assert_eq!(bare.dates.len(), 2);
        unreadable(&store, OUTLINE, "another file");
        let week = format!("{welcome}\nWeek 2 (September 15, 2026): read the first chapter");
        announce(&store, "1", &week, "2026-09-02");
        assert_eq!(after_a_sync(&store, &course)[0].id, bare.id);
        remove(&store, "announcement/1");
        // Another material that can't be read keeps no proposal, nor one the student took out.
        let (kind, title) = (MaterialKind::File, "Schedule.pdf");
        put(&store, "file/schedule", kind, title, "", "2026-09-20");
        outline(&store, "The dates will be posted here.");
        assert!(after_a_sync(&store, &course).is_empty());
        outline(&store, DATES);
        assert_eq!(
            first_class(&after_a_sync(&store, &course)[0]),
            date("2026-09-08")
        );
        unreadable(&store, OUTLINE, "another file");
        tick(&store, OUTLINE, false);
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The same with the calendar in force: an announcement with one of its dates isn't asked
    /// about, another outline with all of them is.
    #[test]
    fn one_date_isnt_offered_while_the_outline_in_force_cant_be_read() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        store
            .accept_calendar_proposal(row.id, None, later())
            .unwrap();
        unreadable(&store, OUTLINE, "another file");
        let welcome = "Classes begin Tuesday, September 8, 2026.";
        announce(&store, "1", welcome, "2026-09-02");
        assert!(after_a_sync(&store, &course).is_empty());
        // Nor with the day of the exam beside it, nor next to the student's own dates.
        let exam = "Final exam: December 15, 2026.";
        announce(&store, "2", exam, "2026-09-10");
        assert!(after_a_sync(&store, &course).is_empty());
        let other = demo();
        let first = after_a_sync(&other.0, &other.1).remove(0);
        let own = corrected_to("2026-09-10", &accept(&other.0, first.id));
        other
            .0
            .set_student_calendar(COURSE, Some(&own), later())
            .unwrap();
        unreadable(&other.0, OUTLINE, "another file");
        announce(&other.0, "1", welcome, "2026-09-02");
        assert!(after_a_sync(&other.0, &other.1).is_empty());
        // Another day is.
        let later = "Classes begin Wednesday, September 9, 2026.";
        announce(&store, "1", later, "2026-09-02");
        let news = after_a_sync(&store, &course).remove(0);
        assert_eq!(first_class(&news), date("2026-09-09"));
        dismiss(&store, news.id);
        let (kind, title) = (MaterialKind::File, "Course outline (1).pdf");
        let moved = DATES.replace("Tuesday, December 8", "Wednesday, December 9");
        put(&store, "file/again", kind, title, &moved, "2026-09-20");
        let news = after_a_sync(&store, &course).remove(0);
        let last_class = news.calendar.segments[0].last_class;
        assert_eq!(last_class, Some(date("2026-12-09")));
    }

    /// While the outline in force can't be read, another material with all of its days is offered:
    /// the dates get words that are there, or other week numbers.
    #[test]
    fn all_dates_are_offered_while_the_outline_cant_be_read() {
        let zero = "Week 0 (September 8, 2026): Welcome\n";
        for (more, number, accepted) in [("", 1, true), (zero, 0, true), (zero, 0, false)] {
            let (store, course) = demo();
            outline(&store, BARE);
            let row = after_a_sync(&store, &course).remove(0);
            if accepted {
                accept(&store, row.id);
            }
            unreadable(&store, OUTLINE, "another file");
            assert_eq!(after_a_sync(&store, &course).is_empty(), accepted);
            let (kind, title) = (MaterialKind::Page, "Course schedule");
            let text = format!("{BARE}{more}");
            put(&store, "page/plan", kind, title, &text, "2026-09-04");
            let news = after_a_sync(&store, &course).remove(0);
            assert_eq!(news.calendar.segments[0].first_week_number, number);
            accept(&store, news.id);
            assert!(after_a_sync(&store, &course).is_empty());
        }
    }

    /// An old file that can't be read any more holds nothing back, once other dates than its own
    /// are in force.
    #[test]
    fn an_old_file_that_cant_be_read_holds_nothing_back() {
        let (store, course) = demo();
        let week = "Reading week: October 26-30, 2026 (no classes).";
        outline(&store, &format!("{DATES}{week}\n"));
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        unreadable(&store, OUTLINE, "another file");
        let (kind, title) = (MaterialKind::File, "Course outline (1).pdf");
        let moved = DATES.replace("Tuesday, December 8", "Wednesday, December 9");
        put(&store, "file/again", kind, title, &moved, "2026-09-20");
        let news = after_a_sync(&store, &course).remove(0);
        accept(&store, news.id);
        put(&store, "file/again", kind, title, DATES, "2026-09-20");
        let back = after_a_sync(&store, &course).remove(0);
        let last_class = back.calendar.segments[0].last_class;
        assert_eq!(last_class, Some(date("2026-12-08")));
    }

    /// A proposal that went with its words, came back and was dismissed stays decided, also when
    /// the dismissed one is deleted after 30 days.
    #[test]
    fn a_proposal_that_came_back_is_decided_for_good() {
        let (store, course) = demo();
        let found = after_a_sync(&store, &course).remove(0);
        let read = read_by_ai(&store, &found, corrected_to("2026-09-15", &found));
        store.accept_calendar_proposal(read, None, later()).unwrap();
        for read in [false, true] {
            tick(&store, OUTLINE, read);
            assert_eq!(after_a_sync(&store, &course).len(), usize::from(read));
        }
        let back = store.calendar_proposals(COURSE).unwrap().remove(0);
        let long_ago = later() - chrono::Duration::days(31);
        store.dismiss_calendar_proposal(back.id, long_ago).unwrap();
        store.prune_dismissed_calendars(later()).unwrap();
        assert!(after_a_sync(&store, &course).is_empty());
        announce(&store, "1", "Welcome to the course.", "2026-09-01");
        assert!(after_a_sync(&store, &course).is_empty());

        // An AI's calendar of the same dates that left something open, and the student didn't
        // take the scan's, which leaves nothing open.
        let (store, course) = demo();
        let mut read = after_a_sync(&store, &course).remove(0);
        assert!(read.checks.passing);
        let open = NotShown {
            code: NotShownCode::WeekNumbers,
            segment: 0,
            date: None,
            end: None,
            week: None,
            evidence: Vec::new(),
        };
        (read.checks.passing, read.checks.not_shown) = (false, vec![open]);
        let read = read_by_ai(&store, &read, read.calendar.clone());
        store.accept_calendar_proposal(read, None, later()).unwrap();
        let found = after_a_sync(&store, &course).remove(0);
        store.dismiss_calendar_proposal(found.id, long_ago).unwrap();
        store.prune_dismissed_calendars(later()).unwrap();
        assert!(after_a_sync(&store, &course).is_empty());
    }

    const BARE: &str = "Classes begin Tuesday, September 8, 2026.\n\
                        The last day of classes is Tuesday, December 8, 2026.\n";

    /// The outline numbers no week, and something new says that the first one is week 0. (The
    /// other days are the same.)
    #[test]
    fn a_first_week_0_is_news() {
        let table = "Week 0 (September 8, 2026): Welcome\n\
                     Week 1 (September 15, 2026): Basics\n\
                     Week 12 (December 1, 2026): Review\n";
        for automatic in [true, false] {
            for (id, kind, title) in [
                ("announcement/1", MaterialKind::Announcement, "News"),
                ("page/plan", MaterialKind::Page, "Course schedule"),
            ] {
                let (store, course) = demo();
                outline(&store, BARE);
                let row = after_a_sync(&store, &course).remove(0);
                assert_eq!(row.calendar.segments[0].first_week_number, 1);
                accept(&store, row.id);
                put(&store, id, kind, title, table, "2026-09-04");
                scan_course(&store, &course, at(), automatic).unwrap();
                let news = store.calendar_proposals(COURSE).unwrap().remove(0);
                assert_eq!(news.calendar.segments[0].first_week_number, 0, "{title}");
                accept(&store, news.id);
                assert!(after_a_sync(&store, &course).is_empty());
                remove(&store, id);
                let back = after_a_sync(&store, &course).remove(0);
                assert_eq!(back.calendar.segments[0].first_week_number, 1);
            }
        }
    }

    /// The day of a final exam comes while a proposal waits: the proposal gets it.
    #[test]
    fn a_waiting_proposal_gets_the_day_of_the_final_exam() {
        for automatic in [true, false] {
            let (store, course) = demo();
            after_a_sync(&store, &course);
            let exam = "Final exam: December 15, 2026.";
            announce(&store, "1", exam, "2026-09-10");
            scan_course(&store, &course, at(), automatic).unwrap();
            let rows = store.calendar_proposals(COURSE).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].calendar.final_exam_on, Some(date("2026-12-15")));
        }
    }

    /// An announcement moves the final exam: it keeps its old line, or another one takes its
    /// place among those that are read.
    #[test]
    fn a_final_exam_that_an_announcement_moves_is_news() {
        let (first, moved) = (
            "Final exam: December 15, 2026.",
            "Final exam: December 17, 2026.",
        );
        for accepted in [true, false] {
            for same_one in [true, false] {
                let (store, course) = demo();
                announce(&store, "1", first, "2026-08-25");
                let row = after_a_sync(&store, &course).remove(0);
                assert_eq!(row.calendar.final_exam_on, Some(date("2026-12-15")));
                if accepted {
                    accept(&store, row.id);
                }
                if same_one {
                    let both = format!("{first}\nUpdate: {moved}");
                    announce(&store, "1", &both, "2026-08-25");
                } else {
                    announce(&store, "8", "Welcome to the course.", "2026-09-07");
                    announce(&store, "9", moved, "2026-09-08");
                }
                let news = after_a_sync(&store, &course).remove(0);
                let mut exams = news.dates.iter().filter(|d| d.kind == DateKind::FinalExam);
                let exam = exams.next().unwrap();
                let others = exam.alternatives.iter().map(|other| other.date);
                let days: Vec<NaiveDate> = others.chain([exam.date]).collect();
                assert!(days.contains(&date("2026-12-17")), "{days:?}");
            }
        }
    }

    /// The outline changes and has the day of the final exam now: a sync asks nothing.
    #[test]
    fn a_first_final_exam_in_a_changed_outline_is_no_news() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        outline(&store, &format!("{DATES}Final exam: December 15, 2026.\n"));
        assert!(after_a_sync(&store, &course).is_empty());
        let asked = own_scan(&store, &course).unwrap();
        assert_eq!(asked.calendar.final_exam_on, Some(date("2026-12-15")));
    }

    /// The student dismissed the outline's dates, and others are in force. An announcement says
    /// their first class: no news to a sync if they are the course's own answer, which a copy of
    /// another course's dates isn't, nor are those of 0.1. The student's own scan says it.
    #[test]
    fn a_day_in_force_answers_for_the_courses_own_dates_only() {
        for (fingerprint, news) in [
            ("user", false),
            ("copied", true),
            (MIGRATED_FINGERPRINT, true),
        ] {
            let (store, course) = demo();
            let row = after_a_sync(&store, &course).remove(0);
            store.dismiss_calendar_proposal(row.id, later()).unwrap();
            let mut calendar = corrected_to("2026-09-10", &row);
            calendar.segments[0].last_class = Some(date("2026-12-09"));
            let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
            let id = saved.unwrap().unwrap().id;
            let sql = "UPDATE course_calendars SET fingerprint = ?2 WHERE id = ?1";
            assert_eq!(store.conn().execute(sql, (id, fingerprint)).unwrap(), 1);
            assert!(after_a_sync(&store, &course).is_empty());
            let first = "Classes begin Thursday, September 10, 2026.";
            announce(&store, "1", first, "2026-09-04");
            let asked = !after_a_sync(&store, &course).is_empty();
            assert_eq!(asked, news, "{fingerprint}");
            assert!(own_scan(&store, &course).is_some(), "{fingerprint}");
        }
    }

    const WEEK: &str = "Reading week: October 26-30, 2026 (no classes).";

    /// The student accepted a reading week that only the AI found, and saved another one since.
    /// An announcement that names the AI's is asked about once, like one that names a third.
    #[test]
    fn a_week_of_an_ai_that_the_student_changed_is_asked_about_once() {
        let more = "We don't meet in the last full week of October.\n";
        let third = "Reading week: October 19-23, 2026 (no classes).";
        for text in [WEEK, third] {
            let (store, course) = demo();
            outline(&store, &format!("{BARE}{more}"));
            let found = after_a_sync(&store, &course).remove(0);
            dismiss(&store, found.id);
            let read = read_by_ai_with_a_week(&store, &found, more.trim());
            let mut calendar = accept(&store, read).calendar;
            calendar.breaks[0].span = DateSpan {
                start: date("2026-11-09"),
                end: date("2026-11-13"),
            };
            let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
            assert!(saved.unwrap().is_some());
            announce(&store, "1", text, "2026-09-04");
            let asked = after_a_sync(&store, &course).remove(0);
            dismiss(&store, asked.id);
            assert!(after_a_sync(&store, &course).is_empty(), "{text}");
            announce(&store, "2", "The room has changed.", "2026-09-05");
            assert!(after_a_sync(&store, &course).is_empty(), "{text}");
        }
    }

    /// The student accepted what an AI read, and changed a date of it. Another outline in the place
    /// of the one it read is asked about, as after a proposal of the scan: with the same days, or
    /// without the reading week that is in force.
    #[test]
    fn another_outline_is_asked_about_after_dates_of_an_ai() {
        for by_ai in [true, false] {
            for text in [
                format!("{BARE}{WEEK}\nOffice hours move."),
                BARE.to_string(),
            ] {
                let (store, course) = demo();
                outline(&store, &format!("{BARE}{WEEK}"));
                let found = after_a_sync(&store, &course).remove(0);
                let id = match by_ai {
                    true => read_by_ai(&store, &found, found.calendar.clone()),
                    false => found.id,
                };
                let mut calendar = accept(&store, id).calendar;
                calendar.segments[0].first_class = date("2026-09-10");
                let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
                assert!(saved.unwrap().is_some());
                assert!(after_a_sync(&store, &course).is_empty());
                remove(&store, OUTLINE);
                let (kind, title) = (MaterialKind::File, "Course outline (1).pdf");
                put(&store, "file/again", kind, title, &text, "2026-09-02");
                let asked = after_a_sync(&store, &course).remove(0);
                assert_eq!(first_class(&asked), date("2026-09-08"), "{by_ai} {text}");
            }
        }
    }

    /// Two readings with AI gave two weeks, and the student accepted one after the other. The
    /// first one is asked about when an announcement names it: the dates aren't their own.
    #[test]
    fn an_earlier_reading_doesnt_answer_next_to_a_later_one() {
        let (store, course) = demo();
        let more = "We don't meet in the last full week of October.\n";
        outline(&store, &format!("{BARE}{more}"));
        let found = after_a_sync(&store, &course).remove(0);
        dismiss(&store, found.id);
        let first = read_by_ai_with_a_week(&store, &found, more.trim());
        let first = accept(&store, first);
        let mut second = first.clone();
        let week = second.dates.iter_mut().find(|d| d.end.is_some()).unwrap();
        (week.date, week.end) = (date("2026-11-09"), Some(date("2026-11-13")));
        second.calendar.breaks[0].span = DateSpan {
            start: date("2026-11-09"),
            end: date("2026-11-13"),
        };
        let read = read_by_ai(&store, &second, second.calendar.clone());
        accept(&store, read);
        assert!(after_a_sync(&store, &course).is_empty());
        announce(&store, "1", WEEK, "2026-09-04");
        let asked = after_a_sync(&store, &course).remove(0);
        let named = first.calendar.breaks[0].span;
        assert!(asked.calendar.breaks.iter().any(|b| b.span == named));
    }

    /// The scan's question about its own dates waits when the student accepts an AI's, and when
    /// they save others. An announcement takes its week back: the rest of it is still asked about.
    #[test]
    fn a_question_of_the_scan_goes_on_next_to_dates_made_from_an_ais() {
        let (store, course) = demo();
        let words = "We don't meet in the last full week of October.";
        outline(&store, &format!("{BARE}{words}\n"));
        let found = after_a_sync(&store, &course).remove(0);
        let other = "Reading week: November 2-6, 2026 (no classes).";
        announce(&store, "1", other, "2026-09-02");
        let asked = after_a_sync(&store, &course).remove(0);
        assert_eq!(asked.calendar.breaks.len(), 1);
        let read = read_by_ai_with_a_week(&store, &found, words);
        let current = accept(&store, read);
        let own = corrected_to("2026-09-10", &current);
        let saved = store.set_student_calendar(COURSE, Some(&own), later());
        assert!(saved.unwrap().is_some());
        assert_eq!(after_a_sync(&store, &course)[0].id, asked.id);
        let edited = "The midterm covers weeks 1 to 5.";
        announce(&store, "1", edited, "2026-09-02");
        let left = after_a_sync(&store, &course).remove(0);
        assert!(left.calendar.breaks.is_empty());
    }

    /// An outline in which an AI found more than the scan does is uploaded again, and another one
    /// changes: the file still says the AI's week, so a sync doesn't offer to drop it.
    #[test]
    fn an_outline_uploaded_again_keeps_what_an_ai_read_in_it() {
        let (store, course) = demo();
        let words = "We don't meet in the last full week of October.";
        let text = format!("{BARE}{words}\n");
        outline(&store, &text);
        let kind = MaterialKind::File;
        let plan = |more: &str| {
            let text = format!("Week 1: Basics\nWeek 2: Cells\n{more}");
            put(
                &store,
                "file/plan",
                kind,
                "Course schedule.pdf",
                &text,
                "2026-09-01",
            );
        };
        plan("");
        let found = after_a_sync(&store, &course).remove(0);
        assert_eq!(found.manifest.len(), 2);
        dismiss(&store, found.id);
        let read = read_by_ai_with_a_week(&store, &found, words);
        accept(&store, read);
        remove(&store, OUTLINE);
        let title = "Course outline (1).pdf";
        put(&store, "file/again", kind, title, &text, "2026-09-01");
        plan("Bring a calculator.");
        assert!(after_a_sync(&store, &course).is_empty());
        // Once no file says it, it is asked about.
        put(&store, "file/again", kind, title, BARE, "2026-09-01");
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// The student's own scan asks about the outline's first class, which they had dismissed.
    /// An announcement then says the one in force: both days are decided, and the question goes.
    #[test]
    fn the_day_in_force_ends_a_question_of_the_own_scan() {
        let (store, course) = demo();
        outline(&store, BARE);
        let other = "Classes begin Tuesday, September 15, 2026.";
        announce(&store, "1", other, "2026-09-02");
        let row = after_a_sync(&store, &course).remove(0);
        dismiss(&store, row.id);
        let mut own = corrected_to("2026-09-10", &row);
        own.segments[0].last_class = Some(date("2026-12-09"));
        let saved = store.set_student_calendar(COURSE, Some(&own), later());
        assert!(saved.unwrap().is_some());
        tick(&store, "announcement/1", false);
        assert!(after_a_sync(&store, &course).is_empty());
        let asked = own_scan(&store, &course).unwrap();
        assert_eq!(after_a_sync(&store, &course)[0].id, asked.id);
        let confirms = "Classes begin Thursday, September 10, 2026.";
        announce(&store, "2", confirms, "2026-09-04");
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The outline in force can't be read, and the student's own scan asks about what another
    /// page gives. That goes on when an exam day comes, and goes when the page loses its week.
    #[test]
    fn a_question_about_a_part_goes_on_while_the_outline_cant_be_read() {
        let (store, course) = demo();
        let begins = "Classes begin Tuesday, September 8, 2026.";
        let (kind, title) = (MaterialKind::Page, "Course schedule");
        let page = |text: &str| put(&store, "page/plan", kind, title, text, "2026-09-01");
        page(&format!("{begins}\n{WEEK}"));
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        unreadable(&store, OUTLINE, "another file");
        assert!(after_a_sync(&store, &course).is_empty());
        let asked = own_scan(&store, &course).unwrap();
        assert!(asked.calendar.segments[0].last_class.is_none());
        announce(&store, "1", "Final exam: December 15, 2026.", "2026-09-04");
        assert_eq!(after_a_sync(&store, &course)[0].id, asked.id);
        page(begins);
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The student dismissed the outline's dates. Later ones they corrected while accepting them,
    /// and left their reading week out. When an announcement is gone, that week isn't news next
    /// to the dismissed dates: the dates in force told it.
    #[test]
    fn what_the_dates_in_force_told_is_no_news_next_to_dismissed_ones() {
        let (store, course) = demo();
        let first = after_a_sync(&store, &course).remove(0);
        dismiss(&store, first.id);
        let other = "Classes begin Tuesday, September 15, 2026.";
        announce(&store, "1", other, "2026-09-02");
        announce(&store, "2", WEEK, "2026-09-03");
        let row = after_a_sync(&store, &course).remove(0);
        let mut calendar = corrected_to("2026-09-10", &row);
        assert_eq!(calendar.breaks.len(), 1);
        calendar.breaks.clear();
        let edits = Some((calendar, row.dates.clone()));
        store
            .accept_calendar_proposal(row.id, edits, later())
            .unwrap();
        assert!(after_a_sync(&store, &course).is_empty());
        remove(&store, "announcement/1");
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The file with the winter's first class can't be read, and an announcement gives another
    /// day for the fall's. A proposal of the fall alone doesn't take the place of both.
    #[test]
    fn a_proposal_of_two_halves_waits_while_one_cant_be_read() {
        let (store, course) = demo();
        outline(&store, YEAR);
        let winter = "Winter classes begin Monday, January 11, 2027.";
        let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
        put(&store, "file/winter", kind, title, winter, "2026-09-01");
        let row = after_a_sync(&store, &course).remove(0);
        assert_eq!(row.calendar.segments.len(), 2);
        unreadable(&store, "file/winter", "another file");
        assert_eq!(after_a_sync(&store, &course)[0].id, row.id);
        let moved = "Classes begin Wednesday, September 9, 2026.";
        announce(&store, "1", moved, "2026-09-04");
        assert_eq!(after_a_sync(&store, &course)[0].id, row.id);
    }

    /// The student accepted the outline's dates and saved others since: a sync doesn't come back
    /// to it, and their own scan says what the outline has.
    #[test]
    fn the_own_scan_says_what_was_accepted_before() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        let calendar = corrected_to("2026-09-10", &row);
        let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
        assert!(saved.unwrap().is_some());
        announce(&store, "1", "Welcome to the course.", "2026-09-04");
        assert!(after_a_sync(&store, &course).is_empty());
        let asked = own_scan(&store, &course).unwrap();
        assert_eq!(asked.calendar, row.calendar);
    }

    /// A second reading week in the outline is asked about, and gone before the student answers:
    /// the proposal has the dates in force then, and the same sync takes it away.
    #[test]
    fn a_question_that_is_gone_goes_with_the_sync_that_sees_it() {
        let (store, course) = demo();
        announce(
            &store,
            "1",
            "Reading week: October 12-16, 2026 (no classes).",
            "2026-09-04",
        );
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        let second = "Reading week: November 9-13, 2026 (no classes).\n";
        outline(&store, &format!("{DATES}{second}"));
        let asked = after_a_sync(&store, &course).remove(0);
        assert_eq!(asked.checks.conflicts.len(), 1);
        outline(&store, DATES);
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// Another reading week waits for an answer when its announcement is edited: that week goes,
    /// and the day of the final exam comes. The card asks about the exam now.
    #[test]
    fn a_first_final_exam_takes_the_place_of_a_week_that_went() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        let week = "Reading week is November 2-6, 2026.";
        announce(&store, "1", week, "2026-09-02");
        let waiting = after_a_sync(&store, &course);
        assert_eq!(waiting.len(), 1);
        assert!(
            !waiting[0]
                .dates
                .iter()
                .any(|d| d.kind == DateKind::FinalExam)
        );
        announce(&store, "1", "Final exam: December 15, 2026.", "2026-09-02");
        let asked = after_a_sync(&store, &course).remove(0);
        assert_eq!(asked.calendar.final_exam_on, Some(date("2026-12-15")));
        assert!(asked.calendar.breaks.is_empty());
    }

    /// What accepting this card takes away or moves, as code and days.
    fn losses(row: &CalendarRow) -> Vec<String> {
        let changes = row.checks.changes.iter();
        let lost = changes.filter(|change| {
            use ChangeCode::{BreakRemoved, ExamsRemoved, FinalExamMoved, FinalExamRemoved};
            matches!(
                change.code,
                BreakRemoved | ExamsRemoved | FinalExamMoved | FinalExamRemoved
            )
        });
        lost.map(|change| {
            let days = change.params.iter().filter(|param| param.key != "kind");
            let days: Vec<&str> = days.map(|param| &*param.value).collect();
            format!("{} {}", change.code.as_str(), days.join(" "))
        })
        .collect()
    }

    /// Dates in force from announcement 1 (`text`), which isn't read any more, as a newer one
    /// moves the last class.
    fn in_force_and_unread(text: &str, own: bool) -> (Store, Course) {
        let (store, course) = demo();
        announce(&store, "1", text, "2026-09-02");
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        if own {
            let saved = store.set_student_calendar(COURSE, Some(&row.calendar), later());
            assert!(saved.unwrap().unwrap().dates.is_empty());
        }
        two_take_its_place(&store, &course);
        assert!(after_a_sync(&store, &course).is_empty());
        announce(
            &store,
            "5",
            "The last class is on December 4.",
            "2026-09-20",
        );
        (store, course)
    }

    const IN_FORCE: [(&str, &str); 4] = [
        (
            "Reading week: October 26-30, 2026 (no classes).",
            "break_removed 2026-10-26 2026-10-30",
        ),
        (
            "No class on Monday, October 12, 2026.",
            "break_removed 2026-10-12 2026-10-12",
        ),
        (
            "Final exam: December 15, 2026.",
            "final_exam_removed 2026-12-15",
        ),
        (
            "The final exam period is December 10-22, 2026.",
            "exams_removed 2026-12-10 2026-12-22",
        ),
    ];

    /// The announcement that gave the reading week or the exam has no place any more, and a card
    /// asks about another date. What is in force stays on it, with its words, also once the
    /// student has saved the dates as their own; accepting it loses nothing.
    #[test]
    fn a_card_keeps_what_is_in_force_while_its_announcement_isnt_read() {
        for (text, _) in IN_FORCE {
            for own in [false, true] {
                let (store, course) = in_force_and_unread(text, own);
                let before = store.accepted_calendar(COURSE).unwrap().unwrap().calendar;
                let asked = after_a_sync(&store, &course);
                let card = &asked[0];
                assert_eq!(losses(card), [""; 0], "{text} {own}");
                assert_eq!(card.calendar.breaks, before.breaks, "{text} {own}");
                assert_eq!(card.calendar.exam_period, before.exam_period, "{text}");
                assert_eq!(card.calendar.final_exam_on, before.final_exam_on, "{text}");
                let id = material("announcement/1");
                let mut words = card.dates.iter().flat_map(|date| &date.evidence);
                assert!(words.any(|words| words.material_id == id), "{text} {own}");
                assert!(card.manifest.iter().any(|entry| entry.material_id == id));
                assert!(!store.calendar_staleness(card).unwrap().stale);
                // The next sync and the student's own scan find the same.
                assert_eq!(after_a_sync(&store, &course), asked, "{text} {own}");
                assert_eq!(own_scan(&store, &course).unwrap().id, card.id);
                let accepted = accept(&store, card.id);
                assert_eq!(accepted.calendar.final_exam_on, before.final_exam_on);
                assert!(after_a_sync(&store, &course).is_empty(), "{text} {own}");
            }
        }
    }

    /// The same where a link stands between the words that gave the date, also once something else
    /// in the announcement has changed: they are looked up in the text without its addresses, as
    /// they were read.
    #[test]
    fn a_card_keeps_what_is_in_force_with_a_link_between_its_words() {
        let link = "(https://example.edu/2025/11/09/week-7-no-class)";
        let card_of = |text: &str, own: bool, edited: bool| {
            let (store, course) = in_force_and_unread(text, own);
            if edited {
                let text = format!("{text} The room has changed.");
                announce(&store, "1", &text, "2026-09-02");
                not_read_any_more(&store, "1");
            }
            assert!(!reads_note(&store, &course, "1"));
            let card = after_a_sync(&store, &course).remove(0);
            let words = card.dates.iter().flat_map(|date| &date.evidence);
            let quotes: Vec<_> = words.map(|words| words.quote.clone()).collect();
            assert_eq!(losses(&card), [""; 0], "{text} {own} {edited}");
            (card.calendar, card.checks.not_shown, quotes)
        };
        for (text, _) in IN_FORCE {
            for words in [
                "Reading week",
                "No class",
                "Final exam",
                "exam period",
                "2026",
            ] {
                let Some(at) = text.find(words).map(|at| at + words.len()) else {
                    continue;
                };
                let with_link = format!("{} {link}{}", &text[..at], &text[at..]);
                for (own, edited) in [(false, false), (false, true), (true, true)] {
                    let card = card_of(&with_link, own, edited);
                    assert_eq!(card, card_of(text, own, edited), "{with_link} {own}");
                }
            }
        }
    }

    /// Each day off is a date of its own. The first one's announcement has no place any more beside
    /// a newer one and three with main dates of the course.
    #[test]
    fn a_day_off_stays_beside_a_newer_one() {
        let (store, course) = demo();
        let first = "No class on Monday, October 12, 2026.";
        announce(&store, "1", first, "2026-09-10");
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        for (id, text) in [
            ("2", "Reading week: October 26-30, 2026 (no classes)."),
            ("3", "The last class is on December 4."),
            ("4", "The final exam period is December 10-22, 2026."),
            ("5", "No class on Wednesday, November 18, 2026."),
        ] {
            announce(&store, id, text, "2026-09-20");
        }
        assert!(!reads_note(&store, &course, "1"));
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(losses(&card), [""; 0]);
        let accepted = accept(&store, card.id).calendar;
        let off: Vec<NaiveDate> = accepted.breaks.iter().map(|off| off.span.start).collect();
        let days = ["2026-10-12", "2026-10-26", "2026-11-18"].map(date);
        assert_eq!(off, days);
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// It goes once the announcement is gone, or says something else, or the student has taken it
    /// out of the readings. Then the card says in a line what accepting it takes away.
    #[test]
    fn a_card_says_what_it_takes_away_once_the_words_are_gone() {
        for (text, lost) in IN_FORCE {
            for own in [false, true] {
                for how in ["gone", "edited", "taken out"] {
                    let (store, course) = in_force_and_unread(text, own);
                    assert_eq!(losses(&after_a_sync(&store, &course)[0]), [""; 0]);
                    let kind = MaterialKind::Announcement;
                    let (id, news) = ("announcement/1", "The room has changed.");
                    match how {
                        "gone" => remove(&store, id),
                        "edited" => put(&store, id, kind, "Midterm", news, "2026-09-02"),
                        _ => tick(&store, id, false),
                    }
                    let card = after_a_sync(&store, &course).remove(0);
                    assert_eq!(losses(&card), [lost], "{text} {own} {how}");
                }
            }
        }
    }

    /// A day that the student has taken out of the dates doesn't come back for its words.
    #[test]
    fn a_card_brings_no_day_back_that_the_student_took_out() {
        for (text, _) in IN_FORCE {
            let (store, course) = in_force_and_unread(text, false);
            let row = store.accepted_calendar(COURSE).unwrap().unwrap();
            let mut own = row.calendar;
            own.breaks.clear();
            (own.exam_period, own.final_exam_on) = (None, None);
            let saved = store.set_student_calendar(COURSE, Some(&own), later());
            saved.unwrap();
            let card = after_a_sync(&store, &course).remove(0).calendar;
            assert!(card.breaks.is_empty(), "{text}");
            assert_eq!((card.exam_period, card.final_exam_on), (None, None));
        }
    }

    /// Next to dates in force that an AI read, the student's own scan says what else it finds. What
    /// only isn't read is nothing else.
    #[test]
    fn the_own_scan_takes_nothing_off_an_ais_dates_that_only_isnt_read() {
        for (text, _) in IN_FORCE {
            let (store, course) = demo();
            announce(&store, "1", text, "2026-09-02");
            let row = after_a_sync(&store, &course).remove(0);
            let read = read_by_ai(&store, &row, row.calendar.clone());
            accept(&store, read);
            two_take_its_place(&store, &course);
            assert_eq!(own_scan(&store, &course), None, "{text}");
            remove(&store, "announcement/1");
            assert!(own_scan(&store, &course).is_some(), "{text}");
        }
    }

    /// A card that an earlier version made without the day in force, and that still waits, gets it.
    #[test]
    fn a_waiting_card_without_the_day_in_force_gets_it() {
        for (text, _) in IN_FORCE {
            let (store, course) = in_force_and_unread(text, false);
            let card = after_a_sync(&store, &course).remove(0);
            let id = material("announcement/1");
            let mut old = card.clone();
            old.calendar.breaks.clear();
            (old.calendar.exam_period, old.calendar.final_exam_on) = (None, None);
            let is_other = |date: &ProposedDate| date.evidence.iter().all(|e| e.material_id != id);
            old.dates.retain(is_other);
            old.manifest.retain(|entry| entry.material_id != id);
            let old = NewCalendarRow {
                course_id: old.course_id,
                origin: old.origin,
                calendar: old.calendar,
                dates: old.dates,
                checks: old.checks,
                manifest: old.manifest,
                fingerprint: old.fingerprint,
                provenance: None,
            };
            store.insert_calendar_proposal(&old, later()).unwrap();
            let waiting = after_a_sync(&store, &course).remove(0);
            assert_eq!(waiting.calendar, card.calendar, "{text}");
            assert_eq!(waiting.dates, card.dates, "{text}");
        }
    }

    /// One of two announcements that gave a day can't be read for now. The card has all its days
    /// nevertheless, the one in force that isn't read among them, so it takes what is new.
    #[test]
    fn a_card_with_dates_in_force_takes_news_while_a_text_cant_be_read() {
        let (store, course) = in_force_and_unread(IN_FORCE[0].0, false);
        let last = "The last class is on December 4. No class after it.";
        announce(&store, "6", last, "2026-09-21");
        let card = after_a_sync(&store, &course).remove(0);
        let quoted = quoted_materials(&card.dates, &card.checks.conflicts);
        assert!(quoted.contains(&*material("announcement/6")));
        unreadable(&store, "announcement/6", "another text");
        let exams = "The final exam period is December 10-22, 2026.";
        announce(&store, "7", exams, "2026-09-22");
        let next = after_a_sync(&store, &course).remove(0);
        assert!(next.id != card.id);
        assert!(next.calendar.exam_period.is_some());
        assert_eq!(next.calendar.breaks.len(), 1);
    }

    /// A newer announcement takes the place of what isn't read: the card shows the new week or
    /// the new day of the exam only, and says in a line what moved.
    #[test]
    fn a_newer_announcement_moves_the_day_in_force() {
        for (n, moved, lost) in [
            (
                0,
                "Reading week is November 9-13, 2026, no classes.",
                IN_FORCE[0].1,
            ),
            (
                2,
                "Final exam: December 17, 2026.",
                "final_exam_moved 2026-12-15 2026-12-17",
            ),
            (3, "The final exam period is December 11-23, 2026.", ""),
        ] {
            for own in [false, true] {
                let (store, course) = in_force_and_unread(IN_FORCE[n].0, own);
                announce(&store, "5", moved, "2026-09-20");
                assert!(!reads_note(&store, &course, "1"));
                let card = after_a_sync(&store, &course).remove(0);
                assert_eq!(losses(&card).join(""), lost, "{own}");
                assert!(card.checks.conflicts.is_empty(), "{moved} {own}");
                let mut dates = card.dates.iter();
                assert!(
                    dates.all(|date| date.alternatives.is_empty()),
                    "{moved} {own}"
                );
                let calendar = accept(&store, card.id).calendar;
                let weeks: Vec<_> = calendar.breaks.iter().map(|off| off.span.start).collect();
                assert_eq!(weeks, [date("2026-11-09")][..usize::from(n == 0)], "{own}");
                assert!(after_a_sync(&store, &course).is_empty(), "{moved} {own}");
            }
        }
    }

    /// An older text says another day: the one in force is the newer one, so both are there to
    /// choose from, as with both read, and accepting the card as it is loses nothing. The same for
    /// an announcement next to one that has no time of posting: nobody knows which is newer.
    #[test]
    fn an_older_text_takes_nothing_from_the_dates_in_force() {
        let cases = [
            (
                "Reading week: October 26-30, 2026 (no classes).",
                "Reading week is November 9-13, 2026, no classes.",
                "2026-11-09",
            ),
            (
                "Final exam: December 15, 2026.",
                "Final exam: December 17, 2026.",
                "2026-12-17",
            ),
        ];
        let others = [
            "in the outline",
            "in a file posted later",
            "posted before",
            "one has no time",
        ];
        let cases = cases.into_iter().flat_map(|case| others.map(|o| (case, o)));
        for ((older, text, day), other) in cases {
            let (store, course) = demo();
            match other {
                "in the outline" => outline(&store, &format!("{DATES}\n{older}")),
                "posted before" => announce(&store, "2", older, "2026-09-01"),
                "in a file posted later" => put(
                    &store,
                    "file/sched",
                    MaterialKind::File,
                    "Course schedule.pdf",
                    older,
                    "2026-09-10",
                ),
                _ => {}
            }
            announce(&store, "1", text, "2026-09-02");
            let signals = store.calendar_signals(COURSE).unwrap();
            let inputs = reading_inputs(&store, &course, at(), &signals).unwrap();
            let found = inputs.scan(None).unwrap();
            let newer = date(day);
            // The student takes the announcement's day.
            let mut own = found.calendar.clone();
            match own.breaks.first_mut() {
                Some(week) => {
                    let end = newer + chrono::Duration::days(4);
                    week.span = DateSpan { start: newer, end };
                }
                None => own.final_exam_on = Some(newer),
            }
            let card = own_scan(&store, &course).unwrap();
            let edited = Some((own, found.dates));
            let chosen = store.accept_calendar_proposal(card.id, edited, later());
            let chosen = chosen.unwrap();
            let has = |row: &CalendarRow| {
                let mut weeks = row.calendar.breaks.iter();
                row.calendar.final_exam_on == Some(newer)
                    || weeks.any(|off| off.span.start == newer)
            };
            assert!(has(&chosen), "{text} {other}");
            not_read_any_more(&store, "1");
            let last = "The last class is on December 4.";
            let mut note = last.to_string();
            if other == "one has no time" {
                let sql = "UPDATE materials SET published_at = NULL WHERE id = ?1";
                let id = material("announcement/1");
                assert_eq!(store.conn().execute(sql, [id]).unwrap(), 1);
                note = format!("{last} {older}");
            }
            announce(&store, "5", &note, "2026-09-20");
            assert!(!reads_note(&store, &course, "1"));
            let card = after_a_sync(&store, &course).remove(0);
            assert!(has(&card), "{text} {other}: {:?}", card.calendar);
            assert_eq!(losses(&card), [""; 0], "{text} {other}");
            let is_choice = |row: &CalendarRow| {
                let mut dates = row.dates.iter();
                dates.any(|date| !date.alternatives.is_empty()) || !row.checks.conflicts.is_empty()
            };
            assert!(is_choice(&card), "{text} {other}");
            assert!(has(&accept(&store, card.id)), "{text} {other}");
        }
    }

    /// "There is no final exam" ends the one in force.
    #[test]
    fn no_final_exam_ends_the_one_in_force() {
        let exam = IN_FORCE[2].0;
        let (store, course) = in_force_and_unread(exam, false);
        let none = "The last class is on December 4. There is no final exam in this course.";
        announce(&store, "5", none, "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(losses(&card), [IN_FORCE[2].1]);
    }

    /// The days that a card gives for the final exam, its own one first.
    fn exam_days(row: &CalendarRow) -> Vec<NaiveDate> {
        let exams = row.dates.iter().filter(|d| d.kind == DateKind::FinalExam);
        let days = exams.flat_map(|exam| {
            let others = exam.alternatives.iter().map(|other| other.date);
            iter::once(exam.date).chain(others)
        });
        days.collect()
    }

    /// The outline has a day for the final exam and a newer announcement another one: the card has
    /// both, next to the one in force. The student chooses the new one, and it is in force with
    /// everything else that the card had. Then an announcement says that there is none: the card
    /// takes it away, with those words, and nothing brings it back.
    #[test]
    fn the_student_chooses_the_day_of_a_final_exam_that_moves() {
        let [old, new] = ["2026-12-14", "2026-12-16"].map(date);
        let (store, course) = demo();
        outline(
            &store,
            &format!("{DATES}Final exam: December 14, 2026.\nWeek 9 (November 3, 2026): Maps\n"),
        );
        let first = accept(&store, after_a_sync(&store, &course).remove(0).id);
        assert_eq!(first.calendar.final_exam_on, Some(old));
        assert!(!first.calendar.weeks.is_empty());
        let moved = "The final exam is on December 16, 2026.";
        announce(&store, "1", moved, "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(exam_days(&card), [old, new]);
        assert_eq!(losses(&card), [""; 0]);
        assert!(!card.checks.passing);
        let mut edits = CourseDatesInput::from(&card.calendar);
        edits.final_exam_on = Some(new);
        let calendar = chosen(&card, Some(edits)).unwrap().unwrap();
        let only_the_day = CourseCalendar {
            final_exam_on: Some(new),
            ..card.calendar.clone()
        };
        assert_eq!(calendar, only_the_day);
        let edited = Some((calendar, card.dates.clone()));
        let row = store.accept_calendar_proposal(card.id, edited, later());
        assert_eq!(row.unwrap().calendar.final_exam_on, Some(new));
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);

        let none = "There is no final exam in this course.";
        announce(&store, "2", none, "2026-10-05");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(losses(&card), ["final_exam_removed 2026-12-16"]);
        assert_eq!(exam_days(&card), []);
        let said = &card.checks.no_final_exam;
        assert_eq!(said.len(), 1);
        assert_eq!(said[0].material_id, material("announcement/2"));
        let quote = "There is no final exam in this course";
        assert_eq!(said[0].quote.as_deref(), Some(quote));
        assert_eq!(card.checks.not_shown, first.checks.not_shown);
        assert_eq!(after_a_sync(&store, &course)[0].id, card.id);
        assert_eq!(accept(&store, card.id).calendar.final_exam_on, None);
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
        // Nor does another card, also where those words aren't read any more.
        not_read_any_more(&store, "2");
        assert!(after_a_sync(&store, &course).is_empty());
        let week = "Reading week: November 9-13, 2026 (no classes).";
        announce(&store, "3", week, "2026-10-12");
        let card = after_a_sync(&store, &course).remove(0);
        assert!(!reads_note(&store, &course, "2"));
        assert_eq!(
            (card.calendar.final_exam_on, exam_days(&card)),
            (None, vec![])
        );
        accept(&store, card.id);
        announce(&store, "4", "Final exam: December 18, 2026.", "2026-11-02");
        let card = after_a_sync(&store, &course).remove(0);
        assert!(exam_days(&card).contains(&date("2026-12-18")));
        assert!(card.checks.no_final_exam.is_empty());
    }

    /// "There is no final exam" is asked about once for each announcement that says so, if a final
    /// exam is in force. Not if a day for it is as new.
    #[test]
    fn no_final_exam_is_asked_about_once() {
        let none = "There is no final exam in this course.";
        let exam = "The final exam is on December 16, 2026.";
        // (Nothing has a day for it, or only the announcement itself.)
        for text in [none.to_string(), format!("{none} {exam}")] {
            let (store, course) = demo();
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(&store, "1", none, "2026-09-20");
            assert!(after_a_sync(&store, &course).is_empty());
            announce(&store, "2", &text, "2026-09-21");
            assert_eq!(after_a_sync(&store, &course).is_empty(), text == none);
        }
        // The outline has a day that was never told: the student's own scan says why it is left
        // out.
        let (store, course) = demo();
        outline(&store, &format!("{DATES}{exam}"));
        announce(&store, "1", none, "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(exam_days(&card), []);
        assert_eq!(card.checks.no_final_exam.len(), 1);

        // The student took that day out of their dates: the outline's words for it bring nothing
        // up, nor those that say the same as they do.
        for (n, text) in [exam, none].into_iter().enumerate() {
            let (store, course) = demo();
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            let row = store.accepted_calendar(COURSE).unwrap().unwrap();
            let own = row.calendar.clone();
            assert_eq!(own.final_exam_on, None);
            store
                .set_student_calendar(COURSE, Some(&own), later())
                .unwrap();
            outline(&store, &format!("{DATES}{exam}"));
            assert!(after_a_sync(&store, &course).is_empty());
            announce(&store, "1", text, "2026-09-20");
            assert_eq!(after_a_sync(&store, &course).len(), 1 - n, "{text}");
        }

        let (store, course) = demo();
        announce(&store, "1", exam, "2026-09-10");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        // Said before the day was given.
        announce(&store, "2", none, "2026-09-09");
        assert!(after_a_sync(&store, &course).is_empty());
        for id in ["3", "4"] {
            announce(&store, id, none, &format!("2026-09-2{id}"));
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(losses(&card), ["final_exam_removed 2026-12-16"]);
            dismiss(&store, card.id);
            assert!(after_a_sync(&store, &course).is_empty(), "{id}");
            let row = store.accepted_calendar(COURSE).unwrap().unwrap();
            assert_eq!(row.calendar.final_exam_on, Some(date("2026-12-16")));
        }
    }

    /// The announcement that there is no final exam goes, or says something else now: what gives a
    /// day for one is asked about again, also where the student never heard of it. Not if the same
    /// words are there again, nor after a sync if the student has taken them out and knows the day.
    /// (The same words say less behind "Evening section:".)
    #[test]
    fn the_day_comes_back_when_nothing_says_there_is_no_final_exam() {
        let none = "There is no final exam in this course.";
        for how in [
            "deleted",
            "edited",
            "of a section",
            "taken out",
            "taken out and edited",
            "posted again",
            "posted again and taken out",
        ] {
            for (was_in_force, says_it) in [(true, "outline"), (true, "note"), (false, "note")] {
                let case = format!("{how} {was_in_force} {says_it}");
                let (store, course) = demo();
                let exam = "Final exam: December 16, 2026.";
                match says_it {
                    "outline" => outline(&store, &format!("{DATES}{exam}")),
                    _ => announce(&store, "0", exam, "2026-09-01"),
                }
                if was_in_force {
                    accept(&store, after_a_sync(&store, &course).remove(0).id);
                }
                announce(&store, "1", none, "2026-09-10");
                let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
                assert_eq!(row.calendar.final_exam_on, None, "{case}");
                assert!(after_a_sync(&store, &course).is_empty(), "{case}");
                if how.starts_with("taken out") {
                    tick(&store, "announcement/1", false);
                }
                if how.ends_with("edited") {
                    announce(&store, "1", "Welcome to the course.", "2026-09-10");
                }
                if how == "of a section" {
                    announce(
                        &store,
                        "1",
                        &format!("Evening section: {none}"),
                        "2026-09-10",
                    );
                }
                if how == "deleted" || how.starts_with("posted again") {
                    remove(&store, "announcement/1");
                }
                if how.starts_with("posted again") {
                    announce(&store, "2", none, "2026-09-11");
                }
                if how == "posted again and taken out" {
                    tick(&store, "announcement/2", false);
                }
                let cards = after_a_sync(&store, &course);
                // (A day they never heard of is news to a sync, however it comes.)
                let is_asked = match how {
                    "taken out" | "posted again and taken out" => !was_in_force,
                    _ => how != "posted again",
                };
                assert_eq!(cards.len(), usize::from(is_asked), "{case}");
                let own = own_scan(&store, &course);
                assert_eq!(own.is_some(), how != "posted again", "{case}");
                let Some(card) = store.calendar_proposals(COURSE).unwrap().pop() else {
                    continue;
                };
                assert_eq!(exam_days(&card), [date("2026-12-16")], "{case}");
                // It waits, and one answer is enough.
                assert_eq!(after_a_sync(&store, &course)[0].id, card.id, "{case}");
                dismiss(&store, card.id);
                assert!(after_a_sync(&store, &course).is_empty(), "{case}");
            }
        }
    }

    /// The announcement that there is no final exam says more now, and isn't read: nothing comes back.
    #[test]
    fn a_note_that_says_more_still_says_that_there_is_no_final_exam() {
        let [week, _, exam, exams] = IN_FORCE.map(|(text, _)| text);
        let (store, course) = demo();
        outline(&store, &format!("{DATES}{week}\n{exams}\n{exam}"));
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        let none = "There is no final exam in this course.";
        announce(&store, "1", none, "2026-09-10");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(losses(&card), [IN_FORCE[2].1]);
        accept(&store, card.id);
        three_other_dates(&store);
        announce(&store, "6", week, "2026-09-16");
        let more = format!("{none} Bring a pen to each quiz.");
        for text in [none, &more] {
            announce(&store, "1", text, "2026-09-10");
            assert!(after_a_sync(&store, &course).is_empty(), "{text}");
            assert!(!reads_note(&store, &course, "1"));
            assert!(own_scan(&store, &course).is_none(), "{text}");
        }
    }

    /// An older announcement says that there is no final exam too, and one between them gives its
    /// day: that counts again once the newest is gone.
    #[test]
    fn an_older_no_final_exam_does_not_keep_the_day_away() {
        let (store, course) = demo();
        let exam = "Final exam: December 16, 2026.";
        for (id, text) in [("1", "This course has no final exam."), ("2", exam)] {
            announce(&store, id, text, &format!("2026-09-0{id}"));
        }
        let first = accept(&store, after_a_sync(&store, &course).remove(0).id);
        assert_eq!(first.calendar.final_exam_on, Some(date("2026-12-16")));
        let none = "There is no final exam in this course.";
        announce(&store, "3", none, "2026-09-03");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(accept(&store, card.id).calendar.final_exam_on, None);
        remove(&store, "announcement/3");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(exam_days(&card), [date("2026-12-16")]);
    }

    /// The announcement is corrected to another course: this one has its final exam again.
    #[test]
    fn the_day_comes_back_when_no_final_exam_is_of_another_course() {
        for (text, is_back) in [
            ("In DEMO205, there is no final exam.", true),
            ("In DEMO205,\nthere is no final exam.", true),
            ("DEMO205: the final exam has been cancelled.", true),
            ("Evening section: there is no final exam.", true),
            (
                "To repeat it: there is no final exam in this course.",
                false,
            ),
        ] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}Final exam: December 16, 2026."));
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            let none = "There is no final exam in this course.";
            announce(&store, "1", none, "2026-09-10");
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(accept(&store, card.id).calendar.final_exam_on, None);
            announce(&store, "1", text, "2026-09-10");
            let cards = after_a_sync(&store, &course);
            let days: Vec<_> = cards.iter().flat_map(exam_days).collect();
            let expected: &[&str] = if is_back { &["2026-12-16"] } else { &[] };
            let expected: Vec<_> = expected.iter().map(|day| date(day)).collect();
            assert_eq!(days, expected, "{text}");
        }
    }

    /// Dates are in force without a final exam, and the outline gives its day later: a sync doesn't
    /// say that. It asks about both days once an announcement gives another one.
    #[test]
    fn an_announced_day_is_news_beside_the_outlines() {
        let (store, course) = demo();
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        outline(&store, &format!("{DATES}Final exam: December 14, 2026."));
        assert!(after_a_sync(&store, &course).is_empty());
        let text = "The final exam will be held on December 16, 2026.";
        announce(&store, "1", text, "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        let mut days = exam_days(&card);
        days.sort();
        assert_eq!(days, ["2026-12-14", "2026-12-16"].map(date));
        // Two announcements with two days are still left to the student's own scan.
        dismiss(&store, card.id);
        let (store, course) = demo();
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        outline(&store, &format!("{DATES}Final exam: December 14, 2026."));
        for (id, day) in [("1", 16), ("2", 17)] {
            let text = format!("The final exam will be held on December {day}, 2026.");
            announce(&store, id, &text, "2026-09-20");
        }
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The student turned "There is no final exam" down, or accepted it and put the day in again, and
    /// took the day out later by themselves: it doesn't come back when that announcement goes.
    #[test]
    fn a_day_that_the_student_took_out_stays_out() {
        for is_accepted in [false, true] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}Final exam: December 16, 2026."));
            let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
            let none = "There is no final exam in this course.";
            announce(&store, "1", none, "2026-09-10");
            let card = after_a_sync(&store, &course).remove(0);
            let save = |calendar: &CourseCalendar| {
                let saved = store.set_student_calendar(COURSE, Some(calendar), later());
                saved.unwrap();
                assert!(after_a_sync(&store, &course).is_empty(), "{is_accepted}");
            };
            match is_accepted {
                true => {
                    accept(&store, card.id);
                    save(&row.calendar);
                }
                false => dismiss(&store, card.id),
            }
            save(&CourseCalendar {
                final_exam_on: None,
                ..row.calendar
            });
            remove(&store, "announcement/1");
            assert!(after_a_sync(&store, &course).is_empty(), "{is_accepted}");
        }
    }

    /// The student confirmed the dates after "There is no final exam", or accepted another card: the
    /// day comes back to these dates too.
    #[test]
    fn the_day_comes_back_to_dates_that_came_later() {
        let none = "There is no final exam in this course.";
        for is_confirmed in [true, false] {
            let (store, course) = demo();
            announce(&store, "0", "Final exam: December 16, 2026.", "2026-09-01");
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(&store, "1", none, "2026-09-10");
            let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
            if is_confirmed {
                let saved = store.confirm_student_calendar(COURSE, &row.calendar, later());
                saved.unwrap();
            } else {
                for (id, text) in [("2", DATES), ("3", IN_FORCE[3].0), ("4", IN_FORCE[0].0)] {
                    announce(&store, id, text, &format!("2026-09-1{id}"));
                }
                let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
                assert!(!reads_note(&store, &course, "0"));
                assert!(row.checks.no_final_exam.is_empty());
            }
            assert!(after_a_sync(&store, &course).is_empty(), "{is_confirmed}");
            remove(&store, "announcement/1");
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(exam_days(&card), [date("2026-12-16")], "{is_confirmed}");
            dismiss(&store, card.id);
            assert!(after_a_sync(&store, &course).is_empty(), "{is_confirmed}");
            assert!(own_scan(&store, &course).is_none(), "{is_confirmed}");
        }
    }

    /// The student turned another day down once, and accepted "There is no final exam" later. Once
    /// that is gone, both days are asked about again: their answer was about an exam in force.
    #[test]
    fn days_that_were_answered_before_come_back_too() {
        let exam = |day: u32| format!("Final exam: December {day}, 2026.");
        for is_taken_out in [false, true] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}{}", exam(18)));
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(&store, "1", &exam(16), "2026-09-10");
            dismiss(&store, after_a_sync(&store, &course).remove(0).id);
            let none = "There is no final exam in this course.";
            announce(&store, "2", none, "2026-09-15");
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            match is_taken_out {
                true => tick(&store, "announcement/2", false),
                false => remove(&store, "announcement/2"),
            }
            // (Who took the words out hears about it from their own scan.)
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.len(), usize::from(!is_taken_out));
            let card = own_scan(&store, &course).unwrap();
            let card = store.calendar_row(card.id).unwrap().unwrap();
            let days = [16, 18].map(|day| date(&format!("2026-12-{day}")));
            assert_eq!(exam_days(&card), days, "{is_taken_out}");
            dismiss(&store, card.id);
            assert!(after_a_sync(&store, &course).is_empty(), "{is_taken_out}");
            assert!(own_scan(&store, &course).is_none(), "{is_taken_out}");
        }
    }

    /// The same where an announcement gave the day that they turned down, and none of these
    /// announcements had a place when they accepted that there is none.
    #[test]
    fn a_day_that_was_answered_before_comes_back_from_a_note() {
        let exam = |day: u32| format!("Final exam: December {day}, 2026.");
        let (store, course) = demo();
        outline(&store, &format!("{DATES}{}", IN_FORCE[3].0));
        announce(&store, "0", &exam(14), "2026-09-04");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        announce(&store, "1", &exam(16), "2026-09-05");
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        three_other_dates(&store);
        let none = "There is no final exam in this course.";
        announce(&store, "5", none, "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        assert!(!reads_note(&store, &course, "1"));
        assert_eq!(accept(&store, card.id).calendar.final_exam_on, None);
        for id in ["0", "5"] {
            remove(&store, &format!("announcement/{id}"));
        }
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(exam_days(&card), [date("2026-12-16")]);
        dismiss(&store, card.id);
        assert!(after_a_sync(&store, &course).is_empty());
        assert!(own_scan(&store, &course).is_none());
    }

    /// "There is no final exam" is gone, and so is every day for one: nothing else that the student
    /// has turned down is asked about again.
    #[test]
    fn what_was_turned_down_stays_so_without_a_day_for_the_exam() {
        let (store, course) = demo();
        let text = format!("{DATES}{}", IN_FORCE[3].0);
        outline(&store, &text);
        announce(&store, "0", "Final exam: December 16, 2026.", "2026-09-04");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        announce(&store, "1", IN_FORCE[0].0, "2026-09-05");
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        three_other_dates(&store);
        let none = "There is no final exam in this course.";
        announce(&store, "5", none, "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        assert!(!reads_note(&store, &course, "1"));
        assert_eq!(accept(&store, card.id).calendar.final_exam_on, None);
        for id in ["0", "5"] {
            remove(&store, &format!("announcement/{id}"));
        }
        assert!(after_a_sync(&store, &course).is_empty());
        assert!(reads_note(&store, &course, "1"));
    }

    /// The student turned a reading week down. It waits again with something new about the final
    /// exam, and goes when that is gone.
    #[test]
    fn a_card_that_was_turned_down_waits_only_for_its_exam() {
        let exam = "Final exam: December 16, 2026.";
        let none = "There is no final exam in this course.";
        for is_taken_away in [true, false] {
            let (store, course) = demo();
            if is_taken_away {
                outline(&store, &format!("{DATES}{exam}"));
            }
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(&store, "1", IN_FORCE[0].0, "2026-09-10");
            dismiss(&store, after_a_sync(&store, &course).remove(0).id);
            let new = if is_taken_away { none } else { exam };
            announce(&store, "2", new, "2026-09-15");
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(card.calendar.breaks.len(), 1);
            assert_eq!(exam_days(&card).is_empty(), is_taken_away);
            match is_taken_away {
                true => remove(&store, "announcement/2"),
                false => announce(&store, "3", none, "2026-09-16"),
            }
            assert!(after_a_sync(&store, &course).is_empty(), "{is_taken_away}");
        }
    }

    /// Announcements of the dates that the outline has, posted on September 12 to 14.
    fn three_other_dates(store: &Store) {
        let first = "First class is Tuesday, September 8, 2026.";
        let last = "Last class is Tuesday, December 8, 2026.";
        for (id, text) in [("2", first), ("3", last), ("4", IN_FORCE[3].0)] {
            announce(store, id, text, &format!("2026-09-1{id}"));
        }
    }

    /// A card without the final exam waits, and its reading week isn't read any more: it goes on
    /// waiting as it is.
    #[test]
    fn a_card_without_the_exam_waits_as_it_is() {
        let (store, course) = demo();
        let exams = IN_FORCE[3].0;
        let text = format!("{DATES}{exams}\nFinal exam: December 16, 2026.");
        outline(&store, &text);
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        announce(&store, "1", IN_FORCE[0].0, "2026-09-05");
        let none = "There is no final exam in this course.";
        announce(&store, "5", none, "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(losses(&card), ["final_exam_removed 2026-12-16"]);
        assert_eq!(card.calendar.breaks.len(), 1);
        three_other_dates(&store);
        let now = after_a_sync(&store, &course).remove(0);
        assert!(!reads_note(&store, &course, "1"));
        assert_eq!((now.id, now.calendar.breaks.len()), (card.id, 1));
    }

    /// The student confirms the dates in force, or saves others without a word about the final
    /// exam: a card that adds its day or takes it away goes on waiting. Not if they said it.
    #[test]
    fn a_card_about_the_final_exam_waits_for_its_own_answer() {
        let exam = "Final exam: December 16, 2026.";
        for adds in [true, false] {
            let (store, course) = demo();
            if !adds {
                outline(&store, &format!("{DATES}{exam}"));
            }
            let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
            let none = "There is no final exam in this course.";
            announce(&store, "1", if adds { exam } else { none }, "2026-09-10");
            let card = after_a_sync(&store, &course).remove(0);
            let saved = store.confirm_student_calendar(COURSE, &row.calendar, later());
            saved.unwrap();
            let waiting = after_a_sync(&store, &course);
            assert_eq!(waiting.len(), 1, "{adds}");
            assert_eq!(waiting[0].id, card.id, "{adds}");
            let saved = store.set_student_calendar(COURSE, Some(&row.calendar), later());
            saved.unwrap();
            assert!(store.calendar_proposals(COURSE).unwrap().is_empty());
            assert!(after_a_sync(&store, &course).is_empty(), "{adds}");
        }
    }

    /// One announcement gave the break in force and said that there is no final exam. It isn't read
    /// any more, and a newer one gives another week: the one in force stays the card's own.
    #[test]
    fn a_break_in_force_gets_no_time_from_what_else_its_note_says() {
        let (store, course) = demo();
        outline(&store, &format!("{DATES}Final exam: December 16, 2026."));
        let both = "Fall break: October 26-30, 2026 (no classes). \
                    There is no final exam in this course.";
        announce(&store, "1", both, "2026-09-10");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        three_other_dates(&store);
        let week = "Reading week: October 19-23, 2026 (no classes).";
        announce(&store, "5", week, "2026-09-15");
        let card = after_a_sync(&store, &course).remove(0);
        assert!(!reads_note(&store, &course, "1"));
        assert_eq!(exam_days(&card), []);
        assert_eq!(card.calendar.breaks[0].span.start, date("2026-10-26"));
        let options = card.checks.conflicts[0].options.iter();
        let options: Vec<NaiveDate> = options.map(|option| option.date).collect();
        assert_eq!(options, [date("2026-10-26"), date("2026-10-19")]);
    }

    /// The first proposal had no final exam, as an announcement said so next to the outline's day,
    /// which the student never saw. A new announcement with another day is asked about, also if the
    /// first one was posted again since, or the student has taken it out.
    #[test]
    fn a_final_exam_after_all_is_asked_about() {
        let exam = |day: u32| format!("Final exam: December {day}, 2026.");
        let none = "There is no final exam in this course.";
        for how in ["there", "posted again", "taken out"] {
            for has_time in [true, false] {
                let (store, course) = demo();
                outline(&store, &format!("{DATES}{}", exam(16)));
                if !has_time {
                    let sql = "UPDATE materials SET published_at = NULL WHERE id = ?1";
                    store.conn().execute(sql, [material(OUTLINE)]).unwrap();
                }
                announce(&store, "1", none, "2026-09-10");
                accept(&store, after_a_sync(&store, &course).remove(0).id);
                match how {
                    "posted again" => {
                        remove(&store, "announcement/1");
                        announce(&store, "2", none, "2026-09-11");
                    }
                    "taken out" => tick(&store, "announcement/1", false),
                    _ => {}
                }
                assert!(after_a_sync(&store, &course).is_empty(), "{how}");
                announce(&store, "3", &exam(18), "2026-09-20");
                let card = after_a_sync(&store, &course).remove(0);
                let days: BTreeSet<NaiveDate> = exam_days(&card).into_iter().collect();
                let both = [16, 18].map(|day| date(&format!("2026-12-{day}")));
                assert_eq!(days, both.into(), "{how} {has_time}");
            }
        }
    }

    /// The same, and what the student can do then.
    #[test]
    fn a_final_exam_after_all_can_be_taken_out_again() {
        let exam = |day: u32| format!("Final exam: December {day}, 2026.");
        let (store, course) = demo();
        outline(&store, &format!("{DATES}{}", exam(16)));
        let none = "There is no final exam in this course.";
        announce(&store, "1", none, "2026-09-10");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        assert!(after_a_sync(&store, &course).is_empty());
        announce(&store, "2", &exam(18), "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(
            exam_days(&card),
            [18, 16].map(|day| date(&format!("2026-12-{day}")))
        );
        assert_eq!(card.calendar.final_exam_on, None);
        // The student takes it out again, and their own scan says that there is none. That card
        // waits for them.
        let (calendar, dates) = (card.calendar.clone(), card.dates.clone());
        let chosen = CourseCalendar {
            final_exam_on: Some(date("2026-12-18")),
            ..calendar
        };
        let row = store.accept_calendar_proposal(card.id, Some((chosen, dates)), later());
        assert!(row.unwrap().calendar.final_exam_on.is_some());
        tick(&store, "announcement/2", false);
        assert!(after_a_sync(&store, &course).is_empty());
        let own = own_scan(&store, &course).unwrap();
        for _ in 0..2 {
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(card.id, own.id);
            assert_eq!(losses(&card), ["final_exam_removed 2026-12-18"]);
        }
    }

    /// A card that waits has a final exam, and a newer announcement says that there is none: the
    /// card loses it. If the announcement that gave it isn't read any more, the student is asked
    /// once they have accepted the card.
    #[test]
    fn no_final_exam_is_heard_while_a_card_waits() {
        for is_read in [true, false] {
            let (store, course) = demo();
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(&store, "1", "Final exam: December 16, 2026.", "2026-09-05");
            for (id, text) in [("2", DATES), ("3", IN_FORCE[0].0)] {
                announce(&store, id, text, &format!("2026-09-1{id}"));
            }
            if !is_read {
                announce(&store, "4", IN_FORCE[3].0, "2026-09-14");
            }
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(card.calendar.final_exam_on, Some(date("2026-12-16")));
            let none = "There is no final exam in this course.";
            announce(&store, "5", none, "2026-09-20");
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(reads_note(&store, &course, "1"), is_read);
            assert_eq!(exam_days(&card).is_empty(), is_read);
            assert_eq!(card.calendar.breaks.len(), 1);
            assert_eq!(after_a_sync(&store, &course)[0].id, card.id);
            let row = accept(&store, card.id);
            let cards = after_a_sync(&store, &course);
            assert_eq!(row.calendar.final_exam_on.is_none(), is_read);
            assert_eq!(cards.is_empty(), is_read);
            if let [card] = &cards[..] {
                assert_eq!(losses(card), ["final_exam_removed 2026-12-16"]);
                assert_eq!(card.calendar.breaks.len(), 1);
            }
        }
    }

    /// A card that moves the final exam in force waits, and neither of the announcements with a day is
    /// read any more. A newer one that there is no final exam is heard all the same.
    #[test]
    fn no_final_exam_is_heard_while_a_card_that_moves_it_waits() {
        let (store, course) = demo();
        outline(&store, &format!("{DATES}{}", IN_FORCE[3].0));
        announce(&store, "0", "Final exam: December 14, 2026.", "2026-09-04");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        announce(&store, "1", "Final exam: December 16, 2026.", "2026-09-05");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(exam_days(&card).len(), 2);
        three_other_dates(&store);
        assert_eq!(after_a_sync(&store, &course)[0].id, card.id);
        let none = "There is no final exam in this course.";
        announce(&store, "5", none, "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        let is_read = ["0", "1"].map(|id| reads_note(&store, &course, id));
        assert_eq!(is_read, [false; 2]);
        assert_eq!(losses(&card), ["final_exam_removed 2026-12-14"]);
    }

    /// "There is no final exam" was posted again: the next cards quote the announcement that the
    /// course has, once, whether it is read or not.
    #[test]
    fn no_final_exam_has_the_announcement_that_is_there() {
        let says_so = |card: &CalendarRow| {
            let said = card.checks.no_final_exam.iter().map(|w| &*w.material_id);
            assert_eq!(said.collect::<Vec<_>>(), [material("announcement/1")]);
            let mut made_from = card.manifest.iter();
            assert!(made_from.any(|entry| entry.material_id == material("announcement/1")));
            assert_eq!(exam_days(card), []);
        };
        for is_read in [true, false] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}Final exam: December 16, 2026."));
            let none = "There is no final exam in this course.";
            announce(&store, "0", none, "2026-09-02");
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            remove(&store, "announcement/0");
            announce(&store, "1", none, "2026-09-03");
            if is_read {
                announce(&store, "2", IN_FORCE[0].0, "2026-09-12");
            } else {
                four_take_the_places(&store, IN_FORCE[0].0);
            }
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(reads_note(&store, &course, "1"), is_read);
            says_so(&card);
            // (Two cards told it now.)
            accept(&store, card.id);
            let moved = "Reading week: November 9-13, 2026 (no classes).";
            announce(&store, "9", moved, "2026-10-12");
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(reads_note(&store, &course, "1"), is_read);
            says_so(&card);
        }
    }

    /// The outline says that there is no final exam, and an announcement gives a day for one: the
    /// student is asked about that day, and the outline takes it away neither before nor after.
    /// Nor does a note about a quiz, the midterm or one section.
    #[test]
    fn only_words_about_the_courses_final_exam_take_it_away() {
        let none = "There is no final exam in this course.";
        let (store, course) = demo();
        outline(&store, &format!("{DATES}{none}"));
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        announce(&store, "1", "Final exam: December 16, 2026.", "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(exam_days(&card), [date("2026-12-16")]);
        assert_eq!(
            accept(&store, card.id).calendar.final_exam_on,
            Some(date("2026-12-16"))
        );
        outline(&store, &format!("{DATES}Two essays. {none}"));
        for text in [
            "There is no quiz this week.",
            "There is no midterm exam in this course.",
            "There is no final exam for the evening section.",
            "Evening section: no final exam.",
        ] {
            announce(&store, text, text, "2026-10-05");
            assert!(after_a_sync(&store, &course).is_empty(), "{text}");
            assert_eq!(own_scan(&store, &course), None, "{text}");
        }
    }

    /// "The final exam on December 14 is cancelled. It will be held on December 16": the course has
    /// one, and a sync asks about its new day. Without a plain day, or where only the room changes, it
    /// says nothing, as the student would have no exam at all.
    #[test]
    fn a_final_exam_that_is_cancelled_for_another_day_is_not_taken_away() {
        let exam = "The final exam is on December 14, 2026.";
        let off = "The final exam on December 14 is cancelled";
        let days = ["2026-12-14", "2026-12-16"].map(date);
        let in_force = || {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}{exam}"));
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            (store, course)
        };
        for text in [
            format!("{off}. It will be held on December 16, 2026 instead."),
            format!("{off}; it will be held on December 16, 2026 instead."),
            "原定12月14日的期末考试已取消。考试顺延至2026年12月16日。".into(),
        ] {
            let (store, course) = in_force();
            announce(&store, "1", &text, "2026-10-05");
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(exam_days(&card), days, "{text}");
            assert!(card.checks.no_final_exam.is_empty(), "{text}");
            assert!(losses(&card).is_empty(), "{text}");
            let asked = card.dates.iter().find(|d| d.kind == DateKind::FinalExam);
            let new = &asked.unwrap().alternatives[0];
            assert_eq!(new.evidence[0].quote.as_deref(), Some(&*text));
            assert_eq!(card.checks.not_shown, [], "{text}");
        }
        for text in [
            format!("{off}. We will reschedule it for later this week."),
            "The final exam on December 14 in Room 204 is cancelled; we are now in Room 310 at the same time."
                .into(),
            "期末考试已取消，新的日期另行通知。".into(),
        ] {
            let (store, course) = in_force();
            announce(&store, "1", &text, "2026-10-05");
            assert!(after_a_sync(&store, &course).is_empty(), "{text}");
            assert_eq!(own_scan(&store, &course), None, "{text}");
        }

        // An outline gives other days beside it: the student compares.
        let (store, course) = demo();
        outline(
            &store,
            &format!("{DATES}{exam}\nThe final exam is cancelled."),
        );
        let card = after_a_sync(&store, &course).remove(0);
        let open = card.checks.not_shown.iter().map(|what| what.code);
        assert_eq!(open.collect::<Vec<_>>(), [NotShownCode::FinalExam]);

        // It is taken away, and then the same announcement says more.
        let (store, course) = in_force();
        announce(&store, "1", &format!("{off}."), "2026-10-05");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(losses(&card), ["final_exam_removed 2026-12-14"]);
        accept(&store, card.id);
        let open = format!("{off}. We will reschedule it for later this week.");
        announce(&store, "1", &open, "2026-10-05");
        assert!(after_a_sync(&store, &course).is_empty());
        let more = format!("{off}. It will be held on December 16, 2026 instead.");
        announce(&store, "1", &more, "2026-10-05");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(exam_days(&card), [days[1], days[0]]);
        assert!(card.checks.no_final_exam.is_empty());
    }

    /// A sync asks once about the day of a final exam that was never told, if an announcement says
    /// it. Not about two such days of two announcements, or one that only the outline gives.
    #[test]
    fn a_final_exam_is_asked_about_once_for_each_day() {
        let exam = |day: u32| format!("The final exam is on December {day}, 2026.");
        let added = |store: &Store, course: &Course| -> Vec<String> {
            let cards = after_a_sync(store, course);
            let changes = cards.iter().flat_map(|card| &card.checks.changes);
            let added = changes.filter(|change| change.code == ChangeCode::FinalExamAdded);
            added.map(|change| change.params[0].value.clone()).collect()
        };
        let in_force = || {
            let (store, course) = demo();
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            (store, course)
        };
        let (store, course) = in_force();
        announce(&store, "1", &exam(15), "2026-10-01");
        assert_eq!(added(&store, &course), ["2026-12-15"]);
        assert_eq!(added(&store, &course), ["2026-12-15"], "it waits");
        let card = store.calendar_proposals(COURSE).unwrap().remove(0);
        dismiss(&store, card.id);
        assert!(after_a_sync(&store, &course).is_empty());
        // Another day was never told, and the first one isn't in force.
        announce(&store, "2", &exam(17), "2026-10-08");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(
            exam_days(&card),
            [17, 15].map(|d| date(&format!("2026-12-{d}")))
        );
        assert_eq!(card.calendar.final_exam_on, Some(date("2026-12-17")));
        accept(&store, card.id);
        assert!(after_a_sync(&store, &course).is_empty());

        let (store, course) = in_force();
        announce(&store, "1", &exam(15), "2026-10-01");
        announce(&store, "2", &exam(17), "2026-10-08");
        assert!(after_a_sync(&store, &course).is_empty(), "one is wrong");
        remove(&store, "announcement/1");
        assert_eq!(added(&store, &course), ["2026-12-17"]);

        let (store, course) = in_force();
        outline(&store, &format!("{DATES}{}", exam(15)));
        assert!(after_a_sync(&store, &course).is_empty(), "the outline's");
        announce(&store, "1", &exam(15), "2026-10-01");
        assert_eq!(added(&store, &course), ["2026-12-15"]);
    }

    /// The student has no final exam because an announcement said so, and a newer one gives its day,
    /// one that they knew. It is asked about once for each such announcement, also if they have
    /// saved their dates since. Not if they took the day out themselves.
    #[test]
    fn a_day_is_news_again_after_no_final_exam() {
        let exam = "The final exam is on December 16, 2026";
        let none = "There is no final exam in this course.";
        let reading_week = "Reading week: October 26-30, 2026 (no classes).";
        for by in ["outline", "announcement", "form since", "form only"] {
            let (store, course) = demo();
            match by {
                "announcement" => announce(&store, "0", &format!("{exam}."), "2026-09-09"),
                _ => outline(&store, &format!("{DATES}{exam}.")),
            }
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            if by != "form only" {
                announce(&store, "1", none, "2026-09-10");
                let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
                assert_eq!(row.calendar.final_exam_on, None);
            }
            if by.starts_with("form") {
                let row = store.accepted_calendar(COURSE).unwrap().unwrap();
                let own = CourseCalendar {
                    final_exam_on: None,
                    ..row.calendar
                };
                let saved = store.set_student_calendar(COURSE, Some(&own), later());
                assert!(saved.unwrap().is_some());
            }
            assert!(after_a_sync(&store, &course).is_empty(), "{by}");
            // Said before the student heard that there is none, and a day that isn't the exam's.
            announce(&store, "2", &format!("{exam}!"), "2026-09-09");
            assert!(after_a_sync(&store, &course).is_empty(), "{by}");
            let other = "The final exam for DEMO205 is on December 16, 2026.";
            announce(&store, "other", other, "2026-09-12");
            assert!(after_a_sync(&store, &course).is_empty(), "{by}");
            for id in ["3", "4"] {
                let text = format!("{exam} after all.");
                announce(&store, id, &text, &format!("2026-09-1{id}"));
                let cards = after_a_sync(&store, &course);
                if by == "form only" {
                    assert!(cards.is_empty());
                    continue;
                }
                assert_eq!(exam_days(&cards[0]), [date("2026-12-16")], "{by} {id}");
                assert_eq!(after_a_sync(&store, &course).len(), 1, "it waits");
                dismiss(&store, cards[0].id);
                assert!(after_a_sync(&store, &course).is_empty(), "{by} {id}");
            }
            let edited = format!("{exam}. Bring a pencil.");
            announce(&store, "2", &edited, "2026-09-09");
            assert!(after_a_sync(&store, &course).is_empty(), "{by}");
            announce(&store, "5", reading_week, "2026-09-18");
            assert_eq!(after_a_sync(&store, &course).len(), 1, "{by}");
        }
    }

    /// A sync asks about a day that an announcement gives for the final exam, not about one that is
    /// only named beside it, whether one is in force or not. The student's own scan reads both.
    #[test]
    fn a_day_that_is_only_named_beside_the_exam_is_no_news() {
        let exam = "The final exam is on December 14, 2026.";
        for text in [
            "The final exam covers everything up to December 4, 2026.",
            "Office hours before the final exam: December 11, 2026.",
            "Final exam topics were discussed on December 3, 2026.",
            "The final exam will not be on December 15, 2026.",
            "The final exam is tentatively on December 15, 2026.",
            "The final exam for DEMO205 is on December 15, 2026.",
        ] {
            for in_force in ["", exam] {
                let (store, course) = demo();
                outline(&store, &format!("{DATES}{in_force}"));
                accept(&store, after_a_sync(&store, &course).remove(0).id);
                announce(&store, "1", text, "2026-09-20");
                assert!(after_a_sync(&store, &course).is_empty(), "{text}");
                // Another announcement with the day itself, or a second sentence of this one.
                announce(
                    &store,
                    "1",
                    &format!("{text} {}", day_of_exam(16)),
                    "2026-09-21",
                );
                let card = after_a_sync(&store, &course).remove(0);
                assert!(exam_days(&card).contains(&date("2026-12-16")), "{text}");
            }
        }
        // Nor does it come with a card about something else, or with the first one.
        let vague = "The final exam is tentatively on December 15, 2026.";
        let (store, course) = demo();
        announce(&store, "1", vague, "2026-09-02");
        let card = after_a_sync(&store, &course).remove(0);
        assert!(exam_days(&card).is_empty());
        accept(&store, card.id);
        let week = "Reading week: October 26-30, 2026 (no classes).";
        announce(&store, "2", week, "2026-09-04");
        let card = after_a_sync(&store, &course).remove(0);
        assert!(exam_days(&card).is_empty());
        let card = own_scans_row(&store, &course);
        assert_eq!(exam_days(&card), [date("2026-12-15")]);
        // The student's own scan told it: it stays on the card that waits.
        let cards = after_a_sync(&store, &course);
        assert_eq!(exam_days(&cards[0]), [date("2026-12-15")]);
        // So does it on the next ones, also once the dates in force are the student's own.
        let mut own = accept(&store, cards[0].id).calendar;
        own.segments[0].last_class = Some(date("2026-12-07"));
        store
            .set_student_calendar(COURSE, Some(&own), later())
            .unwrap();
        announce(&store, "3", "No class on October 12, 2026.", "2026-09-06");
        let cards = after_a_sync(&store, &course);
        assert_eq!(exam_days(&cards[0]), [date("2026-12-15")]);
        // Nor is one of two days that were told a question again, unless the student asks.
        let (store, course) = demo();
        outline(&store, &format!("{DATES}{exam}"));
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        announce(&store, "1", &day_of_exam(16), "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        choose_exam(&store, &card, "2026-12-16");
        let other = "The final exam for DEMO205 is on December 14, 2026.";
        announce(&store, "2", other, "2026-09-21");
        assert!(after_a_sync(&store, &course).is_empty());
        let card = own_scans_row(&store, &course);
        assert_eq!(exam_days(&card).len(), 2);
    }

    /// The announcement that gave the exam's day says it no more. The day isn't proposed again with
    /// the new words, nor does it stay on a card that waits.
    #[test]
    fn a_day_whose_words_were_changed_was_not_told() {
        for text in [
            "The final exam on December 16, 2026 has been postponed.",
            "The final exam is tentatively on December 16, 2026.",
            "The final exam for DEMO205 is on December 16, 2026.",
        ] {
            for is_accepted in [true, false] {
                let (store, course) = demo();
                accept(&store, after_a_sync(&store, &course).remove(0).id);
                announce(&store, "1", &day_of_exam(16), "2026-09-20");
                let card = after_a_sync(&store, &course).remove(0);
                assert_eq!(exam_days(&card), [date("2026-12-16")]);
                if is_accepted {
                    accept(&store, card.id);
                }
                announce(&store, "1", text, "2026-09-20");
                for card in after_a_sync(&store, &course) {
                    assert!(exam_days(&card).is_empty(), "{is_accepted}: {text}");
                }
            }
        }
    }

    /// "There is no final exam" was accepted, then a newer announcement gave a day again. Once that
    /// one is gone, the older one counts again.
    #[test]
    fn no_final_exam_counts_again_once_the_newer_day_is_gone() {
        let none = "There is no final exam in this course.";
        for is_edited in [false, true] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}{}", day_of_exam(14)));
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(&store, "1", none, "2026-09-10");
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(&store, "2", &day_of_exam(16), "2026-09-12");
            let card = after_a_sync(&store, &course).remove(0);
            choose_exam(&store, &card, "2026-12-16");
            assert!(after_a_sync(&store, &course).is_empty());
            match is_edited {
                true => announce(&store, "2", "No class on October 12, 2026.", "2026-09-12"),
                false => remove(&store, "announcement/2"),
            }
            let card = after_a_sync(&store, &course).remove(0);
            let gone = ["final_exam_removed 2026-12-16"];
            assert_eq!(losses(&card), gone, "{is_edited}");
        }
    }

    /// The student turned "There is no final exam" down, or left the exam in on its card. Then the
    /// exam moved, and the announcement that moved it is gone: the older one stays answered.
    #[test]
    fn no_final_exam_that_was_turned_down_never_counts_again() {
        for keeps in [false, true] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}{}", day_of_exam(14)));
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(
                &store,
                "1",
                "There is no final exam in this course.",
                "2026-09-10",
            );
            let card = after_a_sync(&store, &course).remove(0);
            assert!(!card.checks.no_final_exam.is_empty());
            match keeps {
                true => choose_exam(&store, &card, "2026-12-14"),
                false => dismiss(&store, card.id),
            }
            assert!(after_a_sync(&store, &course).is_empty());
            announce(&store, "2", &day_of_exam(16), "2026-09-12");
            let card = after_a_sync(&store, &course).remove(0);
            choose_exam(&store, &card, "2026-12-16");
            remove(&store, "announcement/2");
            let week = "Reading week: October 26-30, 2026 (no classes).";
            announce(&store, "3", week, "2026-09-13");
            let card = after_a_sync(&store, &course).remove(0);
            let gone = "final_exam_removed 2026-12-16".to_string();
            assert!(!losses(&card).contains(&gone), "{keeps}");
            assert!(card.checks.no_final_exam.is_empty(), "{keeps}");
        }
    }

    fn own_scans_row(store: &Store, course: &Course) -> CalendarRow {
        let card = own_scan(store, course).unwrap();
        store.calendar_row(card.id).unwrap().unwrap()
    }

    /// The student chooses one of the days that a card has for the final exam.
    fn choose_exam(store: &Store, card: &CalendarRow, day: &str) {
        let calendar = CourseCalendar {
            final_exam_on: Some(date(day)),
            ..card.calendar.clone()
        };
        let edited = Some((calendar, card.dates.clone()));
        store
            .accept_calendar_proposal(card.id, edited, later())
            .unwrap();
    }

    /// The second sentence with the same day says that the exam is then.
    #[test]
    fn any_sentence_of_an_announcement_can_say_the_exams_day() {
        let (store, course) = demo();
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        let other = "The final exam for DEMO205 is on December 16, 2026.";
        let text = format!("{other} {}", day_of_exam(16));
        announce(&store, "1", &text, "2026-09-20");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(exam_days(&card), [date("2026-12-16")]);
    }

    fn day_of_exam(day: u32) -> String {
        format!("The final exam is on December {day}, 2026.")
    }

    /// "The oral part is on December 14 and the written part on December 16": the student chooses,
    /// as between the days of two materials.
    #[test]
    fn two_days_of_one_announcement_are_a_question() {
        for text in [
            "The final exam has two parts: the oral part is on December 14, 2026 and the written part on December 16, 2026.",
            "Final exam: section 1 on December 14, 2026, section 2 on December 16, 2026.",
        ] {
            let (store, course) = demo();
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(&store, "1", text, "2026-09-20");
            let card = after_a_sync(&store, &course).remove(0);
            let days = [14, 16].map(|day| date(&format!("2026-12-{day}")));
            assert_eq!(exam_days(&card), days, "{text}");
            assert_eq!(card.calendar.final_exam_on, None, "{text}");
            dismiss(&store, card.id);
            assert!(after_a_sync(&store, &course).is_empty(), "{text}");
        }
    }

    /// The student turned "There is no final exam" down: a later card about another date doesn't
    /// take the exam away. A newer announcement that says so is asked about.
    #[test]
    fn what_was_said_of_no_final_exam_and_turned_down_stays_so() {
        let none = "There is no final exam in this course.";
        let reading_week = "Reading week: October 26-30, 2026 (no classes).";
        let in_force = |store: &Store| {
            let row = store.accepted_calendar(COURSE).unwrap().unwrap();
            row.calendar.final_exam_on
        };
        for by in ["dismissed", "put in again", "own scan"] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}{}", day_of_exam(16)));
            let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(&store, "1", none, "2026-09-10");
            let card = after_a_sync(&store, &course).remove(0);
            match by {
                "put in again" => {
                    accept(&store, card.id);
                    let saved = store.set_student_calendar(COURSE, Some(&row.calendar), later());
                    assert!(saved.unwrap().is_some());
                }
                _ => dismiss(&store, card.id),
            }
            assert!(after_a_sync(&store, &course).is_empty(), "{by}");
            announce(&store, "2", reading_week, "2026-09-12");
            if by == "own scan" {
                let card = own_scans_row(&store, &course);
                assert_eq!(losses(&card), ["final_exam_removed 2026-12-16"]);
                continue;
            }
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(losses(&card), [] as [String; 0], "{by}");
            assert!(card.checks.no_final_exam.is_empty());
            accept(&store, card.id);
            assert_eq!(in_force(&store), Some(date("2026-12-16")), "{by}");
            assert!(after_a_sync(&store, &course).is_empty());
            // (The dates in force aren't the student's own any more.)
            announce(&store, "day", "No class on October 12, 2026.", "2026-09-12");
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(losses(&card), [] as [String; 0], "{by}");
            accept(&store, card.id);
            assert_eq!(in_force(&store), Some(date("2026-12-16")), "{by}");
            for another in [
                "DEMO205: There is no final exam.",
                "In DEMO205,\nthere is no final exam.",
                "If you take the project option,\nthere is no final exam.",
                "There is no final exam in this course\nfor graduate students.",
            ] {
                announce(&store, "another", another, "2026-09-13");
                assert!(after_a_sync(&store, &course).is_empty(), "{another}");
            }
            announce(&store, "3", none, "2026-09-14");
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(losses(&card), ["final_exam_removed 2026-12-16"], "{by}");
            accept(&store, card.id);
            assert_eq!(in_force(&store), None, "{by}");
        }
    }

    /// Of two days the student chose one, and the announcement with the other one goes: nothing to
    /// say. It is once the words of the one they chose go.
    #[test]
    fn only_the_words_of_the_chosen_exam_day_count() {
        for chosen in [14, 16] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}{}", day_of_exam(14)));
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            announce(&store, "1", &day_of_exam(16), "2026-09-20");
            let card = after_a_sync(&store, &course).remove(0);
            choose_exam(&store, &card, &format!("2026-12-{chosen}"));
            assert!(after_a_sync(&store, &course).is_empty());
            remove(&store, "announcement/1");
            let cards = after_a_sync(&store, &course);
            assert_eq!(cards.is_empty(), chosen == 14, "{chosen}");
        }
    }

    /// The student said that neither of two days is right, and then saved their own dates. Once the
    /// newer one is gone, the other one isn't a first one, also in a changed outline's company.
    #[test]
    fn a_day_that_was_to_choose_is_no_first_one() {
        let (store, course) = demo();
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        for (id, text) in [
            ("1", "The final exam is on December 15, 2026."),
            ("2", "The final exam is on December 17, 2026."),
            ("3", "The last class is on December 4."),
        ] {
            announce(&store, id, text, &format!("2026-10-0{id}"));
        }
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(
            exam_days(&card),
            [17, 15].map(|day| date(&format!("2026-12-{day}")))
        );
        let none = CourseCalendar {
            final_exam_on: None,
            ..card.calendar.clone()
        };
        let edited = Some((none, card.dates.clone()));
        let row = store.accept_calendar_proposal(card.id, edited, later());
        let own = row.unwrap().calendar;
        let saved = store.set_student_calendar(COURSE, Some(&own), later());
        assert!(saved.unwrap().is_some());
        assert!(after_a_sync(&store, &course).is_empty());
        remove(&store, "announcement/2");
        outline(&store, &format!("{DATES}Bring an apron."));
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The student has put the day in again after "There is no final exam". That announcement isn't
    /// read any more, so a card about something else leaves the day as it is.
    #[test]
    fn a_day_that_the_student_put_in_again_outlasts_no_final_exam() {
        let exam = date("2026-12-16");
        let (store, course) = demo();
        outline(&store, &format!("{DATES}Final exam: December 16, 2026."));
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        let none = "There is no final exam in this course.";
        announce(&store, "1", none, "2026-09-02");
        let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
        assert_eq!(row.calendar.final_exam_on, None);
        let own = CourseCalendar {
            final_exam_on: Some(exam),
            ..row.calendar
        };
        let saved = store.set_student_calendar(COURSE, Some(&own), later());
        assert!(saved.unwrap().is_some());
        four_take_the_places(&store, "Reading week: October 26-30, 2026.");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(losses(&card), [""; 0]);
        assert_eq!(card.calendar.final_exam_on, Some(exam));
        assert!(card.checks.no_final_exam.is_empty());
    }

    /// Four newer announcements with the other main dates of the course take every place, with
    /// `exam` as the day of the final exam.
    fn four_take_the_places(store: &Store, exam: &str) {
        for (id, text, day) in [
            (
                "2",
                "First class is Tuesday, September 8, 2026.",
                "2026-09-10",
            ),
            (
                "3",
                "The final exam period is December 14-22, 2026.",
                "2026-09-12",
            ),
            ("4", exam, "2026-09-14"),
            ("5", "The last class is on December 4, 2026.", "2026-09-16"),
        ] {
            announce(store, id, text, day);
        }
    }

    /// A card keeps the week of an announcement that isn't read, and what else its new text says
    /// hasn't been told: it is news once the announcement is read again.
    #[test]
    fn a_kept_announcement_that_was_edited_has_news_once_it_is_read() {
        let (store, course) = demo();
        announce(&store, "1", IN_FORCE[0].0, "2026-09-02");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        four_take_the_places(&store, "Final exam: December 15, 2026.");
        let more = format!("{} No class on Monday, November 16, 2026.", IN_FORCE[0].0);
        announce(&store, "1", &more, "2026-09-02");
        assert!(!reads_note(&store, &course, "1"));
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(card.calendar.breaks.len(), 1);
        accept(&store, card.id);
        assert!(after_a_sync(&store, &course).is_empty());
        remove(&store, "announcement/2");
        assert!(reads_note(&store, &course, "1"));
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(card.calendar.breaks.len(), 2);
        dismiss(&store, card.id);
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The week of an announcement that isn't read is in force. Once the announcement is deleted or
    /// says another thing, the week is asked about, though nothing else has changed. That the
    /// student took it out is their own answer, and their own scan says what is left.
    #[test]
    fn a_kept_week_goes_with_its_words() {
        for how in ["deleted", "edited", "taken out"] {
            let (store, course) = demo();
            announce(&store, "1", IN_FORCE[0].0, "2026-09-02");
            accept(&store, after_a_sync(&store, &course).remove(0).id);
            four_take_the_places(&store, "Final exam: December 15, 2026.");
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(losses(&card), [""; 0], "{how}");
            accept(&store, card.id);
            assert!(after_a_sync(&store, &course).is_empty(), "{how}");
            assert!(!reads_note(&store, &course, "1"));
            match how {
                "deleted" => remove(&store, "announcement/1"),
                "edited" => announce(&store, "1", "Welcome to the course.", "2026-09-02"),
                _ => tick(&store, "announcement/1", false),
            }
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.is_empty(), how == "taken out", "{how}");
            assert!(own_scan(&store, &course).is_some(), "{how}");
            let card = store.calendar_proposals(COURSE).unwrap().remove(0);
            assert_eq!(losses(&card), [IN_FORCE[0].1], "{how}");
        }
    }

    /// The announcement that gave the reading week is edited to another one, while four newer ones
    /// with other dates have the places. The card doesn't only take the week away: it has the new one.
    #[test]
    fn an_announcement_that_was_edited_is_read_for_its_new_date() {
        let (store, course) = demo();
        announce(&store, "1", IN_FORCE[0].0, "2026-09-02");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        four_take_the_places(&store, "Final exam: December 15, 2026.");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        assert!(!reads_note(&store, &course, "1"));
        let new = "Reading week: October 19-23, 2026 (no classes).";
        announce(&store, "1", new, "2026-09-02");
        for _ in 0..2 {
            let card = after_a_sync(&store, &course).remove(0);
            assert!(reads_note(&store, &course, "1"));
            assert_eq!(card.calendar.breaks[0].span.start, date("2026-10-19"));
            assert_eq!(losses(&card), [IN_FORCE[0].1]);
        }
        let card = store.calendar_proposals(COURSE).unwrap().remove(0);
        let row = accept(&store, card.id);
        assert!(row.calendar.exam_period.is_some());
        assert!(row.dates.iter().any(|d| d.kind == DateKind::FinalExam));
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The student has saved the dates as their own, so the calendar quotes nothing. The card that
    /// keeps the reading week quotes its announcement, which has no place: it doesn't get one by
    /// that, and the next sync makes the same card.
    #[test]
    fn a_waiting_card_gives_no_place_to_what_it_keeps() {
        let (store, course) = demo();
        announce(&store, "0", "Welcome to the course!", "2026-09-07");
        let week = "Fall break: October 26-30, 2026 (no classes).";
        announce(&store, "1", week, "2026-09-15");
        let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
        let own = Some(&row.calendar);
        store.set_student_calendar(COURSE, own, later()).unwrap();
        for (id, text, day) in [
            (
                "2",
                "Classes begin Tuesday, September 8, 2026.",
                "2026-09-10",
            ),
            ("3", "The last class is on December 4, 2026.", "2026-09-11"),
            ("4", "Reading week: October 26-29, 2026.", "2026-09-18"),
        ] {
            announce(&store, id, text, day);
        }
        let first = after_a_sync(&store, &course).remove(0);
        assert!(!reads_note(&store, &course, "1") && reads_note(&store, &course, "0"));
        assert!(
            first
                .manifest
                .iter()
                .any(|e| e.material_id == material("announcement/1"))
        );
        for _ in 0..2 {
            let next = after_a_sync(&store, &course).remove(0);
            assert_eq!((next.id, &next.dates), (first.id, &first.dates));
        }
        // The same once it is in force.
        accept(&store, first.id);
        assert!(after_a_sync(&store, &course).is_empty());
        assert!(!reads_note(&store, &course, "1"));
    }

    /// The announcement of the reading week also says something that the dates don't have. A card
    /// that keeps the week has the doubt too, and accepting it doesn't settle that.
    #[test]
    fn a_kept_week_comes_with_the_doubt_of_its_announcement() {
        let (store, course) = demo();
        let text = format!("{} There is no class in Week 5.", IN_FORCE[0].0);
        announce(&store, "1", &text, "2026-09-02");
        let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
        let doubts = |row: &CalendarRow| {
            let open = row.checks.not_shown.iter();
            let open = open.filter(|what| what.code == NotShownCode::DaysOff);
            open.cloned().collect::<Vec<_>>()
        };
        assert_eq!(doubts(&row).len(), 1);
        four_take_the_places(&store, "Final exam: December 15, 2026.");
        let card = after_a_sync(&store, &course).remove(0);
        assert!(!reads_note(&store, &course, "1"));
        assert_eq!(doubts(&card), doubts(&row));
        assert!(!card.checks.passing);
        accept(&store, card.id);
        assert!(after_a_sync(&store, &course).is_empty());
        // It goes with the week.
        let moved = "Reading week: November 2-6, 2026 (no classes).";
        announce(&store, "6", moved, "2026-09-18");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(losses(&card), [IN_FORCE[0].1]);
        assert_eq!(doubts(&card), []);
    }

    /// A newer announcement with another name gives other days of the week that is kept. The card
    /// asks about them, so the last day of the kept one isn't open beside that.
    #[test]
    fn what_the_card_asks_is_no_doubt_beside_it() {
        let (store, course) = demo();
        announce(
            &store,
            "1",
            "Fall break: October 26-30, 2026.",
            "2026-09-02",
        );
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        four_take_the_places(&store, "Reading week: October 26-29, 2026.");
        let card = after_a_sync(&store, &course).remove(0);
        assert!(!reads_note(&store, &course, "1"));
        let week = card.dates.iter().find(|d| d.kind == DateKind::BreakSpan);
        assert_eq!(week.unwrap().alternatives.len(), 1);
        let mut open = card.checks.not_shown.iter();
        assert!(!open.any(|what| what.code == NotShownCode::DaysOff));
    }

    /// Only its days come from the announcement that isn't read any more: neither how its dates
    /// count next to the rest, nor what it left open about the outline, is the card's.
    #[test]
    fn a_kept_week_comes_without_the_other_doubts_of_its_announcement() {
        let week = IN_FORCE[0].0;
        let counted = format!("{week} Week 8 starts on November 2, 2026.");
        for text in [&counted, "Reading week: October 26-30 (no classes)."] {
            let (store, course) = demo();
            announce(&store, "1", text, "2026-09-02");
            let open = |row: &CalendarRow| {
                let open = row.checks.not_shown.iter();
                open.map(|what| (what.code, what.week)).collect::<Vec<_>>()
            };
            let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
            let beside = match text == counted {
                true => (NotShownCode::WeekDoesNotFit, Some(13)),
                false => (NotShownCode::Year, None),
            };
            assert!(open(&row).contains(&beside), "{:?}", open(&row));
            four_take_the_places(&store, "Final exam: December 15, 2026.");
            let card = after_a_sync(&store, &course).remove(0);
            assert!(!reads_note(&store, &course, "1"));
            assert_eq!(card.calendar.breaks[0].span.start, date("2026-10-26"));
            let left = [
                (NotShownCode::LastClass, None),
                (NotShownCode::WeekAfterBreak, Some(9)),
            ];
            assert_eq!(open(&card), left, "{text}");
        }
    }

    /// The announcement gave a day off too, and a newer one moves the week. The card keeps the day
    /// off, without what was open about the week that is gone.
    #[test]
    fn a_day_off_is_kept_without_the_doubt_about_another_break() {
        let (store, course) = demo();
        let text = format!("{} {}", IN_FORCE[0].0, IN_FORCE[1].0);
        announce(&store, "1", &text, "2026-09-02");
        let open = |row: &CalendarRow| {
            let mut words = row.checks.not_shown.iter().flat_map(|what| &what.evidence);
            words.any(|words| words.material_id == material("announcement/1"))
        };
        let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
        assert!(open(&row));
        four_take_the_places(
            &store,
            "Reading week: November 2-6, 2026 (no classes). Final exam: December 15, 2026.",
        );
        let card = after_a_sync(&store, &course).remove(0);
        assert!(!reads_note(&store, &course, "1"));
        let starts = card.calendar.breaks.iter().map(|off| off.span.start);
        assert!(starts.eq([date("2026-10-12"), date("2026-11-02")]));
        assert!(!open(&card), "{:#?}", card.checks.not_shown);
    }

    /// Only the oldest of five announcements says when the classes begin, and no outline does. It
    /// is read, also when the student starts in the middle of the term: there is no calendar
    /// without that day.
    #[test]
    fn the_first_class_of_an_old_announcement_is_read() {
        for at_once in [false, true] {
            let (store, course) = demo();
            outline(&store, "Welcome to the course.");
            let first = "The first class is on Tuesday, September 8, 2026.";
            let last = "The last class is on December 4, 2026.";
            let notes = [first, IN_FORCE[0].0, IN_FORCE[2].0, last, IN_FORCE[3].0];
            for (n, text) in notes.into_iter().enumerate() {
                announce(
                    &store,
                    &format!("{n}"),
                    text,
                    &format!("2026-09-{}", 10 + n),
                );
                if at_once {
                    continue;
                }
                let card = after_a_sync(&store, &course).remove(0);
                assert_eq!(losses(&card), [""; 0], "{text}");
                accept(&store, card.id);
            }
            assert!(reads_note(&store, &course, "0"), "{at_once}");
            if at_once {
                let card = own_scan(&store, &course).unwrap();
                accept(&store, card.id);
            }
            let calendar = store.accepted_calendar(COURSE).unwrap().unwrap().calendar;
            assert_eq!(calendar.segments[0].first_class, date("2026-09-08"));
            assert_eq!(calendar.segments[0].last_class, Some(date("2026-12-04")));
            assert_eq!(calendar.final_exam_on, Some(date("2026-12-15")));
            // (Four are read: the week is the oldest of the other three.)
            assert_eq!(calendar.breaks.len(), usize::from(!at_once));
        }
    }

    /// The student dismissed another first day of the exams. The announcement that said it isn't
    /// read any more: what it said isn't in force, and the days of the outline are.
    #[test]
    fn a_dismissed_first_day_of_the_exams_doesnt_come_back() {
        let (store, course) = demo();
        outline(&store, &format!("{DATES}{}", IN_FORCE[3].0));
        let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
        let other = "The last class is on December 7. Final exam period: December 14-22, 2026.";
        announce(&store, "1", other, "2026-09-02");
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        two_take_its_place(&store, &course);
        announce(
            &store,
            "5",
            "The last class is on December 4.",
            "2026-09-20",
        );
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(card.calendar.exam_period, row.calendar.exam_period);
        let mut dates = card.dates.iter();
        let exams = dates.find(|said| said.kind == DateKind::ExamPeriod);
        assert!(exams.unwrap().alternatives.is_empty());
    }

    /// What an older outline says takes nothing from the day of an announcement: that there is no
    /// final exam, or that the reading week has fewer days.
    #[test]
    fn an_older_outline_ends_no_date_in_force() {
        for (older, text) in [
            ("There is no final exam in this course.", IN_FORCE[2].0),
            (
                "Reading week: October 26-28, 2026 (no classes).",
                IN_FORCE[0].0,
            ),
        ] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}{older}"));
            announce(&store, "1", text, "2026-09-02");
            let before = accept(&store, after_a_sync(&store, &course).remove(0).id);
            let exams = "The final exam period is December 14-22, 2026.";
            two_take_its_place(&store, &course);
            announce(&store, "5", exams, "2026-09-20");
            announce(
                &store,
                "6",
                "The last class is on December 4.",
                "2026-09-21",
            );
            assert!(!reads_note(&store, &course, "1"));
            let card = after_a_sync(&store, &course).remove(0);
            let (then, now) = (before.calendar, card.calendar);
            assert_eq!(now.final_exam_on, then.final_exam_on, "{older}");
            assert_eq!(now.breaks, then.breaks, "{older}");
        }
    }

    /// Two announcements gave the exams another first day. The one in force stays, whichever the
    /// student has taken. With one of their own, the exams stay with a day that was told.
    #[test]
    fn the_exams_in_force_keep_their_first_day() {
        for start in ["2026-12-14", "2026-12-10", "2026-12-11"] {
            let (store, course) = demo();
            let older = "The final exam period is December 10-22, 2026.";
            announce(&store, "0", older, "2026-09-02");
            let exams = "The final exam period is December 14-22, 2026.";
            announce(&store, "1", exams, "2026-09-03");
            let row = after_a_sync(&store, &course).remove(0);
            let mut chosen = row.calendar.clone();
            chosen.exam_period.as_mut().unwrap().start = date(start);
            let edited = Some((chosen, row.dates));
            let in_force = store.accept_calendar_proposal(row.id, edited, later());
            let period = in_force.unwrap().calendar.exam_period;
            assert_eq!(period.unwrap().start, date(start));
            not_read_any_more(&store, "0");
            two_take_its_place(&store, &course);
            announce(
                &store,
                "5",
                "The last class is on December 4.",
                "2026-09-20",
            );
            assert!(!reads_note(&store, &course, "0"));
            let card = after_a_sync(&store, &course).remove(0);
            let kept = card.calendar.exam_period;
            assert_eq!(kept.map(|exams| exams.end), period.map(|exams| exams.end));
            assert_eq!(kept == period, start != "2026-12-11", "{kept:?}");
        }
    }

    /// The outline says the dates in force in other words, which the calendar hasn't: a card
    /// brings them, also while the words of another date in force aren't read.
    #[test]
    fn new_words_of_the_outline_are_asked_about_next_to_what_isnt_read() {
        for unread in [false, true] {
            let (store, course) = demo();
            announce(&store, "1", IN_FORCE[0].0, "2026-09-02");
            let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
            if unread {
                two_take_its_place(&store, &course);
            }
            assert!(after_a_sync(&store, &course).is_empty());
            let words = DATES.replace("Classes begin", "First lecture:");
            outline(
                &store,
                &words.replace("last day of classes is", "last class is on"),
            );
            assert_eq!(reads_note(&store, &course, "1"), !unread);
            let in_force = store.accepted_calendar(COURSE).unwrap().unwrap();
            assert!(store.calendar_staleness(&in_force).unwrap().stale);
            let card = after_a_sync(&store, &course).remove(0);
            assert!(card.calendar.same_dates(&row.calendar), "{unread}");
            accept(&store, card.id);
            assert!(after_a_sync(&store, &course).is_empty(), "{unread}");
        }
    }

    /// The student turned down another last class, and the note that gave it isn't read any more.
    /// That is no answer about the dates in force, once they have lost their words and the outline
    /// has them in others.
    #[test]
    fn a_dismissal_doesnt_answer_new_words_for_the_dates_in_force() {
        for unread in [false, true] {
            let (store, course) = demo();
            announce(&store, "1", IN_FORCE[0].0, "2026-09-02");
            let row = accept(&store, after_a_sync(&store, &course).remove(0).id);
            if unread {
                two_take_its_place(&store, &course);
            }
            let last = "The last class is on December 4.";
            announce(&store, "5", last, "2026-09-20");
            dismiss(&store, after_a_sync(&store, &course).remove(0).id);
            not_read_any_more(&store, "5");
            assert!(after_a_sync(&store, &course).is_empty());
            outline(
                &store,
                &DATES.replace("The last day of classes", "Our last class"),
            );
            let card = after_a_sync(&store, &course).remove(0);
            assert!(card.calendar.same_dates(&row.calendar), "{unread}");
        }
    }

    /// The announcement that gave the exam in force is gone, and an older one has the same text: a
    /// card quotes that one. And a newer one that moves the exam is newer than the words that are
    /// left.
    #[test]
    fn a_day_in_force_has_the_words_of_the_announcement_that_is_left() {
        let exam = IN_FORCE[2].0;
        for (newer, lost) in [
            (
                "Final exam: December 17, 2026.",
                "final_exam_moved 2026-12-15 2026-12-17",
            ),
            (IN_FORCE[0].0, ""),
        ] {
            let (store, course) = demo();
            announce(&store, "0", exam, "2026-09-01");
            announce(&store, "1", exam, "2026-09-02");
            announce(&store, "a", "Welcome!", "2026-09-06");
            announce(&store, "b", "Office hours.", "2026-09-07");
            let row = after_a_sync(&store, &course).remove(0);
            let left = material("announcement/0");
            assert!(!quoted_materials(&row.dates, &row.checks.conflicts).contains(&*left));
            accept(&store, row.id);
            four_take_the_places(&store, newer);
            remove(&store, "announcement/1");
            assert!(!reads_note(&store, &course, "0"));
            let card = after_a_sync(&store, &course).remove(0);
            assert_eq!(losses(&card).join(""), lost);
            let quoted = quoted_materials(&card.dates, &card.checks.conflicts);
            assert_eq!(quoted.contains(&*left), lost.is_empty());
            assert!(!store.calendar_staleness(&card).unwrap().stale);
            assert_eq!(after_a_sync(&store, &course), [card]);
        }
    }

    /// The teacher goes back to a day that the student has answered about: in a new announcement,
    /// in the words of an older one or in others, or by changing the same one back.
    #[test]
    fn a_teacher_goes_back_to_an_earlier_day() {
        let (tenth, fourth) = (
            "Our last class is December 10.",
            "The last class is on December 4.",
        );
        for (second, third, text) in [
            ("2", "3", tenth),
            ("2", "3", "Our last class is December 10 after all."),
            ("1", "1", tenth),
            ("1", "1", "Update: our last class is December 10 after all."),
        ] {
            for dismissed in [false, true] {
                let (store, course) = demo();
                accept(&store, after_a_sync(&store, &course).remove(0).id);
                announce(&store, "1", tenth, "2026-09-15");
                let card = after_a_sync(&store, &course).remove(0);
                match dismissed {
                    true => dismiss(&store, card.id),
                    false => _ = accept(&store, card.id),
                }
                announce(&store, second, fourth, "2026-10-01");
                accept(&store, after_a_sync(&store, &course).remove(0).id);
                announce(&store, third, text, "2026-10-20");
                let asked = after_a_sync(&store, &course);
                assert_eq!(asked.len(), 1, "{third} {text} {dismissed}");
                let last = asked[0].calendar.segments[0].last_class;
                assert_eq!(last, Some(date("2026-12-10")), "{third} {text}");
                // One answer is enough.
                dismiss(&store, asked[0].id);
                assert!(after_a_sync(&store, &course).is_empty(), "{third} {text}");
            }
        }
    }

    /// An AI's proposal with another first class waits beside the scan's, and the outline gets other
    /// words in between. The student answers both, and nothing says the scan's day anew.
    #[test]
    fn an_ais_proposal_doesnt_open_what_the_scans_answered() {
        for accepted in [false, true] {
            let (store, course) = demo();
            let row = after_a_sync(&store, &course).remove(0);
            let ai = read_by_ai(&store, &row, corrected_to("2026-09-22", &row));
            outline(&store, &format!("{DATES}Bring a pencil."));
            let waiting = after_a_sync(&store, &course);
            assert!(waiting.iter().any(|card| card.id == row.id));
            let scans = store.calendar_row(row.id).unwrap().unwrap();
            match accepted {
                true => {
                    accept(&store, ai);
                    correct(&store, &scans, row.id, "2026-09-21");
                }
                false => {
                    dismiss(&store, row.id);
                    dismiss(&store, ai);
                }
            }
            assert!(after_a_sync(&store, &course).is_empty(), "{accepted}");
        }
    }

    /// An announcement says the exam days that the student's own dates have, next to a first
    /// class that they corrected: it confirms them. Other days are news.
    #[test]
    fn exam_days_of_the_students_own_dates_are_no_news() {
        for (text, news) in [
            ("The final exam period is December 10-22, 2026.", false),
            ("The final exam period is December 10-21, 2026.", true),
            ("Final exam: December 15, 2026.", false),
            ("Final exam: December 16, 2026.", true),
        ] {
            let (store, course) = demo();
            let row = after_a_sync(&store, &course).remove(0);
            accept(&store, row.id);
            let mut own = corrected_to("2026-09-10", &row);
            own.exam_period = Some(DateSpan {
                start: date("2026-12-10"),
                end: date("2026-12-22"),
            });
            own.final_exam_on = Some(date("2026-12-15"));
            let saved = store.set_student_calendar(COURSE, Some(&own), later());
            assert!(saved.unwrap().is_some());
            assert!(after_a_sync(&store, &course).is_empty());
            announce(&store, "1", text, "2026-09-02");
            let asked = !after_a_sync(&store, &course).is_empty();
            assert_eq!(asked, news, "{text}");
        }
    }

    /// A card told the day of a final exam that the dates in force don't have. It waits, as an AI's
    /// does. Another day is news to a sync then, and it goes with the last.
    #[test]
    fn a_final_exam_that_moves_while_a_card_asks_is_news() {
        let (first, moved) = (
            "Final exam: December 15, 2026.",
            "Final exam: December 17, 2026.",
        );
        for by_ai in [false, true] {
            for text in [format!("{first}\nUpdate: {moved}"), moved.to_owned()] {
                let (store, course) = demo();
                let row = after_a_sync(&store, &course).remove(0);
                let id = match by_ai {
                    true => read_by_ai(&store, &row, row.calendar.clone()),
                    false => row.id,
                };
                accept(&store, id);
                announce(&store, "1", first, "2026-09-02");
                let asked = after_a_sync(&store, &course).remove(0);
                assert_eq!(asked.calendar.final_exam_on, Some(date("2026-12-15")));
                let mut waiting = after_a_sync(&store, &course);
                assert_eq!((waiting.len(), waiting[0].id), (1, asked.id));
                let row = waiting.remove(0);
                let read = read_by_ai(&store, &row, row.calendar.clone());
                assert_eq!(after_a_sync(&store, &course).len(), 2);
                store.dismiss_calendar_proposal(read, later()).unwrap();
                announce(&store, "1", &text, "2026-09-02");
                let news = after_a_sync(&store, &course);
                let exam = |d: &&ProposedDate| d.kind == DateKind::FinalExam;
                let exam = news[0].dates.iter().find(exam).unwrap();
                let others = exam.alternatives.iter().map(|other| other.date);
                let mut days = others.chain([exam.date]);
                assert!(days.any(|day| day == date("2026-12-17")));
                assert_eq!(after_a_sync(&store, &course), news);
                announce(&store, "1", "The exam isn't planned yet.", "2026-09-02");
                assert!(after_a_sync(&store, &course).is_empty());
            }
        }
    }

    /// The corrected first class had two sources. One goes, is reworded, or is uploaded again:
    /// the other days are the same, so a sync doesn't ask about the old one.
    #[test]
    fn a_corrected_date_that_loses_a_quote_isnt_asked_about_again() {
        let welcome = "Classes begin Tuesday, September 8, 2026.";
        type Change = fn(&Store);
        let changes: [Change; 3] = [
            |store| remove(store, "announcement/1"),
            |store| {
                let text = "Lectures start on Tuesday, September 8, 2026.";
                announce(store, "1", text, "2026-09-02");
            },
            |store| {
                remove(store, OUTLINE);
                let (kind, title) = (MaterialKind::File, "Course outline (1).pdf");
                put(store, "file/again", kind, title, DATES, "2026-09-20");
            },
        ];
        for change in changes {
            let (store, course) = demo();
            announce(&store, "1", welcome, "2026-09-02");
            let row = after_a_sync(&store, &course).remove(0);
            let current = correct(&store, &row, row.id, "2026-09-10");
            change(&store);
            assert!(store.calendar_staleness(&current).unwrap().stale);
            assert!(after_a_sync(&store, &course).is_empty());
            // "The syllabus has changed" stands there: a scan they ask for says what it finds.
            assert!(own_scan(&store, &course).is_some());
        }
    }

    /// What the student decided stays decided when they take the tick of a page without dates
    /// away, or delete the copy of the outline.
    #[test]
    fn an_outline_that_isnt_read_any_more_brings_nothing_back() {
        for dismissed in [true, false] {
            let (store, course) = demo();
            let (kind, title) = (MaterialKind::Page, "Course information");
            let text = "How to find the room.";
            put(&store, "page/info", kind, title, text, "2026-09-01");
            let welcome = "Classes begin Tuesday, September 8, 2026.";
            announce(&store, "1", welcome, "2026-09-02");
            let row = after_a_sync(&store, &course).remove(0);
            assert_eq!(row.manifest.len(), 3);
            if dismissed {
                dismiss(&store, row.id);
            } else {
                correct(&store, &row, row.id, "2026-09-10");
            }
            tick(&store, "page/info", false);
            assert!(after_a_sync(&store, &course).is_empty());
            let status = TextStatus::NotDownloaded;
            store
                .set_text_state(&material(OUTLINE), status, None, None)
                .unwrap();
            store.replace_chunks(&material(OUTLINE), &[]).unwrap();
            assert!(after_a_sync(&store, &course).is_empty());
            // The same next to the student's own dates.
            let own = corrected_to("2026-09-11", &row);
            store
                .set_student_calendar(COURSE, Some(&own), later())
                .unwrap();
            if !dismissed {
                assert!(after_a_sync(&store, &course).is_empty());
            }
        }
    }

    /// An AI also reads the dated parts of slides. They are no outline: the scan's other dates
    /// stay answered, also when the slides change.
    #[test]
    fn the_dated_parts_an_ai_read_are_no_outline() {
        let (store, course) = demo();
        let slides = |text: &str| {
            let (kind, title) = (MaterialKind::File, "Lecture 3.pdf");
            put(&store, "file/slides", kind, title, text, "2026-09-15");
            let id = material("file/slides");
            let stored = store.get_material(&id).unwrap().unwrap();
            ManifestEntry {
                material_id: id,
                content_hash: stored.content_hash,
                chunk_ords: vec![0],
            }
        };
        // (What the student said to the scan's own proposal is deleted by now.)
        let first = after_a_sync(&store, &course).remove(0);
        let long_ago = later() - TimeDelta::days(31);
        store.dismiss_calendar_proposal(first.id, long_ago).unwrap();
        store.prune_dismissed_calendars(later()).unwrap();
        let mut read = first.clone();
        read.manifest.push(slides("Midterm: October 20, 2026."));
        let calendar = corrected_to("2026-09-15", &first);
        let read = read_by_ai(&store, &read, calendar);
        accept(&store, read);
        assert!(after_a_sync(&store, &course).is_empty());
        slides("Midterm: October 21, 2026.");
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The student accepted week numbers that only an AI read. That an announcement it was made
    /// from is deleted brings the scan's own numbers no second time.
    #[test]
    fn week_numbers_that_only_an_ai_read_stay() {
        let (store, course) = demo();
        announce(&store, "1", "Welcome to the course.", "2026-09-02");
        let found = after_a_sync(&store, &course).remove(0);
        accept(&store, found.id);
        let mut calendar = found.calendar.clone();
        calendar.segments[0].first_week_number = 0;
        let read = read_by_ai(&store, &found, calendar);
        let current = accept(&store, read);
        assert!(after_a_sync(&store, &course).is_empty());
        remove(&store, "announcement/1");
        assert!(!store.calendar_staleness(&current).unwrap().stale);
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// What the student's own scan left as a question gets the day of the final exam, also next
    /// to dates in force that answer the rest.
    #[test]
    fn a_question_of_the_own_scan_goes_on_next_to_dates_in_force() {
        let (store, course) = demo();
        let text = "Reading week: October 26-30, 2026 (no classes).";
        announce(&store, "1", text, "2026-09-02");
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        tick(&store, "announcement/1", false);
        assert!(own_scan(&store, &course).is_some());
        let exam = "Final exam: December 15, 2026.";
        announce(&store, "2", exam, "2026-11-10");
        let left = after_a_sync(&store, &course).remove(0);
        assert!(left.calendar.breaks.is_empty());
        assert_eq!(left.calendar.final_exam_on, Some(date("2026-12-15")));
    }

    /// The week numbers come from an announcement that isn't read any more, as two others are.
    /// It is still there, so they stand.
    #[test]
    fn week_numbers_stay_while_their_announcement_isnt_read() {
        for accepted in [true, false] {
            let (store, course) = demo();
            let week = "Reading week: October 26-30, 2026 (no classes).\n";
            outline(&store, &format!("{BARE}{week}"));
            let half = "The second half of the course starts in week 9 (November 2, 2026).";
            announce(&store, "1", half, "2026-08-25");
            let row = after_a_sync(&store, &course).remove(0);
            assert!(row.calendar.breaks[0].numbered);
            if accepted {
                accept(&store, row.id);
            }
            two_take_its_place(&store, &course);
            let left = after_a_sync(&store, &course);
            if accepted {
                assert!(left.is_empty());
                assert_eq!(own_scan(&store, &course), None);
            } else {
                assert_eq!(left, std::slice::from_ref(&row));
                assert_eq!(own_scan(&store, &course).unwrap().id, row.id);
            }
        }
    }

    /// The announcement gives another reading week than the outline, and isn't read any more:
    /// the waiting proposal goes on asking which is right. Once it is deleted, it doesn't.
    #[test]
    fn a_question_stays_while_its_announcement_isnt_read() {
        let (store, course) = demo();
        let week = "Reading week: October 26-30, 2026 (no classes).";
        outline(&store, &format!("{DATES}{week}\n"));
        let other = "Reading week: November 2-6, 2026 (no classes).";
        announce(&store, "1", other, "2026-08-25");
        let row = after_a_sync(&store, &course).remove(0);
        assert_eq!(row.checks.conflicts.len(), 1);
        two_take_its_place(&store, &course);
        assert_eq!(after_a_sync(&store, &course), std::slice::from_ref(&row));
        // Also when the outline changes meanwhile.
        outline(&store, &format!("{DATES}{week}\nOffice hours: Mondays."));
        assert_eq!(after_a_sync(&store, &course), std::slice::from_ref(&row));
        remove(&store, "announcement/1");
        let left = after_a_sync(&store, &course).remove(0);
        assert_eq!(left.id, row.id);
        assert!(left.checks.conflicts.is_empty());
    }

    /// The reading week is only in an announcement that isn't read any more, and then the outline
    /// gets another sentence: no calendar without the reading week takes the place of the one in
    /// force, or of the waiting one.
    #[test]
    fn a_changed_outline_takes_no_date_away_that_an_announcement_still_gives() {
        let text = "Reading week: October 26-30, 2026 (no classes).";
        let more = format!("{DATES}Office hours move to Thursdays.");
        for state in ["accepted", "own", "waiting"] {
            let (store, course) = demo();
            announce(&store, "1", text, "2026-08-25");
            let row = after_a_sync(&store, &course).remove(0);
            if state != "waiting" {
                accept(&store, row.id);
            }
            if state == "own" {
                let own = corrected_to("2026-09-10", &row);
                let own = store.set_student_calendar(COURSE, Some(&own), later());
                assert!(own.unwrap().is_some());
            }
            two_take_its_place(&store, &course);
            outline(&store, &more);
            let waiting = after_a_sync(&store, &course);
            match state {
                "waiting" => assert_eq!(waiting, std::slice::from_ref(&row)),
                _ => assert!(waiting.is_empty(), "{state}"),
            }
            // Nor does the student's own scan, next to what they accepted.
            if state == "accepted" {
                assert_eq!(own_scan(&store, &course), None);
            }
            // Another day is news all the same.
            outline(
                &store,
                &more.replace("Tuesday, December 8", "Wednesday, December 9"),
            );
            let news = after_a_sync(&store, &course).remove(0);
            let last_class = news.calendar.segments[0].last_class;
            assert_eq!(last_class, Some(date("2026-12-09")), "{state}");
            // And it goes when the outline takes it back.
            if state != "waiting" {
                outline(&store, &format!("{more} Bring a pen."));
                for _ in 0..2 {
                    assert!(after_a_sync(&store, &course).is_empty(), "{state}");
                }
            }
        }

        // All dates are in the announcement, and a page without one changes.
        let (store, course) = demo();
        outline(&store, "The dates are announced on the course page.");
        announce(&store, "1", DATES, "2026-08-25");
        let row = after_a_sync(&store, &course).remove(0);
        two_take_its_place(&store, &course);
        outline(&store, "The dates are announced, and not here.");
        assert_eq!(after_a_sync(&store, &course), [row]);
    }

    /// The day of a first final exam is said when the student asks for a scan, with what is read
    /// then: next to a proposal that waits, and to the dates in force.
    #[test]
    fn the_own_scan_says_a_first_final_exam_while_an_announcement_isnt_read() {
        for accepted in [false, true] {
            let (store, course) = demo();
            let week = "Reading week: October 26-30, 2026 (no classes).";
            announce(&store, "1", week, "2026-08-25");
            let row = after_a_sync(&store, &course).remove(0);
            if accepted {
                accept(&store, row.id);
            }
            two_take_its_place(&store, &course);
            let exam = "Final exam: December 15, 2026.";
            outline(&store, &format!("{DATES}Office hours move.\n{exam}\n"));
            let waiting = after_a_sync(&store, &course);
            assert!(waiting.iter().all(|waiting| *waiting == row));
            assert_eq!(waiting.is_empty(), accepted);
            let asked = own_scan(&store, &course).unwrap();
            assert_eq!(asked.calendar.final_exam_on, Some(date("2026-12-15")));
        }
    }

    /// Of two announcements one isn't read any more and the other is gone: what the second gave
    /// doesn't stay with what the first one still says.
    #[test]
    fn a_date_goes_also_while_another_one_isnt_read() {
        let (store, course) = demo();
        let week = "Reading week: October 26-30, 2026 (no classes).";
        announce(&store, "1", week, "2026-08-25");
        let moved = "The last day of classes is Wednesday, December 9, 2026.";
        announce(&store, "2", moved, "2026-08-26");
        let row = after_a_sync(&store, &course).remove(0);
        let choices = |row: &CalendarRow| -> usize {
            row.dates.iter().map(|date| date.alternatives.len()).sum()
        };
        assert_eq!((choices(&row), row.calendar.breaks.len()), (1, 1));
        remove(&store, "announcement/2");
        two_take_its_place(&store, &course);
        let left = after_a_sync(&store, &course).remove(0);
        assert_eq!(choices(&left), 0);
    }

    /// What the student dismissed isn't asked about again when it is all there again, also if
    /// less of it was asked about in the meantime.
    #[test]
    fn dismissed_dates_that_are_back_take_a_question_about_less_away() {
        let week = "Reading week: October 26-30, 2026 (no classes).";
        let exam = "Final exam: December 15, 2026.";
        for (text, edited) in [(week, false), (exam, true)] {
            let (store, course) = demo();
            announce(&store, "1", text, "2026-09-02");
            let row = after_a_sync(&store, &course).remove(0);
            dismiss(&store, row.id);
            tick(&store, "announcement/1", false);
            if edited {
                outline(&store, &format!("{DATES}Office hours move to Thursdays."));
                assert_eq!(after_a_sync(&store, &course).len(), 1);
            } else {
                assert!(own_scan(&store, &course).is_some());
            }
            outline(&store, DATES);
            tick(&store, "announcement/1", true);
            assert!(after_a_sync(&store, &course).is_empty(), "{text}");
        }
    }

    /// A reading with AI finds more in the outline than the scan does. While the outline still
    /// says it, an edit of something else takes none of its dates away.
    #[test]
    fn a_changed_outline_takes_no_date_away_that_an_ai_read_in_it() {
        let (store, course) = demo();
        let more = "We don't meet in the last full week of October.\n";
        outline(&store, &format!("{DATES}{more}"));
        let found = after_a_sync(&store, &course).remove(0);
        assert!(found.calendar.breaks.is_empty());
        accept(&store, found.id);
        let read = read_by_ai_with_a_week(&store, &found, more.trim());
        let current = accept(&store, read);
        assert!(after_a_sync(&store, &course).is_empty());
        outline(&store, &format!("{DATES}{more}Office hours move."));
        assert!(!store.calendar_staleness(&current).unwrap().stale);
        assert!(after_a_sync(&store, &course).is_empty());
        // Another day is news, until the outline takes it back.
        let moved = DATES.replace("Tuesday, December 8", "Wednesday, December 9");
        outline(&store, &format!("{moved}{more}"));
        assert_eq!(after_a_sync(&store, &course).len(), 1);
        outline(&store, &format!("{DATES}{more}"));
        assert!(after_a_sync(&store, &course).is_empty());
        // The same once the student has made the dates their own.
        let own = store.set_student_calendar(COURSE, Some(&current.calendar), later());
        assert!(own.unwrap().is_some());
        outline(&store, &format!("{DATES}{more}Office hours move again."));
        assert!(after_a_sync(&store, &course).is_empty());
        // An outline without the week is asked about.
        outline(&store, &format!("{DATES}Office hours move."));
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// The scan reads the outline's words in another way than the AI did: a changed outline is
    /// asked about again, also once the dates are the student's own.
    #[test]
    fn other_dates_than_an_ai_read_in_the_same_words_are_asked_about() {
        for (own, another) in [(false, false), (true, false), (false, true), (true, true)] {
            let (store, course) = demo();
            let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
            let plan = "Week 3 (September 22, 2026): Cells\n";
            put(&store, "file/plan", kind, title, plan, "2026-09-01");
            let found = after_a_sync(&store, &course).remove(0);
            assert_eq!(found.manifest.len(), 2);
            dismiss(&store, found.id);
            let read = read_by_ai(&store, &found, corrected_to("2026-09-15", &found));
            let current = accept(&store, read);
            if own {
                let own = store.set_student_calendar(COURSE, Some(&current.calendar), later());
                assert!(own.unwrap().is_some());
            }
            assert!(after_a_sync(&store, &course).is_empty());
            if another {
                let plan = format!("{plan}Bring a calculator.");
                put(&store, "file/plan", kind, title, &plan, "2026-09-01");
            } else {
                outline(&store, &format!("{DATES}Office hours move."));
            }
            let asked = after_a_sync(&store, &course).remove(0);
            assert_eq!(first_class(&asked), date("2026-09-08"), "{own} {another}");
        }
    }

    /// A teacher fills in the topics of the schedule during the term. The weeks are the same: the
    /// dates in force and a proposal that waits have lost nothing, and nobody is asked. A week
    /// that isn't there any more on its day is a quote that is gone.
    #[test]
    fn a_new_topic_in_the_schedule_asks_nothing() {
        const WEEK: &str = "Week 2 (September 15, 2026): Basics\n";
        let topics = [
            "Week 2 (September 15, 2026): Cells and genes\n",
            "Week 2 (September 15, 2026): Cells; quiz on September 17, chapter 3\n",
            "Week 2 (September 15, 2026)\n",
            "Week 2 (September 15, 2026): Cells\nWeek 2 (September 17, 2026): Lab\n",
        ];
        let others = [
            "",
            "Week 2 (September 22, 2026): Basics\n",
            "Week 3 (September 15, 2026): Basics\n",
        ];
        let waiting = |store: &Store, id: i64| {
            let rows = store.calendar_proposals(COURSE).unwrap();
            rows.into_iter().find(|row| row.id == id).unwrap()
        };
        let is_stale = |store: &Store, row: &CalendarRow| {
            let staleness = store.calendar_staleness(row).unwrap();
            assert_eq!(staleness.stale, !staleness.lost_quotes_in.is_empty());
            staleness.stale
        };
        for by_ai in [false, true] {
            let (store, course) = demo();
            outline(&store, DATES);
            let row = after_a_sync(&store, &course).remove(0);
            let row = match by_ai {
                true => {
                    let id = read_by_ai(&store, &row, row.calendar.clone());
                    waiting(&store, id)
                }
                false => row,
            };
            // While it waits.
            for week in topics {
                outline(&store, &DATES.replace(WEEK, week));
                assert!(!is_stale(&store, &row), "{by_ai} {week}");
            }
            for week in others {
                outline(&store, &DATES.replace(WEEK, week));
                assert!(is_stale(&store, &row), "{by_ai} {week}");
            }
            // In force.
            outline(&store, DATES);
            accept(&store, row.id);
            assert!(after_a_sync(&store, &course).is_empty());
            for week in topics {
                outline(&store, &DATES.replace(WEEK, week));
                let in_force = store.accepted_calendar(COURSE).unwrap().unwrap();
                assert!(!is_stale(&store, &in_force), "{by_ai} {week}");
                assert!(after_a_sync(&store, &course).is_empty(), "{by_ai} {week}");
                let asked = own_scan(&store, &course);
                assert!(asked.is_none(), "{by_ai} {week}");
            }
            for week in others {
                outline(&store, &DATES.replace(WEEK, week));
                let in_force = store.accepted_calendar(COURSE).unwrap().unwrap();
                assert!(is_stale(&store, &in_force), "{by_ai} {week}");
            }
            // Without the row the scan offers the same dates with what is left of their words.
            outline(&store, &DATES.replace(WEEK, ""));
            assert_eq!(after_a_sync(&store, &course).len(), 1, "{by_ai}");
        }
    }

    /// Only a week is looked for by its number and its day. A first class that the schedule's first
    /// row gives is quoted as words, like any other date: they are there or not.
    #[test]
    fn a_first_class_is_looked_for_word_for_word() {
        let (store, course) = demo();
        let table = "Week 1 (September 8, 2026): Basics\n\
                     Week 2 (September 15, 2026): Cells\n\
                     Week 3 (September 22, 2026): Genes\n";
        outline(&store, table);
        let row = after_a_sync(&store, &course).remove(0);
        let first = row.dates.iter().find(|d| d.kind == DateKind::FirstClass);
        assert_eq!(first.and_then(|first| first.week), Some(1));
        let is_stale = |from: &str, to: &str| {
            outline(&store, &table.replace(from, to));
            store.calendar_staleness(&row).unwrap().stale
        };
        assert!(!is_stale("Cells", "Plants"));
        assert!(is_stale("Basics", "Plants"));
    }

    fn has_the_schools_week(calendar: &CourseCalendar) -> bool {
        let mut breaks = calendar.breaks.iter();
        breaks.any(|b| b.span.start == date("2026-10-26"))
    }

    /// The school's reading week is in a proposal without words of the materials. A new schedule
    /// with a class in it takes it out, and every later week has another number then.
    #[test]
    fn a_class_in_the_schools_reading_week_is_news() {
        let table = "Week 8 (October 27, 2026): Stones\nWeek 9 (November 3, 2026): Climate\n";
        for (automatic, by_ai) in [(true, false), (false, false), (true, true), (false, true)] {
            let (store, course) = demo_at_school();
            let row = after_a_sync(&store, &course).remove(0);
            assert!(has_the_schools_week(&row.calendar));
            let id = match by_ai {
                true => read_by_ai(&store, &row, row.calendar.clone()),
                false => row.id,
            };
            accept(&store, id);
            assert!(after_a_sync(&store, &course).is_empty());
            let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
            put(&store, "file/schedule", kind, title, table, "2026-09-18");
            if !automatic {
                assert!(own_scan(&store, &course).is_some(), "{by_ai}");
            } else {
                assert_eq!(after_a_sync(&store, &course).len(), 1, "{by_ai}");
            }
            let asked = store.calendar_proposals(COURSE).unwrap().remove(0);
            assert!(!has_the_schools_week(&asked.calendar));
            assert_eq!(first_class(&asked), date("2026-09-08"));
            // Once.
            dismiss(&store, asked.id);
            assert!(after_a_sync(&store, &course).is_empty(), "{by_ai}");
            // Without the schedule the week is there again, as in the dates in force.
            remove(&store, "file/schedule");
            assert!(after_a_sync(&store, &course).is_empty(), "{by_ai}");
        }

        // The student typed the week with its weekends.
        let (store, course) = demo_at_school();
        let row = after_a_sync(&store, &course).remove(0);
        let mut calendar = row.calendar.clone();
        calendar.breaks[0].span = DateSpan {
            start: date("2026-10-24"),
            end: date("2026-11-01"),
        };
        accept(&store, row.id);
        let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
        saved.unwrap();
        let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
        put(&store, "file/schedule", kind, title, table, "2026-09-18");
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// A class in the school's reading week is no news to a sync when the dates in force count that
    /// week, or when the class isn't new: an AI read the week as one off, next to a schedule that
    /// has always had a class in it.
    #[test]
    fn a_class_in_the_schools_reading_week_that_is_known_is_no_news() {
        let table = "Week 8 (October 27, 2026): Stones\nWeek 9 (November 3, 2026): Climate\n";
        let (store, course) = demo_at_school();
        let with_week = after_a_sync(&store, &course).remove(0);
        let mut calendar = with_week.calendar.clone();
        calendar.breaks.clear();
        let edited = Some((calendar, with_week.dates.clone()));
        let accepted = store.accept_calendar_proposal(with_week.id, edited, later());
        assert!(!has_the_schools_week(&accepted.unwrap().calendar));
        let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
        put(&store, "file/schedule", kind, title, table, "2026-09-18");
        assert!(after_a_sync(&store, &course).is_empty());

        // The student dismissed the dates with that week.
        let (store, course) = demo_at_school();
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        put(&store, "file/schedule", kind, title, table, "2026-09-18");
        assert!(after_a_sync(&store, &course).is_empty());

        // The student typed dates of their own, without that week.
        let (store, course) = demo_at_school();
        let mut calendar = after_a_sync(&store, &course).remove(0).calendar;
        calendar.breaks.clear();
        let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
        saved.unwrap();
        put(&store, "file/schedule", kind, title, table, "2026-09-18");
        assert!(after_a_sync(&store, &course).is_empty());

        let (store, course) = demo_at_school();
        // (Words that the scan doesn't read as a break.)
        let words = "The studio stays closed from the ninth to the thirteenth of November.";
        let text = format!("{BARE}{words}\n{table}");
        outline(&store, &text);
        let mut row = after_a_sync(&store, &course).remove(0);
        assert!(!has_the_schools_week(&row.calendar));
        // (The AI read it before the first scan.)
        let sql = "DELETE FROM course_calendars WHERE id = ?1";
        assert_eq!(store.conn().execute(sql, [row.id]).unwrap(), 1);
        let span = DateSpan {
            start: date("2026-11-09"),
            end: date("2026-11-13"),
        };
        let mut closed = with_week.dates[0].clone();
        closed.kind = DateKind::BreakSpan;
        (closed.date, closed.end) = (span.start, Some(span.end));
        (closed.week, closed.numbered) = (None, Some(false));
        closed.evidence[0].quote = Some(words.into());
        let mut calendar = with_week.calendar;
        calendar.breaks.push(CalendarBreak {
            span,
            kind: BreakKind::Other,
            label: "Closed".into(),
            numbered: false,
        });
        row.dates = with_week.dates;
        row.dates.push(closed);
        let id = read_by_ai(&store, &row, calendar);
        assert!(has_the_schools_week(&accept(&store, id).calendar));
        announce(&store, "1", "Welcome to the course.", "2026-09-05");
        assert!(after_a_sync(&store, &course).is_empty());
        // The outline changes in another place, and still has the words that the AI read.
        outline(&store, &format!("{text}The studio is in room 12.\n"));
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// An announcement took the school's week out, and the student accepted that. The week is back
    /// in what the scan finds when the announcement is gone, or when it only isn't read any more:
    /// a sync asks about neither, and the student's own scan says the first.
    #[test]
    fn the_schools_reading_week_is_back_only_if_its_class_is_gone() {
        let note = "About the schedule: Week 8 (October 27, 2026) is about stones.";
        for is_gone in [true, false] {
            let (store, course) = demo_at_school();
            announce(&store, "1", note, "2026-08-25");
            let row = after_a_sync(&store, &course).remove(0);
            assert!(!has_the_schools_week(&row.calendar));
            accept(&store, row.id);
            if is_gone {
                remove(&store, "announcement/1");
            } else {
                two_take_its_place(&store, &course);
            }
            assert!(after_a_sync(&store, &course).is_empty(), "{is_gone}");
            let found = own_scan(&store, &course);
            let has_it = found.map(|found| has_the_schools_week(&found.calendar));
            assert_eq!(has_it, is_gone.then_some(true));
        }

        // Nor is it back when the outline changes in another place, for dates that an AI read too;
        // and a card about the class goes on waiting.
        for (by_ai, waits) in [(false, false), (true, false), (false, true)] {
            let (store, course) = demo_at_school();
            announce(&store, "1", note, "2026-08-25");
            let row = after_a_sync(&store, &course).remove(0);
            if !waits {
                let id = match by_ai {
                    true => read_by_ai(&store, &row, row.calendar.clone()),
                    false => row.id,
                };
                assert!(!has_the_schools_week(&accept(&store, id).calendar));
            }
            two_take_its_place(&store, &course);
            for text in [BARE.to_owned(), format!("{BARE}Office hours: Mondays.\n")] {
                outline(&store, &text);
                let waiting = after_a_sync(&store, &course);
                let ids: Vec<_> = waiting.iter().map(|row| row.id).collect();
                assert_eq!(ids, waits.then_some(row.id).into_iter().collect::<Vec<_>>());
            }
        }

        // The class is gone, and something else of then is only not read.
        let (store, course) = demo_at_school();
        announce(&store, "1", "Welcome to the course.", "2026-08-25");
        announce(&store, "more", note, "2026-08-26");
        let row = after_a_sync(&store, &course).remove(0);
        assert!(!has_the_schools_week(&row.calendar));
        accept(&store, row.id);
        two_take_its_place(&store, &course);
        remove(&store, "announcement/more");
        let found = own_scan(&store, &course).unwrap();
        assert!(has_the_schools_week(&found.calendar));
    }

    /// The week is in force, and the materials that are read change without a word about it.
    #[test]
    fn the_schools_reading_week_is_asked_about_once() {
        let (store, course) = demo_at_school();
        let row = after_a_sync(&store, &course).remove(0);
        assert!(has_the_schools_week(&accept(&store, row.id).calendar));
        announce(&store, "1", "Welcome to the course.", "2026-08-25");
        assert!(after_a_sync(&store, &course).is_empty());
        assert!(own_scan(&store, &course).is_none());

        let (store, course) = demo_at_school();
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        announce(&store, "1", "Welcome to the course.", "2026-08-25");
        assert!(own_scan(&store, &course).is_none());
    }

    /// The outline itself has the class, as a sentence, and changes.
    #[test]
    fn the_schools_reading_week_is_back_when_the_outline_moves_the_class() {
        let quiz = |day: &str| format!("{BARE}Quiz 2 in class on {day}, 2026.\n");
        let (store, course) = demo_at_school();
        outline(&store, &quiz("October 28"));
        let row = after_a_sync(&store, &course).remove(0);
        assert!(!has_the_schools_week(&accept(&store, row.id).calendar));
        outline(&store, &quiz("November 4"));
        let asked = after_a_sync(&store, &course);
        assert_eq!(asked.len(), 1);
        assert!(has_the_schools_week(&asked[0].calendar));
    }

    /// A class took the school's reading week out of the dates in force, and now the teacher writes
    /// that week: in the note that had the class, or in the schedule.
    #[test]
    fn a_text_that_names_the_schools_reading_week_is_news_where_the_dates_lack_it() {
        const WEEK: &str = "Reading week: October 26-30, 2026 (no classes)";
        let note = |text: &str| ("announcement/1", format!("{text}\n"));
        let class = note("About the schedule: Week 8 (October 27, 2026) is about stones.");
        let schedule = |with_week: bool| {
            let mut rows: Vec<String> = (1..=14).map(|n| format!("Week {n}: Topic {n}")).collect();
            if with_week {
                rows.insert(7, WEEK.to_string());
            }
            ("file/schedule", rows.join("\n"))
        };
        let write = |store: &Store, (id, text): &(&str, String)| {
            let (kind, title) = match *id {
                "file/schedule" => (MaterialKind::File, "Course schedule.pdf"),
                _ => (MaterialKind::Announcement, "News"),
            };
            put(store, id, kind, title, text, "2026-08-25");
        };
        let corrected = note(&format!("Correction. {WEEK}."));
        for (before, after) in [(&class, &corrected), (&schedule(false), &schedule(true))] {
            for automatic in [true, false] {
                let (store, course) = demo_at_school();
                write(&store, before);
                let row = after_a_sync(&store, &course).remove(0);
                assert!(!has_the_schools_week(&accept(&store, row.id).calendar));
                write(&store, after);
                scan_course(&store, &course, at(), automatic).unwrap();
                let asked = store.calendar_proposals(COURSE).unwrap();
                assert_eq!(asked.len(), 1, "{after:?} {automatic}");
                assert!(has_the_schools_week(&asked[0].calendar));
                // Once, also with a reminder.
                dismiss(&store, asked[0].id);
                announce(&store, "2", &format!("Reminder. {WEEK}."), "2026-09-03");
                assert!(after_a_sync(&store, &course).is_empty());
                assert!(own_scan(&store, &course).is_none());
            }
        }

        // The student has typed the week since, with its weekends.
        let (store, course) = demo_at_school();
        let with_week = after_a_sync(&store, &course).remove(0).calendar;
        write(&store, &class);
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        let mut calendar = with_week;
        calendar.breaks[0].span = DateSpan {
            start: date("2026-10-24"),
            end: date("2026-11-01"),
        };
        let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
        saved.unwrap();
        write(&store, &corrected);
        assert!(after_a_sync(&store, &course).is_empty());

        // The week is in force: the note only repeats it.
        let (store, course) = demo_at_school();
        let row = after_a_sync(&store, &course).remove(0);
        assert!(has_the_schools_week(&accept(&store, row.id).calendar));
        write(&store, &corrected);
        assert!(after_a_sync(&store, &course).is_empty());
        assert!(own_scan(&store, &course).is_none());
    }

    /// The student typed the school's week with its weekends, and another date that isn't the
    /// outline's. A material that names the week in the same way confirms it.
    #[test]
    fn a_text_that_names_the_week_in_force_with_its_weekends_is_no_news() {
        let week = "Reading week: October 24 - November 1, 2026 (no classes).";
        let class = "Week 8 (October 27, 2026): Stones";
        for (first, last) in [("2026-09-10", "2026-12-08"), ("2026-09-08", "2026-12-04")] {
            for (id, kind) in [
                ("announcement/1", MaterialKind::Announcement),
                ("file/dates", MaterialKind::File),
            ] {
                for (text, news) in [(week, false), (class, true)] {
                    let (store, course) = demo_at_school();
                    let row = after_a_sync(&store, &course).remove(0);
                    let mut calendar = row.calendar.clone();
                    accept(&store, row.id);
                    calendar.segments[0].first_class = date(first);
                    calendar.segments[0].last_class = Some(date(last));
                    calendar.breaks[0].span = DateSpan {
                        start: date("2026-10-24"),
                        end: date("2026-11-01"),
                    };
                    let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
                    saved.unwrap();
                    put(&store, id, kind, "Key dates", text, "2026-08-25");
                    let asked = after_a_sync(&store, &course);
                    assert_eq!(asked.len(), usize::from(news), "{first} {last} {id} {text}");
                }
            }
        }
    }

    /// A schedule as a Word file gives it: a row a line, its cells between tabs.
    const ROWS: &str = "Week\tDate\tTopic\n\
                        1\tSept 8\tClay\n2\tSept 15\tKilns\n3\tSept 22\tSlips\n\
                        4\tSept 29\tThrowing\n5\tOct 6\tGlazes\n6\tOct 13\tFiring\n\
                        7\tOct 20\tPorcelain\n\tOct 26–30\tReading week – no class\n\
                        8\tNov 3\tStoneware\n9\tNov 10\tRaku\n10\tNov 17\tGlass\n\
                        11\tNov 24\tMuseums\n12\tDec 1\tReview\n";

    /// The student typed these dates: a first class, a reading week and what `more` adds.
    fn typed(
        store: &Store,
        first_class: &str,
        week: Option<(&str, &str)>,
        more: impl Fn(&mut CourseCalendar),
    ) {
        let mut calendar = CourseCalendar {
            segments: vec![TeachingSegment {
                first_class: date(first_class),
                first_week_number: 1,
                last_class: None,
            }],
            breaks: Vec::new(),
            exam_period: None,
            final_exam_on: None,
            weeks: Vec::new(),
        };
        let week = week.map(|(start, end)| CalendarBreak {
            span: DateSpan {
                start: date(start),
                end: date(end),
            },
            kind: BreakKind::ReadingWeek,
            label: "Reading week".into(),
            numbered: false,
        });
        calendar.breaks.extend(week);
        more(&mut calendar);
        let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
        assert!(saved.unwrap().is_some());
    }

    /// The student typed the dates, and the outline's schedule can be read since: it gives the
    /// same teaching days and has no last class. Nothing is new to them.
    #[test]
    fn typed_dates_that_have_more_than_the_schedule_ask_nothing() {
        let week = Some(("2026-10-26", "2026-10-30"));
        let with_weekends = Some(("2026-10-24", "2026-11-01"));
        for week in [week, with_weekends] {
            for last in [None, Some("2026-12-08")] {
                for exams in [None, Some("2026-12-22")] {
                    let (store, course) = demo();
                    outline(&store, "Bring an apron to every class.");
                    typed(&store, "2026-09-08", week, |calendar| {
                        calendar.segments[0].last_class = last.map(date);
                        calendar.exam_period = exams.map(|end| DateSpan {
                            start: date("2026-12-10"),
                            end: date(end),
                        });
                        calendar.final_exam_on = exams.map(|_| date("2026-12-14"));
                    });
                    for text in [ROWS, &ROWS.replace("Glazes", "Ash")] {
                        outline(&store, text);
                        let asked = after_a_sync(&store, &course);
                        assert!(asked.is_empty(), "{week:?} {last:?} {exams:?}");
                    }
                    // Their own scan says what it finds, also a week without its weekends.
                    if last.is_some() || week == with_weekends {
                        assert!(own_scan(&store, &course).is_some());
                    }
                }
            }
        }
    }

    /// The typed dates have the reading week of an announcement that isn't read any more, with its
    /// weekends or without, and more than the schedule, which is new: nothing is new to the student.
    /// They are asked once its words are gone.
    #[test]
    fn a_typed_week_whose_announcement_is_not_read_is_no_news() {
        let rows = ROWS.replace("\tOct 26–30\tReading week – no class\n", "");
        for week in [("2026-10-26", "2026-10-30"), ("2026-10-24", "2026-11-01")] {
            for is_gone in [false, true] {
                let (store, course) = demo();
                outline(&store, BARE);
                announce(&store, "1", IN_FORCE[0].0, "2026-09-02");
                accept(&store, after_a_sync(&store, &course).remove(0).id);
                typed(&store, "2026-09-08", Some(week), |calendar| {
                    calendar.segments[0].last_class = Some(date("2026-12-08"));
                    calendar.exam_period = Some(DateSpan {
                        start: date("2026-12-09"),
                        end: date("2026-12-22"),
                    });
                });
                two_take_its_place(&store, &course);
                if is_gone {
                    remove(&store, "announcement/1");
                }
                outline(&store, &format!("{BARE}\n{rows}"));
                let asked = after_a_sync(&store, &course);
                assert_eq!(asked.len(), usize::from(is_gone), "{week:?}");
                if let [card] = &asked[..] {
                    let (start, end) = week;
                    let removed = format!("break_removed {start} {end}");
                    assert!(losses(card).contains(&removed), "{week:?}");
                }
            }
        }
    }

    /// A week typed with its weekends is the outline's own after a sync. The student's own scan
    /// says how the outline writes it.
    #[test]
    fn a_typed_week_with_its_weekends_is_the_outlines_week_after_a_sync() {
        let (store, course) = demo();
        outline(&store, "Bring an apron to every class.");
        let week = Some(("2026-10-24", "2026-11-01"));
        typed(&store, "2026-09-08", week, |calendar| {
            calendar.segments[0].last_class = Some(date("2026-12-08"));
        });
        let said = "Reading week: October 26-30, 2026 (no classes).";
        outline(&store, &format!("{BARE}{said}\n"));
        assert!(after_a_sync(&store, &course).is_empty());
        let found = own_scan(&store, &course).unwrap().calendar.breaks;
        assert_eq!(found[0].span.start, date("2026-10-26"));
        assert_eq!(found[0].span.end, date("2026-10-30"));
    }

    /// A schedule with a class in the typed reading week: the later weeks have other numbers.
    #[test]
    fn a_class_in_the_typed_week_is_asked_about_once() {
        for week in [("2026-10-26", "2026-10-30"), ("2026-10-24", "2026-11-01")] {
            let (store, course) = demo();
            outline(&store, "Bring an apron to every class.");
            typed(&store, "2026-09-08", Some(week), |_| {});
            let full = ROWS.replace("\tOct 26–30\tReading week – no class", "8\tOct 27\tAsh");
            let full = full
                .replace("12\tDec", "13\tDec")
                .replace("11\tNov", "12\tNov");
            let full = full
                .replace("10\tNov 17", "11\tNov 17")
                .replace("9\tNov 10", "10\tNov 10");
            let full = full.replace("8\tNov 3", "9\tNov 3");
            outline(&store, &full);
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.len(), 1, "{week:?}");
            assert!(asked[0].calendar.breaks.is_empty());
            dismiss(&store, asked[0].id);
            outline(&store, &full.replace("Glazes", "Salt"));
            assert!(after_a_sync(&store, &course).is_empty(), "{week:?}");
        }
    }

    /// Another day than the typed ones is asked about, once.
    #[test]
    fn a_schedule_with_another_day_than_the_typed_ones_is_asked_about_once() {
        let week = Some(("2026-10-26", "2026-10-30"));
        for (first, week) in [
            ("2026-09-08", None),
            ("2026-09-10", week),
            // A weekday less, and one more.
            ("2026-09-08", Some(("2026-10-26", "2026-10-29"))),
            ("2026-09-08", Some(("2026-10-24", "2026-11-02"))),
        ] {
            for accepts in [true, false] {
                let (store, course) = demo();
                outline(&store, "Bring an apron to every class.");
                typed(&store, first, week, |calendar| {
                    calendar.segments[0].last_class = Some(date("2026-12-08"));
                });
                outline(&store, ROWS);
                let asked = after_a_sync(&store, &course);
                assert_eq!(asked.len(), 1, "{first} {week:?}");
                assert_eq!(first_class(&asked[0]), date("2026-09-08"));
                let span = asked[0].calendar.breaks[0].span;
                assert_eq!(span.start, date("2026-10-26"));
                assert_eq!(span.end, date("2026-10-30"));
                match accepts {
                    true => drop(accept(&store, asked[0].id)),
                    false => dismiss(&store, asked[0].id),
                }
                outline(&store, &ROWS.replace("Glazes", "Ash"));
                let asked = after_a_sync(&store, &course);
                assert!(asked.is_empty(), "{first} {week:?} {accepts}");
            }
        }
    }

    /// The outline gives a second day for the last class: the typed one isn't the only one.
    #[test]
    fn another_last_class_than_the_typed_one_is_asked_about_once() {
        let week = Some(("2026-10-26", "2026-10-30"));
        let first = "The last class is on December 1, 2026.\n";
        let second = "The last class is on December 8, 2026.\n";
        let (store, course) = demo();
        outline(&store, "Bring an apron to every class.");
        typed(&store, "2026-09-08", week, |calendar| {
            calendar.segments[0].last_class = Some(date("2026-12-01"));
        });
        outline(&store, &format!("{first}\n{ROWS}"));
        assert!(after_a_sync(&store, &course).is_empty());
        outline(&store, &format!("{first}{second}\n{ROWS}"));
        let asked = after_a_sync(&store, &course);
        assert_eq!(asked.len(), 1);
        dismiss(&store, asked[0].id);
        let rows = ROWS.replace("Glazes", "Ash");
        outline(&store, &format!("{first}{second}\n{rows}"));
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The student typed dates after they had accepted the scan's or an AI's. When the outline
    /// takes back one of those, they are asked once, also if it gives no other day.
    #[test]
    fn a_day_that_the_outline_takes_back_is_asked_about_next_to_typed_dates() {
        let week = Some(("2026-10-24", "2026-11-01"));
        let last = "The last day of classes is Tuesday, December 8, 2026.\n";
        for by_ai in [false, true] {
            let (store, course) = demo();
            outline(&store, &format!("{last}\n{ROWS}"));
            let found = after_a_sync(&store, &course).remove(0);
            assert_eq!(
                found.calendar.segments[0].last_class,
                Some(date("2026-12-08"))
            );
            if by_ai {
                dismiss(&store, found.id);
                let read = read_by_ai(&store, &found, found.calendar.clone());
                accept(&store, read);
            } else {
                accept(&store, found.id);
            }
            typed(&store, "2026-09-08", week, |calendar| {
                calendar.segments[0].last_class = Some(date("2026-12-08"));
            });
            outline(
                &store,
                &format!("{last}\n{}", ROWS.replace("Glazes", "Ash")),
            );
            assert!(after_a_sync(&store, &course).is_empty(), "{by_ai}");
            outline(&store, ROWS);
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.len(), 1, "{by_ai}");
            dismiss(&store, asked[0].id);
            outline(&store, &ROWS.replace("Glazes", "Ash"));
            assert!(after_a_sync(&store, &course).is_empty(), "{by_ai}");
        }
    }

    /// Dates that count as an estimate get one proposal with the same days, once the schedule
    /// shows them. Whatever the student does with it, a changed topic brings no second one.
    #[test]
    fn a_schedule_ends_an_estimate_once() {
        let words = "Reading week: October 26-30, 2026 (no classes).";
        for how in ["accepted", "dismissed", "neither"] {
            let (store, course) = demo();
            outline(&store, &format!("{BARE}{words}\n"));
            let row = after_a_sync(&store, &course).remove(0);
            let current = accept(&store, row.id);
            let staleness = store.calendar_staleness(&current).unwrap();
            assert!(current.in_doubt(&staleness));
            let text = format!("{BARE}{words}\n\n{ROWS}");
            outline(&store, &text);
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.len(), 1, "{how}");
            assert!(asked[0].calendar.same_dates(&current.calendar));
            match how {
                "accepted" => drop(accept(&store, asked[0].id)),
                "dismissed" => dismiss(&store, asked[0].id),
                _ => {}
            }
            for topic in ["Ash", "Salt"] {
                outline(&store, &text.replace("Glazes", topic));
                let asked = after_a_sync(&store, &course);
                assert_eq!(asked.len(), usize::from(how == "neither"), "{how}");
            }
        }
    }

    /// The outline said everything in sentences, and its table can be read since: no news. A
    /// paragraph for each cell is what a Word file had in the store before.
    #[test]
    fn the_rows_of_a_table_are_no_news_next_to_the_same_dates() {
        let said = "Week 7 (October 20, 2026): Porcelain\nReading week: October 26-30, 2026 (no \
                    classes).\nWeek 8 (November 3, 2026): Stoneware\n";
        let table = format!("{ROWS}13\tDec 8\tExhibition\n");
        let cells = table.replace(['\t', '\n'], "\n\n");
        let (store, course) = demo();
        outline(&store, &format!("{BARE}{said}\n{cells}"));
        let row = after_a_sync(&store, &course).remove(0);
        let current = accept(&store, row.id);
        assert!(!current.in_doubt(&store.calendar_staleness(&current).unwrap()));
        for table in [table.clone(), table.replace("Glazes", "Ash")] {
            outline(&store, &format!("{BARE}{said}\n{table}"));
            assert!(after_a_sync(&store, &course).is_empty());
        }
        // A class that the table calls off is.
        let off = table.replace("Porcelain", "No class: faculty retreat");
        outline(&store, &format!("{BARE}{said}\n{off}"));
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// An announcement with a class in the school's week was read for the dates in force and isn't
    /// any more. That hides no other date: the scan finds another first class than the AI read, and
    /// nobody has told the student.
    #[test]
    fn an_unread_class_in_the_schools_week_hides_no_other_date_than_an_ai_read() {
        let last = "The last day of classes is Tuesday, December 8, 2026.";
        let first = "Classes begin Tuesday, September 8, 2026.";
        let note = "Midterm test: October 28, 2026, in class.";
        for own in [false, true] {
            for (read_as, still_read, news) in [
                ("2026-09-10", false, true),
                ("2026-09-10", true, true),
                // The AI read the same day as the scan.
                ("2026-09-08", false, false),
            ] {
                let (store, course) = demo_at_school();
                outline(&store, last);
                let (kind, title) = (MaterialKind::File, "Key dates.pdf");
                put(&store, "file/dates", kind, title, first, "2026-08-20");
                announce(&store, "1", note, "2026-08-25");
                let row = after_a_sync(&store, &course).remove(0);
                let sql = "DELETE FROM course_calendars WHERE id = ?1";
                assert_eq!(store.conn().execute(sql, [row.id]).unwrap(), 1);
                assert!(!has_the_schools_week(&row.calendar));
                let mut row = row;
                let mut calendar = row.calendar.clone();
                calendar.segments[0].first_class = date(read_as);
                let is_first = |d: &&mut ProposedDate| d.kind == DateKind::FirstClass;
                row.dates.iter_mut().find(is_first).unwrap().date = date(read_as);
                let id = read_by_ai(&store, &row, calendar.clone());
                accept(&store, id);
                if own {
                    calendar.segments[0].first_class = date("2026-09-14");
                    let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
                    saved.unwrap();
                }
                if !still_read {
                    two_take_its_place(&store, &course);
                }
                outline(&store, &format!("{last} Office hours: Mondays."));
                let asked = after_a_sync(&store, &course);
                let case = format!("{own} {read_as} {still_read}");
                assert_eq!(asked.len(), usize::from(news), "{case}");
                if news {
                    assert_eq!(first_class(&asked[0]), date("2026-09-08"), "{case}");
                }
            }
        }
    }

    /// The student keeps the dates in force and turns down the ones of a new schedule. Its topics
    /// come week by week, and none of them asks again.
    #[test]
    fn a_new_topic_after_a_dismissal_asks_nothing_next_to_dates_in_force() {
        const WEEK: &str = "Reading week: October 26-30, 2026 (no classes)\n";
        const NUMBERED: &str = "Week 8 (October 27, 2026): Reading week, no class\n";
        let row =
            |week: u32, day: &str, topic: &str| format!("Week {week} ({day}, 2026): {topic}\n");
        let dated = |[first, second, third]: [&str; 3]| {
            row(7, "October 20", first)
                + &row(8, "October 27", second)
                + &row(9, "November 3", third)
        };
        let with_week = |[first, second, third]: [&str; 3]| {
            let after = row(8, "November 3", second) + &row(9, "November 10", third);
            row(7, "October 20", first) + WEEK + &after
        };
        let numbered = |[first, _, third]: [&str; 3]| {
            row(7, "October 20", first) + NUMBERED + &row(9, "November 3", third)
        };
        let topics = [
            ["Rocks", "tba", "tba"],
            ["Rocks", "tba", "Climate"],
            ["Rocks", "Stones", "Climate"],
        ];
        // A class in the school's week, and the week in the schedule's own words.
        type Schedule<'a> = (bool, &'a dyn Fn([&str; 3]) -> String);
        let schedules: [Schedule; 3] = [(true, &dated), (false, &with_week), (false, &numbered)];
        let file = |store: &Store, text: &str| {
            let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
            put(store, "file/schedule", kind, title, text, "2026-09-18");
        };
        let course_with = |at_school: bool| match at_school {
            true => demo_at_school(),
            false => {
                let (store, course) = demo();
                outline(&store, BARE);
                (store, course)
            }
        };
        for (at_school, schedule) in schedules {
            let (store, course) = course_with(at_school);
            let in_force = after_a_sync(&store, &course).remove(0);
            accept(&store, in_force.id);
            file(&store, &schedule(["tba"; 3]));
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.len(), 1);
            dismiss(&store, asked[0].id);
            for topics in topics {
                file(&store, &schedule(topics));
                assert!(after_a_sync(&store, &course).is_empty(), "{topics:?}");
                assert!(own_scan(&store, &course).is_none(), "{topics:?}");
            }
            // The outline is there under another id, and the schedule has one more topic.
            remove(&store, OUTLINE);
            let (kind, title) = (MaterialKind::File, "Course outline.pdf");
            put(&store, "file/again", kind, title, BARE, "2026-09-01");
            file(&store, &schedule(["Rocks", "Stones", "Glaciers"]));
            assert!(after_a_sync(&store, &course).is_empty());
            // A row has other dates.
            file(
                &store,
                &schedule(topics[0]).replace("November 3", "November 5"),
            );
            assert_eq!(after_a_sync(&store, &course).len(), 1);
        }

        // The row with the class now names the school's week.
        let (store, course) = demo_at_school();
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        file(&store, &dated(["tba"; 3]));
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        file(&store, &numbered(["tba"; 3]));
        assert_eq!(after_a_sync(&store, &course).len(), 1);

        // Dates that were dismissed answer for what they told: a class in the school's week is
        // news next to them too, also after the outline has changed in another place.
        let (store, course) = demo_at_school();
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        let note = "The last day of classes is Friday, December 4, 2026.";
        announce(&store, "1", note, "2026-09-03");
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        outline(&store, &format!("{BARE}Office hours move."));
        assert!(after_a_sync(&store, &course).is_empty());
        file(&store, &dated(["tba"; 3]));
        assert_eq!(after_a_sync(&store, &course).len(), 1);

        // What the student dismissed before they accepted the dates in force says nothing about
        // these: the outline goes back to the first ones.
        let (store, course) = course_with(false);
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        outline(
            &store,
            &BARE.replace("Tuesday, December 8", "Friday, December 4"),
        );
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        outline(&store, &format!("{BARE}Office hours move."));
        assert_eq!(after_a_sync(&store, &course).len(), 1);

        // Without dates in force, a changed outline is asked about again.
        let (store, course) = course_with(false);
        outline(&store, &format!("{BARE}{}", with_week(["tba"; 3])));
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        assert!(after_a_sync(&store, &course).is_empty());
        outline(&store, &format!("{BARE}{}", with_week(topics[0])));
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// A schedule with a class in the week is gone. A sync says that the week is back where the
    /// dates in force were the scan's, as they have lost their words; an AI can have left the week
    /// out for another reason, and the student's own scan says it.
    #[test]
    fn the_schools_reading_week_is_back_when_the_schedule_is_gone() {
        let table = "Week 8 (October 27, 2026): Stones\nWeek 9 (November 3, 2026): Climate\n";
        for by_ai in [false, true] {
            let (store, course) = demo_at_school();
            let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
            put(&store, "file/schedule", kind, title, table, "2026-09-01");
            let row = after_a_sync(&store, &course).remove(0);
            let id = match by_ai {
                true => read_by_ai(&store, &row, row.calendar.clone()),
                false => row.id,
            };
            assert!(!has_the_schools_week(&accept(&store, id).calendar));
            remove(&store, "file/schedule");
            let waiting = after_a_sync(&store, &course);
            let asks: Vec<_> = waiting.iter().map(|row| &row.calendar).collect();
            assert_eq!(asks.len(), usize::from(!by_ai));
            assert!(asks.into_iter().all(has_the_schools_week));
            let found = own_scan(&store, &course).unwrap();
            assert!(has_the_schools_week(&found.calendar));
        }
    }

    /// Something new gives another day for one of the dates in force, and the day in force stays
    /// the likelier one: the student is asked which is right, once.
    #[test]
    fn another_day_to_choose_from_is_asked_about_next_to_the_same_dates() {
        let week = "Reading week: October 26-30, 2026 (no classes).";
        let other = "Reading week: November 2-6, 2026 (no classes).";
        let with_week = format!("{DATES}{week}\n");
        let both = format!("{with_week}{other}\n");
        let table = "Week 1 (September 15, 2026): Basics\n\
                     Week 2 (September 22, 2026): Cells\n";
        let weeks = (DateKind::BreakSpan, date("2026-11-02"));
        let first = (DateKind::FirstClass, date("2026-09-15"));
        let cases: [(&str, &str, &str, (DateKind, NaiveDate)); 3] = [
            (&with_week, "announcement/1", other, weeks),
            (&with_week, OUTLINE, &both, weeks),
            (BARE, "page/plan", table, first),
        ];
        for (before, id, text, (kind, day)) in cases {
            for (by_ai, automatic) in [(false, true), (false, false), (true, true), (true, false)] {
                let (store, course) = demo();
                outline(&store, before);
                let row = after_a_sync(&store, &course).remove(0);
                let in_force = match by_ai {
                    true => read_by_ai(&store, &row, row.calendar.clone()),
                    false => row.id,
                };
                accept(&store, in_force);
                assert!(after_a_sync(&store, &course).is_empty());
                match id {
                    OUTLINE => outline(&store, text),
                    "page/plan" => {
                        let title = "Course schedule";
                        put(&store, id, MaterialKind::Page, title, text, "2026-09-18");
                    }
                    _ => announce(&store, "1", text, "2026-09-10"),
                }
                scan_course(&store, &course, at(), automatic).unwrap();
                let asked = store.calendar_proposals(COURSE).unwrap().remove(0);
                let mut options = asked.checks.conflicts.iter().flat_map(|c| &c.options);
                let others = asked.dates.iter().filter(|d| d.kind == kind);
                let mut others = others.flat_map(|d| &d.alternatives);
                assert!(
                    options.any(|o| o.date == day) || others.any(|o| o.date == day),
                    "{id} {by_ai} {automatic}"
                );
                // It waits for an answer, which counts.
                assert_eq!(after_a_sync(&store, &course)[0].id, asked.id);
                match automatic {
                    true => drop(accept(&store, asked.id)),
                    false => dismiss(&store, asked.id),
                }
                assert!(after_a_sync(&store, &course).is_empty(), "{id} {by_ai}");
                assert_eq!(own_scan(&store, &course), None, "{id} {by_ai}");
            }
        }
    }

    /// Two days for one date: words that give them, the calendar with each, and the day itself.
    struct TwoDays {
        kind: DateKind,
        words: [&'static str; 3],
        days: [&'static str; 3],
    }

    const TWO_DAYS: [TwoDays; 3] = [
        TwoDays {
            kind: DateKind::LastClass,
            words: [
                "The last day of classes is Tuesday, December 8, 2026.",
                "The last day of classes is Friday, December 4, 2026.",
                "The last day of classes is Thursday, December 3, 2026.",
            ],
            days: ["2026-12-08", "2026-12-04", "2026-12-03"],
        },
        TwoDays {
            kind: DateKind::FirstClass,
            words: [
                "Classes begin Tuesday, September 8, 2026.",
                "Classes begin Monday, September 14, 2026.",
                "Classes begin Thursday, September 10, 2026.",
            ],
            days: ["2026-09-08", "2026-09-14", "2026-09-10"],
        },
        TwoDays {
            kind: DateKind::BreakSpan,
            words: [
                "Reading week: October 26-30, 2026 (no classes).",
                "Reading week: November 9-13, 2026 (no classes).",
                "Reading week: October 12-16, 2026 (no classes).",
            ],
            days: ["2026-10-26", "2026-11-09", "2026-10-12"],
        },
    ];

    impl TwoDays {
        /// `BARE` and the first of the three weeks.
        fn outline() -> String {
            format!("{BARE}{}\n", TWO_DAYS[2].words[0])
        }

        /// The calendar with this day for the date.
        fn set(&self, calendar: &CourseCalendar, day: usize) -> CourseCalendar {
            let (mut calendar, day) = (calendar.clone(), date(self.days[day]));
            match self.kind {
                DateKind::FirstClass => calendar.segments[0].first_class = day,
                DateKind::LastClass => calendar.segments[0].last_class = Some(day),
                _ => {
                    let end = day + TimeDelta::days(4);
                    calendar.breaks[0].span = DateSpan { start: day, end };
                }
            }
            calendar
        }

        /// The student answers `row` with this day.
        fn answer(&self, store: &Store, row: &CalendarRow, day: usize) {
            let edited = Some((self.set(&row.calendar, day), row.dates.clone()));
            let accepted = store.accept_calendar_proposal(row.id, edited, later());
            accepted.unwrap();
        }

        /// Whether the proposal asks about this day, for the date itself or as another choice.
        fn asks(&self, row: &CalendarRow, day: usize) -> bool {
            let day = date(self.days[day]);
            let dates = row.dates.iter().filter(|d| d.kind == self.kind);
            let mut dates = dates.flat_map(|d| {
                let others = d.alternatives.iter().map(|other| other.date);
                others.chain([d.date])
            });
            let conflicts = row.checks.conflicts.iter();
            let mut options = conflicts
                .filter(|c| c.kind == self.kind)
                .flat_map(|c| &c.options);
            dates.any(|d| d == day) || options.any(|o| o.date == day)
        }
    }

    /// How the student came to decide between the two days of a date, and the one that a new
    /// announcement says then: not the one in force.
    const DECIDED_BETWEEN_TWO: [(&str, usize); 8] = [
        ("moved", 0),
        ("moved, own dates", 0),
        ("moved, after an AI's reading", 0),
        ("dismissed", 1),
        ("two files, the first", 1),
        ("two files, the second", 0),
        ("two files, own dates", 1),
        ("two files, dismissed", 0),
    ];

    /// DEMO101 after that decision, with the note that moved the date as announcement 1.
    fn decided_between_two(two: &TwoDays, how: &str) -> (Store, Course) {
        let (store, course) = demo();
        outline(&store, &TwoDays::outline());
        let file = how.starts_with("two files");
        if file {
            let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
            put(
                &store,
                "file/schedule",
                kind,
                title,
                two.words[1],
                "2026-09-01",
            );
        } else {
            let first = after_a_sync(&store, &course).remove(0);
            let id = match how {
                "moved, after an AI's reading" => {
                    read_by_ai(&store, &first, first.calendar.clone())
                }
                _ => first.id,
            };
            accept(&store, id);
            let note = format!("The schedule has changed. {}", two.words[1]);
            announce(&store, "1", &note, "2026-09-04");
        }
        let row = after_a_sync(&store, &course).remove(0);
        assert!(two.asks(&row, 0) && two.asks(&row, 1), "{how}");
        let save = |day| {
            let own = two.set(&row.calendar, day);
            let saved = store.set_student_calendar(COURSE, Some(&own), later());
            assert!(saved.unwrap().is_some());
            for waits in store.calendar_proposals(COURSE).unwrap() {
                dismiss(&store, waits.id);
            }
        };
        match how {
            "moved" | "moved, after an AI's reading" | "two files, the second" => {
                two.answer(&store, &row, 1);
            }
            "two files, the first" => two.answer(&store, &row, 0),
            "moved, own dates" => save(1),
            "two files, own dates" => save(0),
            _ => dismiss(&store, row.id),
        }
        assert!(after_a_sync(&store, &course).is_empty(), "{how}");
        (store, course)
    }

    /// The student has chosen one of two days, or dismissed both. A new announcement that says
    /// the other one is asked about, once: the teacher took the change back, or confirmed it.
    #[test]
    fn a_day_told_before_is_news_when_a_new_announcement_says_it() {
        for two in &TWO_DAYS {
            for (how, day) in DECIDED_BETWEEN_TWO {
                for automatic in [true, false] {
                    let what = format!("{:?}, {how}, {automatic}", two.kind);
                    let (store, course) = decided_between_two(two, how);
                    let text = format!("About the schedule, after all: {}", two.words[day]);
                    announce(&store, "2", &text, "2026-09-07");
                    scan_course(&store, &course, at(), automatic).unwrap();
                    let asked = store.calendar_proposals(COURSE).unwrap();
                    assert!(
                        asked.first().is_some_and(|row| two.asks(row, day)),
                        "{what}"
                    );
                    let asked = &asked[0];
                    // It waits for an answer, also when a note without a date comes.
                    announce(&store, "3", "Welcome to the course.", "2026-08-20");
                    assert_eq!(after_a_sync(&store, &course)[0].id, asked.id, "{what}");
                    // One answer is enough, whatever it is.
                    if automatic {
                        two.answer(&store, asked, day);
                    } else {
                        dismiss(&store, asked.id);
                    }
                    assert!(after_a_sync(&store, &course).is_empty(), "{what}");
                    assert_eq!(own_scan(&store, &course), None, "{what}");
                    let again = format!("{text} See you there!");
                    announce(&store, "2", &again, "2026-09-07");
                    assert!(after_a_sync(&store, &course).is_empty(), "{what}");
                    // Another announcement asks again about a day that isn't in force.
                    let text = format!("The schedule is confirmed: {}", two.words[day]);
                    announce(&store, "4", &text, "2026-09-08");
                    let asks = !after_a_sync(&store, &course).is_empty();
                    assert_eq!(asks, !automatic, "{what}");
                }
            }
        }
    }

    /// A date goes back and forth, each time by a new announcement that the student accepts, on the
    /// card or as dates of their own. Each change is asked about once.
    #[test]
    fn a_date_that_goes_back_and_forth_is_asked_about_each_time() {
        for two in &TWO_DAYS {
            for own in [false, true] {
                for automatic in [true, false] {
                    let (store, course) = demo();
                    outline(&store, &TwoDays::outline());
                    accept(&store, after_a_sync(&store, &course)[0].id);
                    for (n, day) in [1, 0, 1, 0, 1].into_iter().enumerate() {
                        let what = format!("{:?}, {own}, {automatic}, change {n}", two.kind);
                        let text = format!("Change {n} of the schedule: {}", two.words[day]);
                        let posted = format!("2026-09-0{}", n + 3);
                        announce(&store, &n.to_string(), &text, &posted);
                        scan_course(&store, &course, at(), automatic).unwrap();
                        let asked = store.calendar_proposals(COURSE).unwrap();
                        assert_eq!(asked.len(), 1, "{what}");
                        assert!(two.asks(&asked[0], day), "{what}");
                        two.answer(&store, &asked[0], day);
                        if own {
                            let calendar = store.accepted_calendar(COURSE).unwrap().unwrap();
                            let saved = Some(&calendar.calendar);
                            let saved = store.set_student_calendar(COURSE, saved, later());
                            assert!(saved.unwrap().is_some());
                        }
                        assert!(after_a_sync(&store, &course).is_empty(), "{what}");
                        let in_force = store.accepted_calendar(COURSE).unwrap().unwrap();
                        let expected = two.set(&in_force.calendar, day);
                        assert_eq!(in_force.calendar, expected, "{what}");
                    }
                }
            }
        }
    }

    /// What isn't news after such a decision: a reminder of the day in force, the same words
    /// again, an announcement that comes back among those that are read, or one without a date.
    #[test]
    fn a_decision_between_two_days_holds_without_a_new_announcement_of_the_other() {
        for two in &TWO_DAYS {
            for (how, day) in DECIDED_BETWEEN_TWO {
                if how.ends_with("dismissed") {
                    continue;
                }
                let what = format!("{:?}, {how}", two.kind);
                let (store, course) = decided_between_two(two, how);
                let quiet = || {
                    assert!(after_a_sync(&store, &course).is_empty(), "{what}");
                };
                let reminder = format!("A reminder: {}", two.words[1 - day]);
                announce(&store, "2", &reminder, "2026-09-07");
                quiet();
                if how.ends_with("own dates") {
                    // The files are uploaded again as they were. (Another calendar in force gets
                    // the new words.)
                    remove(&store, OUTLINE);
                    let (kind, title) = (MaterialKind::File, "Course outline (1).pdf");
                    let text = TwoDays::outline();
                    put(&store, "file/again", kind, title, &text, "2026-09-03");
                    quiet();
                    if how.starts_with("two files") {
                        remove(&store, "file/schedule");
                        let (id, title) = ("file/schedule-again", "Course schedule (1).pdf");
                        put(&store, id, kind, title, two.words[1], "2026-09-03");
                        quiet();
                    }
                }
                if !how.starts_with("two files") {
                    let text = format!("The schedule has changed! {}", two.words[1]);
                    announce(&store, "1", &text, "2026-09-04");
                    quiet();
                    two_take_its_place(&store, &course);
                    quiet();
                    remove(&store, "announcement/8");
                    remove(&store, "announcement/9");
                    announce(&store, "1", &text, "2026-09-04");
                    quiet();
                }
            }
        }
        // Nor is the one day that the student dismissed.
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        dismiss(&store, row.id);
        announce(&store, "1", TWO_DAYS[1].words[0], "2026-09-04");
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// Two proposals told one day each for the last class, so neither has both. The first day is
    /// news when a new announcement says it, also next to the student's own dates.
    #[test]
    fn a_day_of_an_earlier_proposal_is_news_when_a_new_announcement_says_it() {
        let first = "The last day of classes is Tuesday, December 8, 2026.";
        let then = "The last day of classes is Friday, December 4, 2026.";
        for (own, by_student) in [(false, false), (false, true), (true, false), (true, true)] {
            let what = format!("{own} {by_student}");
            let (store, course) = demo();
            outline(&store, "Classes begin Tuesday, September 8, 2026.");
            let says = |id: &str, words: String| announce(&store, id, &words, "2026-09-04");
            says("1", format!("The schedule: {first}"));
            let asked = after_a_sync(&store, &course).remove(0);
            accept(&store, asked.id);
            says("1", format!("The schedule has changed: {then}"));
            let asked = after_a_sync(&store, &course).remove(0);
            assert!(asked.dates.iter().all(|d| d.alternatives.is_empty()));
            let row = accept(&store, asked.id);
            let last = |row: &CalendarRow| row.calendar.segments[0].last_class;
            assert_eq!(last(&row), Some(date("2026-12-04")));
            if own {
                let saved = store.set_student_calendar(COURSE, Some(&row.calendar), later());
                assert!(saved.unwrap().is_some());
            }
            assert!(after_a_sync(&store, &course).is_empty(), "{what}");
            says("2", format!("A reminder of the schedule: {then}"));
            assert!(after_a_sync(&store, &course).is_empty(), "{what}");
            assert_eq!(own_scan(&store, &course), None, "{what}");
            let once_more = format!("The schedule once more: {first}");
            announce(&store, "2", &once_more, "2026-09-05");
            if by_student {
                assert!(own_scan(&store, &course).is_some(), "{what}");
            }
            let asked = after_a_sync(&store, &course);
            assert_eq!(
                asked.iter().filter_map(last).collect::<Vec<_>>(),
                [date("2026-12-08")],
                "{what}"
            );
            dismiss(&store, asked[0].id);
            assert!(after_a_sync(&store, &course).is_empty(), "{what}");
            assert_eq!(own_scan(&store, &course), None, "{what}");
        }
    }

    /// The announcement that moved a date is edited, and takes the change back; or a page that had
    /// no date says the other day. Both were read before, and didn't say it then.
    #[test]
    fn an_edited_text_that_says_the_other_day_is_news() {
        for two in &TWO_DAYS {
            for (own, by_ai) in [(false, false), (true, false), (false, true)] {
                for by_page in [false, true] {
                    let what = format!("{:?} {own} {by_ai} {by_page}", two.kind);
                    let (store, course) = demo();
                    outline(&store, &TwoDays::outline());
                    let page = |text: &str| {
                        let (kind, title) = (MaterialKind::Page, "Course schedule");
                        put(&store, "page/plan", kind, title, text, "2026-09-03");
                    };
                    page("This week: basics.");
                    let note = format!("The schedule has changed. {}", two.words[1]);
                    announce(&store, "1", &note, "2026-09-04");
                    let mut row = after_a_sync(&store, &course).remove(0);
                    if by_ai {
                        dismiss(&store, row.id);
                        row.id = read_by_ai(&store, &row, row.calendar.clone());
                    }
                    two.answer(&store, &row, 1);
                    if own {
                        let calendar = two.set(&row.calendar, 1);
                        let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
                        assert!(saved.unwrap().is_some());
                    }
                    assert!(after_a_sync(&store, &course).is_empty(), "{what}");
                    let back = format!("After all: {}", two.words[0]);
                    match by_page {
                        true => page(&back),
                        false => announce(&store, "1", &back, "2026-09-04"),
                    }
                    let asked = after_a_sync(&store, &course);
                    assert!(asked.first().is_some_and(|row| two.asks(row, 0)), "{what}");
                }
            }
        }
    }

    /// The announcement that says the other day is deleted before the student has answered, and
    /// comes back: they are asked again. (A question about a week goes on waiting meanwhile.)
    #[test]
    fn an_unanswered_question_comes_back_with_its_announcement() {
        for two in &TWO_DAYS[..2] {
            for (how, day) in [("moved", 0), ("two files, the first", 1)] {
                let what = format!("{:?}, {how}", two.kind);
                let (store, course) = decided_between_two(two, how);
                let text = format!("About the schedule, after all: {}", two.words[day]);
                for _ in 0..2 {
                    announce(&store, "2", &text, "2026-09-07");
                    let asked = after_a_sync(&store, &course);
                    assert!(
                        asked.first().is_some_and(|row| two.asks(row, day)),
                        "{what}"
                    );
                    remove(&store, "announcement/2");
                    assert!(after_a_sync(&store, &course).is_empty(), "{what}");
                }
            }
        }
    }

    /// The outline can't be read for now, and a new announcement says the other first class. That is
    /// asked about, although the other dates can't be found.
    #[test]
    fn a_day_that_comes_back_is_news_while_the_outline_cant_be_read() {
        let two = &TWO_DAYS[1];
        for how in ["moved", "moved, own dates", "dismissed"] {
            let (store, course) = decided_between_two(two, how);
            unreadable(&store, OUTLINE, "a new version");
            assert!(after_a_sync(&store, &course).is_empty(), "{how}");
            let day = usize::from(how == "dismissed");
            let text = format!("About the schedule, after all: {}", two.words[day]);
            announce(&store, "2", &text, "2026-09-07");
            let asked = after_a_sync(&store, &course);
            assert!(asked.first().is_some_and(|row| two.asks(row, day)), "{how}");
        }
    }

    /// An AI's reading offered two weeks for the one break, as another reading of it.
    #[test]
    fn the_other_reading_of_a_week_is_news_when_a_new_announcement_says_it() {
        let two = &TWO_DAYS[2];
        let (store, course) = demo();
        outline(&store, &TwoDays::outline());
        let row = after_a_sync(&store, &course).remove(0);
        dismiss(&store, row.id);
        let mut dates = row.dates.clone();
        for week in dates.iter_mut().filter(|d| d.kind == two.kind) {
            let day = date(two.days[1]);
            week.alternatives.push(AlternativeDate {
                date: day,
                end: Some(day + TimeDelta::days(4)),
                label: String::new(),
                evidence: week.evidence.clone(),
                numbered: Some(false),
                first_week_number: None,
            });
        }
        let calendar = row.calendar.clone();
        let read = read_by_ai(&store, &CalendarRow { dates, ..row }, calendar);
        accept(&store, read);
        assert!(after_a_sync(&store, &course).is_empty());
        let reminder = format!("A reminder: {}", two.words[0]);
        announce(&store, "1", &reminder, "2026-09-04");
        assert!(after_a_sync(&store, &course).is_empty());
        let text = format!("About the schedule: {}", two.words[1]);
        announce(&store, "2", &text, "2026-09-05");
        let asked = after_a_sync(&store, &course);
        assert!(asked.first().is_some_and(|row| two.asks(row, 1)));
    }

    /// Days of different dates are no choice: the first classes of the two halves of a year, and
    /// two breaks that different proposals told. A reminder of one that the student changed or
    /// left out asks nothing.
    #[test]
    fn days_of_other_dates_are_no_choice_between_two() {
        let winter = "Winter classes begin Monday, January 11, 2027.";
        let (store, course) = demo();
        outline(&store, &format!("{BARE}{winter}\n"));
        let row = after_a_sync(&store, &course).remove(0);
        let mut own = accept(&store, row.id).calendar;
        own.segments[1].first_class = date("2027-01-12");
        let saved = store.set_student_calendar(COURSE, Some(&own), later());
        assert!(saved.unwrap().is_some());
        announce(
            &store,
            "1",
            &format!("The schedule: {winter}"),
            "2026-09-04",
        );
        assert!(after_a_sync(&store, &course).is_empty());

        let holiday = "Thanksgiving: October 12, 2026 (no classes).";
        let (store, course) = demo();
        outline(&store, &TwoDays::outline());
        let row = after_a_sync(&store, &course).remove(0);
        let without = accept(&store, row.id).calendar;
        announce(
            &store,
            "1",
            &format!("The schedule: {holiday}"),
            "2026-09-04",
        );
        let row = after_a_sync(&store, &course).remove(0);
        assert_eq!(accept(&store, row.id).calendar.breaks.len(), 2);
        let saved = store.set_student_calendar(COURSE, Some(&without), later());
        assert!(saved.unwrap().is_some());
        announce(&store, "2", &format!("A reminder: {holiday}"), "2026-09-05");
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The final exam was told on two days, and the first one, if any, is in force. A third day is
    /// news, also for the student's own scan, and waits for an answer.
    #[test]
    fn a_final_exam_that_moves_a_second_time_is_news() {
        let exam = |day: u32| format!("Final exam: December {day}, 2026.");
        for by_file in [false, true] {
            for automatic in [true, false] {
                for accepted in [true, false] {
                    let what = format!("{by_file} {automatic} {accepted}");
                    let (store, course) = demo();
                    outline(&store, &format!("{BARE}{}", exam(14)));
                    if by_file {
                        let (kind, title) = (MaterialKind::File, "Exam schedule.pdf");
                        put(&store, "file/exams", kind, title, &exam(16), "2026-09-01");
                    } else {
                        let first = after_a_sync(&store, &course).remove(0);
                        accept(&store, first.id);
                        announce(&store, "1", &exam(16), "2026-09-04");
                    }
                    let both = after_a_sync(&store, &course).remove(0);
                    let own = (!by_file).then_some(date("2026-12-14"));
                    assert_eq!(both.calendar.final_exam_on, own, "{what}");
                    match accepted {
                        true => drop(accept(&store, both.id)),
                        false => dismiss(&store, both.id),
                    }
                    assert!(after_a_sync(&store, &course).is_empty(), "{what}");
                    // A reminder of one of the two isn't, if none is in force, nor of the one
                    // that is.
                    let day = if by_file { 16 } else { 14 };
                    let reminder = format!("A reminder of the schedule. {}", exam(day));
                    announce(&store, "2", &reminder, "2026-09-06");
                    assert!(after_a_sync(&store, &course).is_empty(), "{what}");
                    announce(&store, "2", &exam(18), "2026-09-07");
                    scan_course(&store, &course, at(), automatic).unwrap();
                    let asked = store.calendar_proposals(COURSE).unwrap().remove(0);
                    let named = asked.dates.iter().find(|d| d.kind == DateKind::FinalExam);
                    let others = named.unwrap().alternatives.iter().map(|other| other.date);
                    let days: BTreeSet<_> = others.chain([named.unwrap().date]).collect();
                    let all = [14, 16, 18].map(|day| date(&format!("2026-12-{day}")));
                    assert_eq!(days, all.into(), "{what}");
                    assert_eq!(asked.calendar.final_exam_on, own, "{what}");
                    assert_eq!(after_a_sync(&store, &course)[0].id, asked.id, "{what}");
                    accept(&store, asked.id);
                    assert!(after_a_sync(&store, &course).is_empty(), "{what}");
                    assert_eq!(own_scan(&store, &course), None, "{what}");
                }
            }
        }
    }

    /// The student turned down another day of the final exam, so the first one is in force. The
    /// other one is asked about when it is confirmed, and not when the one in force is repeated.
    #[test]
    fn a_final_exam_that_was_turned_down_is_news_when_it_is_confirmed() {
        let exam = |day: u32| format!("Final exam: December {day}, 2026.");
        let (store, course) = demo();
        outline(&store, &format!("{BARE}{}", exam(14)));
        let first = after_a_sync(&store, &course).remove(0);
        accept(&store, first.id);
        announce(&store, "1", &format!("A draft. {}", exam(16)), "2026-09-04");
        dismiss(&store, after_a_sync(&store, &course)[0].id);
        assert!(after_a_sync(&store, &course).is_empty());
        announce(
            &store,
            "2",
            &format!("A reminder. {}", exam(14)),
            "2026-09-05",
        );
        assert!(after_a_sync(&store, &course).is_empty());
        announce(
            &store,
            "2",
            &format!("It is settled. {}", exam(16)),
            "2026-09-06",
        );
        let asked = after_a_sync(&store, &course).remove(0);
        accept(&store, asked.id);
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The final exam moved twice, and the announcement between the two comes back among those that
    /// are read: the student has answered that day.
    #[test]
    fn a_final_exam_that_was_answered_is_no_news_when_its_announcement_comes_back() {
        let exam = |day: u32| format!("The exam moves. Final exam: December {day}, 2026.");
        let (store, course) = demo();
        outline(&store, &format!("{BARE}{}", exam(14)));
        accept(&store, after_a_sync(&store, &course)[0].id);
        announce(&store, "1", &exam(16), "2026-09-01");
        accept(&store, after_a_sync(&store, &course)[0].id);
        not_read_any_more(&store, "1");
        announce(&store, "3", &exam(18), "2026-09-07");
        let third = after_a_sync(&store, &course).remove(0);
        assert!(
            !third
                .manifest
                .iter()
                .any(|e| e.material_id == material("announcement/1"))
        );
        accept(&store, third.id);
        assert!(after_a_sync(&store, &course).is_empty());
        announce(&store, "1", &exam(16), "2026-09-01");
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// An older calendar of the course can't be read, for example one that a later version made. The
    /// student can still save dates.
    #[test]
    fn dates_are_saved_next_to_an_older_calendar_that_cant_be_read() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        let calendar = accept(&store, row.id).calendar;
        let sql = "UPDATE course_calendars SET evidence_json = 'later' WHERE id = ?1";
        assert_eq!(store.conn().execute(sql, [row.id]).unwrap(), 1);
        let own = store.set_student_calendar(COURSE, Some(&calendar), later());
        assert!(own.unwrap().is_some());
        let own = store.set_student_calendar(COURSE, Some(&calendar), later());
        assert!(own.unwrap().is_some());
    }

    /// Two materials give the same week, one of them with its weekends. An announcement that
    /// repeats it is a reminder of the week in force, whichever of the two that is.
    #[test]
    fn a_week_without_its_weekends_is_the_week_in_force() {
        let weeks = [
            "Reading week: October 26-30, 2026 (no classes).",
            "Reading week: October 24 - November 1, 2026 (no classes).",
        ];
        for (chosen, span) in [
            (0, ("2026-10-26", "2026-10-30")),
            (1, ("2026-10-24", "2026-11-01")),
        ] {
            let (store, course) = demo();
            outline(&store, &format!("{BARE}{}\n", weeks[0]));
            let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
            put(&store, "file/schedule", kind, title, weeks[1], "2026-09-01");
            let row = after_a_sync(&store, &course).remove(0);
            let mut calendar = row.calendar.clone();
            calendar.breaks[0].span = DateSpan {
                start: date(span.0),
                end: date(span.1),
            };
            let edited = Some((calendar, row.dates.clone()));
            store
                .accept_calendar_proposal(row.id, edited, later())
                .unwrap();
            let reminder = format!("A reminder: {}", weeks[1 - chosen]);
            announce(&store, "1", &reminder, "2026-09-04");
            assert!(after_a_sync(&store, &course).is_empty(), "{chosen}");
            // The days next to it are another week.
            let other = "After all: Reading week: October 26 - November 2, 2026 (no classes).";
            announce(&store, "1", other, "2026-09-05");
            assert_eq!(after_a_sync(&store, &course).len(), 1, "{chosen}");
        }
        // Nor is a longer one that starts on the same day, also if the student was told both.
        let (store, course) = demo();
        outline(&store, &format!("{BARE}{}\n", weeks[0]));
        let longer = "Reading week: October 26 - November 3, 2026 (no classes).";
        let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
        put(&store, "file/schedule", kind, title, longer, "2026-09-01");
        let row = after_a_sync(&store, &course).remove(0);
        let mut calendar = row.calendar.clone();
        calendar.breaks[0].span = DateSpan {
            start: date("2026-10-26"),
            end: date("2026-10-30"),
        };
        let edited = Some((calendar, row.dates.clone()));
        store
            .accept_calendar_proposal(row.id, edited, later())
            .unwrap();
        assert!(after_a_sync(&store, &course).is_empty());
        announce(&store, "1", &format!("After all: {longer}"), "2026-09-04");
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// A page without a date is read with the outline, and the teacher edits it every week. That
    /// brings back none of the dates that the student dismissed or corrected; a day in it does.
    #[test]
    fn an_edited_page_without_a_date_brings_no_decided_dates_back() {
        for how in ["dismissed", "corrected", "own dates", "an AI's"] {
            let (store, course) = demo();
            let page = |text: &str| {
                let (kind, title) = (MaterialKind::Page, "Course schedule");
                put(&store, "page/plan", kind, title, text, "2026-09-03");
            };
            page("This week: basics.");
            let row = after_a_sync(&store, &course).remove(0);
            assert_eq!(row.manifest.len(), 2, "the page is read");
            match how {
                "dismissed" => dismiss(&store, row.id),
                "corrected" => drop(correct(&store, &row, row.id, "2026-09-10")),
                "own dates" => {
                    let own = corrected_to("2026-09-10", &row);
                    let saved = store.set_student_calendar(COURSE, Some(&own), later());
                    assert!(saved.unwrap().is_some());
                    dismiss(&store, row.id);
                }
                _ => {
                    let read = read_by_ai(&store, &row, corrected_to("2026-09-10", &row));
                    accept(&store, read);
                    dismiss(&store, row.id);
                }
            }
            assert!(after_a_sync(&store, &course).is_empty(), "{how}");
            for text in ["This week: cells.", "This week: membranes."] {
                page(text);
                assert!(after_a_sync(&store, &course).is_empty(), "{how}");
            }
            remove(&store, "page/plan");
            assert!(after_a_sync(&store, &course).is_empty(), "{how}");
            page("Classes begin Wednesday, September 9, 2026.");
            let asked = after_a_sync(&store, &course);
            assert!(
                asked.first().is_some_and(|row| TWO_DAYS[1].asks(row, 0)),
                "{how}"
            );
            dismiss(&store, asked[0].id);
            // What gave a date is still asked about when it changes: next to dates in force, when
            // its words do.
            outline(&store, &format!("{DATES}Office hours move."));
            let asks = after_a_sync(&store, &course).len();
            assert_eq!(asks, usize::from(how == "dismissed"), "{how}");
            outline(&store, &DATES.replace("Classes begin", "Classes start"));
            assert_eq!(after_a_sync(&store, &course).len(), 1, "{how}");
        }
    }

    /// The week in force explains the numbers of a schedule, and its words aren't read any more: the
    /// own scan says nothing about the schedule, as the card has the week.
    #[test]
    fn a_schedule_fits_a_week_that_only_isnt_read() {
        let (store, course) = demo();
        let table = |topic: &str| {
            format!(
                "{BARE}Week 1 (September 8, 2026): Part 1\nWeek 7 (October 20, 2026): Part 7\n\
                 Week 8 (November 3, 2026): {topic}\nWeek 13 (December 8, 2026): Part 13\n"
            )
        };
        outline(&store, &table("Part 8"));
        announce(&store, "1", IN_FORCE[0].0, "2026-09-02");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        four_take_the_places(&store, "Final exam: December 15, 2026.");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        assert!(!reads_note(&store, &course, "1"));
        outline(&store, &table("Review"));
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// A schedule leaves out a week without a word, so its numbers contradict the dates in force.
    /// The student's own scan says so, once; a sync doesn't ask about the same dates.
    #[test]
    fn the_own_scan_says_that_a_schedule_counts_other_weeks() {
        let row =
            |(number, day): (u32, &str)| format!("Week {number} ({day}, 2026): Part {number}\n");
        let table: String = [
            (1, "September 8"),
            (2, "September 15"),
            (7, "October 20"),
            (8, "November 3"),
            (9, "November 10"),
            (13, "December 8"),
        ]
        .map(row)
        .concat();
        for how in ["accepted", "dismissed", "an AI's"] {
            let (store, course) = demo();
            outline(&store, BARE);
            let first = after_a_sync(&store, &course).remove(0);
            match how {
                "accepted" => drop(accept(&store, first.id)),
                "dismissed" => dismiss(&store, first.id),
                _ => {
                    let read = read_by_ai(&store, &first, first.calendar.clone());
                    accept(&store, read);
                }
            }
            assert!(after_a_sync(&store, &course).is_empty(), "{how}");
            let (kind, title) = (MaterialKind::File, "Class schedule.pdf");
            put(&store, "file/schedule", kind, title, &table, "2026-09-18");
            assert!(after_a_sync(&store, &course).is_empty(), "{how}");
            let asked = own_scan(&store, &course).unwrap();
            let misfits = |what: &NotShown| what.code == NotShownCode::WeekDoesNotFit;
            assert!(asked.not_shown.iter().any(misfits), "{how}");
            // It waits for an answer, and isn't said twice.
            assert_eq!(after_a_sync(&store, &course)[0].id, asked.id, "{how}");
            match how {
                "accepted" => drop(accept(&store, asked.id)),
                _ => dismiss(&store, asked.id),
            }
            assert!(after_a_sync(&store, &course).is_empty(), "{how}");
            assert_eq!(own_scan(&store, &course), None, "{how}");
            if how == "accepted" {
                // Nor when the student makes these dates their own.
                let own = store.accepted_calendar(COURSE).unwrap().unwrap().calendar;
                let saved = store.set_student_calendar(COURSE, Some(&own), later());
                assert!(saved.unwrap().is_some());
            } else {
                // Nor when another topic changes in it.
                let edited = table.replace("Part 9", "Review");
                put(&store, "file/schedule", kind, title, &edited, "2026-09-18");
            }
            assert_eq!(own_scan(&store, &course), None, "{how}");
        }
    }

    /// What isn't said again: a schedule that the AI had read for the dates, one with the same gap
    /// that only changed in another place, and other words that the new material leaves open.
    #[test]
    fn the_own_scan_says_nothing_new_about_the_weeks() {
        let table = "Week 1 (September 8, 2026): Cells\n\
                     Week 2 (September 15, 2026): Genes\n\
                     Week 7 (October 20, 2026): Membranes\n\
                     Week 8 (November 3, 2026): Proteins\n\
                     Week 13 (December 8, 2026): Review\n";
        let (kind, title) = (MaterialKind::File, "Class schedule.pdf");
        let is_misfit = |what: &NotShown| what.code == NotShownCode::WeekDoesNotFit;
        for by_ai in [true, false] {
            let (store, course) = demo();
            outline(&store, BARE);
            put(&store, "file/schedule", kind, title, table, "2026-09-01");
            let mut row = after_a_sync(&store, &course).remove(0);
            assert!(row.checks.not_shown.iter().any(is_misfit));
            if by_ai {
                // (It goes when the next proposal is made.)
                let long_ago = later() - TimeDelta::days(31);
                store.dismiss_calendar_proposal(row.id, long_ago).unwrap();
                row.checks.not_shown.clear();
                let read = read_by_ai(&store, &row, row.calendar.clone());
                accept(&store, read);
                assert_eq!(store.answered_calendars(COURSE).unwrap().len(), 1);
                assert_eq!(own_scan(&store, &course), None);
                // Also once the student has made these dates their own.
                let own = store.set_student_calendar(COURSE, Some(&row.calendar), later());
                assert!(own.unwrap().is_some());
            } else {
                accept(&store, row.id);
                let text = format!("{table}Bring a calculator.\n");
                put(&store, "file/schedule", kind, title, &text, "2026-09-01");
            }
            assert_eq!(own_scan(&store, &course), None, "{by_ai}");
        }
        let (store, course) = demo();
        outline(&store, BARE);
        let row = after_a_sync(&store, &course).remove(0);
        let calendar = accept(&store, row.id).calendar;
        let text = "There are no classes on the Monday after the midterm.\n";
        put(&store, "file/schedule", kind, title, text, "2026-09-01");
        let signals = store.calendar_signals(COURSE).unwrap();
        let inputs = reading_inputs(&store, &course, at(), &signals).unwrap();
        let found = inputs.scan(Some(&calendar)).unwrap();
        let schedule = material("file/schedule");
        let of_it = |what: &&NotShown| what.evidence.iter().any(|e| e.material_id == schedule);
        assert!(
            found
                .not_shown
                .iter()
                .find(of_it)
                .is_some_and(|what| !is_misfit(what))
        );
        assert_eq!(own_scan(&store, &course), None);
    }

    /// A day that the student corrected, and one that is in force, are no other days: an
    /// announcement that only confirms the correction asks nothing.
    #[test]
    fn an_announcement_that_confirms_the_corrected_day_is_no_news() {
        let october = "Reading week: October 26-30, 2026 (no classes).";
        let november = "Reading week: November 2-6, 2026 (no classes).";
        let third = "Reading week: November 9-13, 2026 (no classes).";
        let first = |day| format!("Classes begin {day}, 2026.");
        let week = |row: &CalendarRow, start, end| {
            let mut calendar = row.calendar.clone();
            let (start, end) = (date(start), date(end));
            calendar.breaks[0].span = DateSpan { start, end };
            calendar
        };
        for own in [false, true] {
            for edited in [false, true] {
                for (more, confirms, other) in [
                    (october, november.to_owned(), third.to_owned()),
                    (
                        "",
                        first("Wednesday, September 9"),
                        first("Thursday, September 10"),
                    ),
                ] {
                    let (store, course) = demo();
                    outline(&store, &format!("{DATES}{more}\n"));
                    let row = after_a_sync(&store, &course).remove(0);
                    let corrected = match more {
                        "" => corrected_to("2026-09-09", &row),
                        _ => week(&row, "2026-11-02", "2026-11-06"),
                    };
                    if own {
                        accept(&store, row.id);
                        let own = store.set_student_calendar(COURSE, Some(&corrected), later());
                        assert!(own.unwrap().is_some());
                    } else {
                        let edits = Some((corrected, row.dates.clone()));
                        let accepted = store.accept_calendar_proposal(row.id, edits, later());
                        accepted.unwrap();
                    }
                    assert!(after_a_sync(&store, &course).is_empty());
                    announce(&store, "1", &confirms, "2026-09-04");
                    let signals = store.calendar_signals(COURSE).unwrap();
                    let inputs = reading_inputs(&store, &course, at(), &signals).unwrap();
                    assert_eq!(inputs.manifest.len(), 2, "the announcement is read");
                    assert!(after_a_sync(&store, &course).is_empty(), "{own} {confirms}");
                    if edited && more.is_empty() {
                        // Nor next to a changed outline.
                        outline(&store, &format!("{DATES}Office hours move."));
                        assert!(after_a_sync(&store, &course).is_empty(), "{own}");
                    }
                    // A third day is.
                    announce(&store, "1", &other, "2026-09-04");
                    assert_eq!(after_a_sync(&store, &course).len(), 1, "{own} {other}");
                }
            }
        }
    }

    /// The reading week moved, and the student decided so. A schedule or a note with a class in the
    /// week that it was says nothing for that week, until one gives it in words.
    #[test]
    fn a_class_in_the_week_that_moved_away_doesnt_say_that_week_again() {
        let old = "Reading week: October 26-30, 2026 (no classes).";
        let new = "Reading week: November 9-13, 2026 (no classes).";
        let class = "Week 8 (October 27, 2026): Data";
        let schedule = format!("{class}\nWeek 9 (November 3, 2026): Tests\n{new}\n");
        let moved = DateSpan {
            start: date("2026-11-09"),
            end: date("2026-11-13"),
        };
        let write = |store: &Store, id: &str, text: &str| match id {
            "announcement" => announce(store, "2", text, "2026-09-06"),
            _ => {
                let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
                put(store, "file/schedule", kind, title, text, "2026-09-18");
            }
        };
        let gives = |row: &CalendarRow, text: &str| {
            let start = date(text);
            row.calendar.breaks.iter().any(|b| b.span.start == start)
        };
        for own in [false, true] {
            for (id, text) in [("file", schedule.as_str()), ("announcement", class)] {
                let (store, course) = demo();
                outline(&store, &format!("{BARE}{old}\n"));
                accept(&store, after_a_sync(&store, &course)[0].id);
                announce(&store, "1", new, "2026-09-04");
                let asked = after_a_sync(&store, &course).remove(0);
                let mut calendar = asked.calendar.clone();
                calendar.breaks[0].span = moved;
                if own {
                    let saved = store.set_student_calendar(COURSE, Some(&calendar), later());
                    saved.unwrap();
                    dismiss(&store, asked.id);
                } else {
                    let edits = Some((calendar, asked.dates.clone()));
                    let accepted = store.accept_calendar_proposal(asked.id, edits, later());
                    accepted.unwrap();
                }
                assert!(after_a_sync(&store, &course).is_empty());
                write(&store, id, text);
                assert!(after_a_sync(&store, &course).is_empty(), "{own} {id}");
                assert_eq!(own_scan(&store, &course), None, "{own} {id}");

                // A proposal about something else shows the class too, and the student dismisses it.
                let last = "The last day of classes is Thursday, December 10, 2026.";
                write(&store, id, &format!("{text}\n{last}"));
                let other = after_a_sync(&store, &course).remove(0);
                dismiss(&store, other.id);
                write(&store, id, old);
                let again = after_a_sync(&store, &course);
                assert_eq!(again.len(), 1, "{own} {id}");
                assert!(gives(&again[0], "2026-10-26") || gives(&again[0], "2026-11-09"));
            }
        }
    }

    /// The reading week moved to an earlier one, so the old week was only the other option on the
    /// card. A schedule with a class in it counts the weeks in another way all the same.
    #[test]
    fn a_class_in_the_week_that_was_only_an_option_is_news() {
        let old = "Reading week: November 9-13, 2026 (no classes).";
        let full = |weeks: &str| format!("Week 9 (November 3, 2026): Data\n{weeks}");
        let through = full("Week 10 (November 10, 2026): Tests\nWeek 11 (November 17, 2026): End");
        for (own, new) in [
            (false, "October 12-16"),
            (false, "October 26-30"),
            (true, "October 12-16"),
        ] {
            let moved = format!("Reading week: {new}, 2026 (no classes).");
            for (text, news) in [
                ("Week 10 (November 10, 2026): Tests", true),
                (&through, true),
                // It fits the dates in force.
                ("Week 9 (November 10, 2026): Tests", false),
                ("Office hours move to Mondays.", false),
            ] {
                let (store, course) = demo();
                outline(&store, &format!("{BARE}{old}\n"));
                accept(&store, after_a_sync(&store, &course)[0].id);
                announce(&store, "1", &moved, "2026-08-25");
                let asked = after_a_sync(&store, &course).remove(0);
                if own {
                    let saved = store.set_student_calendar(COURSE, Some(&asked.calendar), later());
                    saved.unwrap();
                } else {
                    accept(&store, asked.id);
                }
                announce(&store, "2", "Welcome to the course.", "2026-09-05");
                announce(&store, "3", "The room has changed.", "2026-09-07");
                assert!(after_a_sync(&store, &course).is_empty(), "{own} {new}");
                let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
                put(&store, "file/schedule", kind, title, text, "2026-09-18");
                let waiting = after_a_sync(&store, &course);
                assert_eq!(waiting.len(), usize::from(news), "{own} {new} {text}");
                if news {
                    // One answer is enough.
                    assert!(waiting[0].calendar.breaks[0].numbered, "{own} {new} {text}");
                    dismiss(&store, waiting[0].id);
                    assert!(
                        after_a_sync(&store, &course).is_empty(),
                        "{own} {new} {text}"
                    );
                    assert_eq!(own_scan(&store, &course), None, "{own} {new} {text}");
                }
            }
        }
    }

    /// A second schedule with the numbers that the card's own one had tells nothing new, also about
    /// the week that was only an option there, and which the student chose.
    #[test]
    fn a_second_schedule_with_the_numbers_of_the_first_is_no_news() {
        let schedule = |topic: &str| {
            format!("Week 9 (November 3, 2026): {topic}\nWeek 10 (November 10, 2026): Tests")
        };
        let (store, course) = demo();
        outline(&store, &format!("{BARE}{A_WEEK}\n"));
        accept(&store, after_a_sync(&store, &course)[0].id);
        let moved = "Reading week: October 26-30, 2026 (no classes).";
        announce(&store, "1", moved, "2026-09-02");
        let file = |id: &str, title: &str, text: &str| {
            put(&store, id, MaterialKind::File, title, text, "2026-09-18");
        };
        file("file/schedule", "Course schedule.pdf", &schedule("Data"));
        let card = after_a_sync(&store, &course).remove(0);
        let week = &card.calendar.breaks[0];
        assert!(week.span.start == date("2026-11-09") && week.numbered);
        let is_option =
            |o: &AlternativeDate| o.date == date("2026-10-26") && o.numbered == Some(true);
        let mut questions = card.checks.conflicts.iter();
        assert!(questions.any(|c| c.options.iter().any(is_option)));
        // The student counts the weeks in another way.
        accept(&store, card.id);
        let mut own = card.calendar.clone();
        own.breaks[0].numbered = false;
        own.breaks[0].span = DateSpan {
            start: date("2026-10-26"),
            end: date("2026-10-30"),
        };
        assert!(has_the_schools_week(&own));
        let saved = store.set_student_calendar(COURSE, Some(&own), later());
        saved.unwrap();
        assert!(after_a_sync(&store, &course).is_empty());

        // The note isn't read any more, and another file has the rows.
        two_take_its_place(&store, &course);
        assert!(after_a_sync(&store, &course).is_empty());
        remove(&store, "file/schedule");
        file("file/second", "Class schedule.pdf", &schedule("Maps"));
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The student turned down another reading week, on a card that had the one in force as its
    /// other option. The card doesn't say that a class gives that week a number, so this is still
    /// news when the outline names it.
    #[test]
    fn the_number_of_an_option_answers_nothing_about_the_week_in_force() {
        let (store, course) = demo_at_school();
        let in_force = after_a_sync(&store, &course).remove(0);
        assert!(!accept(&store, in_force.id).calendar.breaks[0].numbered);
        let class = "Next: Week 8 (October 27, 2026) is about stones.";
        let moved = "Reading week: November 9-13, 2026 (no classes).";
        announce(&store, "1", class, "2026-09-02");
        announce(&store, "2", moved, "2026-09-04");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(card.calendar.breaks[0].span.start, date("2026-11-09"));
        let is_option =
            |o: &AlternativeDate| o.date == date("2026-10-26") && o.numbered == Some(true);
        let mut questions = card.checks.conflicts.iter();
        assert!(questions.any(|c| c.options.iter().any(is_option)));
        dismiss(&store, card.id);
        assert!(after_a_sync(&store, &course).is_empty());

        remove(&store, "announcement/2");
        let week = "Reading week: October 26-30, 2026 (no classes).";
        outline(&store, &format!("{BARE}{week}\n"));
        let asked = after_a_sync(&store, &course);
        assert_eq!(asked.len(), 1);
        assert!(has_the_schools_week(&asked[0].calendar) && asked[0].calendar.breaks[0].numbered);
    }

    /// The same where the dates in force have lost their words in between.
    #[test]
    fn the_number_of_an_option_answers_nothing_once_words_were_lost() {
        let (store, course) = demo_at_school();
        outline(&store, BARE);
        accept(&store, after_a_sync(&store, &course)[0].id);
        let class = "Next: Week 8 (October 27, 2026) is about stones.";
        announce(&store, "2", class, "2026-09-02");
        announce(&store, "3", A_WEEK, "2026-09-04");
        dismiss(&store, after_a_sync(&store, &course)[0].id);
        outline(
            &store,
            &BARE.replace("Classes begin", "The first class is on"),
        );
        after_a_sync(&store, &course);
        let week = "Reading week: October 26-30, 2026 (no classes).";
        outline(&store, &format!("{BARE}{week}\n"));
        let asked = after_a_sync(&store, &course);
        assert_eq!(asked.len(), 1);
        assert!(has_the_schools_week(&asked[0].calendar));
    }

    const A_WEEK: &str = "Reading week: November 9-13, 2026 (no classes).";

    /// The student dismissed a date that a note gave, next to the dates in force, and now the
    /// outline gives it: the teacher means it. Another note doesn't say more than the first one.
    #[test]
    fn an_outline_that_takes_over_the_day_of_a_dismissed_note_is_news() {
        let first = "Classes begin Tuesday, September 8, 2026.\n";
        let last = "The last day of classes is Friday, December 4, 2026.";
        let rows = "Week 9 (November 3, 2026): Data\nWeek 10 (November 17, 2026): Tests\n";
        let week = "Reading week (November 9-13, 2026), no classes\n";
        let typed = |calendar: &CourseCalendar| {
            let mut own = calendar.clone();
            own.segments[0].last_class = Some(date("2026-12-08"));
            own
        };
        for (before, own, note, after) in [
            (BARE, false, A_WEEK, format!("{BARE}{A_WEEK}\n")),
            (
                BARE,
                false,
                "Probably no classes on November 9-13, 2026 (reading week).",
                format!("{BARE}{rows}{week}"),
            ),
            (first, false, last, format!("{first}{last}\n")),
            (first, true, last, format!("{first}{last}\n")),
        ] {
            let (store, course) = demo();
            outline(&store, before);
            let in_force = accept(&store, after_a_sync(&store, &course)[0].id);
            if own {
                let own = typed(&in_force.calendar);
                let saved = store.set_student_calendar(COURSE, Some(&own), later());
                saved.unwrap();
            }
            announce(&store, "1", note, "2026-09-02");
            let waiting = after_a_sync(&store, &course);
            assert_eq!(waiting.len(), 1, "{note}");
            dismiss(&store, waiting[0].id);
            assert!(after_a_sync(&store, &course).is_empty(), "{note}");
            // Another note, and another text of the outline.
            announce(&store, "2", &format!("Reminder. {note}"), "2026-09-04");
            outline(&store, &format!("{before}Office hours: Mondays.\n"));
            assert!(after_a_sync(&store, &course).is_empty(), "{note}");

            outline(&store, &after);
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.len(), 1, "{after}");
            assert!(own_scan(&store, &course).is_some(), "{after}");
            // One answer is enough.
            dismiss(&store, asked[0].id);
            outline(&store, &format!("{after}Office hours: Mondays.\n"));
            assert!(after_a_sync(&store, &course).is_empty(), "{after}");
            assert_eq!(own_scan(&store, &course), None, "{after}");
        }
    }

    /// The first day of a final exam isn't a reason to ask after a sync, also where a dismissed
    /// card had told it.
    #[test]
    fn an_outline_that_takes_over_the_first_final_exam_waits_for_the_student() {
        let (store, course) = demo();
        outline(&store, BARE);
        accept(&store, after_a_sync(&store, &course)[0].id);
        let exam = "The final exam is on December 14, 2026.";
        announce(&store, "1", &format!("{A_WEEK}\n{exam}"), "2026-09-02");
        let card = after_a_sync(&store, &course).remove(0);
        assert_eq!(card.calendar.final_exam_on, Some(date("2026-12-14")));
        dismiss(&store, card.id);
        outline(&store, &format!("{BARE}Office hours: Mondays.\n"));
        assert_eq!(own_scan(&store, &course), None);
        outline(&store, &format!("{BARE}{exam}\n"));
        assert!(after_a_sync(&store, &course).is_empty());
        // Their own scan says it, until they have answered that as well.
        let said = own_scan(&store, &course).unwrap();
        assert_eq!(said.calendar.final_exam_on, Some(date("2026-12-14")));
        dismiss(&store, said.id);
        outline(&store, &format!("{BARE}{exam}\nOffice hours: Mondays.\n"));
        assert_eq!(own_scan(&store, &course), None);
    }

    /// The outline has said a day and the student has dismissed it. Another file that says it later
    /// only repeats it, also where a note had said it before the outline.
    #[test]
    fn a_second_file_that_repeats_a_dismissed_day_is_no_news() {
        let file = |store: &Store, text: &str| {
            let (kind, title) = (MaterialKind::File, "Key dates.pdf");
            put(store, "file/dates", kind, title, text, "2026-09-18");
        };
        let exams = "The exam period is December 11-22, 2026.";
        let hours = "Office hours: Mondays.";
        for with_a_note in [false, true] {
            let (store, course) = demo();
            outline(&store, BARE);
            file(&store, hours);
            accept(&store, after_a_sync(&store, &course)[0].id);
            let dismiss_the_card = || {
                let asked = after_a_sync(&store, &course);
                assert_eq!(asked.len(), 1, "{with_a_note}");
                assert!(asked[0].calendar.exam_period.is_some());
                dismiss(&store, asked[0].id);
            };
            if with_a_note {
                announce(&store, "1", exams, "2026-09-02");
                dismiss_the_card();
            }
            outline(&store, &format!("{BARE}{exams}\n"));
            dismiss_the_card();
            file(&store, &format!("{hours}\n{exams}"));
            assert!(after_a_sync(&store, &course).is_empty(), "{with_a_note}");
            assert_eq!(own_scan(&store, &course), None, "{with_a_note}");
        }
    }

    /// A second announcement that is changed to say it too repeats it as well, also when the outline
    /// says something else that is new.
    #[test]
    fn another_note_that_repeats_a_dismissed_day_is_no_news() {
        let exams = "The exam period is December 11-22, 2026.";
        let hours = "Office hours: Mondays.";
        let (store, course) = demo();
        outline(&store, BARE);
        announce(&store, "2", hours, "2026-09-02");
        accept(&store, after_a_sync(&store, &course)[0].id);
        announce(&store, "1", exams, "2026-09-03");
        let card = after_a_sync(&store, &course).remove(0);
        let read = store.calendar_row(card.id).unwrap().unwrap().manifest;
        assert!(
            read.iter()
                .any(|m| m.material_id.ends_with("/announcement/2"))
        );
        dismiss(&store, card.id);
        announce(&store, "2", &format!("{hours} {exams}"), "2026-09-02");
        outline(&store, &format!("{BARE}{hours}\n"));
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// So does a file that is new.
    #[test]
    fn a_new_file_that_repeats_a_dismissed_day_is_no_news() {
        let exams = "The exam period is December 11-22, 2026.";
        let (store, course) = demo();
        outline(&store, BARE);
        accept(&store, after_a_sync(&store, &course)[0].id);
        announce(&store, "1", exams, "2026-09-03");
        dismiss(&store, after_a_sync(&store, &course)[0].id);
        let (kind, title) = (MaterialKind::File, "Key dates.pdf");
        put(&store, "file/dates", kind, title, exams, "2026-09-18");
        outline(&store, &format!("{BARE}Office hours: Mondays.\n"));
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// The dates in force have a day from a note, and the student has dismissed a card with another
    /// one. The outline that now says the day in force gives no reason to ask about the other.
    #[test]
    fn an_outline_that_takes_over_a_day_in_force_is_no_news() {
        let exams = "The exam period is December 11-22, 2026.";
        for (in_force, dismissed) in [(exams, A_WEEK), (A_WEEK, exams)] {
            let (store, course) = demo();
            outline(&store, BARE);
            announce(&store, "1", in_force, "2026-09-02");
            accept(&store, after_a_sync(&store, &course)[0].id);
            announce(&store, "2", dismissed, "2026-09-03");
            let card = after_a_sync(&store, &course).remove(0);
            dismiss(&store, card.id);
            outline(&store, &format!("{BARE}{in_force}\n"));
            assert!(after_a_sync(&store, &course).is_empty(), "{in_force}");
            assert_eq!(own_scan(&store, &course), None, "{in_force}");
        }
    }

    /// The question of a dismissed card has the row of a week among its options. The row is there
    /// with its number and its day, whatever its topic is now.
    #[test]
    fn the_topic_of_a_row_that_a_question_quotes_is_no_news() {
        let rows = |last: &str| {
            format!(
                "Classes begin Tuesday, September 8, 2026.\n\
                 The last day of classes is Friday, December 4, 2026.\n\
                 Week 1 (September 8, 2026): Basics\nWeek 12 (November 24, 2026): Seas\n\
                 Week 13 (December 1, 2026): Review\n{last}\n"
            )
        };
        let (store, course) = demo();
        outline(&store, &rows("Week 14 (December 8, 2026): tba"));
        accept(&store, after_a_sync(&store, &course)[0].id);
        announce(&store, "1", A_WEEK, "2026-09-02");
        let card = after_a_sync(&store, &course).remove(0);
        let quotes_the_row = |c: &CalendarConflict| {
            let mut words = c.options.iter().flat_map(|option| &option.evidence);
            words.any(|words| words.quote.as_deref().unwrap_or("").contains("Week 14"))
        };
        assert!(card.checks.conflicts.iter().any(quotes_the_row));
        dismiss(&store, card.id);
        for topic in ["Review", "Presentations"] {
            outline(
                &store,
                &rows(&format!("Week 14 (December 8, 2026): {topic}")),
            );
            assert!(after_a_sync(&store, &course).is_empty(), "{topic}");
            assert_eq!(own_scan(&store, &course), None, "{topic}");
        }
        outline(&store, &rows("Week 14 (December 10, 2026): Presentations"));
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// The teacher leaves the topic and writes behind it that there is no class: the old row is still
    /// the beginning of the new one.
    #[test]
    fn a_row_that_keeps_its_topic_can_say_that_there_are_no_classes() {
        let rows = |eight: &str, nine: &str| {
            format!(
                "{BARE}Week 7 (October 20, 2026): Fish\n{eight}\nWeek 9 (November 3, 2026): {nine}\n"
            )
        };
        let table = |eight: &str, nine: &str| {
            format!(
                "{BARE}Week\tDate\tTopic\n7\tOctober 20, 2026\tFish\n{eight}\n\
                 9\tNovember 3, 2026\t{nine}\n"
            )
        };
        let cells = |eight: &str, nine: &str| table(eight, nine).replace('\t', "\n");
        // (A cell behind the topic.)
        let readings = |eight: &str, nine: &str| {
            let rows = cells(eight, nine).replace("Topic\n", "Topic\nReading\n");
            let rows = rows.replace("Fish\n", "Fish\nChapter 7\n");
            rows.replace("\n9\n", "\nChapter 8\n9\n") + "Chapter 9\n"
        };
        type Layout<'a> = (&'a dyn Fn(&str, &str) -> String, &'a str);
        let layouts: [Layout; 5] = [
            (&rows, "Week 8 (October 27, 2026): Mammals"),
            (&rows, "Week 8 (October 27, 2026)"),
            (&table, "8\tOctober 27, 2026\tMammals"),
            (&cells, "8\tOctober 27, 2026\tMammals"),
            (&readings, "8\tOctober 27, 2026\tMammals"),
        ];
        for (text, row) in layouts {
            let (store, course) = demo();
            outline(&store, &text(row, "Insects"));
            accept(&store, after_a_sync(&store, &course)[0].id);
            for topic in [" and birds", " - quiz 2 cancelled", " (lab cancelled)"] {
                outline(&store, &text(&format!("{row}{topic}"), "Insects"));
                assert!(after_a_sync(&store, &course).is_empty(), "{row}{topic}");
            }
            outline(&store, &text(&format!("{row} - CANCELLED"), "Insects"));
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.len(), 1, "{row}");
            // Once is enough: the new card quotes the row as it is now.
            dismiss(&store, asked[0].id);
            outline(&store, &text(&format!("{row} - CANCELLED"), "Viruses"));
            assert!(after_a_sync(&store, &course).is_empty(), "{row}");
        }
    }

    /// Of two classes a week, with a row each, one is off: the week has the other one.
    #[test]
    fn one_of_two_classes_that_is_off_is_no_news() {
        let rows = |tuesday: &str, thursday: &str| {
            format!(
                "{BARE}Week\tDate\tTopic\n7\tOctober 20, 2026\tFish\n7\tOctober 22, 2026\tFish II\n\
                 8\tOctober 27, 2026\tMammals{tuesday}\n8\tOctober 29, 2026\tMammals II{thursday}\n\
                 9\tNovember 3, 2026\tInsects\n9\tNovember 5, 2026\tInsects II\n"
            )
        };
        let off = " - class cancelled";
        let (store, course) = demo();
        outline(&store, &rows("", ""));
        accept(&store, after_a_sync(&store, &course)[0].id);
        for (tuesday, thursday, cards) in [(off, "", 0), ("", off, 0), (off, off, 1)] {
            outline(&store, &rows(tuesday, thursday));
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.len(), cards, "{tuesday} {thursday}");
        }
    }

    /// An AI's reading quotes a row only up to its topic, and the row had no classes then already.
    /// That is no news with the next topic, for dates in force and for dismissed ones. It is where
    /// the row says so only later.
    #[test]
    fn a_row_that_was_off_when_an_ai_read_it_is_no_news() {
        let rows = |eight: &str, nine: &str| {
            let eight = format!("Week 8 (October 27, 2026): Mammals{eight}\n");
            format!("{BARE}{eight}Week 9 (November 3, 2026): {nine}\n")
        };
        let off = " - class cancelled";
        let cases = [(off, off, false), ("", off, true), ("", "", false)];
        let decided = cases
            .into_iter()
            .flat_map(|case| [(case, true), (case, false)]);
        for ((then, now, is_news), is_accepted) in decided {
            let (store, course) = demo();
            outline(&store, &rows(then, "Insects"));
            let signals = store.calendar_signals(COURSE).unwrap();
            let inputs = reading_inputs(&store, &course, at(), &signals).unwrap();
            let source = material(OUTLINE);
            let first = "Classes begin Tuesday, September 8, 2026.";
            let week = |week: i64, on: &str, quote: &str| ExtractedWeek {
                week,
                starts_on: Some(on.into()),
                kind: WeekKind::Teaching,
                topic: None,
                quote: quote.into(),
                header_quote: None,
                source: source.clone(),
                carried: false,
            };
            let answer = CalendarExtraction {
                stated_term: StatedTerm::default(),
                claims: vec![ExtractedClaim {
                    kind: ClaimKind::FirstClass,
                    date: "2026-09-08".into(),
                    end_date: None,
                    label: String::new(),
                    quote: first.into(),
                    source: source.clone(),
                }],
                weeks: vec![
                    week(8, "2026-10-27", "Week 8 (October 27, 2026): Mammals"),
                    week(9, "2026-11-03", "Week 9 (November 3, 2026)"),
                ],
                not_found: Vec::new(),
            };
            let read = inputs.propose(&answer, &inputs.sources, None).unwrap();
            let row = NewCalendarRow {
                course_id: COURSE.into(),
                origin: CalendarOrigin::Ai,
                dates: read.dates.clone(),
                checks: checks_of(&read, &inputs),
                calendar: read.calendar,
                manifest: inputs.manifest.clone(),
                fingerprint: inputs.fingerprint(),
                provenance: None,
            };
            let id = store.insert_calendar_proposal(&row, later()).unwrap();
            match is_accepted {
                true => drop(accept(&store, id)),
                false => dismiss(&store, id),
            }
            assert!(!is_accepted || after_a_sync(&store, &course).is_empty());
            outline(&store, &rows(now, "Insects and spiders"));
            let row = store.calendar_row(id).unwrap().unwrap();
            let staleness = store.calendar_staleness(&row).unwrap();
            assert_eq!(staleness.stale, is_news, "{then} {now} {is_accepted}");
            if is_accepted {
                let asked = after_a_sync(&store, &course);
                assert_eq!(!asked.is_empty(), is_news, "{then} {now}");
            }
        }
    }

    /// A week that is called off behind its topic has its words still.
    #[test]
    fn a_week_that_is_called_off_has_lost_no_words() {
        let rows = |eight: &str, nine: &str| {
            let eight = format!("Week 8 (October 27, 2026): Mammals{eight}\n");
            format!("{BARE}{eight}Week 9 (November 3, 2026){nine}\n")
        };
        let (store, course) = demo();
        outline(&store, &rows("", ": Insects"));
        accept(&store, after_a_sync(&store, &course)[0].id);
        let off = " - class cancelled";
        for (eight, nine, lost) in [
            ("", ": Insects", (false, false)),
            (off, ": Insects", (true, false)),
            ("", ": no class", (true, true)),
            (off, ": no class", (true, true)),
        ] {
            outline(&store, &rows(eight, nine));
            let row = store.accepted_calendar(&course.id).unwrap().unwrap();
            let staleness = store.calendar_staleness(&row).unwrap();
            assert_eq!(
                (staleness.stale, staleness.lost_words),
                lost,
                "{eight} {nine}"
            );
        }
    }

    /// The card for "no class" was dismissed. More words in that row don't bring it back.
    #[test]
    fn a_dismissed_row_without_classes_may_get_more_words() {
        let (store, course) = demo();
        let row = "Week 8 (October 27, 2026): Mammals";
        outline(&store, &format!("{BARE}{row}\n"));
        accept(&store, after_a_sync(&store, &course)[0].id);
        outline(&store, &format!("{BARE}{row}; no class\n"));
        dismiss(&store, after_a_sync(&store, &course)[0].id);
        for more in [". Essay 1 due", ", read chapter 8"] {
            outline(&store, &format!("{BARE}{row}; no class{more}\n"));
            assert!(after_a_sync(&store, &course).is_empty(), "{more}");
        }
    }

    /// The card asked which of two reading weeks is right, and the student dismissed it. Then the
    /// wrong one goes. The class in a week that a question quotes may get another topic.
    #[test]
    fn a_dismissed_question_is_asked_about_once_one_of_its_days_is_gone() {
        let file = |store: &Store, text: &str| {
            let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
            put(store, "file/schedule", kind, title, text, "2026-09-18");
        };
        let week = "Reading week: October 26-30, 2026 (no classes).";
        let (store, course) = demo();
        outline(&store, BARE);
        accept(&store, after_a_sync(&store, &course)[0].id);
        outline(&store, &format!("{BARE}{week}\n"));
        file(&store, &format!("{A_WEEK}\nEssay 1 is about rocks."));
        let card = after_a_sync(&store, &course).remove(0);
        assert!(card.checks.conflicts.iter().any(|c| c.options.len() == 2));
        dismiss(&store, card.id);
        file(&store, &format!("{A_WEEK}\nEssay 1 is about stones."));
        assert!(after_a_sync(&store, &course).is_empty());
        file(&store, "Essay 1 is about rocks.");
        let asked = after_a_sync(&store, &course);
        assert_eq!(asked.len(), 1);
        assert!(asked[0].checks.conflicts.is_empty() && has_the_schools_week(&asked[0].calendar));

        let rows = |topic: &str| {
            format!(
                "Week 7 (October 20, 2026): tba\nWeek 8 (October 27, 2026): {topic}\n\
                 Week 9 (November 3, 2026): tba\n"
            )
        };
        let (store, course) = demo();
        outline(&store, &format!("{BARE}{week}\n"));
        accept(&store, after_a_sync(&store, &course)[0].id);
        file(&store, &rows("tba"));
        dismiss(&store, after_a_sync(&store, &course)[0].id);
        file(&store, &rows("Stones"));
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// The same where both are rows with the days from Monday to Friday, whose words give the week's
    /// number too.
    #[test]
    fn a_dismissed_question_about_two_rows_is_asked_again_once_one_is_no_reading_week() {
        let schedule = |store: &Store, eight: &str, ten: &str| {
            let text = format!(
                "Week\tDate\tTopic\n7\tOctober 19-23\ttba\n8\tOctober 26-30\t{eight}\n\
                 9\tNovember 2-6\ttba\n10\tNovember 9-13\t{ten}\n11\tNovember 16-20\ttba\n"
            );
            let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
            put(store, "file/schedule", kind, title, &text, "2026-09-18");
        };
        for (topic, cards) in [
            ("Stones", 1),
            ("No class", 1),
            ("Reading week (no classes)", 0),
        ] {
            let (store, course) = demo();
            outline(&store, BARE);
            schedule(&store, "tba", "Reading week");
            accept(&store, after_a_sync(&store, &course)[0].id);
            schedule(&store, "Reading week", "Reading week");
            let card = after_a_sync(&store, &course).remove(0);
            assert!(card.checks.conflicts.iter().any(|c| c.options.len() == 2));
            dismiss(&store, card.id);
            schedule(&store, "Reading week", topic);
            assert_eq!(after_a_sync(&store, &course).len(), cards, "{topic}");
        }
    }

    /// Who accepted one of the two has that one. The other may go.
    #[test]
    fn the_other_day_of_an_accepted_question_may_go() {
        let file = |store: &Store, text: &str| {
            let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
            put(store, "file/schedule", kind, title, text, "2026-09-18");
        };
        let (store, course) = demo();
        let week = "Reading week: October 26-30, 2026 (no classes).";
        outline(&store, &format!("{BARE}{week}\n"));
        file(&store, &format!("{A_WEEK}\nEssay 1 is about rocks."));
        let card = after_a_sync(&store, &course).remove(0);
        assert!(card.checks.conflicts.iter().any(|c| c.options.len() == 2));
        let in_force = accept(&store, card.id);
        assert!(has_the_schools_week(&in_force.calendar));
        file(&store, "Essay 1 is about rocks.");
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// A version of the outline without the reading week came and the student kept their dates.
    /// The week is back in other words: the dates in force get them.
    #[test]
    fn dates_in_force_get_new_words_also_after_a_dismissal() {
        let with = |words: &str| format!("{BARE}{words}\n");
        let (store, course) = demo();
        outline(
            &store,
            &with("Reading week: October 26-30, 2026 (no classes)."),
        );
        let in_force = accept(&store, after_a_sync(&store, &course)[0].id);
        outline(&store, BARE);
        dismiss(&store, after_a_sync(&store, &course)[0].id);
        assert!(after_a_sync(&store, &course).is_empty());

        let back = "There are no classes in the reading week, October 26-30, 2026.";
        outline(&store, &with(back));
        let asked = after_a_sync(&store, &course);
        assert_eq!(asked.len(), 1);
        assert!(asked[0].calendar.same_dates(&in_force.calendar));
        // They have their old words until the student accepts. One answer is enough.
        dismiss(&store, asked[0].id);
        outline(&store, &with(&format!("{back}\nOffice hours: Mondays.")));
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The outline gets its rows after a dismissal, and gives the dates in force. They have lost no
    /// words, so there is nothing to ask.
    #[test]
    fn dates_in_force_that_lost_no_words_need_no_new_ones() {
        let (store, course) = demo_at_school();
        outline(&store, BARE);
        let in_force = accept(&store, after_a_sync(&store, &course)[0].id);
        let note = "Midterm test: October 28, 2026, in class. \
                    The last day of classes is Friday, December 4, 2026.";
        announce(&store, "1", note, "2026-08-25");
        dismiss(&store, after_a_sync(&store, &course)[0].id);
        two_take_its_place(&store, &course);
        let rows = "Week 7 (October 20, 2026): Rocks\nWeek 8 (November 3, 2026): Stones\n";
        outline(&store, &format!("{BARE}{rows}"));
        assert!(!store.calendar_staleness(&in_force).unwrap().stale);
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// The week is off in the dates in force, and the schedule's row says so now. Where they have
    /// classes in it, that is news, also after the student dismissed that week.
    #[test]
    fn a_row_that_says_what_the_dates_in_force_have_is_no_news() {
        let rows = |topic: &str| {
            format!(
                "Week 7 (October 20, 2026): Rocks\nWeek 8 (October 27, 2026): {topic}\n\
                 Week 9 (November 3, 2026): tba\n"
            )
        };
        let file = |store: &Store, topic: &str| {
            let (kind, title) = (MaterialKind::File, "Course schedule.pdf");
            put(
                store,
                "file/schedule",
                kind,
                title,
                &rows(topic),
                "2026-09-18",
            );
        };
        let week = "Reading week: October 26-30, 2026 (no classes).";
        let day = "There is no class on Tuesday, October 27, 2026.";
        for (off, topic) in [
            (week, "Reading week"),
            (week, "No class"),
            (day, "No class"),
        ] {
            let (store, course) = demo();
            outline(&store, &format!("{BARE}{off}\n"));
            file(&store, "tba");
            let in_force = accept(&store, after_a_sync(&store, &course)[0].id);
            assert_eq!(in_force.calendar.breaks.len(), 1, "{off}");
            file(&store, topic);
            assert!(after_a_sync(&store, &course).is_empty(), "{off} {topic}");
            let staleness = store.calendar_staleness(&in_force).unwrap();
            assert!(!staleness.stale, "{off} {topic}");
        }

        let (store, course) = demo();
        outline(&store, BARE);
        file(&store, "tba");
        accept(&store, after_a_sync(&store, &course)[0].id);
        announce(&store, "1", week, "2026-09-20");
        dismiss(&store, after_a_sync(&store, &course)[0].id);
        assert!(after_a_sync(&store, &course).is_empty());
        file(&store, "Reading week");
        assert_eq!(after_a_sync(&store, &course).len(), 1);

        // The same where the schedule came later, so that the dates in force don't quote it.
        let (store, course) = demo();
        outline(&store, BARE);
        accept(&store, after_a_sync(&store, &course)[0].id);
        file(&store, "tba");
        announce(&store, "1", week, "2026-09-20");
        dismiss(&store, after_a_sync(&store, &course)[0].id);
        file(&store, "We do not meet this week");
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// A card had the school's reading week with its weekends, and the next note names it without
    /// them: it is the same week.
    #[test]
    fn the_other_spelling_of_the_schools_week_is_no_news_to_a_card_that_has_it() {
        let long = "Reading week: October 24 - November 1, 2026 (no classes).";
        let short = "Reading week: October 26-30, 2026 (no classes).";
        for (one, other) in [(long, short), (short, long)] {
            let (store, course) = demo_at_school();
            announce(
                &store,
                "1",
                "Midterm test: October 28, 2026, in class.",
                "2026-08-25",
            );
            let in_force = accept(&store, after_a_sync(&store, &course)[0].id);
            assert!(in_force.calendar.breaks.is_empty());
            announce(&store, "1", &format!("Correction. {one}"), "2026-08-25");
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.len(), 1, "{one}");
            dismiss(&store, asked[0].id);
            announce(&store, "1", &format!("Correction. {other}"), "2026-08-25");
            let cards = after_a_sync(&store, &course).len();
            // (The first note that names other days than the school's calendar is asked about.)
            assert_eq!(cards, usize::from(other == long), "{one}");
        }
    }

    /// The dates in force have the school's reading week. The student dismissed a card without it, as
    /// a note had a class in that week, and with another last class. The note that now names the week
    /// tells their own scan nothing: the last class is the one they turned down.
    #[test]
    fn the_schools_week_in_force_is_no_news_to_the_own_scan() {
        let (store, course) = demo_at_school();
        outline(&store, BARE);
        let in_force = accept(&store, after_a_sync(&store, &course)[0].id);
        assert!(has_the_schools_week(&in_force.calendar));
        let last = "Correction: the last day of classes is Friday, December 4, 2026.";
        announce(&store, "2", last, "2026-09-02");
        let test = "Midterm test: October 28, 2026, in class.";
        announce(&store, "1", test, "2026-09-01");
        let asked = after_a_sync(&store, &course);
        assert_eq!(asked.len(), 1);
        assert!(!has_the_schools_week(&asked[0].calendar));
        dismiss(&store, asked[0].id);
        let note = "Reading week: October 26-30, 2026 (no classes).";
        announce(&store, "1", note, "2026-09-01");
        assert!(after_a_sync(&store, &course).is_empty());
        assert_eq!(own_scan(&store, &course), None);
    }

    /// Below the weeks is a table of the labs, which start later and count from 1 too.
    #[test]
    fn a_new_topic_beside_a_table_of_the_labs_asks_nothing() {
        let table = |heading: &str, from: &str, topic: &str| {
            let on = |at: i64| {
                (date(from) + TimeDelta::weeks(at))
                    .format("%b %-d")
                    .to_string()
            };
            let rows = (0..8).map(|at| format!("{}\t{}\t{topic} {at}\n", at + 1, on(at)));
            format!("{heading}\tDate\tTopic\n{}", rows.collect::<String>())
        };
        let text = |topic: &str| {
            let weeks = table("Week", "2026-09-08", topic);
            format!(
                "{BARE}{weeks}\nLab schedule\n{}",
                table("Lab", "2026-09-17", "Lab")
            )
        };
        for dismissed in [false, true] {
            let (store, course) = demo();
            outline(&store, &text("Topic"));
            let card = after_a_sync(&store, &course).remove(0);
            let weeks = card.dates.iter().filter(|d| d.kind == DateKind::WeekStart);
            assert!(weeks.count() > 4);
            accept(&store, card.id);
            if dismissed {
                announce(&store, "1", A_WEEK, "2026-09-02");
                dismiss(&store, after_a_sync(&store, &course)[0].id);
            }
            for topic in ["Cells", "Genes"] {
                outline(&store, &text(topic));
                assert!(after_a_sync(&store, &course).is_empty(), "{topic}");
            }
        }
    }

    /// The same in a table that starts with the day, as a web page gives it (a line for each cell)
    /// or with tabs: the week's number is in its own column. A week that moves asks once.
    #[test]
    fn a_new_topic_in_a_table_that_starts_with_the_day_asks_nothing() {
        // (From `moved` on, each week is seven days later.)
        let table = |between: &str, topic: &str, moved: i64| {
            let row = |week: i64| {
                let later = week - 1 + i64::from(week >= moved);
                let day = date("2026-09-08") + TimeDelta::weeks(later);
                let day = day.format("%b %-d").to_string();
                [day, week.to_string(), format!("{topic} {week}")].join(between) + "\n"
            };
            let heading = ["Date", "Week", "Topic"].join(between);
            format!(
                "{BARE}\n{heading}\n{}",
                (1..=13).map(row).collect::<String>()
            )
        };
        for between in ["\n", "\t"] {
            let (store, course) = demo();
            outline(&store, &table(between, "Cells", 99));
            let card = after_a_sync(&store, &course).remove(0);
            let weeks = card.dates.iter().filter(|d| d.kind == DateKind::WeekStart);
            assert!(weeks.count() > 4, "{between:?}");
            accept(&store, card.id);
            for topic in ["Genes", "Rivers and maps"] {
                outline(&store, &table(between, topic, 99));
                assert!(after_a_sync(&store, &course).is_empty(), "{between:?}");
                assert_eq!(own_scan(&store, &course), None, "{between:?}");
            }
            outline(&store, &table(between, "Genes", 8));
            let asked = after_a_sync(&store, &course);
            assert_eq!(asked.len(), 1, "{between:?}");
            accept(&store, asked[0].id);
            assert!(after_a_sync(&store, &course).is_empty(), "{between:?}");
            outline(&store, &table(between, "Cells", 8));
            assert!(after_a_sync(&store, &course).is_empty(), "{between:?}");
        }
    }

    /// A day in force that only the student or an AI gave is no news, but a schedule that counts
    /// its week in another way is.
    #[test]
    fn other_week_numbers_of_a_day_in_force_are_news() {
        let week = "Reading week: November 2-6, 2026 (no classes).\n";
        let weeks = |rows: [(u32, &str); 3]| -> String {
            let row = |(number, day)| format!("Week {number} ({day}, 2026): Part {number}\n");
            rows.map(row).concat()
        };
        let counted = weeks([(8, "October 26"), (9, "November 2"), (10, "November 9")]);
        let not_counted = weeks([(7, "October 19"), (8, "October 26"), (9, "November 9")]);
        let undated_counted = "Week 8: Cells\nWeek 9: Reading week\nWeek 10: Genes\n";
        let without_9 = undated((1..=13).filter(|week| *week != 9));
        for state in ["own", "edited", "an AI's", "dismissed"] {
            for (table, news) in [
                ("", false),
                (&undated(8..=10), false),
                // (A few weeks, with a test in each.)
                (&undated([3, 6, 11]), false),
                (&undated([2, 4, 6, 8, 10, 12]), false),
                (&not_counted, false),
                (undated_counted, true),
                (&without_9, true),
                (&counted, true),
            ] {
                let (store, course) = demo();
                outline(&store, BARE);
                let row = after_a_sync(&store, &course).remove(0);
                let mut calendar = row.calendar.clone();
                calendar.breaks.push(CalendarBreak {
                    span: DateSpan {
                        start: date("2026-11-02"),
                        end: date("2026-11-06"),
                    },
                    kind: BreakKind::ReadingWeek,
                    label: "Reading week".into(),
                    numbered: false,
                });
                match state {
                    "dismissed" => dismiss(&store, row.id),
                    "edited" => {
                        let edits = Some((calendar.clone(), row.dates.clone()));
                        let accepted = store.accept_calendar_proposal(row.id, edits, later());
                        accepted.unwrap();
                    }
                    _ => drop(accept(&store, row.id)),
                }
                if state == "own" {
                    let own = store.set_student_calendar(COURSE, Some(&calendar), later());
                    assert!(own.unwrap().is_some());
                } else if state != "edited" {
                    let read = read_by_ai(&store, &row, calendar);
                    accept(&store, read);
                }
                assert!(after_a_sync(&store, &course).is_empty());
                let (kind, title) = (MaterialKind::Page, "Course schedule");
                let text = format!("{week}{table}");
                put(&store, "page/plan", kind, title, &text, "2026-09-18");
                // (With the same dates, the schedule can end the estimate.)
                let in_force = store.accepted_calendar(COURSE).unwrap().unwrap();
                let asked = after_a_sync(&store, &course);
                let mut others = asked.iter().map(|row| &row.calendar);
                let other = others.any(|other| !other.same_dates(&in_force.calendar));
                assert_eq!(other, news, "{state}: {table}");
                assert_eq!(after_a_sync(&store, &course), asked);
            }
        }

        // The first class is corrected, and an announcement counts from the week after it.
        let (store, course) = demo();
        outline(&store, BARE);
        let row = after_a_sync(&store, &course).remove(0);
        correct(&store, &row, row.id, "2026-09-14");
        let first = "Classes begin Monday, September 14, 2026.\n";
        let (one, zero) = ("Week 1 (September 14, 2026)", "Week 1 (September 21, 2026)");
        for (rows, news) in [(one, false), (zero, true)] {
            announce(
                &store,
                "1",
                &format!("{first}{rows}: Basics\n"),
                "2026-09-04",
            );
            let asked = !after_a_sync(&store, &course).is_empty();
            assert_eq!(asked, news, "{rows}");
        }
    }

    /// "Week 3: Part 3", for these weeks.
    fn undated(weeks: impl IntoIterator<Item = u32>) -> String {
        let row = |week| format!("Week {week}: Part {week}\n");
        weeks.into_iter().map(row).collect()
    }

    /// A full year, with the first class and the last one in the outline.
    const YEAR: &str = "Classes begin Tuesday, September 8, 2026.\n\
                        The last day of classes is Friday, April 9, 2027.\n";

    /// The student typed when the winter begins. A page that says the same day, and no number of
    /// its week, is no news, whatever number the student gave it; a schedule with another one is.
    #[test]
    fn a_day_without_a_number_confirms_the_second_half() {
        let begins = "Winter classes begin Monday, January 11, 2027.\n";
        let weeks = |first: u32| {
            let next = first + 1;
            format!(
                "Week {first} (January 11, 2027): Genes\nWeek {next} (January 18, 2027): Cells\n"
            )
        };
        // (Also next to an outline that numbers the fall's weeks, without their dates.)
        let fall = undated(1..=13);
        let outlines = [YEAR.to_string(), format!("{YEAR}{fall}")];
        let numbers = [(15, 1), (1, 15)];
        for ((number, other), text) in numbers
            .iter()
            .flat_map(|n| outlines.iter().map(move |o| (*n, o)))
        {
            let tables = [
                (String::new(), false),
                (weeks(number), false),
                (weeks(other), true),
            ];
            for (table, news) in tables {
                let (store, course) = demo();
                outline(&store, text);
                let row = after_a_sync(&store, &course).remove(0);
                assert_eq!(row.calendar.segments.len(), 1);
                accept(&store, row.id);
                let mut calendar = row.calendar.clone();
                calendar.segments[0].last_class = Some(date("2026-12-08"));
                calendar.segments.push(TeachingSegment {
                    first_class: date("2027-01-11"),
                    last_class: Some(date("2027-04-09")),
                    first_week_number: number,
                });
                let own = store.set_student_calendar(COURSE, Some(&calendar), later());
                assert!(own.unwrap().is_some());
                assert!(after_a_sync(&store, &course).is_empty());
                let (kind, title) = (MaterialKind::Page, "Course schedule");
                let text = format!("{begins}{table}");
                put(&store, "page/plan", kind, title, &text, "2026-09-18");
                let signals = store.calendar_signals(COURSE).unwrap();
                let inputs = reading_inputs(&store, &course, at(), &signals).unwrap();
                assert!(inputs.sources.contains_key(&material("page/plan")));
                let asked = after_a_sync(&store, &course);
                let mut halves = asked.iter().flat_map(|row| &row.calendar.segments);
                let is_other = halves.any(|half| {
                    half.first_week_number == other && half.first_class == date("2027-01-11")
                });
                assert_eq!(
                    (asked.len(), is_other),
                    (usize::from(news), news),
                    "{number}: {table}"
                );
            }
        }
    }

    /// The winter's first class is in an announcement that isn't read any more. Its last class is
    /// the outline's, which then is the year's: no date has gone.
    #[test]
    fn a_second_half_waits_while_its_announcement_isnt_read() {
        let winter = "Winter classes begin Monday, January 11, 2027.";
        for accepted in [false, true] {
            let (store, course) = demo();
            outline(&store, YEAR);
            announce(&store, "1", winter, "2026-09-02");
            let row = after_a_sync(&store, &course).remove(0);
            assert_eq!(row.calendar.segments.len(), 2);
            if accepted {
                accept(&store, row.id);
            }
            two_take_its_place(&store, &course);
            let edited = format!("{YEAR}Office hours move.");
            for text in [YEAR, &edited] {
                outline(&store, text);
                if accepted {
                    assert!(after_a_sync(&store, &course).is_empty(), "{text}");
                    assert!(own_scan(&store, &course).is_none(), "{text}");
                } else {
                    let waiting = after_a_sync(&store, &course);
                    assert_eq!(waiting, std::slice::from_ref(&row), "{text}");
                    assert_eq!(own_scan(&store, &course).unwrap().id, row.id);
                }
            }
            // Once it is gone, the winter is.
            remove(&store, "announcement/1");
            let left = own_scan(&store, &course).unwrap();
            assert_eq!(left.calendar.segments.len(), 1);
        }
    }

    /// An announcement gave the last class, and isn't read any more. Its words change, and still
    /// give the day: the proposal waits. Once it is deleted, the proposal goes on without the
    /// day, also when another announcement that isn't read has it.
    #[test]
    fn an_edited_announcement_keeps_its_day_while_it_isnt_read() {
        let (store, course) = demo();
        outline(&store, "Classes begin Tuesday, September 8, 2026.\n");
        let last = "The last day of classes is Tuesday, December 8, 2026.";
        announce(&store, "1", last, "2026-08-25");
        let row = after_a_sync(&store, &course).remove(0);
        let has_last = |row: &CalendarRow| row.calendar.segments[0].last_class.is_some();
        assert!(has_last(&row));
        two_take_its_place(&store, &course);
        let other = "The last day of classes is December 8, 2026. See you there.";
        announce(&store, "1", other, "2026-08-25");
        not_read_any_more(&store, "1");
        assert_eq!(after_a_sync(&store, &course), std::slice::from_ref(&row));
        remove(&store, "announcement/1");
        let same = "Classes: the last day of classes is Tuesday, December 8, 2026.";
        announce(&store, "2", same, "2026-08-24");
        not_read_any_more(&store, "2");
        let left = after_a_sync(&store, &course).remove(0);
        assert!(!has_last(&left));
    }

    /// The last class is the schedule's last week before the exams, whose days only an
    /// announcement gives. While that isn't read, the schedule alone gives no last class.
    #[test]
    fn a_last_class_before_the_exams_waits_while_these_arent_read() {
        let rows = (1..=14).map(|week: i64| {
            let on = date("2026-09-01") + TimeDelta::weeks(week);
            format!("Week {week} ({}): Part {week}\n", on.format("%B %-d, %Y"))
        });
        let text = format!(
            "Classes begin Tuesday, September 8, 2026.\n{}",
            rows.collect::<String>()
        );
        let exams = "The final exam period is December 14-22, 2026.";
        let has_last = |dates: &[ProposedDate]| dates.iter().any(|d| d.kind == DateKind::LastClass);
        for accepted in [false, true] {
            let (store, course) = demo();
            outline(&store, &text);
            assert!(!has_last(&after_a_sync(&store, &course)[0].dates));
            announce(&store, "1", exams, "2026-09-02");
            let row = after_a_sync(&store, &course).remove(0);
            assert!(has_last(&row.dates));
            if accepted {
                accept(&store, row.id);
            }
            two_take_its_place(&store, &course);
            let waiting = after_a_sync(&store, &course);
            let scanned = own_scan(&store, &course);
            if accepted {
                assert!(waiting.is_empty() && scanned.is_none());
            } else {
                assert_eq!(waiting, std::slice::from_ref(&row));
                assert_eq!(scanned.unwrap().id, row.id);
            }
            remove(&store, "announcement/1");
            assert!(!has_last(&own_scan(&store, &course).unwrap().dates));
        }
    }

    /// The student added a day off to the dates an AI read, and the outline names it later. The
    /// week that only the AI read there stays, however often the dates are saved meanwhile.
    #[test]
    fn a_day_the_student_added_takes_no_date_of_an_ai_away() {
        let more = "We don't meet in the last full week of October.\n";
        let off = "No class on Wednesday, November 18, 2026.\n";
        for saves in [0, 1, 6] {
            let (store, course) = demo();
            outline(&store, &format!("{DATES}{more}"));
            let found = after_a_sync(&store, &course).remove(0);
            accept(&store, found.id);
            let read = read_by_ai_with_a_week(&store, &found, more.trim());
            let row = store.calendar_row(read).unwrap().unwrap();
            let mut calendar = row.calendar.clone();
            let day = date("2026-11-18");
            calendar.breaks.push(CalendarBreak {
                span: DateSpan {
                    start: day,
                    end: day,
                },
                kind: BreakKind::Other,
                label: "No class".into(),
                numbered: true,
            });
            let edits = Some((calendar.clone(), row.dates.clone()));
            store
                .accept_calendar_proposal(read, edits, later())
                .unwrap();
            for _ in 0..saves {
                let own = store.set_student_calendar(COURSE, Some(&calendar), later());
                assert!(own.unwrap().is_some());
            }
            outline(&store, &format!("{DATES}{more}{off}"));
            assert!(after_a_sync(&store, &course).is_empty(), "{saves}");
            // Without the words of the week, the student is asked.
            outline(&store, &format!("{DATES}{off}"));
            assert_eq!(after_a_sync(&store, &course).len(), 1, "{saves}");
        }
    }

    /// An AI read the reading week and counted on after it. A schedule that gives the week a
    /// number is news, on a page or in the outline itself, and the same days without one aren't.
    #[test]
    fn other_week_numbers_than_an_ai_read_are_news() {
        let words = "We don't meet in the last full week of October.\n";
        let week = "Reading week: October 26-30, 2026 (no classes).\n";
        let dated = "Week 7 (October 19, 2026): Cells\nWeek 8 (October 26, 2026): Reading week\n\
                     Week 9 (November 2, 2026): Genes\n";
        let named = "Week 7: Cells\nWeek 8: Reading week\nWeek 9: Genes\n";
        let without_8 = undated((1..=13).filter(|week| *week != 8));
        for in_outline in [false, true] {
            for (table, news) in [
                ("", false),
                (&undated(7..=9)[..], false),
                (&undated([3, 6, 11]), false),
                (named, true),
                (&without_8, true),
                (dated, true),
            ] {
                let (store, course) = demo();
                outline(&store, &format!("{BARE}{words}"));
                let found = after_a_sync(&store, &course).remove(0);
                dismiss(&store, found.id);
                let read = read_by_ai_with_a_week(&store, &found, words.trim());
                let current = accept(&store, read);
                if in_outline {
                    outline(&store, &format!("{BARE}{words}{week}{table}"));
                } else {
                    let (kind, title) = (MaterialKind::Page, "Course schedule");
                    let text = format!("{week}{table}");
                    put(&store, "page/plan", kind, title, &text, "2026-09-18");
                }
                let asked = after_a_sync(&store, &course);
                let mut others = asked.iter().map(|row| &row.calendar);
                let other = others.any(|other| !other.same_dates(&current.calendar));
                assert_eq!(other, news, "{in_outline}: {table}");
                assert_eq!(after_a_sync(&store, &course), asked);
            }
        }
    }

    /// A page gives the days, and the outline's schedule counts the reading week. Once it doesn't
    /// any more, the student is asked, also when the dates were an AI's and are now their own.
    #[test]
    fn a_schedule_that_goes_back_to_the_usual_numbers_is_news() {
        let week = "Reading week: October 26-30, 2026 (no classes).\n";
        for own in [false, true] {
            let (store, course) = demo();
            let (kind, title) = (MaterialKind::Page, "Course schedule");
            let days = format!("{BARE}{week}");
            put(&store, "page/plan", kind, title, &days, "2026-09-01");
            outline(
                &store,
                "Week 7: Cells\nWeek 8: Reading week\nWeek 9: Genes\n",
            );
            let found = after_a_sync(&store, &course).remove(0);
            assert!(found.calendar.breaks[0].numbered);
            let read = read_by_ai(&store, &found, found.calendar.clone());
            let row = accept(&store, read);
            if own {
                let calendar = Some(&row.calendar);
                store
                    .set_student_calendar(COURSE, calendar, later())
                    .unwrap();
            }
            assert!(after_a_sync(&store, &course).is_empty());
            outline(
                &store,
                "Week 7 (October 19, 2026): Cells\nWeek 8 (November 2, 2026): Genes\n",
            );
            let asked = after_a_sync(&store, &course).remove(0);
            assert!(!asked.calendar.breaks[0].numbered, "{own}");
        }
    }

    /// The outline has had a schedule that numbers the reading week all along, and an AI counted
    /// on after it: once the student has accepted that, another material with the days isn't news.
    #[test]
    fn a_number_that_the_student_has_decided_about_isnt_asked_again() {
        let words = "We don't meet in the last full week of October.\n";
        let week = "Reading week: October 26-30, 2026 (no classes).";
        let named = "Week 7: Cells\nWeek 8: Reading week\nWeek 9: Genes\n";
        let (store, course) = demo();
        outline(&store, &format!("{BARE}{words}{week}\n{named}"));
        let page = |text: &str| {
            let (kind, title) = (MaterialKind::Page, "Course schedule");
            put(&store, "page/plan", kind, title, text, "2026-09-03");
        };
        page("This week: basics.");
        announce(&store, "2", &format!("Hello! {week}"), "2026-09-03");
        let found = after_a_sync(&store, &course).remove(0);
        assert_eq!(found.manifest.len(), 3);
        assert!(found.calendar.breaks[0].numbered);
        // (It goes when the next proposal is made.)
        let long_ago = later() - TimeDelta::days(31);
        store.dismiss_calendar_proposal(found.id, long_ago).unwrap();
        let mut calendar = found.calendar.clone();
        calendar.breaks[0].numbered = false;
        let mut dates = found.dates.clone();
        for date in dates.iter_mut().filter(|d| d.kind == DateKind::BreakSpan) {
            date.numbered = Some(false);
        }
        let read = read_by_ai(&store, &CalendarRow { dates, ..found }, calendar);
        accept(&store, read);
        assert!(after_a_sync(&store, &course).is_empty());
        announce(&store, "1", week, "2026-09-04");
        assert!(after_a_sync(&store, &course).is_empty());
        page("This week: cells.");
        assert!(after_a_sync(&store, &course).is_empty());
        announce(&store, "2", &format!("Hello all! {week}"), "2026-09-03");
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The student saved the form of a proposal whose words were gone, so it quotes nothing, and
    /// nobody knows which of its materials gave the dates: a change of any of them counts.
    #[test]
    fn dates_without_quotes_are_asked_about_after_any_change() {
        let (store, course) = demo();
        let page = |text: &str| {
            let (kind, title) = (MaterialKind::Page, "Course schedule");
            put(&store, "page/plan", kind, title, text, "2026-09-03");
        };
        page("This week: basics.");
        let row = after_a_sync(&store, &course).remove(0);
        let edited = Some((corrected_to("2026-09-10", &row), Vec::new()));
        let accepted = store.accept_calendar_proposal(row.id, edited, later());
        assert!(accepted.unwrap().dates.is_empty());
        assert!(after_a_sync(&store, &course).is_empty());
        page("This week: cells.");
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// A list of the weeks with a test says nothing about the reading week's number: added to
    /// the outline it changes none, and it keeps no exam day from a waiting proposal.
    #[test]
    fn a_list_of_some_weeks_changes_no_week_numbers() {
        let week = "Reading week: October 26-30, 2026 (no classes).\n";
        let tests = "Week 3: Quiz 1\nWeek 6: Quiz 2\nWeek 11: Quiz 3\n";
        for accepted in [false, true] {
            let (store, course) = demo();
            outline(&store, &format!("{BARE}{week}"));
            let row = after_a_sync(&store, &course).remove(0);
            assert!(!row.calendar.breaks[0].numbered);
            if accepted {
                accept(&store, row.id);
            }
            outline(&store, &format!("{BARE}{week}{tests}"));
            let mut left = after_a_sync(&store, &course);
            if accepted {
                assert!(left.is_empty());
                continue;
            }
            assert_eq!(left.remove(0).calendar, row.calendar);
            let exam = "Final exam: December 15, 2026.";
            announce(&store, "1", &format!("{tests}{exam}"), "2026-09-04");
            let left = after_a_sync(&store, &course).remove(0);
            assert_eq!(left.calendar.final_exam_on, Some(date("2026-12-15")));
            assert_eq!(left.calendar.breaks, row.calendar.breaks);
        }
    }

    /// The student added the reading week, with a number of its own. An announcement that the
    /// proposal read, and that gave no date, is deleted, and a new one says the days of that week
    /// without a number: the proposal told none, so nothing that it said is gone.
    #[test]
    fn a_number_that_only_the_student_gave_isnt_asked_again() {
        let (store, course) = demo();
        outline(&store, BARE);
        announce(
            &store,
            "1",
            "The midterm covers weeks 1 to 5.",
            "2026-09-02",
        );
        let row = after_a_sync(&store, &course).remove(0);
        assert_eq!(row.manifest.len(), 2);
        let mut calendar = row.calendar.clone();
        calendar.breaks.push(CalendarBreak {
            span: DateSpan {
                start: date("2026-10-26"),
                end: date("2026-10-30"),
            },
            kind: BreakKind::ReadingWeek,
            label: "Reading week".into(),
            numbered: true,
        });
        let edits = Some((calendar, row.dates.clone()));
        store
            .accept_calendar_proposal(row.id, edits, later())
            .unwrap();
        assert!(after_a_sync(&store, &course).is_empty());
        remove(&store, "announcement/1");
        let week = "Reading week: October 26-30, 2026 (no classes).";
        announce(&store, "2", week, "2026-09-04");
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The schedule numbers the reading week as the student's dates do, with the first class they
    /// corrected, and not as the scan's would: an announcement of its days asks nothing.
    #[test]
    fn a_schedule_that_fits_the_corrected_dates_is_no_news() {
        let rows = undated(1..=13).replace("Week 7: Part 7", "Week 7: Reading week");
        for (first, news) in [("2026-09-14", false), ("2026-09-08", true)] {
            let (store, course) = demo();
            outline(&store, &format!("{BARE}{rows}"));
            let row = after_a_sync(&store, &course).remove(0);
            let mut calendar = corrected_to(first, &row);
            calendar.breaks.push(CalendarBreak {
                span: DateSpan {
                    start: date("2026-10-26"),
                    end: date("2026-10-30"),
                },
                kind: BreakKind::ReadingWeek,
                label: "Reading week".into(),
                numbered: true,
            });
            let edits = Some((calendar, row.dates.clone()));
            store
                .accept_calendar_proposal(row.id, edits, later())
                .unwrap();
            assert!(after_a_sync(&store, &course).is_empty());
            let week = "Reading week: October 26-30, 2026 (no classes).";
            announce(&store, "1", week, "2026-09-04");
            let asked = !after_a_sync(&store, &course).is_empty();
            assert_eq!(asked, news, "{first}");
        }
    }

    /// The announcement that gave the reading week isn't read any more, and a page with a
    /// schedule gives that week a number: that is news, next to dates in force and to a proposal.
    #[test]
    fn a_schedule_is_news_also_while_the_announcement_of_the_week_isnt_read() {
        let week = "Reading week: October 26-30, 2026 (no classes).\n";
        let named = "Week 7: Cells\nWeek 8: Reading week\nWeek 9: Genes\n";
        let dated = "Week 7 (October 19, 2026): Cells\nWeek 8 (October 26, 2026): Reading week\n\
                     Week 9 (November 2, 2026): Genes\n";
        for accepted in [false, true] {
            for (table, news) in [("", false), (named, true), (dated, true)] {
                for by_sync in [false, true] {
                    let (store, course) = demo();
                    outline(&store, BARE);
                    announce(&store, "1", week, "2026-09-02");
                    let row = after_a_sync(&store, &course).remove(0);
                    assert!(!row.calendar.breaks[0].numbered);
                    if accepted {
                        accept(&store, row.id);
                    }
                    two_take_its_place(&store, &course);
                    let (kind, title) = (MaterialKind::Page, "Course schedule");
                    let text = format!("{week}{table}");
                    put(&store, "page/plan", kind, title, &text, "2026-09-18");
                    let found = if by_sync {
                        after_a_sync(&store, &course).pop().map(|row| row.calendar)
                    } else {
                        own_scan(&store, &course).map(|row| row.calendar)
                    };
                    let numbered = found.map(|calendar| calendar.breaks[0].numbered);
                    let expected = if news {
                        Some(true)
                    } else {
                        (!accepted).then_some(false)
                    };
                    assert_eq!(numbered, expected, "{accepted} {by_sync}: {table}");
                }
            }
        }
    }

    /// A page gives the fall's last class, which the student had typed. The number that the
    /// winter would usually go on with isn't one that the page says.
    #[test]
    fn the_end_of_the_first_half_confirms_a_second_one_that_starts_again() {
        let (store, course) = demo();
        let winter = "Winter classes begin Monday, January 11, 2027.\n";
        outline(&store, &format!("{YEAR}{winter}"));
        let row = after_a_sync(&store, &course).remove(0);
        let mut calendar = row.calendar.clone();
        assert_eq!(calendar.segments.len(), 2);
        assert_eq!(calendar.segments[1].first_week_number, 1);
        accept(&store, row.id);
        calendar.segments[0].last_class = Some(date("2026-12-08"));
        let own = store.set_student_calendar(COURSE, Some(&calendar), later());
        assert!(own.unwrap().is_some());
        let (kind, title) = (MaterialKind::Page, "Course schedule");
        let last = "The last day of classes is Tuesday, December 8, 2026.\n";
        for (table, news) in [("", false), ("Week 15 (January 11, 2027): Genes\n", true)] {
            let text = format!("{last}{table}");
            put(&store, "page/plan", kind, title, &text, "2026-09-18");
            let inputs_of = store.calendar_signals(COURSE).unwrap();
            let inputs = reading_inputs(&store, &course, at(), &inputs_of).unwrap();
            let found = inputs.scan(None).unwrap();
            assert_eq!(
                found.calendar.segments[0].last_class,
                Some(date("2026-12-08"))
            );
            assert_eq!(found.calendar.segments[1].first_week_number, 15);
            let asked = !after_a_sync(&store, &course).is_empty();
            assert_eq!(asked, news, "{table}");
        }
    }

    /// The student answered a question by saving the dates of one answer. A changed outline that
    /// gives the same two days asks it no more.
    #[test]
    fn a_question_that_the_saved_dates_answered_isnt_asked_again() {
        let week = |days| format!("Reading week: {days}, 2026 (no classes).\n");
        let both = format!("{DATES}{}{}", week("October 26-30"), week("November 2-6"));
        for accepted in [false, true] {
            let (store, course) = demo();
            outline(&store, &both);
            let row = after_a_sync(&store, &course).remove(0);
            assert!(!row.checks.conflicts.is_empty() || !row.dates.is_empty());
            if accepted {
                accept(&store, row.id);
            }
            let own = store.set_student_calendar(COURSE, Some(&row.calendar), later());
            assert!(own.unwrap().is_some());
            assert!(store.calendar_proposals(COURSE).unwrap().is_empty());
            assert!(after_a_sync(&store, &course).is_empty());
            outline(&store, &format!("{both}Office hours move to Thursdays."));
            assert!(after_a_sync(&store, &course).is_empty(), "{accepted}");
            // A third week is another question.
            outline(&store, &format!("{both}{}", week("November 9-13")));
            assert_eq!(after_a_sync(&store, &course).len(), 1, "{accepted}");
        }
    }

    /// A class in the student's calendar is another day to choose from, without words of a
    /// material. It asks nothing next to the dates in force, also when the outline has changed.
    #[test]
    fn a_class_in_the_calendar_asks_nothing_next_to_the_dates_in_force() {
        let (store, course) = demo();
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        class_on(&store, "2026-08-25");
        outline(&store, &format!("{DATES}Office hours move to Thursdays."));
        assert!(after_a_sync(&store, &course).is_empty());
    }

    /// The AI's calendar comes from an outline that was replaced by another file. The days are the
    /// same, and the new one counts the weeks in another way.
    #[test]
    fn week_numbers_of_an_outline_uploaded_again_are_news() {
        let week = "Reading week: October 26-30, 2026 (no classes).\n";
        let table = "Week 7 (October 19, 2026): Cells\n\
                     Week 8 (October 26, 2026): Reading week\n\
                     Week 9 (November 2, 2026): Genes\n";
        let zero = "Week 0 (September 8, 2026): Welcome\n";
        for (before, more, news) in [
            (format!("{BARE}{week}"), table, true),
            (BARE.to_owned(), zero, true),
            (BARE.to_owned(), "Office hours are on Thursdays.\n", false),
        ] {
            let (store, course) = demo();
            outline(&store, &before);
            let row = after_a_sync(&store, &course).remove(0);
            let read = read_by_ai(&store, &row, row.calendar.clone());
            let current = accept(&store, read);
            assert!(after_a_sync(&store, &course).is_empty());
            remove(&store, OUTLINE);
            let (kind, title) = (MaterialKind::File, "Course outline (1).pdf");
            let text = format!("{before}{more}");
            put(&store, "file/again", kind, title, &text, "2026-09-18");
            // (The same dates get the words that are there now.)
            let asked = after_a_sync(&store, &course).remove(0);
            assert_eq!(
                asked.calendar.same_dates(&current.calendar),
                !news,
                "{more}"
            );
            accept(&store, asked.id);
            assert!(after_a_sync(&store, &course).is_empty(), "{more}");
        }
    }

    /// A row of a later schedule on a single day off counts no other week.
    #[test]
    fn a_day_off_with_a_row_of_its_own_is_no_news() {
        let day_off = format!("{BARE}Thanksgiving (no class): October 12, 2026\n");
        let table = "Week 2 (September 14, 2026): Basics\n\
                     Week 6 (October 12, 2026): Cells\n";
        for state in ["accepted", "corrected", "dismissed"] {
            let (store, course) = demo();
            outline(&store, &day_off);
            announce(
                &store,
                "1",
                "The midterm covers weeks 1 to 5.",
                "2026-09-02",
            );
            let row = after_a_sync(&store, &course).remove(0);
            assert!(!row.calendar.breaks[0].numbered);
            match state {
                "accepted" => drop(accept(&store, row.id)),
                "corrected" => drop(correct(&store, &row, row.id, "2026-09-10")),
                _ => dismiss(&store, row.id),
            }
            let (kind, title) = (MaterialKind::Page, "Course schedule");
            put(&store, "page/plan", kind, title, table, "2026-09-18");
            assert!(after_a_sync(&store, &course).is_empty(), "{state}");
            // Nor once something else that the proposal read is gone.
            remove(&store, "announcement/1");
            assert!(after_a_sync(&store, &course).is_empty(), "{state}");
            // Nor in a changed outline, next to the same dates.
            if state == "accepted" {
                outline(&store, &format!("{day_off}{table}"));
                assert!(after_a_sync(&store, &course).is_empty());
            }
        }
    }

    /// The scan and the AI read the same wrong day: correcting one answers the other.
    #[test]
    fn correcting_one_reading_answers_the_other() {
        let (store, course) = demo();
        let found = after_a_sync(&store, &course).remove(0);
        let read = read_by_ai(&store, &found, found.calendar.clone());
        let edited = Some((corrected_to("2026-09-10", &found), found.dates.clone()));
        store
            .accept_calendar_proposal(read, edited, later())
            .unwrap();
        assert!(store.calendar_proposals(COURSE).unwrap().is_empty());
        assert!(after_a_sync(&store, &course).is_empty());

        // Also when the outline has changed since the AI read it, with the scan's first card
        // still waiting or dismissed.
        for dismissed in [false, true] {
            let (store, course) = demo();
            let found = after_a_sync(&store, &course).remove(0);
            let read = read_by_ai(&store, &found, found.calendar.clone());
            if dismissed {
                dismiss(&store, found.id);
            }
            outline(&store, &format!("{DATES}Office hours move to Thursdays."));
            assert_eq!(after_a_sync(&store, &course).len(), 2);
            correct(&store, &found, read, "2026-09-10");
            assert!(store.calendar_proposals(COURSE).unwrap().is_empty());
            assert!(after_a_sync(&store, &course).is_empty());
        }

        // But not one that had gone before: the outline is back to its dates since.
        let (store, course) = demo();
        let found = after_a_sync(&store, &course).remove(0);
        accept(&store, found.id);
        let week = "Reading week: October 26-30, 2026 (no classes).";
        let changed = format!("{DATES}{week}");
        outline(&store, &changed);
        let news = after_a_sync(&store, &course).remove(0);
        accept(&store, news.id);
        let mut read = found.clone();
        read.manifest[0].content_hash = Some(changed);
        let read = read_by_ai(&store, &read, corrected_to("2026-09-10", &found));
        accept(&store, read);
        assert!(after_a_sync(&store, &course).is_empty());
        outline(&store, DATES);
        assert_eq!(
            first_class(&after_a_sync(&store, &course)[0]),
            date("2026-09-08")
        );
    }

    /// What an announcement says is asked about whenever in the term it is posted.
    #[test]
    fn an_announcement_is_read_after_the_first_class_as_before_it() {
        use DateKind::{BreakSpan, FinalExam, FirstClass, LastClass};
        let says = [
            ("The last class is on December 4.", LastClass, "2026-12-04"),
            (
                "Our last class is on Friday, December 4.",
                LastClass,
                "2026-12-04",
            ),
            (
                "The last day of classes is Friday, December 4, 2026.",
                LastClass,
                "2026-12-04",
            ),
            ("Classes end on December 4, 2026.", LastClass, "2026-12-04"),
            (
                "Correction: the last class is December 10.",
                LastClass,
                "2026-12-10",
            ),
            (
                "Dernier cours : vendredi 4 décembre 2026.",
                LastClass,
                "2026-12-04",
            ),
            // (No calendar word that the list of readings looks for.)
            (
                "Le cours se termine le vendredi 4 décembre 2026.",
                LastClass,
                "2026-12-04",
            ),
            (
                "Reading week: October 26-30, 2026 (no classes).",
                BreakSpan,
                "2026-10-26",
            ),
            (
                "Reading week is November 9-13, no classes.",
                BreakSpan,
                "2026-11-09",
            ),
            (
                "No class during reading week (October 26 to October 30).",
                BreakSpan,
                "2026-10-26",
            ),
            (
                "Classes begin Thursday, September 10, 2026.",
                FirstClass,
                "2026-09-10",
            ),
            (
                "The first class is on September 10.",
                FirstClass,
                "2026-09-10",
            ),
            ("Final exam: December 14, 2026.", FinalExam, "2026-12-14"),
            (
                "The final exam is on December 16 at 9 am.",
                FinalExam,
                "2026-12-16",
            ),
            ("期末考试：2026年12月14日。", FinalExam, "2026-12-14"),
        ];
        for (text, kind, day) in says {
            for posted in ["2026-09-05", "2026-09-16"] {
                let (store, course) = demo();
                announce(&store, "1", "Welcome to the course.", "2026-09-01");
                announce(&store, "2", "The room is on the map.", "2026-09-04");
                accept(&store, after_a_sync(&store, &course)[0].id);
                announce(&store, "3", text, posted);
                let found = own_scan(&store, &course)
                    .map(|row| row.dates)
                    .unwrap_or_default();
                let days = found
                    .iter()
                    .filter(|date| date.kind == kind)
                    .flat_map(|date| {
                        let others = date.alternatives.iter().map(|other| other.date);
                        others.chain([date.date])
                    });
                let days: Vec<NaiveDate> = days.collect();
                assert!(days.contains(&date(day)), "{posted}: {text} {days:?}");
            }
        }
    }

    /// The student doesn't answer for weeks, and a note comes every week: the card keeps its dates,
    /// its quote and its number. Once they are in force, the next notes ask nothing either.
    #[test]
    fn a_card_keeps_its_announcement_while_others_come_every_week() {
        let (store, course) = demo();
        let moved = "The last day of classes is now Friday, December 4, 2026.";
        announce(&store, "1", moved, "2026-09-02");
        let row = after_a_sync(&store, &course).remove(0);
        let quotes = |row: &CalendarRow| {
            let ids = quoted_materials(&row.dates, &row.checks.conflicts);
            ids.contains(material("announcement/1").as_str())
        };
        assert!(quotes(&row));
        let notes = [
            ("2", "Welcome to the course.", "2026-09-07"),
            (
                "3",
                "Assignment 1 is due on September 25, see the schedule.",
                "2026-09-14",
            ),
            (
                "4",
                "The slides of week 2 (September 15) are online.",
                "2026-09-18",
            ),
            ("5", "The room has changed.", "2026-09-21"),
        ];
        for (id, text, day) in notes {
            announce(&store, id, text, day);
            let waits = after_a_sync(&store, &course);
            assert_eq!(waits.len(), 1, "{id}");
            assert_eq!((waits[0].id, &waits[0].dates), (row.id, &row.dates), "{id}");
            assert!(quotes(&waits[0]), "{id}");
            assert_eq!(own_scan(&store, &course).unwrap().id, row.id);
        }
        // One repeats the outline's date: the card shows both days, however many come after it.
        let again = "The last day of classes is Tuesday, December 8, 2026.";
        announce(&store, "6", again, "2026-09-21");
        let both = after_a_sync(&store, &course).remove(0);
        for (n, (_, text, day)) in notes.iter().enumerate() {
            announce(&store, &format!("{}", 7 + n), text, day);
            let waits = after_a_sync(&store, &course);
            assert_eq!((waits[0].id, &waits[0].dates), (both.id, &both.dates));
            assert!(announcements_read(&store, &course).contains(&material("announcement/1")));
            let last = both
                .dates
                .iter()
                .find(|d| d.kind == DateKind::LastClass)
                .unwrap();
            assert_eq!(
                (last.date, last.alternatives.len()),
                (date("2026-12-08"), 1)
            );
        }
        accept(&store, both.id);
        for (n, (_, text, day)) in notes.iter().enumerate() {
            announce(&store, &format!("{}", 11 + n), text, day);
            assert!(after_a_sync(&store, &course).is_empty(), "{text}");
            assert_eq!(own_scan(&store, &course), None);
            assert!(announcements_read(&store, &course).contains(&material("announcement/1")));
        }
        // Once its words are gone, or the student doesn't want it read, that is asked about.
        tick(&store, "announcement/1", false);
        let left = own_scan(&store, &course).unwrap();
        assert!(!left.dates.iter().any(|d| d.date == date("2026-12-04")));
    }

    /// The announcements that a scan reads.
    fn announcements_read(store: &Store, course: &Course) -> Vec<String> {
        let signals = store.calendar_signals(COURSE).unwrap();
        let inputs = reading_inputs(store, course, at(), &signals).unwrap();
        let mut ids: Vec<String> = inputs.sources.into_keys().collect();
        ids.retain(|id| id.contains("/announcement/"));
        ids.sort();
        ids
    }

    /// Every day of a card, also the ones to choose from.
    fn days_told(row: &CalendarRow) -> BTreeSet<NaiveDate> {
        let dates = row.dates.iter().flat_map(|d| {
            let others = d.alternatives.iter().map(|other| other.date);
            others.chain([d.date])
        });
        let options = row.checks.conflicts.iter().flat_map(|c| &c.options);
        dates.chain(options.map(|option| option.date)).collect()
    }

    fn reads_note(store: &Store, course: &Course, id: &str) -> bool {
        let id = material(&format!("announcement/{id}"));
        announcements_read(store, course).contains(&id)
    }

    /// However many documents a course has, its newest announcement is read, and a card doesn't
    /// change until something is new.
    #[test]
    fn a_card_stays_the_same_until_something_is_new() {
        let posts = [
            (
                "1",
                "Classes begin Thursday, September 10, 2026.",
                "2026-09-02",
            ),
            (
                "2",
                "The last day of classes is now Friday, December 4, 2026.",
                "2026-09-04",
            ),
            (
                "3",
                "Reading week: October 26-30, 2026 (no classes).",
                "2026-09-17",
            ),
        ];
        let titles = [
            "Course schedule.pdf",
            "Course information.pdf",
            "Module guide.pdf",
        ];
        // (The outline is one more.)
        for further in 0..=titles.len() {
            let (store, course) = demo();
            for title in &titles[..further] {
                let id = format!("file/{title}");
                put(
                    &store,
                    &id,
                    MaterialKind::File,
                    title,
                    "Bring your books.",
                    "2026-09-01",
                );
            }
            for (id, text, day) in posts {
                announce(&store, id, text, day);
            }
            let first = after_a_sync(&store, &course).remove(0);
            let days = ["2026-09-10", "2026-12-04", "2026-10-26"].map(date);
            assert!(
                days.iter()
                    .all(|day| first.dates.iter().any(|d| d.date == *day))
            );
            for _ in 0..3 {
                let again = after_a_sync(&store, &course);
                assert_eq!(again, std::slice::from_ref(&first), "{further}");
            }
            accept(&store, first.id);
            assert!(after_a_sync(&store, &course).is_empty(), "{further}");
            assert_eq!(announcements_read(&store, &course).len(), posts.len());
        }
    }

    /// A note without a date that the scan finds gets a place only if one is free, and then the same
    /// before and after a card quotes another.
    #[test]
    fn a_weekly_note_takes_no_place_from_a_date_of_the_course() {
        let (store, course) = demo();
        let posts = [
            ("1", "Welcome to the course.", "2026-09-02"),
            ("2", "The room is on the map.", "2026-09-05"),
            (
                "4",
                "Week 4: Rivers and lakes of the north\nMy office hours move to September 30.",
                "2026-09-28",
            ),
            // No calendar word.
            ("5", "The library closes early on October 9.", "2026-09-29"),
            // An AI may read when that is; the scan doesn't.
            ("6", "There is no class in Week 8.", "2026-09-30"),
        ];
        for (id, text, day) in posts {
            announce(&store, id, text, day);
        }
        let read = |expected: &[&str]| {
            let expected = expected
                .iter()
                .map(|id| material(&format!("announcement/{id}")));
            assert_eq!(
                announcements_read(&store, &course),
                expected.collect::<Vec<_>>()
            );
        };
        read(&["1", "2", "6"]);
        remove(&store, "announcement/6");
        read(&["1", "2", "4"]);
        announce(
            &store,
            "3",
            "The last class is on December 4.",
            "2026-09-16",
        );
        read(&["1", "2", "3", "4"]);
        let row = after_a_sync(&store, &course).remove(0);
        assert!(row.dates.iter().any(|d| d.date == date("2026-12-04")));
        read(&["1", "2", "3", "4"]);
        let waits = after_a_sync(&store, &course);
        assert_eq!(waits.len(), 1);
        assert_eq!((waits[0].id, &waits[0].dates), (row.id, &row.dates));
        let week = "Reading week: October 26-30, 2026 (no classes).";
        announce(&store, "0", week, "2026-09-15");
        read(&["0", "1", "2", "3"]);
    }

    /// After an answer, places go to announcements that weren't read before. What an older one
    /// says of a day that the student has decided about is no news; a newer one still is.
    #[test]
    fn an_older_note_that_gets_a_place_says_no_day_again() {
        let (store, course) = demo();
        let last = "The last class is on December 4.";
        for (id, text, day) in [
            ("1", "See the outline for the schedule.", "2026-08-31"),
            (
                "2",
                "The last day of classes is Friday, December 4, 2026.",
                "2026-09-10",
            ),
            ("3", last, "2026-09-14"),
            ("4", "Our last class is December 10.", "2026-10-06"),
        ] {
            announce(&store, id, text, day);
        }
        let row = after_a_sync(&store, &course).remove(0);
        assert!(!reads_note(&store, &course, "3"));
        let calendar = accept(&store, row.id).calendar;
        assert_eq!(calendar.segments[0].last_class, Some(date("2026-12-10")));
        assert!(after_a_sync(&store, &course).is_empty());
        assert!(reads_note(&store, &course, "3"));
        assert!(own_scan(&store, &course).is_none());
        announce(&store, "5", last, "2026-10-07");
        let row = after_a_sync(&store, &course).remove(0);
        dismiss(&store, row.id);
        assert!(after_a_sync(&store, &course).is_empty());
        // An older one that has another text since says something new.
        announce(
            &store,
            "2",
            "Corrected: our last class is December 8.",
            "2026-09-10",
        );
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// It says something new if its text has changed since the answer, also when it wasn't read for
    /// the card. And nothing new while its text is the same, also when the newer one is gone.
    #[test]
    fn an_announcement_without_a_place_counts_with_the_text_it_had() {
        let outline = "The last day of classes is Tuesday, December 8, 2026.";
        for (text, edited, cards) in [
            (outline, "The last class is on December 8.", 1),
            (outline, outline, 0),
            (
                "Welcome to the labs.",
                "The last class is on December 8.",
                1,
            ),
        ] {
            let (store, course) = demo();
            announce(
                &store,
                "1",
                "See the outline for the schedule.",
                "2026-09-01",
            );
            announce(&store, "2", "Please fill in the survey.", "2026-09-04");
            announce(&store, "3", text, "2026-09-14");
            announce(&store, "4", "Our last class is December 10.", "2026-10-06");
            let row = after_a_sync(&store, &course).remove(0);
            assert!(!reads_note(&store, &course, "3"), "{text}");
            let told = days_told(&row);
            assert!(told.contains(&date("2026-12-08")) && told.contains(&date("2026-12-10")));
            dismiss(&store, row.id);
            assert!(after_a_sync(&store, &course).is_empty());
            announce(&store, "3", edited, "2026-09-14");
            remove(&store, "announcement/4");
            let asked = after_a_sync(&store, &course).len();
            assert!(reads_note(&store, &course, "3"));
            assert_eq!(asked, cards, "{text} -> {edited}");
        }
    }

    /// A teacher who goes back to the first text says that day again: the student has answered
    /// about another one since.
    #[test]
    fn an_announcement_that_goes_back_to_its_first_text_is_news() {
        let (store, course) = demo();
        let (tenth, eighth) = (
            "Our last class is December 10.",
            "Our last class is December 8.",
        );
        announce(&store, "1", tenth, "2026-10-06");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        announce(&store, "1", eighth, "2026-10-06");
        let row = after_a_sync(&store, &course).remove(0);
        assert!(!days_told(&row).contains(&date("2026-12-10")));
        accept(&store, row.id);
        announce(&store, "1", tenth, "2026-10-06");
        let row = after_a_sync(&store, &course).remove(0);
        assert!(days_told(&row).contains(&date("2026-12-10")));
    }

    /// A card that was dismissed before an announcement came answers nothing about it, whatever
    /// was accepted in between and undone.
    #[test]
    fn an_undone_calendar_is_asked_about_though_an_older_card_was_dismissed() {
        let (store, course) = demo();
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        announce(&store, "1", "Our last class is December 10.", "2026-10-06");
        let row = after_a_sync(&store, &course).remove(0);
        accept(&store, row.id);
        store.set_student_calendar(COURSE, None, later()).unwrap();
        assert!(own_scan(&store, &course).is_some());
        let row = after_a_sync(&store, &course).remove(0);
        assert!(days_told(&row).contains(&date("2026-12-10")));
    }

    /// The student's own scan tells what is left of the dates in force, though they have dismissed
    /// a card before.
    #[test]
    fn an_own_scan_tells_what_is_left_after_an_older_card_was_dismissed() {
        let (store, course) = demo();
        dismiss(&store, after_a_sync(&store, &course).remove(0).id);
        announce(&store, "1", "Our last class is December 10.", "2026-10-06");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        let week = "Reading week: October 12-16, 2026 (no classes).";
        announce(&store, "2", week, "2026-10-07");
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        assert!(own_scan(&store, &course).is_none());
        remove(&store, "announcement/2");
        assert!(own_scan(&store, &course).is_some());
    }

    /// Two cards: the first told December 10, which note 1 says. That one had no place in the
    /// second, and has one again after the answer. `undone`: so is the calendar of the first, and
    /// the second is dismissed.
    fn with_a_note_that_is_read_again(undone: bool) -> (Store, Course) {
        let (store, course) = demo();
        let (tuesday, friday) = (
            "The last day of classes is Tuesday, December 8, 2026.",
            "The last day of classes is Friday, December 4, 2026.",
        );
        let first = [
            ("1", "Our last class is December 10.", "2026-09-02"),
            ("2", tuesday, "2026-09-17"),
            ("3", friday, "2026-09-25"),
            ("4", tuesday, "2026-10-12"),
        ];
        for (id, text, day) in first {
            announce(&store, id, text, day);
            after_a_sync(&store, &course);
        }
        accept(&store, after_a_sync(&store, &course).remove(0).id);
        let again = "The last class is on December 4.";
        announce(&store, "5", again, "2026-10-19");
        let row = after_a_sync(&store, &course).remove(0);
        let first_note = material("announcement/1");
        assert!(row.manifest.iter().all(|e| e.material_id != first_note));
        let (last, other) = (date("2026-12-04"), date("2026-12-10"));
        assert_eq!(row.calendar.segments[0].last_class, Some(last));
        assert!(!days_told(&row).contains(&other), "{:?}", row.dates);
        if undone {
            store.set_student_calendar(COURSE, None, later()).unwrap();
            dismiss(&store, row.id);
        } else {
            accept(&store, row.id);
            assert!(after_a_sync(&store, &course).is_empty());
        }
        assert!(reads_note(&store, &course, "1"));
        (store, course)
    }

    /// The same for a day that an earlier card told, and not the one in force.
    #[test]
    fn a_note_of_an_earlier_answer_that_is_read_again_is_no_news() {
        let (store, course) = with_a_note_that_is_read_again(false);
        assert!(after_a_sync(&store, &course).is_empty());
        // A new note that says it is news, also in the same words.
        announce(&store, "6", "Our last class is December 10.", "2026-10-20");
        assert_eq!(after_a_sync(&store, &course).len(), 1);
    }

    /// The student's own scan says it, and so does a sync once the calendar they accepted is
    /// undone: then nothing of that answer is left.
    #[test]
    fn a_day_told_before_is_told_where_the_answer_is_gone_or_the_student_asks() {
        let says_it = |row: &CalendarRow| days_told(row).contains(&date("2026-12-10"));
        let (store, course) = with_a_note_that_is_read_again(false);
        assert!(own_scan(&store, &course).is_some());
        assert!(says_it(&after_a_sync(&store, &course)[0]));
        let (store, course) = with_a_note_that_is_read_again(true);
        assert!(says_it(&after_a_sync(&store, &course)[0]));
    }

    /// "There is no class in Week 8" puts the dates in doubt, also when it has lost its place.
    #[test]
    fn a_doubt_stays_while_the_course_has_the_note() {
        let (store, course) = demo();
        for (id, text, day) in [
            (
                "1",
                "Please read the syllabus before the midterm.",
                "2026-09-03",
            ),
            ("2", "The quiz is in week 7.", "2026-09-08"),
            ("3", "There is no class in Week 8.", "2026-09-18"),
            (
                "4",
                "The schedule for the labs starts on September 21.",
                "2026-09-30",
            ),
            ("5", "Final exam: December 16, 2026.", "2026-10-08"),
        ] {
            announce(&store, id, text, day);
        }
        let row = after_a_sync(&store, &course).remove(0);
        assert!(reads_note(&store, &course, "3"));
        let row = accept(&store, row.id);
        assert!(!row.checks.not_shown.is_empty() || row.checks.disagrees_with_notes);
        for _ in 0..2 {
            assert!(after_a_sync(&store, &course).is_empty());
            assert!(!reads_note(&store, &course, "3"));
        }
        // The outline comes again with the same dates: nothing to ask either.
        let outline = material("file/outline");
        let chunks = store.get_chunks(&outline, 0, None).unwrap();
        let text = format!("{}\nBring your books.", chunks[0].text);
        put(
            &store,
            "file/outline",
            MaterialKind::File,
            "outline.pdf",
            &text,
            "2026-09-01",
        );
        assert!(after_a_sync(&store, &course).is_empty());
        // Without it the dates are asked about, though another note of the card has no place now:
        // that one raises no doubt.
        let quiz = "Quiz 3 is in week 5, on October 8.";
        announce(&store, "6", quiz, "2026-10-09");
        remove(&store, "announcement/3");
        let row = after_a_sync(&store, &course).remove(0);
        assert!(row.checks.passing);
        assert!(!["2", "4"].iter().all(|id| reads_note(&store, &course, id)));
    }

    /// A document that loses its place to a better one takes its doubt with it, unless a card
    /// keeps the reading week that it gave.
    #[test]
    fn a_doubt_of_a_document_ends_with_its_place() {
        let numbered = "Week 7 (October 20, 2026): Part 7\nWeek 8 (November 3, 2026): Part 8\n";
        for (rows, week) in [("", ""), (numbered, IN_FORCE[0].0)] {
            let doubt = format!("There is no class in Week 5. {week}");
            a_document_loses_its_place(rows, &doubt, week.is_empty());
        }
    }

    fn a_document_loses_its_place(rows: &str, doubt: &str, ends: bool) {
        let (store, course) = demo();
        if !rows.is_empty() {
            outline(&store, &format!("{BARE}{rows}"));
        }
        let file = |title: &str, text: &str| {
            let id = format!("file/{title}");
            put(&store, &id, MaterialKind::File, title, text, "2026-09-01");
        };
        file("Module guide.pdf", "Bring your books.");
        file("Module guide 2.pdf", "Bring your books.");
        file("Course information.pdf", doubt);
        let row = after_a_sync(&store, &course).remove(0);
        let has_notes = |row: &CalendarRow| {
            let mut read = row.manifest.iter();
            read.any(|entry| entry.material_id == material("file/Course information.pdf"))
        };
        assert!(has_notes(&row), "{:?}", row.manifest);
        assert!(!row.checks.passing);
        accept(&store, row.id);
        assert!(after_a_sync(&store, &course).is_empty());
        file("Course schedule.pdf", "Bring your books.");
        let asked = after_a_sync(&store, &course);
        assert_eq!(!asked.is_empty(), ends, "{doubt}");
        assert!(
            asked
                .iter()
                .all(|row| row.checks.passing && !has_notes(row))
        );
    }

    /// Four documents and four announcements: the list on the screen, the scan and an AI reading
    /// have the same eight. (An estimate counts the tokens of the same context. An AI can also get a
    /// passage with a date from an announcement past the four.)
    #[test]
    fn four_documents_and_four_announcements_are_read() {
        let (store, course) = demo();
        for title in [
            "Course schedule.pdf",
            "Course information.pdf",
            "Module guide.pdf",
        ] {
            let id = format!("file/{title}");
            let text = "Bring your books.";
            put(&store, &id, MaterialKind::File, title, text, "2026-09-01");
        }
        // The last class, said in the second week.
        announce(
            &store,
            "1",
            "The last class is on December 4.",
            "2026-09-14",
        );
        let row = after_a_sync(&store, &course).remove(0);
        assert!(row.dates.iter().any(|d| d.date == date("2026-12-04")));
        let more = [
            ("2", "Reading week: October 26-30, 2026 (no classes)."),
            ("3", "Fall break: November 9-13, 2026 (no classes)."),
        ];
        for (n, (id, text)) in more.into_iter().enumerate() {
            announce(&store, id, text, &format!("2026-09-1{}", 6 + n));
            accept(&store, after_a_sync(&store, &course).remove(0).id);
        }
        announce(&store, "4", "Final exam: December 14, 2026.", "2026-09-19");
        let quoted = store.accepted_calendar(COURSE).unwrap().unwrap();
        let quoted = quoted_materials(&quoted.dates, &quoted.checks.conflicts);
        for id in ["1", "2", "3"] {
            assert!(quoted.contains(material(&format!("announcement/{id}")).as_str()));
        }
        let signals = store.calendar_signals(COURSE).unwrap();
        let listed = sources_of(&store, &course, at()).unwrap();
        let listed = listed.iter().filter(|entry| entry.candidate.included);
        let listed: BTreeSet<String> = listed.map(|e| e.candidate.material_id.clone()).collect();
        let inputs = reading_inputs(&store, &course, at(), &signals).unwrap();
        let scanned: BTreeSet<String> = inputs.sources.keys().cloned().collect();
        let (place, budget) = (
            Destination::OnDevice,
            calendar_budget(Destination::OnDevice),
        );
        let context = calendar_context(&store, COURSE, at(), place, budget, &signals);
        let sent = inputs.sources_by_handle(&store, &context.unwrap()).unwrap();
        let sent: BTreeSet<String> = sent.values().map(|s| s.material_id.clone()).collect();
        assert_eq!(sent, listed);
        assert_eq!(scanned, listed);
        assert_eq!(listed.len(), 8, "{listed:?}");
    }

    /// A stored reading's manifest names each handle's text as the context it was made with did:
    /// the course's outline (one chunk) and two documents of three chunks and two, numbered on
    /// from one to the next.
    #[test]
    fn a_readings_manifest_gives_its_handles_the_texts_of_its_context() {
        let (store, course) = demo();
        let texts = [
            ("Course schedule.pdf", 3, "Classes begin September 8, 2026."),
            (
                "Course information.pdf",
                2,
                "The last class is on December 4, 2026.",
            ),
        ];
        for (title, parts, said) in texts {
            let id = material(&format!("file/{title}"));
            put(
                &store,
                &format!("file/{title}"),
                MaterialKind::File,
                title,
                said,
                "2026-09-01",
            );
            let chunks: Vec<Chunk> = (0..parts)
                .map(|ord| Chunk {
                    material_id: id.clone(),
                    ord,
                    locator: Some(format!("p. {}", ord + 1)),
                    text: format!("{said} Part {} of {title}.", ord + 1),
                })
                .collect();
            store.replace_chunks(&id, &chunks).unwrap();
        }
        let signals = store.calendar_signals(COURSE).unwrap();
        let inputs = reading_inputs(&store, &course, at(), &signals).unwrap();
        let place = Destination::OnDevice;
        let budget = calendar_budget(place);
        let context = calendar_context(&store, COURSE, at(), place, budget, &signals).unwrap();
        let manifest = &context.manifest().materials;
        let parts: Vec<usize> = manifest.iter().map(|m| m.chunk_ords.len()).collect();
        assert_eq!(parts, [1, 3, 2], "{manifest:?}");
        type ByHandle =
            std::collections::HashMap<String, pagelamp_core::calendar::validate::SourceMaterial>;
        let ids = |by_handle: ByHandle| -> BTreeMap<String, String> {
            let ids = by_handle.into_iter();
            ids.map(|(handle, source)| (handle, source.material_id))
                .collect()
        };
        let made = ids(inputs.sources_by_handle(&store, &context).unwrap());
        let stored = ids(inputs.sources_by_manifest(&store, manifest).unwrap());
        assert_eq!(made.len(), 6);
        assert_eq!(stored, made);
    }

    /// The list on the screen, the scan and an AI reading have the same announcements, also one
    /// that only a card's quote keeps among them, and the student's choices hold for each.
    #[test]
    fn every_reader_has_the_same_announcements() {
        let (store, course) = demo();
        announce(
            &store,
            "1",
            "Our last class is on December 4, 2026.",
            "2026-09-02",
        );
        after_a_sync(&store, &course);
        announce(&store, "2", "Welcome to the course.", "2026-09-07");
        announce(&store, "3", "The room has changed.", "2026-09-16");
        announce(
            &store,
            "4",
            "Reading week is October 26-30, no classes.",
            "2026-09-18",
        );
        announce(&store, "5", "Bring your books.", "2026-09-06");
        let read = || -> [Vec<String>; 3] {
            let signals = store.calendar_signals(COURSE).unwrap();
            let listed = sources_of(&store, &course, at()).unwrap();
            let listed = listed.iter().filter(|entry| entry.candidate.included);
            let listed = listed
                .map(|entry| entry.candidate.material_id.clone())
                .collect();
            let scanned = reading_inputs(&store, &course, at(), &signals).unwrap();
            let budget = calendar_budget(Destination::OnDevice);
            let place = Destination::OnDevice;
            let context = calendar_context(&store, COURSE, at(), place, budget, &signals);
            let sent = scanned
                .sources_by_handle(&store, &context.unwrap())
                .unwrap();
            let sent = sent
                .values()
                .map(|source| source.material_id.clone())
                .collect();
            [listed, scanned.sources.keys().cloned().collect(), sent].map(|mut ids: Vec<String>| {
                ids.retain(|id| id.contains("/announcement/"));
                ids.sort();
                ids
            })
        };
        let ids = |of: &[&str]| -> Vec<String> {
            of.iter()
                .map(|id| material(&format!("announcement/{id}")))
                .collect()
        };
        let [listed, scanned, sent] = read();
        assert_eq!(listed, ids(&["1", "2", "4", "5"]));
        assert_eq!((&scanned, &sent), (&listed, &listed));
        let removed = ["1", "4"].map(|id| (material(&format!("announcement/{id}")), false));
        store.set_calendar_sources(COURSE, &removed.into()).unwrap();
        let [listed, scanned, sent] = read();
        assert!(!listed.contains(&material("announcement/1")), "{listed:?}");
        assert!(!listed.contains(&material("announcement/4")), "{listed:?}");
        assert_eq!((&scanned, &sent), (&listed, &listed));
    }

    /// A text that trips the reader costs its own course the proposal, and no other one; nor
    /// does it end the sync the scan runs in.
    #[test]
    fn a_panic_or_an_error_in_one_course_leaves_the_others_alone() {
        let courses = ["a", "panics", "fails", "nothing", "b"];
        let seen = std::cell::RefCell::new(Vec::new());
        let counts = scan_each(&courses, |course| {
            seen.borrow_mut().push(*course);
            match *course {
                "panics" => panic!("a text the reader trips over"),
                "fails" => Err(no_proposal(1)),
                course => Ok(course != "nothing"),
            }
        });
        assert_eq!(counts, (2, 2));
        assert_eq!(*seen.borrow(), courses);
    }
}
