//! One model run of a feature (model-access design §3.3, §3.7): after the feature's own gate
//! and blocks, every backend goes the same way.
//!
//! - A feature registers its run first (`register_run`), so the run is one generation from its
//!   gate to its stored answer: one per generation id at a time (`busy` otherwise), listed in
//!   `activity()` (an update doesn't restart the app under it), and `cancel_run` stops it: the
//!   HTTP driver drops the request, Codex gets SIGINT and then a kill.
//! - A run that reads a course's materials says so (`run_reads_course`), before its gate reads
//!   the course's AI settings: a later change to them stops it (`stop_course_runs`), whichever
//!   window or process made the change in this app; so does removing the course or its source.
//!   A syllabus reading stops too when the student removes a material from the ones it reads
//!   (`stop_calendar_readings`). In each case a retry or a repair would send the text again.
//!   A change made by another process can't stop the token here: the feature's gate is asked
//!   again before every request (`RunRequest::may_send`), and before the answer is stored.
//! - Events: `started`, `stage waiting_for_model`, the JSON-fallback notice and the repair
//!   stage, answer text (text answers only) and `usage`. The feature sends `finished` once it
//!   has checked and stored the answer.
//! - Every run that reached a backend is one `ai_usage` row: tokens and an estimated cost, or
//!   "free" on this computer, or one run of the ChatGPT plan's weekly cap. A cancelled HTTP
//!   run that never got its counts is recorded with estimated input tokens; a run cancelled
//!   before its first request (`SentFlag`) reached none, and has no row.
//! - The store is only opened before and after the model call, never across it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, Utc};
use pagelamp_core::ai::{AiFeature, BlockReason, Destination, UsageRecord};
use pagelamp_core::ai_gate::{GatedContext, RenderedPrompt, text_block};
use pagelamp_core::store::{GenerationRecord, GenerationStatus, Store, usage_cutoff};
use pagelamp_llm::estimate::{cjk_tenths, count_tokens_upper, usage_cost};
use pagelamp_llm::request::Notice;
use pagelamp_llm::{
    CancellationToken, GenerateRequest, LlmError, MaySend, OutputSpec, StopReason, StreamEvent,
    Usage,
};

use super::settings::backend_key;
use super::{BackendRef, GenEvent, GenNoticeCode, GenStage, ModelChoice, TokenUsage};
use crate::activity::ActivityGuard;
use crate::{App, AppError, AppErrorKind, Result};

/// What a model said in the last run, word for word, and how its answer ended
/// (`App::keep_raw_answers`).
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawAnswer {
    /// Every call's text, a repair's after the answer it repairs.
    pub text: String,
    /// "complete", "max_tokens", "refusal", "content_filter"; `None` for a call that failed, or
    /// whose answer didn't fit the format.
    pub stop: Option<&'static str>,
}

/// The runs in progress in this process, by generation id. A batch ("Read syllabi for N
/// courses") is a run too: its token is the parent of each course's run, so stopping the batch
/// stops the course being read.
#[derive(Default)]
pub(crate) struct Runs(Mutex<HashMap<String, Running>>);

/// One run in progress.
struct Running {
    cancel: CancellationToken,
    /// The course whose materials it reads, once resolved (`Runs::reads_course`).
    course: Option<String>,
    /// Where they go, once the model setup is known.
    destination: Option<Destination>,
    /// It reads the materials the student picked for the course's calendar.
    calendar_sources: bool,
}

impl Runs {
    /// Register `id` (with a token of its own, or a child of `parent`'s); `busy` if a run with
    /// that id is still going.
    pub(crate) fn register(
        &self,
        id: &str,
        parent: Option<&CancellationToken>,
    ) -> Result<(Registration<'_>, CancellationToken)> {
        let mut running = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if running.contains_key(id) {
            return Err(AppError::new(
                AppErrorKind::Busy,
                "This is already running; wait for it or stop it first.",
            ));
        }
        let cancel = match parent {
            Some(parent) => parent.child_token(),
            None => CancellationToken::new(),
        };
        running.insert(
            id.to_string(),
            Running {
                cancel: cancel.clone(),
                course: None,
                destination: None,
                calendar_sources: false,
            },
        );
        Ok((
            Registration {
                runs: self,
                id: id.to_string(),
            },
            cancel,
        ))
    }

    /// Stop run `id` (and its children); false when nothing with that id runs.
    pub(crate) fn cancel(&self, id: &str) -> bool {
        let running = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match running.get(id) {
            Some(run) => {
                run.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Stop every run of this process ("Remove all AI data"); returns how many.
    pub(crate) fn cancel_all(&self) -> usize {
        let running = self.0.lock().unwrap_or_else(|e| e.into_inner());
        running.values().inspect(|run| run.cancel.cancel()).count()
    }

    /// Run `id` reads `course_id`'s materials (for `destination`, when known).
    pub(crate) fn reads_course(&self, id: &str, course_id: &str, destination: Option<Destination>) {
        let mut running = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(run) = running.get_mut(id) {
            run.course = Some(course_id.to_string());
            if destination.is_some() {
                run.destination = destination;
            }
        }
    }

    /// Run `id` is a syllabus reading: it reads the student's calendar sources.
    pub(crate) fn reads_calendar_sources(&self, id: &str) {
        let mut running = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(run) = running.get_mut(id) {
            run.calendar_sources = true;
        }
    }

    /// Stop the syllabus readings of `course_id`; returns how many.
    pub(crate) fn cancel_calendar_readings(&self, course_id: &str) -> usize {
        let running = self.0.lock().unwrap_or_else(|e| e.into_inner());
        running
            .values()
            .filter(|run| run.calendar_sources && run.course.as_deref() == Some(course_id))
            .inspect(|run| run.cancel.cancel())
            .count()
    }

    /// Stop the runs that read `course_id` (with `cloud_only`, those sending to the cloud);
    /// returns how many.
    pub(crate) fn cancel_course(&self, course_id: &str, cloud_only: bool) -> usize {
        let running = self.0.lock().unwrap_or_else(|e| e.into_inner());
        running
            .values()
            .filter(|run| run.course.as_deref() == Some(course_id))
            .filter(|run| !cloud_only || run.destination == Some(Destination::Cloud))
            .inspect(|run| run.cancel.cancel())
            .count()
    }
}

/// Unregisters its run when dropped (also on an early `?` or a panic).
pub(crate) struct Registration<'a> {
    runs: &'a Runs,
    id: String,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let mut running = self.runs.0.lock().unwrap_or_else(|e| e.into_inner());
        running.remove(&self.id);
    }
}

/// A registered run (`App::register_run`); dropping it ends the run.
pub(crate) struct RunGuard<'a> {
    _registration: Registration<'a>,
    /// `None` for a run of a batch: the batch's item stands for it.
    _activity: Option<ActivityGuard>,
}

/// The backend of a run, as the run found it when it read its model choice. A provider set up again
/// after it was removed has the same id (it follows from the service and its address), so the time
/// it was added tells the two apart.
#[derive(Clone, Debug)]
pub(crate) struct RunBackend {
    backend: BackendRef,
    /// `None` for a backend that isn't a provider the student added.
    added_at: Option<DateTime<Utc>>,
}

impl RunBackend {
    /// `backend` as it is now: call it in the store read that reads the run's choice.
    pub(crate) fn of(store: &Store, backend: &BackendRef) -> pagelamp_core::Result<Self> {
        Ok(Self {
            backend: backend.clone(),
            added_at: added_at(store, backend)?,
        })
    }

    /// Whether the run's provider went while it ran (`ai remove`, from this or another process),
    /// also when the same one was added again since. Every store step of a run asks this.
    pub(crate) fn gone(&self, store: &Store) -> pagelamp_core::Result<bool> {
        Ok(match &self.backend {
            BackendRef::Provider { .. } => {
                // Not "added later": the clock may have been set back in between.
                self.added_at.is_none() || added_at(store, &self.backend)? != self.added_at
            }
            _ => false,
        })
    }
}

fn added_at(store: &Store, backend: &BackendRef) -> pagelamp_core::Result<Option<DateTime<Utc>>> {
    let BackendRef::Provider { provider_id } = backend else {
        return Ok(None);
    };
    Ok(store.model_provider(provider_id)?.map(|row| row.created_at))
}

/// What a feature asks of one run.
pub(crate) struct RunRequest<'a> {
    pub generation_id: &'a str,
    /// The run's token (`App::register_run`).
    pub cancel: &'a CancellationToken,
    /// The feature's gate once more, before the prompt is sent each time: another process may
    /// have changed what it decides since (the token only knows this one).
    pub may_send: MaySend,
    pub feature: AiFeature,
    pub choice: &'a ModelChoice,
    /// The choice's backend as the run found it: a run of a provider removed since writes nothing.
    pub backend: &'a RunBackend,
    /// Where the model runs, as the run decided it before building its context
    /// (`App::run_destination`): the run's "on this computer" label and its billing follow it,
    /// never the provider's address alone.
    pub destination: Destination,
    pub prompt: RenderedPrompt,
    pub output: OutputSpec,
    pub max_output_tokens: u32,
}

/// What an explanation, a study plan or a weekly note asks again while it runs, of what is
/// stored then (another process may have changed it): before each request (`App::may_send`) and
/// before its end is stored (`App::record_ending`).
#[derive(Clone)]
pub(crate) struct RunGate {
    backend: RunBackend,
    /// The courses its prompt is about.
    courses: Vec<String>,
    /// Where it sends their materials' text; `None`: their structure only, which question (b)
    /// isn't about.
    text_to: Option<Destination>,
}

/// What a `RunGate` finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GateNow {
    Open,
    /// A course may not be sent any more: hidden, or removed and not purged yet; for a run that
    /// sends text also its AI settings (`text_block`).
    Closed,
    CourseGone,
    ProviderGone,
}

impl RunGate {
    /// The gate of a run that sends the text of one course's materials to `destination`.
    pub(crate) fn text_of(course_id: &str, destination: Destination, backend: &RunBackend) -> Self {
        Self {
            backend: backend.clone(),
            courses: vec![course_id.to_string()],
            text_to: Some(destination),
        }
    }

    /// The gate of a run that sends only the structure of the courses in `context`, a weekly
    /// note's also the titles of today's study plan items.
    pub(crate) fn structure_of(context: &GatedContext, backend: &RunBackend) -> Self {
        Self {
            backend: backend.clone(),
            courses: context.course_ids().map(str::to_string).collect(),
            text_to: None,
        }
    }

    fn ask(&self, store: &Store) -> pagelamp_core::Result<GateNow> {
        let mut closed = false;
        for id in &self.courses {
            let Some(course) = store.get_course(id)? else {
                return Ok(GateNow::CourseGone);
            };
            closed |= match self.text_to {
                Some(destination) => text_block(&course, destination).is_some(),
                None => course.hidden,
            };
        }
        Ok(if self.backend.gone(store)? {
            GateNow::ProviderGone
        } else if closed {
            GateNow::Closed
        } else {
            GateNow::Open
        })
    }
}

/// A finished run: the answer as it came (the feature validates it) and its provenance.
#[derive(Clone, Debug)]
pub(crate) struct RunOutcome {
    /// The parsed answer of a JSON run.
    pub json: Option<serde_json::Value>,
    pub backend_label: String,
    /// The model that answered (Codex may fall back from a retired default).
    pub model: String,
    pub on_device: bool,
    /// What it used and cost (`GenerationMeta`).
    pub cost: RunCost,
}

/// A run's counts as the facade shows them, and its cost as its usage row has it.
#[derive(Clone, Debug, Default)]
pub(crate) struct RunCost {
    pub usage: TokenUsage,
    /// micro-USD: 0 on this computer, `None` unpriced or on the ChatGPT plan.
    pub micro_usd: Option<u64>,
    /// The counts are estimates (the provider didn't report them).
    pub estimated: bool,
}

/// Whether a request of a run was let go.
pub(crate) struct SentFlag(Arc<AtomicBool>);

impl SentFlag {
    /// `may_send` for the whole run (its retries and its repair too), noted in the flag when it
    /// lets a request go. A run that was stopped meanwhile sends nothing more either.
    pub(crate) fn noting(may_send: MaySend, cancel: &CancellationToken) -> (MaySend, SentFlag) {
        let sent = Arc::new(AtomicBool::new(false));
        let (flag, cancel) = (SentFlag(Arc::clone(&sent)), cancel.clone());
        let noting = move || {
            let may = !cancel.is_cancelled() && may_send();
            sent.fetch_or(may, Ordering::Relaxed);
            may
        };
        (Arc::new(noting), flag)
    }

    pub(crate) fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// How a run's cost is known, for its usage row.
#[derive(Clone, Copy)]
pub(crate) enum Billing<'a> {
    /// An API key: the price list's cost, if the model has one.
    Priced(&'a pagelamp_llm::ProviderProfile),
    /// A model on this computer.
    OnDevice,
    /// A model that a server on this computer runs in the cloud: the price list doesn't know it
    /// (it would count the server as free).
    Unpriced,
    /// A run of the ChatGPT plan (its weekly cap counts it).
    Plan,
}

impl App {
    /// Keep what the model of the last run said, in memory, for `raw_answer`. For the evaluation
    /// of the prompts alone, which shows why an answer was thrown away: no shell calls it.
    #[doc(hidden)]
    pub fn keep_raw_answers(&self) {
        *self.raw() = Some(RawAnswer::default());
    }

    /// What the model of the last run said; `None` unless `keep_raw_answers` was called.
    #[doc(hidden)]
    pub fn raw_answer(&self) -> Option<RawAnswer> {
        self.raw().clone()
    }

    fn raw(&self) -> MutexGuard<'_, Option<RawAnswer>> {
        let raw = self.state.raw_answer.lock();
        raw.unwrap_or_else(|e| e.into_inner())
    }

    /// Register run `id` (a generation, or a batch of them) until the returned guard drops:
    /// `busy` if `id` already runs. With `parent` (its batch), stopping the batch stops it too,
    /// and the batch's `activity()` item stands for it.
    pub(crate) fn register_run(
        &self,
        id: &str,
        parent: Option<&CancellationToken>,
    ) -> Result<(RunGuard<'_>, CancellationToken)> {
        let (registration, cancel) = self.state.runs.register(id, parent)?;
        let activity = parent.is_none().then(|| self.begin_generation(id));
        Ok((
            RunGuard {
                _registration: registration,
                _activity: activity,
            },
            cancel,
        ))
    }

    /// Run `request` on its backend (see the module docs). The caller has registered the run,
    /// gated the context and checked every block; `on_event` gets the run's progress.
    pub(crate) async fn run_model(
        &self,
        request: RunRequest<'_>,
        on_event: &(dyn Fn(GenEvent) + Send + Sync),
    ) -> Result<RunOutcome> {
        // The one door every feature's prompt goes out through: text the gate cleared for a
        // model on this computer never reaches a cloud model by a mix-up.
        if !request.prompt.may_go_to(request.destination) {
            return Err(AppError::new(
                AppErrorKind::Internal,
                "This prompt was made for a model on this computer: nothing was sent.",
            ));
        }
        let cancel = request.cancel.clone();
        match &request.choice.backend {
            BackendRef::Codex => {
                // Every feature checks `run_blocks` first (`codex_blocks`); this is the last
                // line for a build that doesn't offer the ChatGPT plan.
                self.require_chatgpt_plan()?;
                self.codex_run(&request, on_event, &cancel).await
            }
            BackendRef::Provider { .. } => self.http_run(request, on_event, &cancel).await,
            BackendRef::ClaudeCode => Err(AppError::blocked(
                BlockReason::BackendDisabledInThisBuild,
                "The Claude plan isn't available in this build yet.",
            )),
        }
    }

    /// Stop run `id` (a generation or a batch); false when nothing with that id runs.
    pub(crate) fn cancel_run(&self, id: &str) -> bool {
        self.state.runs.cancel(id)
    }

    /// Run `id` reads `course_id`'s materials, sent to `destination` once that is known. Call
    /// it right after resolving the course and BEFORE the gate reads the course's settings:
    /// a change committed before the gate reads them is blocked by the gate, one after is
    /// stopped by `stop_course_runs`.
    pub(crate) fn run_reads_course(
        &self,
        id: &str,
        course_id: &str,
        destination: Option<Destination>,
    ) {
        self.state.runs.reads_course(id, course_id, destination);
    }

    /// The course's AI settings changed, or it was removed (after that is stored): stop this
    /// process's runs that read it. `cloud_only` (question (b) is no longer "allowed"): only
    /// those sending to a cloud model; a run whose destination isn't known yet meets the new
    /// answer at its gate.
    pub(crate) fn stop_course_runs(&self, course_id: &str, cloud_only: bool) -> usize {
        self.state.runs.cancel_course(course_id, cloud_only)
    }

    /// The student removed a material from a course's calendar sources (after the change is
    /// stored): stop this process's syllabus readings of it, other runs go on.
    pub(crate) fn stop_calendar_readings(&self, course_id: &str) -> usize {
        self.state.runs.cancel_calendar_readings(course_id)
    }

    async fn http_run(
        &self,
        request: RunRequest<'_>,
        on_event: &(dyn Fn(GenEvent) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<RunOutcome> {
        let provider = self.provider_for(&request.choice.backend)?;
        let backend_label = provider.row.label.clone();
        let profile = provider.profile.clone();
        let on_device = request.destination == Destination::OnDevice;
        let (may_send, sent) = SentFlag::noting(request.may_send, cancel);
        let backend = provider.backend()?.with_may_send(may_send);
        let model = request.choice.model.clone();
        on_event(GenEvent::Started {
            generation_id: request.generation_id.to_string(),
            backend_label: backend_label.clone(),
            model: model.clone(),
            on_device,
        });
        on_event(GenEvent::Stage {
            stage: GenStage::WaitingForModel,
        });
        // Counted before the prompt moves into the request, for a run cancelled before the
        // provider reported its counts.
        let input_upper = count_tokens_upper(
            &format!(
                "{}{}",
                request.prompt.instructions(),
                request.prompt.user_text()
            ),
            cjk_tenths(profile.wire),
        );
        let text_answer = request.output == OutputSpec::Text;
        if let Some(raw) = &mut *self.raw() {
            *raw = RawAnswer::default();
        }
        let forward = |event: StreamEvent| match event {
            StreamEvent::TextDelta(text) => {
                if let Some(raw) = &mut *self.raw() {
                    raw.text.push_str(&text);
                }
                if text_answer {
                    on_event(GenEvent::TextDelta { text });
                }
            }
            StreamEvent::Notice(Notice::JsonFallback) => on_event(GenEvent::Notice {
                code: GenNoticeCode::JsonFallback,
            }),
            StreamEvent::Notice(Notice::Repairing) => on_event(GenEvent::Stage {
                stage: GenStage::Repairing,
            }),
            _ => {}
        };
        let result = backend
            .generate(
                GenerateRequest {
                    model: model.clone(),
                    prompt: request.prompt,
                    output: request.output,
                    effort: request.choice.effort,
                    max_output_tokens: request.max_output_tokens,
                },
                &forward,
                cancel.clone(),
            )
            .await;
        let billing = if on_device {
            Billing::OnDevice
        } else if profile.on_device() {
            Billing::Unpriced
        } else {
            Billing::Priced(&profile)
        };
        match result {
            Ok(outcome) => {
                if let Some(raw) = &mut *self.raw() {
                    raw.stop = Some(match outcome.stop {
                        StopReason::Complete => "complete",
                        StopReason::MaxTokens => "max_tokens",
                        StopReason::Refusal(_) => "refusal",
                        StopReason::ContentFilter => "content_filter",
                    });
                }
                let cost = self.record_run_usage(
                    request.backend,
                    &model,
                    request.feature,
                    outcome.usage,
                    billing,
                    "ok",
                )?;
                on_event(GenEvent::Usage { usage: cost.usage });
                Ok(RunOutcome {
                    json: outcome.json,
                    backend_label,
                    model: outcome.model_reported.unwrap_or(model),
                    on_device,
                    cost,
                })
            }
            Err(LlmError::Cancelled) if !sent.get() => Err(AppError::cancelled()),
            Err(LlmError::Cancelled) => {
                let estimated = Usage {
                    input_uncached: input_upper,
                    estimated: true,
                    ..Usage::default()
                };
                self.record_run_usage(
                    request.backend,
                    &model,
                    request.feature,
                    estimated,
                    billing,
                    "cancelled",
                )?;
                Err(AppError::cancelled())
            }
            Err(error) => {
                self.record_run_usage(
                    request.backend,
                    &model,
                    request.feature,
                    Usage::default(),
                    billing,
                    "failed",
                )?;
                Err(error.into())
            }
        }
    }

    /// Write a run's `ai_usage` row and return its counts and cost. A run whose provider went
    /// meanwhile (`RunBackend::gone`) writes nothing.
    pub(crate) fn record_run_usage(
        &self,
        backend: &RunBackend,
        model: &str,
        feature: AiFeature,
        usage: Usage,
        billing: Billing<'_>,
        outcome: &str,
    ) -> Result<RunCost> {
        let (micro_usd, cost_basis) = match billing {
            Billing::Priced(profile) => match usage_cost(profile, model, &usage) {
                Some(cost) => (Some(cost), "priced"),
                None => (None, "unpriced"),
            },
            Billing::OnDevice => (Some(0), "free_on_device"),
            Billing::Unpriced => (None, "unpriced"),
            Billing::Plan => (None, "plan"),
        };
        let store = self.write_store()?;
        let now = Utc::now();
        let record = UsageRecord {
            at: now,
            backend: backend_key(&backend.backend),
            model: model.to_string(),
            feature,
            input_uncached: usage.input_uncached,
            cache_read: usage.cache_read,
            cache_write: usage.cache_write,
            output: usage.output,
            reasoning: usage.reasoning,
            micro_usd,
            cost_basis: cost_basis.to_string(),
            estimated: usage.estimated,
            outcome: outcome.to_string(),
        };
        store.in_transaction(|store| {
            if backend.gone(store)? {
                return Ok(());
            }
            store.record_ai_usage(&record)
        })?;
        // The ledger's 13 months: older lines go with each new one (and at each sync). Never
        // an error for a run that ended.
        if let Err(err) = store.prune_ai_usage(usage_cutoff(now)) {
            tracing::warn!(target: "pagelamp::ai", "pruning the usage ledger failed: {err}");
        }
        Ok(RunCost {
            usage: TokenUsage {
                input_tokens: usage.input_uncached + usage.cache_read + usage.cache_write,
                cached_input_tokens: usage.cache_read,
                output_tokens: usage.output,
                reasoning_tokens: usage.reasoning,
            },
            micro_usd,
            estimated: usage.estimated,
        })
    }

    /// The `may_send` of a run with `gate`; a gate that can't be asked sends nothing.
    pub(crate) fn may_send(&self, gate: &RunGate) -> MaySend {
        let (app, gate) = (self.clone(), gate.clone());
        Arc::new(move || {
            let now = app
                .read_store()
                .and_then(|store| gate.ask(&store).map_err(Into::into));
            match now {
                Ok(now) => now == GateNow::Open,
                Err(err) => {
                    tracing::warn!("an AI run stops, its gate can't be asked: {err}");
                    false
                }
            }
        })
    }

    /// The last store step of a run with `gate`: its end (`record`), kept as the gate finds it
    /// then. A course deleted or a provider removed while it ran: nothing is kept, and the error
    /// says how it ended instead (`while_`: what it was doing). Stopped, or a course that may not
    /// be sent any more: it is kept as cancelled, without what it wrote.
    pub(crate) fn record_ending(
        &self,
        gate: &RunGate,
        cancel: &CancellationToken,
        record: &GenerationRecord,
        while_: &str,
    ) -> Result<()> {
        let now = self.write_store()?.in_transaction(|store| {
            let now = match gate.ask(store)? {
                GateNow::Open if cancel.is_cancelled() => GateNow::Closed,
                now => now,
            };
            match now {
                GateNow::Open => store.record_generation(record)?,
                GateNow::Closed => store.record_generation(&GenerationRecord {
                    status: GenerationStatus::Cancelled,
                    output_json: None,
                    error_kind: None,
                    ..record.clone()
                })?,
                GateNow::CourseGone | GateNow::ProviderGone => {}
            }
            Ok(now)
        })?;
        match now {
            GateNow::Open => Ok(()),
            GateNow::Closed | GateNow::CourseGone => Err(AppError::cancelled()),
            GateNow::ProviderGone => Err(not_kept(while_)),
        }
    }
}

/// How a run whose provider went while it ran ends: `while_` says what it was doing.
pub(crate) fn not_kept(while_: &str) -> AppError {
    AppError::new(
        AppErrorKind::Cancelled,
        format!("AI data was removed while {while_}: the model's answer wasn't kept."),
    )
}

/// A generation id as a Codex run folder name: letters, digits, `-` and `_` only.
pub(crate) fn run_folder_name(generation_id: &str) -> String {
    let safe: String = generation_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(64)
        .collect();
    format!("gen-{safe}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_course_s_runs_stop_together_and_question_b_stops_only_cloud_runs() {
        let runs = Runs::default();
        let mut tokens = Vec::new();
        let mut guards = Vec::new();
        for (id, course, destination) in [
            ("cloud", Some("A"), Some(Destination::Cloud)),
            ("local", Some("A"), Some(Destination::OnDevice)),
            ("gating", Some("A"), None),
            ("other", Some("B"), Some(Destination::Cloud)),
            ("unresolved", None, None),
        ] {
            let (guard, cancel) = runs.register(id, None).unwrap();
            if let Some(course) = course {
                runs.reads_course(id, course, destination);
            }
            guards.push(guard);
            tokens.push((id, cancel));
        }
        let stopped = |tokens: &[(&str, CancellationToken)]| -> Vec<String> {
            tokens
                .iter()
                .filter(|(_, cancel)| cancel.is_cancelled())
                .map(|(id, _)| id.to_string())
                .collect()
        };
        assert_eq!(runs.cancel_course("A", true), 1);
        assert_eq!(stopped(&tokens), ["cloud"]);
        assert_eq!(runs.cancel_course("A", false), 3);
        assert_eq!(stopped(&tokens), ["cloud", "local", "gating"]);
        assert_eq!(runs.cancel_course("C", false), 0);
        drop(guards);
        assert_eq!(runs.cancel_course("B", false), 0, "finished runs are gone");
    }

    #[test]
    fn a_removed_calendar_source_stops_only_that_course_s_syllabus_readings() {
        let runs = Runs::default();
        let (_reading, reading) = runs.register("reading", None).unwrap();
        runs.reads_course("reading", "A", None);
        runs.reads_calendar_sources("reading");
        let (_other, other) = runs.register("other-course", None).unwrap();
        runs.reads_course("other-course", "B", None);
        runs.reads_calendar_sources("other-course");
        let (_explaining, explaining) = runs.register("not-a-reading", None).unwrap();
        runs.reads_course("not-a-reading", "A", None);
        assert_eq!(runs.cancel_calendar_readings("A"), 1);
        assert!(reading.is_cancelled());
        assert!(!other.is_cancelled() && !explaining.is_cancelled());
    }

    #[test]
    fn a_run_id_is_registered_once_and_cancelled_by_id() {
        let runs = Runs::default();
        let (registration, cancel) = runs.register("gen-1", None).unwrap();
        assert!(matches!(runs.register("gen-1", None), Err(e) if e.kind == AppErrorKind::Busy));
        assert!(!runs.cancel("other"));
        assert!(runs.cancel("gen-1"));
        assert!(cancel.is_cancelled());
        drop(registration);
        assert!(runs.register("gen-1", None).is_ok(), "free again");
    }

    #[test]
    fn stopping_a_batch_stops_its_current_run() {
        let runs = Runs::default();
        let (_batch, batch_token) = runs.register("batch-1", None).unwrap();
        let (_child, child_token) = runs.register("batch-1:0", Some(&batch_token)).unwrap();
        assert!(runs.cancel("batch-1"));
        assert!(child_token.is_cancelled());
    }

    #[test]
    fn run_folders_are_safe_names() {
        assert_eq!(run_folder_name("7f3a-b2_c"), "gen-7f3a-b2_c");
        assert_eq!(run_folder_name("../../etc"), "gen-------etc");
    }

    /// A prompt built for a model on this computer holds text nobody allowed for the cloud: no
    /// backend gets it as a cloud run, whatever a feature passes along.
    #[tokio::test]
    async fn a_prompt_for_a_model_here_is_never_sent_to_a_cloud_model() {
        use pagelamp_core::ai_gate::{ContextBudget, assemble, week_context};
        use pagelamp_core::model::*;
        use pagelamp_core::secrets::MemorySecrets;
        use pagelamp_core::views::AsOf;
        use std::sync::Arc;

        let temp = tempfile::tempdir().unwrap();
        let app =
            App::open_at_with_secrets(temp.path().into(), Arc::new(MemorySecrets::new())).unwrap();
        let store = app.write_store().unwrap();
        let (course, material) = ("folder:demo/course/DEMO101", "folder:demo/material/notes");
        store
            .upsert_source(&SourceRecord {
                id: "folder:demo".into(),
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
                id: course.into(),
                source_id: "folder:demo".into(),
                external_id: "DEMO101".into(),
                code: None,
                name: "Demo".into(),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        store
            .upsert_material(&MaterialUpsert {
                id: material.into(),
                course_id: course.into(),
                module_id: None,
                kind: MaterialKind::File,
                title: "Notes".into(),
                url: None,
                local_path: None,
                mime: None,
                published_at: None,
                week_hint: Some(3),
            })
            .unwrap();
        store
            .set_text_state(material, TextStatus::Ok, None, Some("hash"))
            .unwrap();
        let chunk = Chunk {
            material_id: material.into(),
            ord: 0,
            locator: None,
            text: "Stomata open in light.".into(),
        };
        store.replace_chunks(material, &[chunk]).unwrap();
        let budget = ContextBudget { max_chars: 1_000 };
        let here = Destination::OnDevice;
        let context =
            week_context(&store, course, Some(3), AsOf::now_local(), here, budget).unwrap();
        drop(store);
        let choice = ModelChoice {
            backend: BackendRef::ClaudeCode,
            model: "any".into(),
            effort: pagelamp_core::ai::Effort::Lowest,
        };
        let backend = RunBackend {
            backend: choice.backend.clone(),
            added_at: None,
        };
        let cancel = CancellationToken::new();
        for (destination, kind) in [
            (Destination::Cloud, AppErrorKind::Internal),
            // Past the door: this backend isn't in the build.
            (Destination::OnDevice, AppErrorKind::Blocked),
        ] {
            let request = RunRequest {
                generation_id: "gen-1",
                cancel: &cancel,
                may_send: Arc::new(|| true),
                feature: AiFeature::CourseCalendar,
                choice: &choice,
                backend: &backend,
                destination,
                prompt: assemble("Explain.", &context, None),
                output: OutputSpec::Text,
                max_output_tokens: 10,
            };
            let err = app.run_model(request, &|_| {}).await.unwrap_err();
            assert_eq!(err.kind, kind, "{destination:?}");
        }
    }
}
