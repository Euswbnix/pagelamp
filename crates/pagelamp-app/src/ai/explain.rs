//! Weekly explanations (model-access design §5.2): one week of a course explained from its
//! materials' text, every paragraph citing the material it comes from.
//!
//! - `explain_week`: registered as a run from the start; gated (the course must be visible and
//!   `readable`; a cloud model reads it only once the student answered question (b) with
//!   "allowed", D37), and the gate asked again before every request and before the explanation is
//!   kept (`RunGate`); the materials that look like assessments are left out unless the student
//!   includes them. The answer is schema-constrained JSON: each paragraph's citation handles are
//!   resolved locally, unknown ones are dropped and counted, a paragraph left without one is
//!   dropped, and too many drops make it `bad_output`. Written in the output language (a
//!   setting: the UI's language or the course's).
//! - `explanation_materials`: the materials whose text an explanation by a cloud model would
//!   send, for question (b).
//! - `saved_explanations`: the kept explanations (5 per course and week), each marked `stale`
//!   when its materials changed or new ones appeared that week.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use chrono::SubsecRound;
use pagelamp_core::ai::{AiFeature, BlockReason, Destination, ModelErrorKind};
use pagelamp_core::ai_gate::{
    AnswerLanguage, ContextManifest, ContextSummary, GateError, GatedContext, LeftOutMaterial,
    assemble_in, course_block, week_changed, week_context_including,
};
use pagelamp_core::model::AiPolicy;
use pagelamp_core::store::{GenerationRecord, GenerationStatus};
use pagelamp_core::term::phase::week_starts_on;
use pagelamp_core::views::{self, AsOf, SessionLends};
use pagelamp_llm::OutputSpec;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::estimate::{explanation_budget, explanation_max_output};
use super::prompts::{PROMPT_VERSION, WEEKLY_EXPLANATION};
use super::run::{RunBackend, RunGate, RunRequest};
use super::settings::{OUTPUT_LANGUAGE, backend_key};
use super::{GenEvent, GenStage, GenerationMeta, feature_choice};
use crate::{App, AppError, AppErrorKind, Result};

/// The most check questions kept.
const MAX_CHECK_QUESTIONS: usize = 3;
/// What a run was doing when its provider went (`not_kept`).
const EXPLAINING: &str = "the week was explained";

/// The language explanations are written in (Settings → AI → Output language).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutputLanguage {
    /// The language the student uses PageLamp in (`ExplainOptions::ui_language`).
    #[default]
    Ui,
    /// The course materials' own language.
    Course,
}

/// Options of one explanation run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ExplainOptions {
    /// Materials the left-out list offered, to send this time ("include").
    pub include: Vec<String>,
    /// The UI's language, e.g. "en" or "zh-CN" (English for any other).
    pub ui_language: Option<String>,
    /// The student chose to go over the monthly budget for this run.
    pub override_budget: bool,
}

/// One week explained.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct WeeklyExplanation {
    pub meta: GenerationMeta,
    pub course_id: String,
    /// The week explained; `None` when the course's weeks are unknown (recent materials).
    pub week: Option<u32>,
    pub sections: Vec<ExplanationSection>,
    /// 2–3 short questions that check understanding.
    pub check_questions: Vec<String>,
    /// Materials not sent, and why ("include" sends one next time).
    pub left_out: Vec<LeftOutMaterial>,
    /// Its materials changed or new ones appeared since it was written: regenerate?
    pub stale: bool,
    /// Citations of handles the materials don't have, dropped (with any paragraph left
    /// without a citation).
    pub dropped_citations: u32,
    /// Paragraphs left out because they cite no material of the week.
    #[serde(default)]
    pub dropped_paragraphs: u32,
    /// The course's AI policy asks to cite AI use: the footer says so.
    pub cite_ai_use: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExplanationSection {
    pub heading: String,
    pub paragraphs: Vec<ExplanationParagraph>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExplanationParagraph {
    /// Markdown (a UI renders a subset, never raw HTML).
    pub text: String,
    /// At least one.
    pub citations: Vec<Citation>,
}

/// A material whose text an explanation would send (`explanation_materials`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExplanationMaterial {
    pub material_id: String,
    pub title: String,
    pub url: Option<String>,
    /// Only its beginning: the rest is over the length limit.
    pub in_part: bool,
}

/// A material a paragraph comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Citation {
    pub handle: String,
    pub material_id: String,
    pub title: String,
    pub locator: Option<String>,
    pub url: Option<String>,
}

/// The model's answer (schema-constrained).
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub(crate) struct ExplanationAnswer {
    pub sections: Vec<AnswerSection>,
    pub check_questions: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub(crate) struct AnswerSection {
    pub heading: String,
    pub paragraphs: Vec<AnswerParagraph>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub(crate) struct AnswerParagraph {
    pub text: String,
    /// Handles like "c3", at least one.
    pub citations: Vec<String>,
}

/// What a generation row keeps about what was sent (no text).
#[derive(Serialize, Deserialize)]
struct Summary {
    context: ContextSummary,
    manifest: ContextManifest,
}

impl App {
    /// Explain one week of `course` (`week`: default the course's default week). See the
    /// module docs. `Blocked` with the course's reason (hidden, prohibited, turned off, no
    /// readable materials, question (b) not answered "allowed" on a cloud backend) or what
    /// stops a run; `NotFound` for an unknown course; `Busy` while `generation_id` runs.
    pub async fn explain_week(
        &self,
        course: &str,
        week: Option<u32>,
        generation_id: &str,
        options: ExplainOptions,
        on_event: impl Fn(GenEvent) + Send + Sync,
    ) -> Result<WeeklyExplanation> {
        self.explain_week_at(
            AsOf::now_local(),
            course,
            week,
            generation_id,
            options,
            on_event,
        )
        .await
    }

    /// `explain_week` as if it were `at` (the evaluation of the prompts: a case has a day of its
    /// own).
    #[doc(hidden)]
    pub async fn explain_week_at(
        &self,
        at: AsOf,
        course: &str,
        week: Option<u32>,
        generation_id: &str,
        options: ExplainOptions,
        on_event: impl Fn(GenEvent) + Send + Sync,
    ) -> Result<WeeklyExplanation> {
        let result = self
            .write_explanation(at, course, week, generation_id, &options, &on_event)
            .await;
        on_event(GenEvent::Finished { ok: result.is_ok() });
        result
    }

    /// The materials whose text a model in the cloud would get for an explanation of `week`
    /// (default: the course's default week) with `include`: for question (b), which the student
    /// answers by looking at them. Their titles only: nothing is sent, and it doesn't matter yet
    /// what question (b) was answered. `Blocked` with the course's reason otherwise, or when no
    /// material of the week can be read.
    pub fn explanation_materials(
        &self,
        course: &str,
        week: Option<u32>,
        include: &[String],
    ) -> Result<Vec<ExplanationMaterial>> {
        let store = self.read_store()?;
        // The run's own selection within the cloud's length limit. Built for a model on this
        // computer, so it can't be sent to another (`RenderedPrompt::may_go_to`).
        let context = match week_context_including(
            &store,
            course,
            week,
            AsOf::now_local(),
            Destination::OnDevice,
            explanation_budget(Destination::Cloud),
            include,
        ) {
            Ok(context) => context,
            Err(GateError::Blocked(reason)) => return Err(blocked(reason)),
            Err(GateError::Store(err)) => return Err(err.into()),
        };
        let mut materials = Vec::new();
        for entry in &context.manifest().materials {
            let Some(material) = store.get_material(&entry.material_id)? else {
                continue;
            };
            let chunks = store.chunk_count(&entry.material_id)? as usize;
            materials.push(ExplanationMaterial {
                material_id: material.id,
                title: material.title,
                url: material.url,
                in_part: entry.chunk_ords.len() < chunks,
            });
        }
        Ok(materials)
    }

    /// The kept explanations of `course` for `week` (`None`: every week), newest first, each
    /// with `stale` computed now.
    pub fn saved_explanations(
        &self,
        course: &str,
        week: Option<u32>,
    ) -> Result<Vec<WeeklyExplanation>> {
        let store = self.read_store()?;
        let course = store.resolve_course_with(course, true)?;
        let at = AsOf::now_local();
        // One snapshot: the calendar in force now (a week it moved makes an explanation stale)
        // and each week's materials, read once per week however many explanations it has; what
        // the course's session lends is read once for all of them.
        store
            .in_read_transaction(|store| {
                let lends = SessionLends::of_session(store, &course, at, true)?;
                let term = views::course_timeline_with(store, &course, at, &lends)?.term;
                let mut listings: HashMap<Option<u32>, Vec<String>> = HashMap::new();
                let mut out = Vec::new();
                for record in store.generations_of(
                    AiFeature::WeeklyExplanation,
                    &course.id,
                    week,
                    GenerationStatus::Accepted,
                )? {
                    let Some(mut explanation) = record
                        .output_json
                        .as_deref()
                        .and_then(|json| serde_json::from_str::<WeeklyExplanation>(json).ok())
                    else {
                        continue;
                    };
                    let summary: Option<Summary> = record
                        .summary_json
                        .as_deref()
                        .and_then(|json| serde_json::from_str(json).ok());
                    let moved = record.week_starts_on.is_some()
                        && record.week.and_then(|week| week_starts_on(&term, week))
                            != record.week_starts_on;
                    explanation.stale = moved
                        || match summary {
                            Some(summary) => {
                                let considered: Vec<String> = summary
                                    .manifest
                                    .materials
                                    .iter()
                                    .map(|entry| entry.material_id.clone())
                                    .chain(
                                        summary
                                            .context
                                            .left_out
                                            .iter()
                                            .map(|m| m.material_id.clone()),
                                    )
                                    .collect();
                                let listed = match listings.entry(record.week) {
                                    Entry::Occupied(listed) => listed.into_mut(),
                                    Entry::Vacant(slot) => slot.insert(
                                        views::week_materials_with(
                                            store,
                                            &course.id,
                                            record.week,
                                            true,
                                            at,
                                            Some(&lends),
                                        )?
                                        .materials
                                        .into_iter()
                                        .map(|material| material.id)
                                        .collect(),
                                    ),
                                };
                                week_changed(store, &summary.manifest, &considered, listed)?
                            }
                            None => true,
                        };
                    out.push(explanation);
                }
                Ok(out)
            })
            .map_err(Into::into)
    }

    /// Delete one kept explanation (the history's "Delete"): its row, with the stored answer.
    /// `NotFound` for an unknown id or one that isn't an explanation.
    pub fn delete_explanation(&self, generation_id: &str) -> Result<()> {
        let store = self.write_store()?;
        let is_explanation = store
            .generation(generation_id)?
            .is_some_and(|record| record.feature == AiFeature::WeeklyExplanation);
        if !is_explanation || !store.delete_generation(generation_id)? {
            return Err(AppError::new(
                AppErrorKind::NotFound,
                format!("There is no explanation {generation_id}."),
            ));
        }
        Ok(())
    }

    /// The output-language setting (default: the UI's language; also when unparseable). A
    /// failed read is an error.
    pub fn ai_output_language(&self) -> Result<OutputLanguage> {
        Ok(self
            .read_store()?
            .setting_or_absent(OUTPUT_LANGUAGE)?
            .unwrap_or_default())
    }

    pub fn set_ai_output_language(&self, language: OutputLanguage) -> Result<()> {
        Ok(self
            .write_store()?
            .set_setting(OUTPUT_LANGUAGE, &language)?)
    }

    async fn write_explanation(
        &self,
        at: AsOf,
        course: &str,
        week: Option<u32>,
        generation_id: &str,
        options: &ExplainOptions,
        on_event: &(dyn Fn(GenEvent) + Send + Sync),
    ) -> Result<WeeklyExplanation> {
        // Registered until the explanation is stored.
        let (_run, cancel) = self.register_run(generation_id, None)?;
        on_event(GenEvent::Stage {
            stage: GenStage::BuildingContext,
        });
        let started = at.now.trunc_subsecs(0);
        // Read before asking where the model runs: the course and its own state, the model, and
        // the answer's language (a broken setting fails before a model server is asked). The
        // store isn't held across the model calls.
        let (course, choice, backend, setting) = {
            let store = self.read_store()?;
            let course = store.resolve_course_with(course, true)?;
            // From here a change to the course's AI settings stops this run; the gate reads them
            // again after that, so no change slips between the two.
            self.run_reads_course(generation_id, &course.id, None);
            let course = store.resolve_course_with(&course.id, true)?;
            let Some(choice) = feature_choice(&store, AiFeature::WeeklyExplanation)? else {
                return Err(blocked(BlockReason::NoModelChosen));
            };
            let backend = RunBackend::of(&store, &choice.backend)?;
            // The course's own state before a model server is asked.
            if let Some(reason) = course_block(&course) {
                return Err(blocked(reason));
            }
            let setting: OutputLanguage = store
                .setting_or_absent(OUTPUT_LANGUAGE)?
                .unwrap_or_default();
            (course, choice, backend, setting)
        };
        // Where the model runs, decided by this run now (a model server here is asked for its
        // list), never an estimate's answer: question (b) and how much text it may carry follow
        // it.
        let destination = self.run_destination(&choice, &cancel).await?;
        let (course, week, week_starts, context, prompt, output, max_output) = {
            let store = self.read_store()?;
            // Before week_context_including reads question (b) (`stop_course_runs`, cloud only).
            self.run_reads_course(generation_id, &course.id, Some(destination));
            let course = store.resolve_course_with(&course.id, true)?;
            let (profile, _) = self.estimate_profile(&choice)?;
            let context = match week_context_including(
                &store,
                &course.id,
                week,
                at,
                destination,
                explanation_budget(destination),
                &options.include,
            ) {
                Ok(context) => context,
                Err(GateError::Blocked(reason)) => {
                    return Err(blocked(self.gate_block(&choice, reason)));
                }
                Err(GateError::Store(err)) => return Err(err.into()),
            };
            let week = views::week_materials(&store, &course.id, week, true, at)?.week;
            let term = views::course_timeline(&store, &course, at)?.term;
            let week_starts = week.and_then(|week| week_starts_on(&term, week));
            let language = answer_language(setting, options.ui_language.as_deref());
            let prompt = assemble_in(WEEKLY_EXPLANATION, &context, None, Some(language));
            let output = explanation_output();
            let max_output = explanation_max_output(&profile, &choice.model, destination);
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
            (
                course,
                week,
                week_starts,
                context,
                prompt,
                output,
                max_output,
            )
        };
        // Asked again before each request and before the end is stored: the course, its AI settings
        // and question (b), and the provider, as they are stored then.
        let gate = RunGate::text_of(&course.id, destination, &backend);
        let run = self
            .run_model(
                RunRequest {
                    generation_id,
                    cancel: &cancel,
                    may_send: self.may_send(&gate),
                    first_request: None,
                    feature: AiFeature::WeeklyExplanation,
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
        let summary = serde_json::to_string(&Summary {
            context: context.summary().clone(),
            manifest: context.manifest().clone(),
        })
        .ok();
        let record = |status, output_json, error_kind: Option<&str>| GenerationRecord {
            id: generation_id.to_string(),
            feature: AiFeature::WeeklyExplanation,
            course_id: Some(course.id.clone()),
            week,
            backend: backend_key(&choice.backend),
            model: choice.model.clone(),
            status,
            created_at: started,
            prompt_version: PROMPT_VERSION,
            output_json,
            summary_json: summary.clone(),
            error_kind: error_kind.map(str::to_string),
            week_starts_on: week_starts,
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
                self.record_ending(&gate, &cancel, &record(status, None, kind), EXPLAINING)?;
                return Err(err);
            }
        };
        on_event(GenEvent::Stage {
            stage: GenStage::Validating,
        });
        let grounded = run
            .json
            .clone()
            .and_then(|json| serde_json::from_value::<ExplanationAnswer>(json).ok())
            .and_then(|answer| ground(answer, &context));
        let Some(grounded) = grounded else {
            let bad = ModelErrorKind::BadOutput;
            let failed = record(GenerationStatus::Failed, None, Some(bad.as_str()));
            self.record_ending(&gate, &cancel, &failed, EXPLAINING)?;
            return Err(AppError {
                model_error: Some(bad),
                ..AppError::new(
                    AppErrorKind::Model,
                    "The model's explanation didn't cite the week's materials.",
                )
            });
        };
        let explanation = WeeklyExplanation {
            meta: GenerationMeta {
                generation_id: generation_id.to_string(),
                feature: AiFeature::WeeklyExplanation,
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
            course_id: course.id.clone(),
            week,
            sections: grounded.sections,
            check_questions: grounded.check_questions,
            left_out: context.summary().left_out.clone(),
            stale: false,
            dropped_citations: grounded.dropped_citations,
            dropped_paragraphs: grounded.dropped_paragraphs,
            cite_ai_use: course.ai_policy == AiPolicy::AllowedWithCitation,
        };
        let kept = record(
            GenerationStatus::Accepted,
            serde_json::to_string(&explanation).ok(),
            None,
        );
        self.record_ending(&gate, &cancel, &kept, EXPLAINING)?;
        Ok(explanation)
    }
}

/// What is left of an answer after `ground`.
struct Grounded {
    sections: Vec<ExplanationSection>,
    check_questions: Vec<String>,
    dropped_citations: u32,
    dropped_paragraphs: u32,
}

/// The answer with every citation resolved against `context` (see the module docs). A paragraph
/// names a place in a material once, though a long page has several handles. `None` when nothing
/// is left, or more citations were made up than resolved.
fn ground(answer: ExplanationAnswer, context: &GatedContext) -> Option<Grounded> {
    let (mut resolved, mut dropped, mut dropped_paragraphs) = (0u32, 0u32, 0u32);
    let mut sections = Vec::new();
    for section in answer.sections {
        let mut paragraphs = Vec::new();
        for paragraph in section.paragraphs {
            let (mut seen, mut places) = (HashSet::new(), HashSet::new());
            let citations: Vec<Citation> = paragraph
                .citations
                .iter()
                .map(|handle| handle.trim())
                .filter(|handle| seen.insert(handle.to_string()))
                .filter_map(|handle| match context.resolve_citation(handle) {
                    Some(target) => {
                        resolved += 1;
                        let place = (&target.material_id, &target.locator);
                        places.insert(place).then(|| Citation {
                            handle: handle.to_string(),
                            material_id: target.material_id.clone(),
                            title: target.title.clone(),
                            locator: target.locator.clone(),
                            url: target.url.clone(),
                        })
                    }
                    None => {
                        dropped += 1;
                        None
                    }
                })
                .collect();
            let text = paragraph.text.trim().to_string();
            if text.is_empty() {
                continue;
            }
            if citations.is_empty() {
                dropped_paragraphs += 1;
                continue;
            }
            paragraphs.push(ExplanationParagraph { text, citations });
        }
        if !paragraphs.is_empty() {
            sections.push(ExplanationSection {
                heading: section.heading.trim().to_string(),
                paragraphs,
            });
        }
    }
    if sections.is_empty() || dropped > resolved {
        return None;
    }
    let check_questions = answer
        .check_questions
        .into_iter()
        .map(|question| question.trim().to_string())
        .filter(|question| !question.is_empty())
        .take(MAX_CHECK_QUESTIONS)
        .collect();
    if dropped_paragraphs > 0 {
        tracing::info!("an explanation lost {dropped_paragraphs} paragraph(s) without a source");
    }
    Some(Grounded {
        sections,
        check_questions,
        dropped_citations: dropped,
        dropped_paragraphs,
    })
}

/// The explanation's answer format (the estimate prices the same one).
pub(crate) fn explanation_output() -> OutputSpec {
    OutputSpec::for_type::<ExplanationAnswer>("weekly_explanation").unwrap_or(OutputSpec::Text)
}

/// The answer's language: the course's, or the UI's when it is one PageLamp speaks (English
/// otherwise).
pub(crate) fn answer_language(
    setting: OutputLanguage,
    ui_language: Option<&str>,
) -> AnswerLanguage {
    match setting {
        OutputLanguage::Course => AnswerLanguage::CourseLanguage,
        OutputLanguage::Ui => match ui_language.map(str::to_ascii_lowercase).as_deref() {
            Some("zh" | "zh-cn" | "zh-hans" | "zh-hans-cn") => AnswerLanguage::SimplifiedChinese,
            _ => AnswerLanguage::English,
        },
    }
}

fn blocked(reason: BlockReason) -> AppError {
    AppError::blocked(
        reason,
        match reason {
            BlockReason::CourseHidden => "This course is hidden: show it to explain its weeks.",
            BlockReason::CoursePolicyProhibited => {
                "This course's AI policy is \"prohibited\", so its materials aren't sent to a model."
            }
            BlockReason::CourseAiTurnedOff => "AI access is turned off for this course.",
            BlockReason::MaterialSharingUnanswered => {
                "Say first whether this course's materials may be shared with an AI service: \
                 PageLamp sends none of their text to a cloud model before you allow it."
            }
            BlockReason::MaterialSharingNotSure => {
                "You weren't sure whether this course's materials may be shared with an AI \
                 service: PageLamp sends none of their text to a cloud model until you allow it."
            }
            BlockReason::MaterialSharingNotAllowed => {
                "You said this course's materials may not be shared with an AI service: use a \
                 model on this computer."
            }
            BlockReason::NoReadableMaterials => "This week has no material PageLamp can read.",
            BlockReason::NoModelChosen => "Choose a model for explanations first.",
            _ => "PageLamp can't start this explanation.",
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ui_language_is_checked_against_what_pagelamp_speaks() {
        use AnswerLanguage::*;
        for (ui, expected) in [
            (Some("en"), English),
            (Some("zh-CN"), SimplifiedChinese),
            (Some("zh-Hans"), SimplifiedChinese),
            (Some("fr"), English),
            (Some("zh-TW"), English),
            (None, English),
        ] {
            assert_eq!(answer_language(OutputLanguage::Ui, ui), expected, "{ui:?}");
        }
        assert_eq!(
            answer_language(OutputLanguage::Course, Some("zh-CN")),
            CourseLanguage
        );
    }
}
