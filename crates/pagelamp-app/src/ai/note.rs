//! The AI weekly note (model-access design §5.3; beta.2): a few sentences on the days it covers
//! and up to three things to focus on, from the courses' structure and the study plan's progress
//! only (`note_context`: never material text, for every course whatever its AI state).
//!
//! - It covers the day it is written and the 7 after it (`note_days`), on every weekday, and is
//!   kept with the first and the last of them, so that no surface works them out.
//! - `write_weekly_note`: started by a click, registered as a run and gated like every run;
//!   the answer is schema-constrained JSON. Focus items that would produce graded work are left
//!   out, a course id the context doesn't have is dropped, and an empty note is `bad_output`.
//!   The note is stored with its AI label (`meta`); the latest 5 runs are kept.
//! - "Prepare it when I open PageLamp on Monday" (`set_prepare_weekly_note_on_monday`): an
//!   opt-in for the student's own API key or a model on this computer only (modes C and D).
//!   The ChatGPT and Claude plans never run in the background (plan D27, revised 2026-09-29).
//!   `startup_tasks` says when to prepare it: the opt-in is on, the note's model allows it,
//!   it is Monday in the reminder zone (wall-clock, so a DST change doesn't move it), no
//!   automatic note was tried yet that Monday, there is no note of that day, and there is
//!   something to write about. Every surface then calls `write_weekly_note` with `automatic`,
//!   which checks the same again and sends one request a Monday at most, whatever comes of it (a
//!   surface that asks again every hour never repeats a failed, paid run). A week with nothing
//!   to write about records no try, so a course synced later that Monday still gets its note.
//!   An automatic run never goes over the budget.
//! - The Monday is taken as the run's first request is let go, in one transaction with the
//!   check that it is still free (`MondayTry`), or at the end of a run that ends by itself
//!   before that (over the budget, the model's server not there, stopped). So a PageLamp that
//!   is closed while it still gathers leaves the Monday free: the next start writes the note.
//!   One closed after the request sends no second one; `WeeklyNoteSettings::cut_off_on` says
//!   so, and the student can write the note by hand.
//! - Nobody started an automatic run, so it never makes the system ask for the keychain's
//!   password. Where it would ask before it gives out the API key, the run is `Blocked(KeychainAsks)`
//!   before any request, and leaves the Monday free: a note the student starts asks them.
//! - Nothing to write about (no active course, no deadline in the next 7 days, no plan item)
//!   is `Blocked(NothingToWrite)`, which `estimate_generation` already says before the click.
//! - `weekly_notes`, `delete_weekly_note`; `delete_generated` covers notes too.

use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use chrono::{Datelike, NaiveDate, SubsecRound, TimeDelta, Utc, Weekday};
use pagelamp_core::ai::{AiFeature, BlockReason, ModelErrorKind};
use pagelamp_core::ai_gate::{
    AnswerLanguage, ContextManifest, ContextSummary, GateError, GatedContext, assemble_in,
    note_context, note_days,
};
use pagelamp_core::model::Timestamp;
use pagelamp_core::planner::{focus_produces_graded_work, without_graded_sentences};
use pagelamp_core::store::{GenerationRecord, GenerationStatus, Store};
use pagelamp_core::views::AsOf;
use pagelamp_llm::{CancellationToken, OutputSpec};
use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::estimate::NOTE_MAX_OUTPUT;
use super::ledger::{FirstRequest, UNFINISHED};
use super::prompts::{PROMPT_VERSION, WEEKLY_NOTE};
use super::run::{RunBackend, RunGate, RunRequest};
use super::settings::{NOTE_ON_MONDAY, NOTE_TRIED_ON, backend_key};
use super::{BackendRef, GenEvent, GenStage, GenerationMeta, ModelChoice, feature_choice};
use crate::{App, AppError, AppErrorKind, Result};

/// The most focus items kept.
pub const MAX_FOCUS_ITEMS: usize = 3;
/// The longest note kept (characters); a longer one is cut at a sentence end when it can be.
const MAX_NOTE_CHARS: usize = 1_200;
/// The same for one thing to focus on: a sentence.
const MAX_FOCUS_CHARS: usize = 240;
/// What a run was doing when its provider went (`not_kept`).
const WRITING: &str = "the weekly note was written";

/// Options of one weekly note run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct WeeklyNoteOptions {
    /// The UI's language, e.g. "en" or "zh-CN" (English for any other).
    pub ui_language: Option<String>,
    /// The student chose to go over the monthly budget for this run (never for `automatic`).
    pub override_budget: bool,
    /// Started because `startup_tasks().prepare_weekly_note` said so, not by a click: refused
    /// unless that still holds.
    pub automatic: bool,
}

/// A weekly note. `meta` is its AI label (backend, model, when, on this computer or not)
/// and what was sent.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct WeeklyNote {
    pub meta: GenerationMeta,
    /// The first day the note covers: the one it was written on (the student's date).
    pub from: NaiveDate,
    /// The last day it covers, a week later. Once that has passed, the note is out of date.
    pub to: NaiveDate,
    /// 2–5 sentences, plain text.
    pub text: String,
    /// The things to focus on in those days, the nearest deadline first (at most 3).
    pub focus: Vec<NoteFocus>,
    /// Prepared at launch on Monday (the opt-in), not by a click.
    pub automatic: bool,
    /// Sentences and focus items left out because they would produce graded work.
    pub graded_work_left_out: u32,
}

/// One thing to focus on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoteFocus {
    pub text: String,
    /// The course it is about, when it names one of the note's courses.
    pub course_id: Option<String>,
}

/// The weekly note's settings (Settings → AI).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WeeklyNoteSettings {
    /// "Prepare it when I open PageLamp on Monday", as the student set it.
    pub prepare_on_monday: bool,
    /// The note's model allows it now: an API key or a model on this computer (modes C and
    /// D). False with the ChatGPT or Claude plan, or no model chosen: then nothing is
    /// prepared, whatever `prepare_on_monday` says.
    pub prepare_on_monday_allowed: bool,
    /// Today (the student's date), if Monday's note was asked for today and PageLamp was closed
    /// before it was there: it isn't asked for again by itself, but can be written by hand.
    /// `None` once a note was written today, and on any other day.
    #[serde(default)]
    pub cut_off_on: Option<NaiveDate>,
}

/// The one try of a Monday's automatic note, of one run.
struct MondayTry {
    today: NaiveDate,
    /// This run took the Monday, or found it taken.
    settled: Mutex<Option<Taken>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Taken {
    ByThisRun,
    /// By another run (another PageLamp), or the student turned the setting off meanwhile.
    Before,
}

impl MondayTry {
    fn new(today: NaiveDate) -> Arc<Self> {
        Arc::new(Self {
            today,
            settled: Mutex::default(),
        })
    }

    /// Takes the Monday if it is free, in the caller's transaction.
    fn take(&self, app: &App, store: &Store) -> pagelamp_core::Result<Taken> {
        let taken = if app.monday_open(store, self.today)? {
            store.set_setting(NOTE_TRIED_ON, &self.today)?;
            Taken::ByThisRun
        } else {
            Taken::Before
        };
        *self.settled() = Some(taken);
        Ok(taken)
    }

    fn settled(&self) -> MutexGuard<'_, Option<Taken>> {
        self.settled.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lost(&self) -> bool {
        *self.settled() == Some(Taken::Before)
    }
}

/// An automatic run that isn't due (any more).
fn not_due() -> AppError {
    AppError::new(
        AppErrorKind::Invalid,
        "The weekly note isn't due to be prepared now.",
    )
}

/// The model's answer (schema-constrained).
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub(crate) struct NoteAnswer {
    /// 2–5 sentences.
    pub note: String,
    /// One to three things to do, the nearest deadline first.
    pub focus: Vec<AnswerFocus>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub(crate) struct AnswerFocus {
    pub text: String,
    /// A course_id from the context, or null.
    pub course_id: Option<String>,
}

/// What a generation row keeps about what was sent (no text).
#[derive(Serialize)]
struct Summary<'a> {
    context: &'a ContextSummary,
    manifest: &'a ContextManifest,
}

impl App {
    /// Write a weekly note (see the module docs). `Blocked` for what stops a run (no model
    /// chosen, nothing to write about, the disclosure, the budget…); `Invalid` for an
    /// `automatic` run that isn't due; `Busy` while a run with `generation_id` goes on.
    pub async fn write_weekly_note(
        &self,
        generation_id: &str,
        options: WeeklyNoteOptions,
        on_event: impl Fn(GenEvent) + Send + Sync,
    ) -> Result<WeeklyNote> {
        self.write_weekly_note_at(Utc::now(), generation_id, options, on_event)
            .await
    }

    /// `write_weekly_note` as if it were `now` (tests: a Monday's automatic run).
    #[doc(hidden)]
    pub async fn write_weekly_note_at(
        &self,
        now: Timestamp,
        generation_id: &str,
        options: WeeklyNoteOptions,
        on_event: impl Fn(GenEvent) + Send + Sync,
    ) -> Result<WeeklyNote> {
        let result = self
            .write_note(now, generation_id, &options, &on_event)
            .await;
        on_event(GenEvent::Finished { ok: result.is_ok() });
        result
    }

    /// The kept weekly notes, newest first. A stored note that can't be read is skipped, with
    /// a warning that names its id (never its text).
    pub fn weekly_notes(&self) -> Result<Vec<WeeklyNote>> {
        let store = self.read_store()?;
        Ok(store
            .course_free_generations(AiFeature::WeeklyNote, Some(GenerationStatus::Accepted))?
            .into_iter()
            .filter_map(|record| {
                let note = record
                    .output_json
                    .as_deref()
                    .and_then(|json| serde_json::from_str(json).ok());
                if note.is_none() {
                    tracing::warn!(target: "pagelamp::ai", id = %record.id, "unreadable weekly note skipped");
                }
                note
            })
            .collect())
    }

    /// Delete one kept note. `NotFound` for an unknown id or one that isn't a weekly note.
    pub fn delete_weekly_note(&self, generation_id: &str) -> Result<()> {
        let store = self.write_store()?;
        let is_note = store
            .generation(generation_id)?
            .is_some_and(|record| record.feature == AiFeature::WeeklyNote);
        if !is_note || !store.delete_generation(generation_id)? {
            return Err(AppError::new(
                AppErrorKind::NotFound,
                format!("There is no weekly note {generation_id}."),
            ));
        }
        Ok(())
    }

    /// The weekly note's settings. A failed read is an error.
    pub fn weekly_note_settings(&self) -> Result<WeeklyNoteSettings> {
        self.weekly_note_settings_at(Utc::now())
    }

    /// `weekly_note_settings` as if it were `now` (tests: a Monday).
    #[doc(hidden)]
    pub fn weekly_note_settings_at(&self, now: Timestamp) -> Result<WeeklyNoteSettings> {
        let store = self.read_store()?;
        let today = self.local_as_of(now).today;
        Ok(WeeklyNoteSettings {
            prepare_on_monday: store.setting_or_absent(NOTE_ON_MONDAY)?.unwrap_or(false),
            prepare_on_monday_allowed: allows_background_runs(
                feature_choice(&store, AiFeature::WeeklyNote)?.as_ref(),
            ),
            cut_off_on: self.note_cut_off(&store, now)?.then_some(today),
        })
    }

    /// Whether today's automatic note was asked for and never came, since the PageLamp that
    /// asked is gone. The usage ledger tells: the row of such a run stays "unfinished", while a
    /// run that ended (written, failed, stopped) says how, and one that never asked (over the
    /// budget, no server) has no row.
    fn note_cut_off(&self, store: &Store, now: Timestamp) -> Result<bool> {
        let today = self.local_as_of(now).today;
        let is_today = |at: Timestamp| self.local_as_of(at).today == today;
        let tried_on: Option<NaiveDate> = store.setting_or_absent(NOTE_TRIED_ON)?;
        // The one being written now has such a row too.
        if tried_on != Some(today) || self.state.runs.writing_weekly_note() {
            return Ok(false);
        }
        let runs = store.course_free_generations(AiFeature::WeeklyNote, None)?;
        if runs.first().is_some_and(|run| is_today(run.created_at)) {
            return Ok(false);
        }
        let around = store.ai_usage_between(now - TimeDelta::days(2), now + TimeDelta::days(1))?;
        Ok(around.iter().any(|row| {
            row.feature == AiFeature::WeeklyNote && row.outcome == UNFINISHED && is_today(row.at)
        }))
    }

    /// Turn "prepare it when I open PageLamp on Monday" on or off. Turning it on is `Invalid`
    /// unless the note's model is an API key or a model on this computer (modes C and D, plan
    /// D27); turning it off always works.
    pub fn set_prepare_weekly_note_on_monday(&self, on: bool) -> Result<WeeklyNoteSettings> {
        {
            let store = self.write_store()?;
            if on
                && !allows_background_runs(feature_choice(&store, AiFeature::WeeklyNote)?.as_ref())
            {
                return Err(AppError::new(
                    AppErrorKind::Invalid,
                    "Preparing the note on Monday needs an API key or a model on this computer \
                     for weekly notes.",
                ));
            }
            store.set_setting(NOTE_ON_MONDAY, &on)?;
        }
        self.weekly_note_settings()
    }

    /// Whether a surface should prepare the weekly note now, at `now` (see the module docs).
    pub(crate) fn weekly_note_due(&self, now: Timestamp) -> Result<bool> {
        self.note_due_in(&self.read_store()?, self.local_as_of(now))
    }

    fn note_due_in(&self, store: &Store, at: AsOf) -> Result<bool> {
        Ok(at.today.weekday() == Weekday::Mon
            && allows_background_runs(feature_choice(store, AiFeature::WeeklyNote)?.as_ref())
            && self.monday_open(store, at.today)?
            // Last, as the heaviest: only on an opted-in Monday before its try.
            && has_something_to_write(store, at)?)
    }

    /// What the run asks as its first request is let go: this Monday, or nothing is sent.
    fn take_monday(&self, monday: &Arc<MondayTry>) -> FirstRequest {
        let (app, monday) = (self.clone(), Arc::clone(monday));
        Arc::new(move |store| Ok((monday.take(&app, store)? == Taken::Before).then(not_due)))
    }

    /// The opt-in is on, no automatic note was tried `today`, and none was written today (a
    /// note the student wrote first is this week's).
    fn monday_open(&self, store: &Store, today: NaiveDate) -> pagelamp_core::Result<bool> {
        let opted_in: bool = store.setting_or_absent(NOTE_ON_MONDAY)?.unwrap_or(false);
        let tried_on: Option<NaiveDate> = store.setting_or_absent(NOTE_TRIED_ON)?;
        if !opted_in || tried_on == Some(today) {
            return Ok(false);
        }
        let latest = store
            .course_free_generations(AiFeature::WeeklyNote, Some(GenerationStatus::Accepted))?;
        Ok(!latest
            .first()
            .is_some_and(|record| self.local_as_of(record.created_at).today == today))
    }

    async fn write_note(
        &self,
        now: Timestamp,
        generation_id: &str,
        options: &WeeklyNoteOptions,
        on_event: &(dyn Fn(GenEvent) + Send + Sync),
    ) -> Result<WeeklyNote> {
        // Registered until the note is stored.
        let (_run, cancel) = self.register_run(generation_id, None)?;
        self.state.runs.writes_weekly_note(generation_id);
        if !options.automatic {
            return self
                .write_registered_note(now, generation_id, &cancel, options, None, on_event)
                .await;
        }
        let at = self.local_as_of(now);
        // Not due: nothing is recorded, so a course synced later that Monday still gets its note.
        // Should the week empty between here and the run's own check, the run stops with
        // `Blocked(NothingToWrite)`: nothing is sent, its try is recorded, and the shells say
        // nothing.
        if !self.note_due_in(&self.read_store()?, at)? {
            return Err(not_due());
        }
        let monday = MondayTry::new(at.today);
        let result = self
            .write_registered_note(
                now,
                generation_id,
                &cancel,
                options,
                Some(&monday),
                on_event,
            )
            .await;
        match &result {
            // Nothing was asked, neither the model nor the student: the Monday stays free.
            Err(err) if err.blocked == Some(BlockReason::KeychainAsks) => {}
            // It ended by itself, with or without a request: that was this Monday's try.
            Err(_) => self.use_up(&monday),
            Ok(_) => {}
        }
        result
    }

    /// `monday` is over for the automatic note, unless its run settled that already. (After
    /// "Remove all AI data" the setting is gone and off: then nothing is written.)
    fn use_up(&self, monday: &MondayTry) {
        if monday.settled().is_some() {
            return;
        }
        let taken = self
            .write_store()
            .and_then(|store| Ok(store.in_transaction(|store| monday.take(self, store))?));
        if let Err(err) = taken {
            tracing::warn!(target: "pagelamp::ai", "Monday's try wasn't recorded: {:?}", err.kind);
        }
    }

    /// `write_note` once its run is registered; `monday` for an automatic one.
    async fn write_registered_note(
        &self,
        now: Timestamp,
        generation_id: &str,
        cancel: &CancellationToken,
        options: &WeeklyNoteOptions,
        monday: Option<&Arc<MondayTry>>,
        on_event: &(dyn Fn(GenEvent) + Send + Sync),
    ) -> Result<WeeklyNote> {
        on_event(GenEvent::Stage {
            stage: GenStage::BuildingContext,
        });
        let at = self.local_as_of(now);
        let started = now.trunc_subsecs(0);
        let covered = note_days(at.today);
        // The gate first, so a note with nothing to write about asks no model server anything;
        // the store isn't held across the model calls.
        let (choice, backend) = {
            let store = self.read_store()?;
            let Some(choice) = feature_choice(&store, AiFeature::WeeklyNote)? else {
                return Err(blocked(BlockReason::NoModelChosen));
            };
            gated_note_context(&store, at)?;
            let backend = RunBackend::of(&store, &choice.backend)?;
            (choice, backend)
        };
        // Where the model runs, decided by this run now (a model server here is asked for its
        // list): its note, its price and its label follow it. A note sends no material text.
        let destination = self.run_destination(&choice, cancel).await?;
        // An automatic run never goes over the budget.
        let override_budget = options.override_budget && !options.automatic;
        // The context again after that wait (up to Ollama's timeout): a course hidden or removed
        // meanwhile isn't sent.
        let (context, prompt, output) = {
            let store = self.read_store()?;
            let context = gated_note_context(&store, at)?;
            let language = ui_answer_language(options.ui_language.as_deref());
            let prompt = assemble_in(WEEKLY_NOTE, &context, None, Some(language));
            let output = note_output();
            if let Some(reason) = self.run_blocks(
                &store,
                &choice,
                destination,
                &prompt,
                &output,
                NOTE_MAX_OUTPUT,
                override_budget,
            )? {
                return Err(blocked(reason));
            }
            let (profile, _) = self.estimate_profile(&choice)?;
            let estimate = pagelamp_llm::estimate::estimate(
                &profile,
                &choice.model,
                &prompt,
                &output,
                choice.effort,
                NOTE_MAX_OUTPUT,
            );
            on_event(GenEvent::Context {
                summary: context.summary().clone(),
                input_tokens: Some(estimate.input_tokens),
            });
            (context, prompt, output)
        };
        // Asked again before each request and before the end is stored: the courses it describes
        // and those of today's plan items, none hidden or removed since, and the provider.
        let gate = RunGate::structure_of(&context, &backend);
        let run = self
            .run_model(
                RunRequest {
                    generation_id,
                    cancel,
                    may_send: self.may_send(&gate),
                    first_request: monday.map(|monday| self.take_monday(monday)),
                    feature: AiFeature::WeeklyNote,
                    choice: &choice,
                    backend: &backend,
                    destination,
                    prompt,
                    output,
                    max_output_tokens: NOTE_MAX_OUTPUT,
                    override_budget,
                },
                on_event,
            )
            .await;
        // Another PageLamp was quicker with this Monday's note: this run sent nothing, and it is
        // no failed one either.
        if monday.is_some_and(|monday| monday.lost()) {
            return Err(not_due());
        }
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
            feature: AiFeature::WeeklyNote,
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
                self.record_ending(&gate, cancel, &record(status, None, kind), WRITING)?;
                return Err(err);
            }
        };
        on_event(GenEvent::Stage {
            stage: GenStage::Validating,
        });
        let checked = run
            .json
            .clone()
            .and_then(|json| serde_json::from_value::<NoteAnswer>(json).ok())
            .and_then(|answer| checked_answer(answer, &context));
        let Some((text, focus, graded_work_left_out)) = checked else {
            let bad = ModelErrorKind::BadOutput;
            let failed = record(GenerationStatus::Failed, None, Some(bad.as_str()));
            self.record_ending(&gate, cancel, &failed, WRITING)?;
            return Err(AppError {
                model_error: Some(bad),
                ..AppError::new(
                    AppErrorKind::Model,
                    "The model's answer wasn't a weekly note.",
                )
            });
        };
        let note = WeeklyNote {
            meta: GenerationMeta {
                generation_id: generation_id.to_string(),
                feature: AiFeature::WeeklyNote,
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
            from: covered.start,
            to: covered.end,
            text,
            focus,
            automatic: options.automatic,
            graded_work_left_out,
        };
        let kept = record(
            GenerationStatus::Accepted,
            serde_json::to_string(&note).ok(),
            None,
        );
        self.record_ending(&gate, cancel, &kept, WRITING)?;
        Ok(note)
    }
}

/// The note's answer format.
pub(crate) fn note_output() -> OutputSpec {
    OutputSpec::for_type::<NoteAnswer>("weekly_note").unwrap_or(OutputSpec::Text)
}

/// Whether `choice` may run in the background: the student's own API key or a model on this
/// computer (modes C and D). The ChatGPT and Claude plans may not (plan D27).
fn allows_background_runs(choice: Option<&ModelChoice>) -> bool {
    matches!(
        choice.map(|choice| &choice.backend),
        Some(BackendRef::Provider { .. })
    )
}

/// The note text, the focus items and how many sentences and items were left out as graded work
/// (the note says what to do as well as the focus does); `None` when no note or no focus item is
/// left.
fn checked_answer(
    answer: NoteAnswer,
    context: &GatedContext,
) -> Option<(String, Vec<NoteFocus>, u32)> {
    let (text, graded_sentences) = without_graded_sentences(without_breaks(&answer.note).trim());
    let text = cut(&text, MAX_NOTE_CHARS);
    let mut focus = Vec::new();
    let mut graded_items = 0;
    for item in answer.focus {
        let item_text = without_breaks(&item.text);
        let item_text = item_text.trim();
        if item_text.is_empty() {
            continue;
        }
        if focus_produces_graded_work(item_text) {
            graded_items += 1;
            continue;
        }
        let course_id = item.course_id.map(|id| id.trim().to_string()).filter(|id| {
            context
                .summary()
                .courses
                .iter()
                .any(|course| course.course_id == *id)
        });
        focus.push(NoteFocus {
            text: cut(item_text, MAX_FOCUS_CHARS),
            course_id,
        });
    }
    focus.truncate(MAX_FOCUS_ITEMS);
    if text.is_empty() || (focus.is_empty() && graded_items == 0) {
        return None;
    }
    Some((text, focus, graded_sentences + graded_items))
}

/// `text` without the `<br>` a model sometimes ends a line with (also `</br>`, `<br/>`): the apps
/// show a note as plain text. Where one stood between two words, a space does. Nothing else in
/// angle brackets is touched: it may be the note's own words.
fn without_breaks(text: &str) -> String {
    static BREAK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\s*</?br\s*/?>\s*").expect("valid regex"));
    BREAK.replace_all(text, " ").into_owned()
}

/// `text` cut to `max` characters: at the last sentence end in the second half of them, else after
/// the last whole word, with "…".
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    let half = head.char_indices().nth(max / 2).map_or(0, |(at, _)| at);
    if let Some(end) = head.rfind(['.', '!', '?', '。', '！', '？'])
        && end >= half
    {
        return head[..end + head[end..].chars().next().map_or(1, char::len_utf8)].to_string();
    }
    // (Room for the "…"; Chinese has no spaces to cut at.)
    let room = head.char_indices().nth(max.saturating_sub(1));
    let room = &head[..room.map_or(0, |(at, _)| at)];
    let words = room.rfind(char::is_whitespace).filter(|at| *at >= half);
    format!("{}…", room[..words.unwrap_or(room.len())].trim_end())
}

/// The language of a note and a plan: the UI's when PageLamp speaks it, else English.
pub(crate) fn ui_answer_language(ui_language: Option<&str>) -> AnswerLanguage {
    match ui_language.map(str::to_ascii_lowercase).as_deref() {
        Some("zh" | "zh-cn" | "zh-hans" | "zh-hans-cn") => AnswerLanguage::SimplifiedChinese,
        _ => AnswerLanguage::English,
    }
}

/// The note's context, or `Blocked(NothingToWrite)` when there is nothing to write about (no
/// active course, no deadline in the next 7 days, no plan item): the one rule the estimate, a
/// run and `startup_tasks` share.
pub(crate) fn writable_note_context(
    store: &Store,
    at: AsOf,
) -> std::result::Result<GatedContext, GateError> {
    let context = note_context(store, at)?;
    if context.is_empty() {
        return Err(GateError::Blocked(BlockReason::NothingToWrite));
    }
    Ok(context)
}

/// `writable_note_context` for a run: a block or a store error as the run's error.
fn gated_note_context(store: &Store, at: AsOf) -> Result<GatedContext> {
    writable_note_context(store, at).map_err(|err| match err {
        GateError::Blocked(reason) => blocked(reason),
        GateError::Store(err) => err.into(),
    })
}

/// Whether the note has something to write about at `at` (`writable_note_context`).
fn has_something_to_write(store: &Store, at: AsOf) -> Result<bool> {
    match writable_note_context(store, at) {
        Ok(_) => Ok(true),
        Err(GateError::Blocked(_)) => Ok(false),
        Err(GateError::Store(err)) => Err(err.into()),
    }
}

fn blocked(reason: BlockReason) -> AppError {
    AppError::blocked(
        reason,
        match reason {
            BlockReason::NoModelChosen => "Choose a model for weekly notes first.",
            BlockReason::NothingToWrite => {
                "There is nothing to write about: no active course, no deadline in the next 7 \
                 days and no study plan item."
            }
            _ => "PageLamp can't start this weekly note.",
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_api_keys_and_local_models_may_run_in_the_background() {
        let choice = |backend| ModelChoice {
            backend,
            model: "m".into(),
            effort: pagelamp_core::ai::Effort::Lowest,
        };
        assert!(!allows_background_runs(None));
        assert!(!allows_background_runs(Some(&choice(BackendRef::Codex))));
        assert!(!allows_background_runs(Some(&choice(
            BackendRef::ClaudeCode
        ))));
        assert!(allows_background_runs(Some(&choice(
            BackendRef::Provider {
                provider_id: "ollama".into()
            }
        ))));
    }

    /// The student would read it: a note is shown as plain text.
    #[test]
    fn a_stray_line_break_tag_is_taken_out() {
        for (text, shown) in [
            ("Until the exam is done.</br>", "Until the exam is done."),
            (
                "One.<br>Two.<BR/>Three. <br /> Four.",
                "One. Two. Three. Four.",
            ),
            ("One.\n<br>\nTwo.", "One. Two."),
            ("<br><br>One.", "One."),
            // Words of a course or a title stay as they are.
            (
                "Go over <b>loops</b>, <brackets> and a < b.",
                "Go over <b>loops</b>, <brackets> and a < b.",
            ),
        ] {
            assert_eq!(without_breaks(text).trim(), shown);
        }
    }

    #[test]
    fn a_long_note_is_cut_at_a_sentence_end() {
        assert_eq!(cut("Short.", 10), "Short.");
        assert_eq!(cut("One two. Three four.", 12), "One two.");
        assert_eq!(cut("第一句很长。第二句很长", 8), "第一句很长。");
        // Not back to the first sentence of a long text.
        assert_eq!(
            cut("Hi. Read chapter four before class", 20),
            "Hi. Read chapter…"
        );
        assert_eq!(cut("no end at all here", 8), "no end…");
        assert_eq!(cut("很长很长很长很长的一句话", 6), "很长很长很…");
    }
}
