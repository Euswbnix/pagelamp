//! "≈ $x" before Generate, and everything that would stop the run (design §3.5, §4.1): the
//! gate's own blocks (question (b) on a cloud backend among them, and a weekly note with
//! nothing to write about), the disclosure, an unpriced model, and the monthly budget. Local
//! and cheap: DB reads only, no network call.

use chrono::Weekday;
use pagelamp_core::ai::{AiFeature, BlockReason, Destination, ModelErrorKind};
use pagelamp_core::ai_gate::{
    AnswerLanguage, ContextBudget, GateError, GatedContext, PlanScope, RenderedPrompt, StudentNote,
    assemble_in, calendar_context, week_context_including,
};
use pagelamp_core::calendar::extraction::CalendarExtraction;
use pagelamp_core::model::Course;
use pagelamp_core::planner::PlanTasks;
use pagelamp_core::store::Store;
use pagelamp_core::views::AsOf;
use pagelamp_llm::OutputSpec;
use pagelamp_llm::profile::ProviderProfile;

use super::settings::{self, backend_key};
use super::{BackendRef, CostEstimate, EstimateRequest, HeldCourse, ModelChoice, prompts};
use crate::course::calendar::{sources_of, unreadable};
use crate::{App, AppError, AppErrorKind, Result};

/// Material text an explanation may carry, in UTF-8 bytes (`ContextBudget::max_chars` says why;
/// design §4.2 starting value).
pub(crate) const EXPLANATION_CONTEXT_CHARS: usize = 200_000;
/// The same for a model on this computer (a smaller context window, design §4.2).
pub(crate) const EXPLANATION_LOCAL_CONTEXT_CHARS: usize = 24_000;
/// Output budgets per feature (tokens). The longest explanation its prompt allows takes about 4,000,
/// and a model may think for longer than that before it answers.
pub(crate) const EXPLANATION_MAX_OUTPUT: u32 = 12_000;
/// The same for a model that may not be asked for so much (`has_room`).
pub(crate) const EXPLANATION_LOW_MAX_OUTPUT: u32 = 6_000;
/// What one task of a study plan takes: the limit has this for each task the model may propose
/// (`GatedContext::most_tasks`, which its prompt names), so that a long plan isn't cut off and lost.
pub(crate) const PLAN_OUTPUT_PER_TASK: u32 = 200;
/// What a model may think before it writes a plan, which counts against the same limit with some
/// providers. Only where `has_room`.
pub(crate) const PLAN_OUTPUT_TO_THINK: u32 = 4_000;
/// Room to think, which counts against this limit with some providers: a note is a few hundred
/// tokens long. Its prompt says how long it is, and what is longer is cut (`MAX_NOTE_CHARS`).
pub(crate) const NOTE_MAX_OUTPUT: u32 = 3_000;
/// A syllabus reading in the cloud, and on this computer (calendar design §7.3): a year of two
/// lectures a week is about 5,000 tokens, and a model may think as long before it answers. Here
/// the context PageLamp asks for, and the memory it takes, grows with it.
pub(crate) const CALENDAR_MAX_OUTPUT: u32 = 8_000;
pub(crate) const CALENDAR_LOCAL_MAX_OUTPUT: u32 = 4_000;
/// Material text a syllabus reading may carry (UTF-8 bytes), in the cloud and on this computer.
pub(crate) const CALENDAR_CONTEXT_CHARS: usize = 60_000;
pub(crate) const CALENDAR_LOCAL_CONTEXT_CHARS: usize = 24_000;
/// The default study-plan horizon (days).
pub(crate) const DEFAULT_PLAN_DAYS: u32 = 14;

impl App {
    pub(crate) fn estimate(&self, at: AsOf, request: &EstimateRequest) -> Result<CostEstimate> {
        let feature = match request {
            EstimateRequest::StudyPlan { .. } => AiFeature::StudyPlan,
            EstimateRequest::WeeklyExplanation { .. } => AiFeature::WeeklyExplanation,
            EstimateRequest::WeeklyNote => AiFeature::WeeklyNote,
            EstimateRequest::CourseCalendar { courses } => {
                return self.calendar_estimate(courses);
            }
        };
        let store = self.read_store()?;
        let Some(choice) = feature_choice(&store, feature)? else {
            return Ok(blocked_estimate(BlockReason::NoModelChosen));
        };
        let (profile, destination) = self.estimate_profile(&choice)?;
        let codex = choice.backend == BackendRef::Codex;
        // The note's day is the reminder zone's, as in its run and `startup_tasks`.
        let at = if feature == AiFeature::WeeklyNote {
            self.local_as_of(at.now)
        } else {
            at
        };

        // The gate decides what may be sent at all, question (b) included.
        let context = match request {
            EstimateRequest::StudyPlan {
                horizon_days,
                courses,
                ..
            } => {
                // The request doesn't ask for the hours and the days off: the run never says more
                // about them than this.
                let scope = PlanScope {
                    courses: courses.clone(),
                    horizon_days: horizon_days.unwrap_or(DEFAULT_PLAN_DAYS),
                    hours_per_week: super::plan::MAX_HOURS_PER_WEEK,
                    days_off: LONGEST_DAYS_OFF.to_vec(),
                    small_window: small_window(&profile, destination),
                };
                // No course to plan for blocks before the click, as the run refuses it.
                super::plan::writable_plan_context(&store, &scope, at)
            }
            // The run's own builder, so an include is priced as the run sends it.
            EstimateRequest::WeeklyExplanation {
                course,
                week,
                include,
            } => week_context_including(
                &store,
                course,
                *week,
                at,
                destination,
                explanation_budget(destination),
                include,
            ),
            // Nothing to write about blocks before the click, as the run refuses it.
            EstimateRequest::WeeklyNote | EstimateRequest::CourseCalendar { .. } => {
                super::note::writable_note_context(&store, at)
            }
        };
        let context = match context {
            Ok(context) => context,
            Err(GateError::Blocked(gate)) => {
                let reason = self.gate_block(&choice, gate);
                let held = match request {
                    EstimateRequest::WeeklyExplanation { course, .. } if reason == gate => {
                        vec![HeldCourse {
                            course_id: store.resolve_course_with(course, true)?.id,
                            reason,
                        }]
                    }
                    _ => Vec::new(),
                };
                return Ok(CostEstimate {
                    held,
                    awaiting_answer: u32::from(reason.awaits_sharing_answer()),
                    ..blocked_estimate(reason)
                });
            }
            Err(GateError::Store(err)) => return Err(err.into()),
        };
        let courses = count(context.summary().courses.len());
        let language = estimate_language(&store, feature)?;
        // What the student asks the plan to focus on is sent along.
        let note = match request {
            EstimateRequest::StudyPlan { note, .. } => note.as_deref().and_then(StudentNote::new),
            _ => None,
        };
        let (prompt, output, max_output) = request_shape_in(
            feature,
            &context,
            &profile,
            &choice.model,
            destination,
            note.as_ref(),
            language,
        );
        let estimate = pagelamp_llm::estimate::estimate(
            &profile,
            &choice.model,
            &prompt,
            &output,
            choice.effort,
            max_output,
        );
        if codex {
            // Runs count against the plan: no price and no money budget, a weekly run cap.
            return Ok(CostEstimate {
                micro_usd_upper: None,
                input_tokens: estimate.input_tokens,
                max_output_tokens: estimate.max_output_tokens,
                reasoning_allowance: estimate.reasoning_allowance,
                repair_possible: estimate.repair_possible,
                price_known: false,
                would_block: self.codex_blocks(&store)?,
                courses,
                held: Vec::new(),
                awaiting_answer: 0,
            });
        }
        let estimate = priced(estimate, &profile, destination, self.unvouched(&choice)?);
        let would_block = self.other_blocks(
            &store,
            &choice.backend,
            &choice.model,
            &profile,
            destination,
            &estimate,
        )?;
        Ok(CostEstimate {
            micro_usd_upper: estimate.micro_usd_upper,
            input_tokens: estimate.input_tokens,
            max_output_tokens: estimate.max_output_tokens,
            reasoning_allowance: estimate.reasoning_allowance,
            repair_possible: estimate.repair_possible,
            price_known: estimate.price_known,
            would_block,
            courses,
            held: Vec::new(),
            awaiting_answer: 0,
        })
    }

    /// "Read syllabi for N courses" (or one): each course's context gated on its own, and only
    /// those that would be read counted; blocked only when no course can be read, or by what
    /// stops every run.
    fn calendar_estimate(&self, courses: &[String]) -> Result<CostEstimate> {
        if courses.is_empty() {
            return Err(AppError::new(
                AppErrorKind::Invalid,
                "Choose at least one course.",
            ));
        }
        let store = self.read_store()?;
        let at = AsOf::now_local();
        let courses = courses
            .iter()
            .map(|course| store.resolve_course_with(course, true))
            .collect::<std::result::Result<Vec<Course>, _>>()?;
        let mut held = Vec::new();
        let choice = feature_choice(&store, AiFeature::CourseCalendar)?;
        let usable = match choice {
            None => Err(BlockReason::NoModelChosen),
            Some(choice) => match self.backend_block(&choice) {
                Some(reason) => Err(reason),
                None => Ok(choice),
            },
        };
        let choice = match usable {
            Ok(choice) => choice,
            // Without a model only what no model could read is known.
            Err(no_model) => {
                for course in &courses {
                    if let Some(reason) =
                        unreadable(&store, course, &sources_of(&store, course, at)?)?
                    {
                        held.push(HeldCourse {
                            course_id: course.id.clone(),
                            reason,
                        });
                    }
                }
                let all_held = held.len() == courses.len();
                let reason = if all_held { held[0].reason } else { no_model };
                return Ok(CostEstimate {
                    held,
                    ..blocked_estimate(reason)
                });
            }
        };
        let (profile, destination) = self.estimate_profile(&choice)?;
        let mut total: Option<pagelamp_llm::estimate::Estimate> = None;
        for course in &courses {
            let signals = store.calendar_signals(&course.id)?;
            let budget = calendar_budget(destination);
            match calendar_context(&store, &course.id, at, destination, budget, &signals) {
                Ok(context) => {
                    let (prompt, output, max_output) = request_shape(
                        AiFeature::CourseCalendar,
                        &context,
                        &profile,
                        &choice.model,
                        destination,
                    );
                    let one = pagelamp_llm::estimate::estimate(
                        &profile,
                        &choice.model,
                        &prompt,
                        &output,
                        choice.effort,
                        max_output,
                    );
                    total = Some(match total {
                        None => one,
                        Some(sum) => pagelamp_llm::estimate::Estimate {
                            input_tokens: sum.input_tokens + one.input_tokens,
                            max_output_tokens: sum.max_output_tokens + one.max_output_tokens,
                            reasoning_allowance: sum.reasoning_allowance + one.reasoning_allowance,
                            repair_possible: sum.repair_possible || one.repair_possible,
                            micro_usd_upper: sum
                                .micro_usd_upper
                                .zip(one.micro_usd_upper)
                                .map(|(a, b)| a + b),
                            micro_usd_budget: sum
                                .micro_usd_budget
                                .zip(one.micro_usd_budget)
                                .map(|(a, b)| a + b),
                            micro_usd_call: sum.micro_usd_call.max(one.micro_usd_call),
                            price_known: sum.price_known && one.price_known,
                        },
                    });
                }
                Err(GateError::Blocked(reason)) => held.push(HeldCourse {
                    course_id: course.id.clone(),
                    reason,
                }),
                Err(GateError::Store(err)) => return Err(err.into()),
            }
        }
        let awaiting = || held.iter().filter(|h| h.reason.awaits_sharing_answer());
        let awaiting_answer = count(awaiting().count());
        let Some(estimate) = total else {
            // Nothing to read: a course that only waits for an answer is the next step.
            let reason = awaiting().next().unwrap_or(&held[0]).reason;
            return Ok(CostEstimate {
                held,
                awaiting_answer,
                ..blocked_estimate(reason)
            });
        };
        let codex = choice.backend == BackendRef::Codex;
        let estimate = priced(estimate, &profile, destination, self.unvouched(&choice)?);
        let would_block = if codex {
            self.codex_blocks(&store)?
        } else {
            self.other_blocks(
                &store,
                &choice.backend,
                &choice.model,
                &profile,
                destination,
                &estimate,
            )?
        };
        Ok(CostEstimate {
            micro_usd_upper: if codex {
                None
            } else {
                estimate.micro_usd_upper
            },
            input_tokens: estimate.input_tokens,
            max_output_tokens: estimate.max_output_tokens,
            reasoning_allowance: estimate.reasoning_allowance,
            repair_possible: estimate.repair_possible,
            price_known: !codex && estimate.price_known,
            would_block,
            courses: count(courses.len() - held.len()),
            held,
            awaiting_answer,
        })
    }

    /// The profile tokens are counted with, and where the model runs. The ChatGPT plan through
    /// Codex runs in OpenAI's cloud; its tokens are counted like OpenAI's Responses wire. No key
    /// needed: an estimate never reads the keychain.
    pub(crate) fn estimate_profile(
        &self,
        choice: &ModelChoice,
    ) -> Result<(ProviderProfile, Destination)> {
        if choice.backend == BackendRef::Codex {
            let profile = pagelamp_llm::profile::preset("openai")
                .expect("the openai preset")
                .clone();
            return Ok((profile, Destination::Cloud));
        }
        let profile = self.provider_profile(&choice.backend)?;
        let destination = match self.listed_runs_here(choice, &profile)? {
            Some(true) => Destination::OnDevice,
            Some(false) => Destination::Cloud,
            None => estimate_destination(&profile, &choice.model),
        };
        Ok((profile, destination))
    }

    /// What the last model list of Ollama on this computer said about `choice`'s model: it
    /// runs here (`true`), or in the cloud or not at all (`false`); `None` without a list.
    fn listed_runs_here(
        &self,
        choice: &ModelChoice,
        profile: &ProviderProfile,
    ) -> Result<Option<bool>> {
        if profile.id != "ollama" || !profile.on_device() {
            return Ok(None);
        }
        let listed = settings::listed_models(&self.read_store()?)?;
        Ok(listed.get(&backend_key(&choice.backend)).map(|models| {
            models
                .iter()
                .any(|(id, here)| *here && same_ollama_model(id, &choice.model))
        }))
    }

    /// An Ollama model on this computer that no model list has vouched for yet: its price is
    /// unknown (it may be one of Ollama's cloud models), so no estimate says it is free.
    pub(crate) fn unvouched(&self, choice: &ModelChoice) -> Result<bool> {
        if choice.backend == BackendRef::Codex {
            return Ok(false);
        }
        let profile = self.provider_profile(&choice.backend)?;
        Ok(profile.id == "ollama"
            && profile.on_device()
            && self.listed_runs_here(choice, &profile)?.is_none())
    }

    /// Whether `choice`'s model runs on this computer, decided as a run decides it (a model
    /// server here is asked for its list). With `ask = false` nothing is asked: then only a
    /// server that runs every model here can confirm it (LM Studio); an Ollama model is unknown.
    pub async fn model_runs_here(&self, choice: &ModelChoice, ask: bool) -> Result<bool> {
        if ask {
            let cancel = pagelamp_llm::CancellationToken::new();
            return Ok(self.run_destination(choice, &cancel).await? == Destination::OnDevice);
        }
        let (profile, destination) = self.estimate_profile(choice)?;
        Ok(destination == Destination::OnDevice && profile.id != "ollama")
    }

    /// Where a run's model runs, decided by the run itself right before it builds its context
    /// (never an estimate's answer carried over). It fails closed: the ChatGPT plan, a provider
    /// off this computer, a server here that can't say (any but LM Studio and Ollama), and an
    /// Ollama model its daemon doesn't list as local (a cloud model, a model it doesn't list at
    /// all, or an answer that isn't a usable list) all count as the cloud. A daemon that
    /// doesn't answer (not running, too slow), or a cancel, is that error: nothing is sent.
    pub(crate) async fn run_destination(
        &self,
        choice: &ModelChoice,
        cancel: &pagelamp_llm::CancellationToken,
    ) -> Result<Destination> {
        if choice.backend == BackendRef::Codex {
            return Ok(Destination::Cloud);
        }
        let profile = self.provider_profile(&choice.backend)?;
        if !profile.on_device() {
            return Ok(Destination::Cloud);
        }
        Ok(match profile.id.as_str() {
            "lm_studio" => Destination::OnDevice,
            // The list comes from the daemon on this computer: nothing leaves it.
            "ollama" => match self.list_models_with(&choice.backend, cancel).await {
                Ok(models)
                    if models
                        .iter()
                        .any(|m| m.on_device && same_ollama_model(&m.id, &choice.model)) =>
                {
                    Destination::OnDevice
                }
                // Not running, not answering in time, or stopped: say so (nothing is sent).
                Err(err)
                    if err.kind == AppErrorKind::Cancelled
                        || matches!(
                            err.model_error,
                            Some(ModelErrorKind::Network | ModelErrorKind::Timeout)
                        ) =>
                {
                    return Err(err);
                }
                // Answered, but not for this model as one it runs here (remote, unlisted, a
                // list it can't give): the cloud.
                _ => Destination::Cloud,
            },
            _ => Destination::Cloud,
        })
    }

    /// What stops a run of `choice` with this prompt besides the gate: the disclosure, then the
    /// ChatGPT plan's weekly cap, or an unpriced model and the monthly budget (which the
    /// student may go past for this run with `override_budget`). `destination`: where the
    /// model runs (a run's own `run_destination`; else the estimate's).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_blocks(
        &self,
        store: &Store,
        choice: &ModelChoice,
        destination: Destination,
        prompt: &RenderedPrompt,
        output: &OutputSpec,
        max_output: u32,
        override_budget: bool,
    ) -> Result<Option<BlockReason>> {
        if choice.backend == BackendRef::Codex {
            return self.codex_blocks(store);
        }
        let (profile, _) = self.estimate_profile(choice)?;
        let estimate = self.run_estimate(choice, destination, prompt, output, max_output)?;
        let block = self.other_blocks(
            store,
            &choice.backend,
            &choice.model,
            &profile,
            destination,
            &estimate,
        )?;
        Ok(block.filter(|reason| !(override_budget && *reason == BlockReason::BudgetReached)))
    }

    /// The estimate of one run (`run_blocks`, and its usage row: `ledger`).
    pub(crate) fn run_estimate(
        &self,
        choice: &ModelChoice,
        destination: Destination,
        prompt: &RenderedPrompt,
        output: &OutputSpec,
        max_output: u32,
    ) -> Result<pagelamp_llm::estimate::Estimate> {
        let (profile, _) = self.estimate_profile(choice)?;
        let estimate = pagelamp_llm::estimate::estimate(
            &profile,
            &choice.model,
            prompt,
            output,
            choice.effort,
            max_output,
        );
        let unvouched = self.unvouched(choice)?;
        Ok(priced(estimate, &profile, destination, unvouched))
    }

    /// The chosen backend can't run here at all: as good as no model chosen, so nothing is asked
    /// about a course for it. (A Codex routing stored by an earlier build.)
    pub(crate) fn backend_block(&self, choice: &ModelChoice) -> Option<BlockReason> {
        (choice.backend == BackendRef::Codex && !self.chatgpt_plan_offered())
            .then_some(BlockReason::BackendDisabledInThisBuild)
    }

    /// The gate's `reason` as a run of `choice` says it: nobody is asked whether a course may be
    /// shared with a model that can't run here (`backend_block`).
    pub(crate) fn gate_block(&self, choice: &ModelChoice, reason: BlockReason) -> BlockReason {
        let about_sharing =
            reason.awaits_sharing_answer() || reason == BlockReason::MaterialSharingNotAllowed;
        self.backend_block(choice)
            .filter(|_| about_sharing)
            .unwrap_or(reason)
    }

    /// The ChatGPT plan: the disclosure, then the weekly run cap.
    fn codex_blocks(&self, store: &Store) -> Result<Option<BlockReason>> {
        // Asked before a run gets here (`backend_block`); never past it without the plan.
        if !self.chatgpt_plan_offered() {
            return Ok(Some(BlockReason::BackendDisabledInThisBuild));
        }
        let version = self.disclosure(&BackendRef::Codex)?.version;
        let acknowledged = settings::disclosures(store)?
            .get(&backend_key(&BackendRef::Codex))
            .is_some_and(|ack| ack.version == version);
        if !acknowledged {
            return Ok(Some(BlockReason::DisclosureNotAcknowledged));
        }
        if self.codex_cap_reached(store)? {
            return Ok(Some(BlockReason::WeeklyRunCapReached));
        }
        Ok(None)
    }

    /// The disclosure, an unpriced model and the budget, in that order. A model that runs on
    /// this computer (`destination`) is free: no price, no budget.
    fn other_blocks(
        &self,
        store: &Store,
        backend: &super::BackendRef,
        model: &str,
        profile: &ProviderProfile,
        destination: Destination,
        estimate: &pagelamp_llm::estimate::Estimate,
    ) -> Result<Option<BlockReason>> {
        let key = backend_key(backend);
        // A model a server here may run in the cloud has a disclosure of its own.
        let (facts, ack_key) = if destination == Destination::Cloud && profile.on_device() {
            (
                super::cloud_via_local_disclosure(profile),
                settings::cloud_key(backend),
            )
        } else {
            (super::disclosure_for(profile), key.clone())
        };
        let acknowledged = settings::disclosures(store)?
            .get(&ack_key)
            .is_some_and(|ack| ack.version == facts.version);
        if !acknowledged {
            return Ok(Some(BlockReason::DisclosureNotAcknowledged));
        }
        if destination == Destination::OnDevice {
            return Ok(None); // free: no price, no budget
        }
        if !estimate.price_known
            && !settings::unpriced(store)?
                .get(&key)
                .is_some_and(|models| models.iter().any(|m| m == model))
        {
            return Ok(Some(BlockReason::PriceUnknownNotAcknowledged));
        }
        // With the margin, not the amount shown.
        let over = super::usage::over_budget(store, estimate.micro_usd_budget)?;
        Ok(over.then_some(BlockReason::BudgetReached))
    }
}

/// The model a feature is routed to, if any.
pub(crate) fn feature_choice(store: &Store, feature: AiFeature) -> Result<Option<ModelChoice>> {
    Ok(settings::routing(store)?.0.get(&feature).cloned())
}

/// How much course text an explanation may carry: ≈ 200k characters in the cloud, ≈ 24k on
/// this computer.
pub(crate) fn explanation_budget(destination: Destination) -> ContextBudget {
    ContextBudget {
        max_chars: match destination {
            Destination::Cloud => EXPLANATION_CONTEXT_CHARS,
            Destination::OnDevice => EXPLANATION_LOCAL_CONTEXT_CHARS,
        },
    }
}

/// Where a model runs, as far as PageLamp can tell without asking anything (estimates, and why
/// a run can't start): a provider off this computer is the cloud; on this computer LM Studio
/// runs its models here, Ollama does unless the model is one of its cloud models by its tag
/// (`is_cloud_model_id`), and any other server can't say, so it counts as the cloud. A run
/// decides again before it sends anything (`run_destination`).
pub(crate) fn estimate_destination(profile: &ProviderProfile, model: &str) -> Destination {
    if !profile.on_device() {
        return Destination::Cloud;
    }
    match profile.id.as_str() {
        "lm_studio" => Destination::OnDevice,
        "ollama" if !pagelamp_llm::profile::is_cloud_model_id(model) => Destination::OnDevice,
        _ => Destination::Cloud,
    }
}

/// The price list's estimate for a model at `destination`. It counts every server on this
/// computer as free, but a model such a server runs in the cloud has no known price, nor has an
/// Ollama model no model list has vouched for (`App::unvouched`).
fn priced(
    estimate: pagelamp_llm::estimate::Estimate,
    profile: &ProviderProfile,
    destination: Destination,
    unvouched: bool,
) -> pagelamp_llm::estimate::Estimate {
    if profile.on_device() && (destination == Destination::Cloud || unvouched) {
        pagelamp_llm::estimate::Estimate {
            micro_usd_upper: None,
            micro_usd_budget: None,
            micro_usd_call: None,
            price_known: false,
            ..estimate
        }
    } else {
        estimate
    }
}

/// Ollama names a model's default tag `latest`: `llama3.2` and `llama3.2:latest` are one model.
fn same_ollama_model(listed: &str, chosen: &str) -> bool {
    let base = |id: &str| id.strip_suffix(":latest").unwrap_or(id).to_string();
    base(listed) == base(chosen)
}

/// How much course text a syllabus reading may carry: ≈ 60k characters in the cloud, ≈ 24k on
/// this computer (calendar design §7.3).
pub(crate) fn calendar_budget(destination: Destination) -> ContextBudget {
    ContextBudget {
        max_chars: match destination {
            Destination::Cloud => CALENDAR_CONTEXT_CHARS,
            Destination::OnDevice => CALENDAR_LOCAL_CONTEXT_CHARS,
        },
    }
}

fn count(courses: usize) -> u32 {
    u32::try_from(courses).unwrap_or(u32::MAX)
}

/// The prompt, answer format and output budget a feature's run with `model` of `profile` at
/// `destination` would use.
pub(crate) fn request_shape(
    feature: AiFeature,
    context: &GatedContext,
    profile: &ProviderProfile,
    model: &str,
    destination: Destination,
) -> (RenderedPrompt, OutputSpec, u32) {
    request_shape_in(feature, context, profile, model, destination, None, None)
}

/// `request_shape` with the student's own note (a study plan's "focus on the midterm"), sent as
/// data, and the answer-language line the run adds, in the answer format the run asks for.
pub(crate) fn request_shape_in(
    feature: AiFeature,
    context: &GatedContext,
    profile: &ProviderProfile,
    model: &str,
    destination: Destination,
    note: Option<&StudentNote>,
    language: Option<AnswerLanguage>,
) -> (RenderedPrompt, OutputSpec, u32) {
    match feature {
        AiFeature::StudyPlan => (
            assemble_in(prompts::STUDY_PLAN, context, note, language),
            OutputSpec::for_type::<PlanTasks>("study_plan_tasks").unwrap_or(OutputSpec::Text),
            plan_max_output(profile, model, destination, context.most_tasks()),
        ),
        AiFeature::WeeklyExplanation => (
            assemble_in(prompts::WEEKLY_EXPLANATION, context, None, language),
            super::explain::explanation_output(),
            explanation_max_output(profile, model, destination),
        ),
        AiFeature::WeeklyNote => (
            assemble_in(prompts::WEEKLY_NOTE, context, None, language),
            super::note::note_output(),
            NOTE_MAX_OUTPUT,
        ),
        AiFeature::CourseCalendar => (
            assemble_in(prompts::COURSE_CALENDAR, context, None, language),
            OutputSpec::for_type::<CalendarExtraction>("course_calendar")
                .unwrap_or(OutputSpec::Text),
            calendar_max_output(profile, destination),
        ),
    }
}

/// The answer-language line the estimate assumes for a run of `feature`, never shorter than the
/// run's: an explanation in the course's language gets that line exactly; one in the UI's
/// language, the note and the plan (whose language is the UI's too) get the longest line the run
/// could add, since the estimate doesn't know the UI's language. A failed read is an error, as in
/// the run.
fn estimate_language(store: &Store, feature: AiFeature) -> Result<Option<AnswerLanguage>> {
    Ok(match feature {
        AiFeature::WeeklyExplanation => {
            let setting: super::OutputLanguage = store
                .setting_or_absent(settings::OUTPUT_LANGUAGE)?
                .unwrap_or_default();
            Some(match setting {
                super::OutputLanguage::Course => AnswerLanguage::CourseLanguage,
                super::OutputLanguage::Ui => LONGEST_UI_LANGUAGE,
            })
        }
        AiFeature::WeeklyNote | AiFeature::StudyPlan => Some(LONGEST_UI_LANGUAGE),
        AiFeature::CourseCalendar => None,
    })
}

/// Of the languages a run in the UI's language can use (English, Simplified Chinese), the one
/// with the longer instruction.
const LONGEST_UI_LANGUAGE: AnswerLanguage = AnswerLanguage::SimplifiedChinese;

/// The days off that take the most words: all but one (a plan needs a study day).
const LONGEST_DAYS_OFF: [Weekday; 6] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Sat,
    Weekday::Sun,
];

/// Whether a model may have a small window, so that it is sent less and asked for less. A server
/// of one's own on this computer can't say where its models run, so they count as the cloud for
/// what may be sent (`estimate_destination`), but their window is as small as that of other
/// models here, and unknown.
pub(crate) fn small_window(profile: &ProviderProfile, destination: Destination) -> bool {
    destination == Destination::OnDevice || (profile.id == "custom" && profile.on_device())
}

/// Whether `model` may be asked for a long answer: it runs in the cloud, and the price list knows
/// how much it writes at most, so that the request and the estimate keep to that
/// (`ProviderProfile::output_limit`). A limit above a model's own can be refused, and on this
/// computer the context PageLamp asks for, and the memory it takes, grows with it.
fn has_room(profile: &ProviderProfile, model: &str, destination: Destination) -> bool {
    !small_window(profile, destination) && profile.knows_output_limit(model)
}

/// How much a weekly explanation may write.
pub(crate) fn explanation_max_output(
    profile: &ProviderProfile,
    model: &str,
    destination: Destination,
) -> u32 {
    if has_room(profile, model, destination) {
        EXPLANATION_MAX_OUTPUT
    } else {
        EXPLANATION_LOW_MAX_OUTPUT
    }
}

/// How much a study plan of so many tasks may write.
fn plan_max_output(
    profile: &ProviderProfile,
    model: &str,
    destination: Destination,
    most_tasks: u32,
) -> u32 {
    let to_think = if has_room(profile, model, destination) {
        PLAN_OUTPUT_TO_THINK
    } else {
        0
    };
    PLAN_OUTPUT_PER_TASK * most_tasks + to_think
}

/// How much a syllabus reading may write.
fn calendar_max_output(profile: &ProviderProfile, destination: Destination) -> u32 {
    if small_window(profile, destination) {
        CALENDAR_LOCAL_MAX_OUTPUT
    } else {
        CALENDAR_MAX_OUTPUT
    }
}

/// An estimate for a run that can't start.
fn blocked_estimate(reason: BlockReason) -> CostEstimate {
    CostEstimate {
        micro_usd_upper: None,
        input_tokens: 0,
        max_output_tokens: 0,
        reasoning_allowance: 0,
        repair_possible: false,
        courses: 0,
        held: Vec::new(),
        awaiting_answer: 0,
        price_known: false,
        would_block: Some(reason),
    }
}

#[cfg(test)]
mod tests {
    use pagelamp_core::ai::Effort;
    use pagelamp_llm::catalog::{cost_micro_usd, lookup};
    use pagelamp_llm::suggest::models_for;
    use pagelamp_llm::{Usage, estimate::input_tokens};

    use super::super::explain::{answer_language, explanation_output};
    use super::super::note::{note_output, ui_answer_language};
    use super::super::{DEFAULT_MONTHLY_BUDGET_MICRO_USD, OutputLanguage};
    use super::*;

    fn here(preset: &str) -> ProviderProfile {
        pagelamp_llm::profile::preset(preset)
            .unwrap()
            .with_base_url("http://127.0.0.1:11434".parse().unwrap())
    }

    /// Ollama names a model's default tag `latest`; any other tag, or another case, is another
    /// model.
    #[test]
    fn only_the_latest_tag_names_the_same_ollama_model() {
        assert!(same_ollama_model("llama3.2:latest", "llama3.2"));
        assert!(same_ollama_model("llama3.2", "llama3.2:latest"));
        assert!(same_ollama_model("llama3.2", "llama3.2"));
        assert!(!same_ollama_model("llama3.2:1b", "llama3.2"));
        assert!(!same_ollama_model("llama3.2", "llama3.2:1b"));
        assert!(!same_ollama_model("Llama3.2", "llama3.2"));
    }

    /// Without asking anything, Ollama's cloud models by their tag, and any server here that
    /// can't say where its models run, count as the cloud; LM Studio's models run here.
    #[test]
    fn the_estimate_s_rule_for_where_a_model_runs() {
        assert_eq!(
            estimate_destination(&here("ollama"), "llama3.2"),
            Destination::OnDevice
        );
        for cloud in [
            "gpt-oss:120b-cloud",
            "qwen3-coder:480b-cloud",
            "kimi-k2:cloud",
        ] {
            assert_eq!(
                estimate_destination(&here("ollama"), cloud),
                Destination::Cloud
            );
        }
        assert_eq!(
            estimate_destination(&here("lm_studio"), "any-model"),
            Destination::OnDevice
        );
        assert_eq!(
            estimate_destination(&here("custom"), "any-model"),
            Destination::Cloud
        );
        let openai = pagelamp_llm::profile::preset("openai").unwrap();
        assert_eq!(estimate_destination(openai, "gpt-5"), Destination::Cloud);
    }

    /// A server of one's own on this computer may have a window as small as that of Ollama here,
    /// though it counts as the cloud for what may be sent.
    #[test]
    fn a_window_here_may_be_small_wherever_the_models_run() {
        assert!(small_window(&here("custom"), Destination::Cloud));
        assert!(small_window(&here("ollama"), Destination::OnDevice));
        // Ollama's cloud models, and a server elsewhere.
        assert!(!small_window(&here("ollama"), Destination::Cloud));
        let elsewhere = pagelamp_llm::profile::preset("custom").unwrap();
        let elsewhere = elsewhere.with_base_url("https://llm.example.edu/v1".parse().unwrap());
        assert!(!small_window(&elsewhere, Destination::Cloud));
        let openai = pagelamp_llm::profile::preset("openai").unwrap();
        assert!(!small_window(openai, Destination::Cloud));
    }

    /// What a month costs at list prices without caching, in micro-dollars (design §3.5): five
    /// courses, which have 22 weeks a month between them. Course text counts as 4 characters a
    /// token.
    fn month(profile: &ProviderProfile, model_for: impl Fn(AiFeature) -> &'static str) -> u64 {
        // The longest explanation that its prompt allows, with the JSON around it. Thinking, which
        // some models can't leave out, comes on top.
        assert!(prompts::WEEKLY_EXPLANATION.contains("under about 1,500 words"));
        const LONGEST_EXPLANATION: u32 = 4_000;
        const LONGEST_PLAN: u32 = 40 * PLAN_OUTPUT_PER_TASK + PLAN_OUTPUT_TO_THINK;
        let text = explanation_budget(Destination::Cloud).max_chars;
        let syllabus = calendar_budget(Destination::Cloud).max_chars;
        // How often, with how much course text, and the tokens of the answer (else its limit).
        let runs = [
            (
                AiFeature::WeeklyExplanation,
                22,
                text,
                Some(LONGEST_EXPLANATION),
            ),
            // A note sends titles and deadlines, which have no limit of their own. Five courses
            // have far fewer than this.
            (AiFeature::WeeklyNote, 5, syllabus, None),
            (AiFeature::CourseCalendar, 5, syllabus, None),
            // A plan sends titles and deadlines too. For five courses it may have 40 tasks.
            (AiFeature::StudyPlan, 5, syllabus, Some(LONGEST_PLAN)),
        ];
        let cost = runs.map(|(feature, times, text, answer)| {
            let empty = GatedContext::empty();
            let model = model_for(feature);
            let (prompt, format, limit) =
                request_shape(feature, &empty, profile, model, Destination::Cloud);
            let input = input_tokens(profile.wire, &prompt, &format) + text.div_ceil(4) as u64;
            let price = lookup(&profile.id, model).unwrap_or_else(|| panic!("no price: {model}"));
            let usage = Usage {
                input_uncached: input,
                output: u64::from(answer.unwrap_or(limit)),
                ..Usage::default()
            };
            times * cost_micro_usd(price.prices(input), &usage)
        });
        cost.iter().sum()
    }

    /// A month with the models this release suggests stays inside the default budget at every
    /// provider that has prices. What has no mark there is done by the one for course calendars.
    #[test]
    fn a_month_with_the_suggested_models_stays_inside_the_default_budget() {
        for preset in ["openai", "anthropic", "gemini", "openrouter"] {
            let marked = |feature| models_for(preset, feature).first().copied();
            let small = marked(AiFeature::CourseCalendar).expect("a model for calendars");
            let profile = pagelamp_llm::profile::preset(preset).unwrap();
            let cost = month(profile, |feature| marked(feature).unwrap_or(small));
            assert!(
                cost <= DEFAULT_MONTHLY_BUDGET_MICRO_USD,
                "{preset}: {cost} micro-USD a month"
            );
        }
    }

    /// For every output-language setting and UI language, the estimate's prompt costs at least
    /// what the run's does, on a model whose structured answers may need a second, repaired
    /// call (`structured_output: false` in the catalog): the estimate and the run's own check
    /// (`run_blocks`) agree on the answer format, and the estimate's language line is never the
    /// shorter one.
    #[test]
    fn the_estimate_is_never_below_the_run() {
        let profile = pagelamp_llm::profile::preset("openai").unwrap();
        let model = "gpt-5.2-pro";
        let price = |prompt: &RenderedPrompt, output: &OutputSpec, max_output: u32| {
            pagelamp_llm::estimate::estimate(
                profile,
                model,
                prompt,
                output,
                Effort::Lowest,
                max_output,
            )
        };
        let context = GatedContext::empty();
        let store = Store::open_in_memory().unwrap();
        for setting in [OutputLanguage::Ui, OutputLanguage::Course] {
            store
                .set_setting(settings::OUTPUT_LANGUAGE, &setting)
                .unwrap();
            let language = estimate_language(&store, AiFeature::WeeklyExplanation).unwrap();
            let (prompt, output, max_output) = request_shape_in(
                AiFeature::WeeklyExplanation,
                &context,
                profile,
                model,
                Destination::Cloud,
                None,
                language,
            );
            let estimated = price(&prompt, &output, max_output);
            assert!(estimated.repair_possible, "{setting:?}: the run's format");
            for ui in [None, Some("en"), Some("zh-CN")] {
                let run = assemble_in(
                    prompts::WEEKLY_EXPLANATION,
                    &context,
                    None,
                    Some(answer_language(setting, ui)),
                );
                let most = explanation_max_output(profile, model, Destination::Cloud);
                let run = price(&run, &explanation_output(), most);
                assert!(
                    estimated.micro_usd_upper >= run.micro_usd_upper,
                    "{setting:?} {ui:?}: {estimated:?} < {run:?}"
                );
            }
        }
        let language = estimate_language(&store, AiFeature::StudyPlan).unwrap();
        let (prompt, output, max_output) = request_shape_in(
            AiFeature::StudyPlan,
            &context,
            profile,
            model,
            Destination::Cloud,
            None,
            language,
        );
        let estimated = price(&prompt, &output, max_output);
        for ui in [None, Some("en"), Some("zh-CN")] {
            let language = Some(ui_answer_language(ui));
            let (prompt, output, max_output) = request_shape_in(
                AiFeature::StudyPlan,
                &context,
                profile,
                model,
                Destination::Cloud,
                None,
                language,
            );
            let run = price(&prompt, &output, max_output);
            assert!(
                estimated.micro_usd_upper >= run.micro_usd_upper,
                "plan {ui:?}: {estimated:?} < {run:?}"
            );
        }
        let language = estimate_language(&store, AiFeature::WeeklyNote).unwrap();
        let (prompt, output, max_output) = request_shape_in(
            AiFeature::WeeklyNote,
            &context,
            profile,
            model,
            Destination::Cloud,
            None,
            language,
        );
        let estimated = price(&prompt, &output, max_output);
        for ui in [None, Some("en"), Some("zh-CN")] {
            let run = assemble_in(
                prompts::WEEKLY_NOTE,
                &context,
                None,
                Some(ui_answer_language(ui)),
            );
            let run = price(&run, &note_output(), NOTE_MAX_OUTPUT);
            assert!(
                estimated.micro_usd_upper >= run.micro_usd_upper,
                "note {ui:?}: {estimated:?} < {run:?}"
            );
        }
    }
}
