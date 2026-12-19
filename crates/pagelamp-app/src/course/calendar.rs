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
use std::sync::Arc;

use chrono::Utc;
use pagelamp_core::ai::{AiFeature, BlockReason, Destination, ModelErrorKind};
use pagelamp_core::ai_gate::{
    ContextManifest, GateError, GatedContext, assemble, calendar_context, course_block, text_block,
};
use pagelamp_core::calendar::CourseCalendar;
use pagelamp_core::calendar::assemble::{Assembled, CalendarChange, CurrentCalendar, outcome_of};
use pagelamp_core::calendar::candidates::{
    CalendarCandidate, ScoredCandidate, content_key, course_candidates, course_sources,
    dated_part_ids,
};
use pagelamp_core::calendar::extraction::CalendarExtraction;
use pagelamp_core::calendar::proposal::{AcceptedCalendar, CalendarProposal};
use pagelamp_core::calendar::reading::reading_inputs;
use pagelamp_core::model::{
    AiLabel, CalendarOrigin, Course, CourseGroup, CoursePhase, CourseTimeline, Material,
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
use crate::ai::run::RunRequest;
use crate::ai::{
    BackendRef, GenEvent, GenStage, backend_key, calendar_budget, feature_choice, request_shape,
};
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
    /// sends nothing anywhere) and propose what changed. Problems never fail the sync.
    pub(crate) fn scan_after_sync(&self, source_id: &str) {
        let result = (|| -> Result<usize> {
            let store = self.write_store()?;
            let at = AsOf::now_local();
            let mut proposed = 0;
            for course in store.list_courses(true)? {
                if course.source_id == source_id
                    && scan_course(&store, &course, at, true)?.is_some()
                {
                    proposed += 1;
                }
            }
            Ok(proposed)
        })();
        match result {
            Ok(n) => {
                tracing::info!(target: "pagelamp::calendar", "scan after sync: {n} proposal(s)")
            }
            Err(err) => tracing::warn!(
                target: "pagelamp::calendar",
                "scan after sync failed: {:?}",
                err.kind
            ),
        }
    }

    /// The course dates form: `Some` puts the student's own calendar in force (the week
    /// numbering is computed here), `None` clears it and the student's term dates ("Undo").
    /// Either way the course's dates are no longer ones copied from another course.
    pub fn set_course_dates(
        &self,
        course: &str,
        dates: Option<CourseDatesInput>,
    ) -> Result<CourseCalendarView> {
        let store = self.write_store()?;
        let course = store.resolve_course_with(course, true)?;
        let calendar = dates
            .as_ref()
            .map(CourseDatesInput::to_calendar)
            .transpose()?;
        store.in_transaction(|store| {
            store.set_student_calendar(&course.id, calendar.as_ref(), Utc::now())?;
            super::session::forget_copied(store, &course.id)?;
            super::set_dates_confirmed(store, &course.id, calendar.is_some())
        })?;
        self.calendar_view(&store, &course, AsOf::now_local())
    }

    /// "These dates are right": the calendar in force, as it is, becomes the student's own, so
    /// its weeks no longer count as an estimate (`AcceptedCalendar::in_doubt`). One that isn't
    /// in doubt stays as it is; `NotFound` without one.
    pub fn confirm_course_calendar(&self, course: &str) -> Result<CourseCalendarView> {
        let store = self.write_store()?;
        let course = store.resolve_course_with(course, true)?;
        let Some(row) = store.accepted_calendar(&course.id)? else {
            return Err(AppError::new(
                AppErrorKind::NotFound,
                format!("{} has no calendar to confirm.", course.display_name()),
            ));
        };
        if row.in_doubt(&store.calendar_staleness(&row)?) {
            store.in_transaction(|store| {
                store.set_student_calendar(&course.id, Some(&row.calendar), Utc::now())?;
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
        let edited = chosen(&row, edits)?.map(|calendar| (calendar, row.dates.clone()));
        let accepted = store.in_transaction(|store| {
            if own {
                let settled = CalendarChecks {
                    not_shown: Vec::new(),
                    disagrees_with_notes: false,
                    ..row.checks.clone()
                };
                store.set_calendar_checks(proposal_id, &settled)?;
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
        let calendar = chosen(&row, edits)?.unwrap_or(row.calendar);
        let at = AsOf::now_local();
        let timeline = views::course_timeline(&store, &course, at)?;
        let in_force = store.accepted_calendar(&course.id)?;
        let current = current_calendar(in_force.as_ref(), &timeline);
        let outcome = outcome_of(&calendar, &current, at.today, false);
        Ok(ProposalPreview {
            calendar,
            resulting_week_today: outcome.resulting_week_today,
            resulting_phase: outcome.resulting_phase,
            changes: outcome.changes,
        })
    }

    /// Accept the proposals the student ticked after comparing them with their outlines. Only
    /// ones whose materials show every date (`CalendarProposal::passing`) can be ticked:
    /// `Invalid` (accepting none) if one of them isn't passing.
    pub fn accept_passing_proposals(
        &self,
        proposal_ids: Vec<i64>,
    ) -> Result<Vec<CourseCalendarView>> {
        {
            let store = self.read_store()?;
            for id in &proposal_ids {
                if !pending(&store, *id)?.checks.passing {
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
    /// Model setup doesn't matter here (the button then says "Set up AI to read syllabi").
    pub fn syllabus_reading_offers(&self) -> Result<Vec<SyllabusOffer>> {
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
            let proposals = store.calendar_proposals(&course.id)?;
            if proposals.iter().any(|row| row.origin == CalendarOrigin::Ai) {
                continue;
            }
            let signals = store.calendar_signals(&course.id)?;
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
        let (course, choice) = {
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
            (course, choice)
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
            let (prompt, output, max_output) =
                request_shape(AiFeature::CourseCalendar, &context, &profile, destination);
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
        let (_, output, max_output) =
            request_shape(AiFeature::CourseCalendar, &context, &profile, destination);
        let provider_id = match &choice.backend {
            BackendRef::Provider { provider_id } => Some(provider_id.clone()),
            _ => None,
        };
        let may_send: MaySend = {
            let (app, course_id) = (self.clone(), course.id.clone());
            let (provider_id, manifest) = (provider_id.clone(), context.manifest().clone());
            Arc::new(move || {
                app.may_still_send(&course_id, provider_id.as_deref(), destination, &manifest)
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
                    feature: AiFeature::CourseCalendar,
                    choice: &choice,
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
            if let Some(id) = provider_id.as_deref()
                && store.model_provider(id)?.is_none()
            {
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
            let row = NewCalendarRow {
                course_id: course.id.clone(),
                origin: CalendarOrigin::Ai,
                dates: assembled.dates.clone(),
                checks: checks_of(&assembled),
                calendar: assembled.calendar,
                manifest: context.manifest().materials.clone(),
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
        provider_id: Option<&str>,
        destination: Destination,
        manifest: &ContextManifest,
    ) -> Result<bool> {
        let store = self.read_store()?;
        let Some(course) = store.get_course(course_id)? else {
            return Ok(false);
        };
        if let Some(id) = provider_id
            && store.model_provider(id)?.is_none()
        {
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
        let timeline = views::course_timeline(store, course, at)?;
        let accepted_row = store.accepted_calendar(&course.id)?;
        // What accepting each proposal would change, against the calendar in force now (another
        // proposal may have been accepted since it was made).
        let current = current_calendar(accepted_row.as_ref(), &timeline);
        let proposals = store
            .calendar_proposals(&course.id)?
            .into_iter()
            .map(|row| {
                let outcome = outcome_of(&row.calendar, &current, at.today, false);
                CalendarProposal {
                    resulting_week_today: outcome.resulting_week_today,
                    resulting_phase: outcome.resulting_phase,
                    changes: outcome.changes,
                    ..proposal_of(row)
                }
            })
            .collect();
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
        .filter(|edits| !edits.is_of(&row.calendar))
        .map(|edits| edits.with_choices(&row.calendar))
        .transpose()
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
    if automatic {
        store.settle_calendar_proposals(&course.id, Utc::now())?;
    }
    let signals = store.calendar_signals(&course.id)?;
    // Nothing is known about the materials while the student's choices can't be read.
    if signals.choices_unreadable {
        return Ok(None);
    }
    // What an earlier scan proposed isn't in the materials any more, or needs no answer.
    let nothing_to_ask = || -> Result<Option<CalendarProposal>> {
        store.withdraw_scan_proposal(&course.id, Utc::now())?;
        Ok(None)
    };
    let inputs = reading_inputs(store, course, at, &signals)?;
    if inputs.sources.is_empty() {
        return nothing_to_ask();
    }
    let fingerprint = inputs.fingerprint();
    if store.calendar_fingerprint_dismissed(&course.id, CalendarOrigin::Scan, &fingerprint)? {
        return nothing_to_ask();
    }
    let scanned = store
        .calendar_proposals(&course.id)?
        .into_iter()
        .find(|row| row.origin == CalendarOrigin::Scan);
    // A proposal of the scan that the student hasn't decided about, from other materials: the
    // calendar that the AI read in these doesn't answer it.
    let undecided = scanned.is_some();
    let waiting = scanned.filter(|row| row.fingerprint == fingerprint);
    let current = store.accepted_calendar(&course.id)?;
    if waiting.is_none()
        && current.as_ref().is_some_and(|row| {
            row.fingerprint == fingerprint && (row.origin == CalendarOrigin::Scan || !undecided)
        })
    {
        return nothing_to_ask();
    }
    // Accepted once, and the student's own dates are in force since: not offered again by
    // itself (a scan the student asks for still says what it finds).
    if automatic
        && waiting.is_none()
        && current.as_ref().is_some_and(CalendarRow::is_students_own)
        && store.calendar_fingerprint_accepted(&course.id, CalendarOrigin::Scan, &fingerprint)?
    {
        return nothing_to_ask();
    }
    let found = inputs.scan(current.as_ref().map(|row| &row.calendar));
    if let Some(mut row) = waiting {
        match &found {
            None => return Ok((!automatic).then(|| proposal_of(row))),
            // The same dates: the proposal the student may be looking at stays, with what is
            // known about it now.
            Some(found) if row.calendar == found.calendar && row.dates == found.dates => {
                if !finds_the_same(&row, found) {
                    row.checks = checks_of(found);
                    store.set_calendar_checks(row.id, &row.checks)?;
                }
                return Ok((!automatic).then(|| proposal_of(row)));
            }
            Some(_) => {}
        }
    }
    let Some(assembled) = found else {
        return nothing_to_ask();
    };
    let in_force = match &current {
        // (The row made of 0.1's dates stays as it was when the student changed them.)
        Some(row) if row.fingerprint == MIGRATED_FINGERPRINT => false,
        Some(row) if row.calendar == assembled.calendar => true,
        Some(row) if automatic => row.leaves_nothing_to_ask(
            &store.calendar_staleness(row)?,
            &assembled.calendar,
            assembled.passing,
        ),
        _ => false,
    };
    if in_force {
        return nothing_to_ask();
    }
    let row = NewCalendarRow {
        course_id: course.id.clone(),
        origin: CalendarOrigin::Scan,
        dates: assembled.dates.clone(),
        checks: checks_of(&assembled),
        calendar: assembled.calendar,
        manifest: inputs.manifest.clone(),
        fingerprint,
        provenance: None,
    };
    let id = store.insert_calendar_proposal(&row, Utc::now())?;
    Ok(store.calendar_row(id)?.map(proposal_of))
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

/// Whether a scan that found the waiting row's dates says the same about them. (Today's week
/// and the changes to the calendar in force differ from day to day.)
fn finds_the_same(row: &CalendarRow, found: &Assembled) -> bool {
    let checks = &row.checks;
    checks.conflicts == found.conflicts
        && checks.not_shown == found.not_shown
        && checks.passing == found.passing
}

/// The checks a proposal is stored with.
fn checks_of(assembled: &Assembled) -> CalendarChecks {
    CalendarChecks {
        conflicts: assembled.conflicts.clone(),
        not_shown: assembled.not_shown.clone(),
        dropped: assembled.dropped.clone(),
        low_quality: assembled.low_quality,
        passing: assembled.passing,
        disagrees_with_notes: assembled.disagrees_with_notes,
        resulting_week_today: assembled.resulting_week_today,
        resulting_phase: Some(assembled.resulting_phase),
        changes: assembled.changes.clone(),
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
    CalendarProposal {
        id: row.id,
        course_id: row.course_id,
        origin: row.origin,
        calendar: row.calendar,
        dates: row.dates,
        conflicts: row.checks.conflicts,
        not_shown: row.checks.not_shown,
        dropped: row.checks.dropped,
        low_quality: row.checks.low_quality,
        passing: row.checks.passing,
        ai_label,
        resulting_week_today: row.checks.resulting_week_today,
        resulting_phase: row.checks.resulting_phase.unwrap_or(CoursePhase::Unknown),
        changes: row.checks.changes,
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
            "Say first whether this course's materials may be shared with an AI service: nothing \
             is sent before you allow it."
        }
        BlockReason::MaterialSharingNotSure => {
            "You weren't sure whether this course's materials may be shared with an AI service: \
             nothing is sent until you allow it."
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
