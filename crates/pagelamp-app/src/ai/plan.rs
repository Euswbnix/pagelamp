//! Study plans PageLamp writes itself (model-access design §5.1): the model proposes tasks from
//! the courses' structure only; PageLamp's scheduler dates them within the student's capacity.
//!
//! - `generate_study_plan`: registered as a run from the start (`cancel_generation` stops it,
//!   `activity()` lists it), gated like every run (the plan context is structure only, for every
//!   visible course whatever its AI state), then scheduled. Tasks that would produce graded work
//!   are left out whatever the model said, or only their description where the title is fine. The
//!   result is a draft (a `draft` generation row). No course to plan for (no visible, active
//!   course, or only hidden ones named) is `Blocked(NoCourseToPlan)`, which `estimate_generation`
//!   already says before the click.
//! - `accept_study_plan`: the student keeps the draft; it is saved as the latest plan with
//!   `origin = pagelamp`.
//! - `set_study_plan_item_done` ticks an item (the weekly progress reminder counts it).

use std::collections::HashSet;

use chrono::SubsecRound;
use pagelamp_core::ai::{AiFeature, BlockReason};
use pagelamp_core::ai_gate::{
    ContextSummary, GateError, GatedContext, PlanScope, StudentNote, plan_context,
};
use pagelamp_core::model::{PlanOrigin, StoredStudyPlan, StudyPlan};
use pagelamp_core::planner::{
    self, MAX_HORIZON_DAYS, PlanDeadline, PlanTask, PlanTasks, PlannerInput, UnscheduledTask,
    without_graded_work,
};
use pagelamp_core::reminders::DayOfWeek;
use pagelamp_core::store::{GenerationRecord, GenerationStatus, Store};
use pagelamp_core::term::AiLabel;
use pagelamp_core::views::AsOf;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::estimate::DEFAULT_PLAN_DAYS;
use super::note::ui_answer_language;
use super::prompts::PROMPT_VERSION;
use super::run::{RunBackend, RunGate, RunRequest};
use super::settings::backend_key;
use super::{GenEvent, GenStage, GenerationMeta, feature_choice, request_shape_in, small_window};
use crate::{App, AppError, AppErrorKind, Result};

/// Study hours per week when the request doesn't say.
pub const DEFAULT_HOURS_PER_WEEK: u32 = 10;
/// The fewest study hours per week a request may ask for.
pub const MIN_HOURS_PER_WEEK: u32 = 1;
/// The most study hours per week a request may ask for.
pub const MAX_HOURS_PER_WEEK: u32 = 80;
/// The shortest plan a request may ask for, in days.
pub const MIN_HORIZON_DAYS: u32 = 1;
/// What a run was doing when its provider went (`not_kept`).
const WRITING: &str = "the study plan was written";

/// What a study plan request may ask for: the limits `generate_study_plan` enforces, for the
/// shells' fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanLimits {
    /// The shortest plan a request may ask for, in days from today.
    pub min_horizon_days: u32,
    /// The longest plan a request may ask for, in days from today.
    pub max_horizon_days: u32,
    /// Days when the request doesn't say.
    pub default_horizon_days: u32,
    /// The fewest study hours per week a request may ask for.
    pub min_hours_per_week: u32,
    /// The most study hours per week a request may ask for.
    pub max_hours_per_week: u32,
    /// Study hours per week when the request doesn't say.
    pub default_hours_per_week: u32,
    /// The student's note is cut to this many characters.
    pub student_note_max_chars: u32,
}

/// The limits `generate_study_plan` enforces (constants: no store, no network).
pub fn plan_limits() -> PlanLimits {
    PlanLimits {
        min_horizon_days: MIN_HORIZON_DAYS,
        max_horizon_days: MAX_HORIZON_DAYS,
        default_horizon_days: DEFAULT_PLAN_DAYS,
        min_hours_per_week: MIN_HOURS_PER_WEEK,
        max_hours_per_week: MAX_HOURS_PER_WEEK,
        default_hours_per_week: DEFAULT_HOURS_PER_WEEK,
        student_note_max_chars: u32::try_from(StudentNote::MAX_CHARS).unwrap_or(u32::MAX),
    }
}

/// What to plan (design §5.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct StudyPlanRequest {
    /// Days the plan covers, from today: 1–56; default 14.
    pub horizon_days: Option<u32>,
    /// Study hours per week: 1–80; default 10. A day holds at most 4 hours.
    pub hours_per_week: Option<u32>,
    /// Weekdays without study.
    pub days_off: Vec<DayOfWeek>,
    /// Course ids or codes; empty: every visible, active course.
    pub courses: Vec<String>,
    /// The student's own note ("focus on the midterm"), cut to 500 characters, sent as data.
    pub note: Option<String>,
    /// The UI's language, e.g. "en" or "zh-CN" (English for any other): the plan is written in
    /// it.
    pub ui_language: Option<String>,
    /// The student chose to go over the monthly budget for this run.
    pub override_budget: bool,
}

/// A draft plan: dates set by PageLamp's scheduler, waiting for `accept_study_plan`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct GeneratedStudyPlan {
    pub meta: GenerationMeta,
    pub plan: StudyPlan,
    /// Tasks the scheduler couldn't place, and why.
    pub unscheduled: Vec<UnscheduledTask>,
    /// The deadlines of the plan's days, and the tests on the day after, that no task is for,
    /// soonest first: the model left them out, or its task would have produced graded work. In
    /// doubt one isn't here, nor one that is done (`Deadline::done`: the request leaves those out).
    /// (Empty in a draft that an earlier version wrote.)
    #[serde(default)]
    pub without_a_task: Vec<PlanDeadline>,
    pub warnings: Vec<PlanWarning>,
    /// Every task the model proposed, as it gave them: their windows, kinds and ids aren't in
    /// `plan`. For the evaluation of the prompts only: neither stored nor shown, so it is empty in
    /// a draft read back.
    #[serde(skip)]
    pub proposed: Vec<PlanTask>,
    /// Those of them left out because they would produce graded work
    /// (`PlanWarningCode::GradedWorkLeftOut`), the same way.
    #[serde(skip)]
    pub graded_left_out: Vec<PlanTask>,
    /// Those of them that were scheduled without the description the model gave them
    /// (`PlanWarningCode::GradedNotesLeftOut`), the same way.
    #[serde(skip)]
    pub graded_notes_left_out: Vec<PlanTask>,
}

/// Something PageLamp changed in the model's proposal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanWarning {
    pub code: PlanWarningCode,
    pub count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanWarningCode {
    /// Tasks that would produce graded work (answers, solutions, write-ups) were left out.
    GradedWorkLeftOut,
    /// Only the description of these tasks was left out: with it, they would. (The scheduler may
    /// still have found no day for one of them.)
    GradedNotesLeftOut,
    /// Material ids the model made up were dropped.
    UnknownMaterialsDropped,
}

impl App {
    /// Write a study plan draft (see the module docs). `Invalid` for a request out of range;
    /// `Blocked` for what stops a run (no model chosen, no course to plan for, the disclosure,
    /// the budget…); `Busy` while a run with `generation_id` goes on.
    pub async fn generate_study_plan(
        &self,
        request: StudyPlanRequest,
        generation_id: &str,
        on_event: impl Fn(GenEvent) + Send + Sync,
    ) -> Result<GeneratedStudyPlan> {
        self.generate_study_plan_at(AsOf::now_local(), request, generation_id, on_event)
            .await
    }

    /// `generate_study_plan` as if it were `at` (the evaluation of the prompts: a case has a day
    /// of its own).
    #[doc(hidden)]
    pub async fn generate_study_plan_at(
        &self,
        at: AsOf,
        request: StudyPlanRequest,
        generation_id: &str,
        on_event: impl Fn(GenEvent) + Send + Sync,
    ) -> Result<GeneratedStudyPlan> {
        let result = self
            .write_plan(at, &request, generation_id, &on_event)
            .await;
        on_event(GenEvent::Finished { ok: result.is_ok() });
        result
    }

    /// Keep draft `generation_id`: it becomes the latest plan (`origin = pagelamp`).
    /// `NotFound` for an unknown id; `Invalid` for a draft already accepted.
    pub fn accept_study_plan(&self, generation_id: &str) -> Result<StoredStudyPlan> {
        let store = self.write_store()?;
        let record = store
            .generation(generation_id)?
            .filter(|record| record.feature == AiFeature::StudyPlan)
            .ok_or_else(|| {
                AppError::new(
                    AppErrorKind::NotFound,
                    format!("There is no study plan draft {generation_id}."),
                )
            })?;
        if record.status != GenerationStatus::Draft {
            return Err(AppError::new(
                AppErrorKind::Invalid,
                "This study plan draft was already accepted.",
            ));
        }
        let draft: GeneratedStudyPlan = record
            .output_json
            .as_deref()
            .and_then(|json| serde_json::from_str(json).ok())
            .ok_or_else(|| {
                AppError::new(
                    AppErrorKind::Internal,
                    "The study plan draft can't be read.",
                )
            })?;
        let label = AiLabel {
            backend_label: draft.meta.backend_label.clone(),
            model: draft.meta.model.clone(),
            created_at: draft.meta.created_at,
            on_device: draft.meta.on_device,
        };
        Ok(store.in_transaction(|store| {
            let stored = store.save_study_plan_as(
                &draft.plan,
                PlanOrigin::PageLamp,
                Some(generation_id),
                Some(&label),
            )?;
            store.record_generation(&GenerationRecord {
                status: GenerationStatus::Accepted,
                ..record
            })?;
            Ok(stored)
        })?)
    }

    /// Tick item `item_index` of plan `plan_id` done or not; the plan as readers see it (the
    /// index counts those items). `NotFound` for an unknown plan or item.
    pub fn set_study_plan_item_done(
        &self,
        plan_id: i64,
        item_index: u32,
        done: bool,
    ) -> Result<StoredStudyPlan> {
        Ok(self
            .write_store()?
            .set_study_plan_item_done(plan_id, item_index, done)?)
    }

    async fn write_plan(
        &self,
        at: AsOf,
        request: &StudyPlanRequest,
        generation_id: &str,
        on_event: &(dyn Fn(GenEvent) + Send + Sync),
    ) -> Result<GeneratedStudyPlan> {
        let (horizon, hours) = checked(request)?;
        // Registered until the draft is stored.
        let (_run, cancel) = self.register_run(generation_id, None)?;
        on_event(GenEvent::Stage {
            stage: GenStage::BuildingContext,
        });
        let started = at.now.trunc_subsecs(0);
        let days_off: Vec<chrono::Weekday> =
            request.days_off.iter().map(|day| day.weekday()).collect();
        let scope = PlanScope {
            courses: request.courses.clone(),
            horizon_days: horizon,
            hours_per_week: hours,
            days_off: days_off.clone(),
            // Once it is known where the model runs (below).
            small_window: false,
        };
        // The gate first, so a plan with nothing to plan for asks no model server anything; the
        // store isn't held across the model calls.
        let (choice, backend) = {
            let store = self.read_store()?;
            let Some(choice) = feature_choice(&store, AiFeature::StudyPlan)? else {
                return Err(blocked(BlockReason::NoModelChosen));
            };
            gated_plan_context(&store, &scope, at)?;
            let backend = RunBackend::of(&store, &choice.backend)?;
            (choice, backend)
        };
        // Where the model runs, decided by this run now (a model server here is asked for its
        // list): its note, its price and its label follow it. A plan sends no material text.
        let destination = self.run_destination(&choice, &cancel).await?;
        let (profile, _) = self.estimate_profile(&choice)?;
        let scope = PlanScope {
            small_window: small_window(&profile, destination),
            ..scope
        };
        // The context again after that wait (up to Ollama's timeout): a course hidden or removed
        // meanwhile isn't sent.
        let (context, prompt, output, max_output) = {
            let store = self.read_store()?;
            let context = gated_plan_context(&store, &scope, at)?;
            let note = request.note.as_deref().and_then(StudentNote::new);
            let language = ui_answer_language(request.ui_language.as_deref());
            let (prompt, output, max_output) = request_shape_in(
                AiFeature::StudyPlan,
                &context,
                &profile,
                &choice.model,
                destination,
                note.as_ref(),
                Some(language),
            );
            if let Some(reason) = self.run_blocks(
                &store,
                &choice,
                destination,
                &prompt,
                &output,
                max_output,
                request.override_budget,
            )? {
                return Err(blocked(reason));
            }
            let estimate = pagelamp_llm::estimate::estimate(
                &profile,
                &choice.model,
                &prompt,
                &output,
                choice.effort,
                max_output,
            );
            on_event(GenEvent::Context {
                summary: context.summary().clone(),
                input_tokens: Some(estimate.input_tokens),
            });
            (context, prompt, output, max_output)
        };
        // Asked again before each request and before the end is stored: the courses it describes,
        // none hidden or removed since, and the provider.
        let gate = RunGate::structure_of(&context, &backend);
        let run = self
            .run_model(
                RunRequest {
                    generation_id,
                    cancel: &cancel,
                    may_send: self.may_send(&gate),
                    first_request: None,
                    feature: AiFeature::StudyPlan,
                    choice: &choice,
                    backend: &backend,
                    destination,
                    prompt,
                    output,
                    max_output_tokens: max_output,
                    override_budget: request.override_budget,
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
        let summary = serde_json::to_string(&Summary {
            context: context.summary(),
            manifest: context.manifest(),
        })
        .ok();
        let record = |status, output_json, error_kind: Option<&str>| GenerationRecord {
            id: generation_id.to_string(),
            feature: AiFeature::StudyPlan,
            course_id: None,
            week: None,
            backend: backend_key(&choice.backend),
            model: choice.model.clone(),
            status,
            created_at: started,
            prompt_version: PROMPT_VERSION,
            output_json,
            summary_json: summary.clone(),
            error_kind: error_kind.map(str::to_string),
            week_starts_on: None,
        };
        let run = match run {
            Ok(run) => run,
            Err(err) => {
                let (status, kind) = match err.kind {
                    AppErrorKind::Cancelled => (GenerationStatus::Cancelled, None),
                    _ => (
                        GenerationStatus::Failed,
                        err.model_error.map(|kind| kind.as_str()),
                    ),
                };
                self.record_ending(&gate, &cancel, &record(status, None, kind), WRITING)?;
                return Err(err);
            }
        };
        on_event(GenEvent::Stage {
            stage: GenStage::Scheduling,
        });
        let Some(tasks) = run
            .json
            .clone()
            .and_then(|json| serde_json::from_value::<PlanTasks>(json).ok())
        else {
            let bad = pagelamp_core::ai::ModelErrorKind::BadOutput;
            let failed = record(GenerationStatus::Failed, None, Some(bad.as_str()));
            self.record_ending(&gate, &cancel, &failed, WRITING)?;
            return Err(AppError {
                model_error: Some(bad),
                ..AppError::new(
                    AppErrorKind::Model,
                    "The model's answer wasn't a list of study tasks.",
                )
            });
        };
        let proposed = tasks.tasks;
        let checked = without_graded_work(proposed.clone());
        let known_materials: HashSet<String> = context
            .manifest()
            .materials
            .iter()
            .map(|entry| entry.material_id.clone())
            .collect();
        let known_courses: HashSet<String> = context
            .summary()
            .courses
            .iter()
            .map(|course| course.course_id.clone())
            .collect();
        let tasks = planner::with_the_only_course(checked.tasks, context.new_materials_of());
        let scheduled = planner::schedule(
            &tasks,
            &PlannerInput {
                start: at.today,
                now: at.time_of_day(),
                horizon_days: horizon,
                hours_per_week: hours,
                days_off: &days_off,
                known_material_ids: &known_materials,
                known_course_ids: &known_courses,
                tests: context.tests(),
                due: context.due(),
                deadlines: context.deadlines(),
            },
        );
        let many = |tasks: &[PlanTask]| u32::try_from(tasks.len()).unwrap_or(u32::MAX);
        let warnings = [
            (PlanWarningCode::GradedWorkLeftOut, many(&checked.left_out)),
            (
                PlanWarningCode::GradedNotesLeftOut,
                many(&checked.without_notes),
            ),
            (
                PlanWarningCode::UnknownMaterialsDropped,
                scheduled.dropped_material_ids,
            ),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(code, count)| PlanWarning { code, count })
        .collect();
        let generated = GeneratedStudyPlan {
            meta: GenerationMeta {
                generation_id: generation_id.to_string(),
                feature: AiFeature::StudyPlan,
                backend_label: run.backend_label,
                model: run.model,
                on_device: run.on_device,
                created_at: started,
                usage: run.cost.usage,
                est_cost_micro_usd: run.cost.micro_usd,
                estimated: run.cost.estimated,
                context: context.summary().clone(),
                prompt_version: PROMPT_VERSION,
            },
            plan: scheduled.plan,
            unscheduled: scheduled.unscheduled,
            without_a_task: scheduled.without_a_task,
            warnings,
            proposed,
            graded_left_out: checked.left_out,
            graded_notes_left_out: checked.without_notes,
        };
        let draft = record(
            GenerationStatus::Draft,
            serde_json::to_string(&generated).ok(),
            None,
        );
        self.record_ending(&gate, &cancel, &draft, WRITING)?;
        Ok(generated)
    }
}

/// What a generation row keeps about what was sent (no text).
#[derive(Serialize)]
struct Summary<'a> {
    context: &'a ContextSummary,
    manifest: &'a pagelamp_core::ai_gate::ContextManifest,
}

/// The request's horizon and weekly hours, or `Invalid`.
fn checked(request: &StudyPlanRequest) -> Result<(u32, u32)> {
    let horizon = request.horizon_days.unwrap_or(DEFAULT_PLAN_DAYS);
    let hours = request.hours_per_week.unwrap_or(DEFAULT_HOURS_PER_WEEK);
    let study_days = 7 - request.days_off.iter().collect::<HashSet<_>>().len().min(7);
    if !(MIN_HORIZON_DAYS..=MAX_HORIZON_DAYS).contains(&horizon) {
        return Err(AppError::new(
            AppErrorKind::Invalid,
            format!("A plan covers {MIN_HORIZON_DAYS} to {MAX_HORIZON_DAYS} days."),
        ));
    }
    if !(MIN_HOURS_PER_WEEK..=MAX_HOURS_PER_WEEK).contains(&hours) {
        return Err(AppError::new(
            AppErrorKind::Invalid,
            format!("Plan {MIN_HOURS_PER_WEEK} to {MAX_HOURS_PER_WEEK} study hours a week."),
        ));
    }
    if study_days == 0 {
        return Err(AppError::new(
            AppErrorKind::Invalid,
            "Leave at least one day of the week for study.",
        ));
    }
    Ok((horizon, hours))
}

/// The plan's context, or `Blocked(NoCourseToPlan)` when it has no course to plan for: the one
/// rule the estimate and a run share.
pub(crate) fn writable_plan_context(
    store: &Store,
    scope: &PlanScope,
    at: AsOf,
) -> std::result::Result<GatedContext, GateError> {
    let context = plan_context(store, scope, at)?;
    if context.summary().courses.is_empty() {
        return Err(GateError::Blocked(BlockReason::NoCourseToPlan));
    }
    Ok(context)
}

/// `writable_plan_context` for a run: a block or a store error as the run's error.
fn gated_plan_context(store: &Store, scope: &PlanScope, at: AsOf) -> Result<GatedContext> {
    writable_plan_context(store, scope, at).map_err(|err| match err {
        GateError::Blocked(reason) => blocked(reason),
        GateError::Store(err) => err.into(),
    })
}

fn blocked(reason: BlockReason) -> AppError {
    AppError::blocked(
        reason,
        match reason {
            BlockReason::NoModelChosen => "Choose a model for study plans first.",
            BlockReason::NoCourseToPlan => "There is no active course to plan for.",
            _ => "PageLamp can't start this study plan run.",
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exported_limits_are_the_ones_enforced() {
        let limits = plan_limits();
        let request = |horizon_days, hours_per_week| StudyPlanRequest {
            horizon_days: Some(horizon_days),
            hours_per_week: Some(hours_per_week),
            ..StudyPlanRequest::default()
        };
        let (days, hours) = (limits.default_horizon_days, limits.default_hours_per_week);
        assert_eq!(
            checked(&StudyPlanRequest::default()).unwrap(),
            (days, hours)
        );
        for (horizon, weekly) in [
            (limits.min_horizon_days, hours),
            (limits.max_horizon_days, hours),
            (days, limits.min_hours_per_week),
            (days, limits.max_hours_per_week),
        ] {
            assert_eq!(
                checked(&request(horizon, weekly)).unwrap(),
                (horizon, weekly)
            );
        }
        for (horizon, weekly) in [
            (limits.min_horizon_days - 1, hours),
            (limits.max_horizon_days + 1, hours),
            (days, limits.min_hours_per_week - 1),
            (days, limits.max_hours_per_week + 1),
        ] {
            let err = checked(&request(horizon, weekly)).unwrap_err();
            assert_eq!(
                err.kind,
                AppErrorKind::Invalid,
                "{horizon} days, {weekly} h"
            );
        }
        let max = usize::try_from(limits.student_note_max_chars).unwrap();
        let note = StudentNote::new(&"é".repeat(max + 20)).unwrap();
        assert_eq!(note.as_str().chars().count(), max);
    }
}
