//! PageLamp's own model calls, as the facade offers them (v0.3 M1; design §3.8). The logic lives
//! here, so the Tauri app, the Swift shell and the CLI can't diverge (rule 12): disclosure facts,
//! policy questions, budgets and estimates are computed in Rust, and the UIs only render them.
//!
//! Model code is in `pagelamp-llm` (drivers) and `pagelamp_core::ai_gate` (the only producer of
//! prompt text).

pub(crate) mod codex;
mod estimate;
mod explain;
mod ledger;
mod note;
mod plan;
pub mod prompts;
mod providers;
pub(crate) mod run;
mod settings;
mod types;
mod usage;

pub use codex::{CHATGPT_PLAN_OFFERED, DEFAULT_WEEKLY_CAP};
pub(crate) use estimate::{
    calendar_budget, feature_choice, request_shape, request_shape_in, small_window,
};
pub use explain::{
    Citation, ExplainOptions, ExplanationMaterial, ExplanationParagraph, ExplanationSection,
    OutputLanguage, WeeklyExplanation,
};
pub use note::{MAX_FOCUS_ITEMS, NoteFocus, WeeklyNote, WeeklyNoteOptions, WeeklyNoteSettings};
pub use plan::{
    GeneratedStudyPlan, PlanLimits, PlanWarning, PlanWarningCode, StudyPlanRequest, plan_limits,
};
#[doc(hidden)]
pub use run::RawAnswer;
pub(crate) use settings::backend_key;
pub use types::*;

use std::time::Duration;

use chrono::NaiveDate;
use pagelamp_core::ai::{AiFeature, Destination, MaterialSharing};
use pagelamp_core::ingest::sha256_hex;
use pagelamp_core::views::AsOf;
use pagelamp_llm::profile::{self, ProviderProfile, Retention, Training, Wire};
use pagelamp_llm::{Backend, CancellationToken, HttpDriver};

use crate::{App, AppError, AppErrorKind, Result};

/// The features this build runs a model for, in display order: the one list. `ai_status` gives
/// these only, the CLI refuses the others, and the desktop app's `AI_FEATURES` (src/api/ai.ts) is
/// checked against it. A feature joins it with the code that runs it.
///
/// A choice stored for another feature (by a build that had it) is left in the settings and
/// counts for nothing here; removing its provider, or all AI data, clears it. A version that has
/// the feature shows the choice again, and runs it only once its model's note is accepted in that
/// version's wording.
pub const AI_FEATURES: &[AiFeature] = &[
    AiFeature::StudyPlan,
    AiFeature::WeeklyExplanation,
    AiFeature::WeeklyNote,
    AiFeature::CourseCalendar,
];

/// Bumped whenever the fixed disclosure paragraphs (what AI is used for, what is sent, limitations
/// and risks, ownership) change in the UIs: part of every `DisclosureFacts::version`, so the
/// student is asked again, for each note accepted before.
const DISCLOSURE_WORDING_VERSION: u32 = 5;

/// How long `detect_local_servers` waits for a local server.
const DETECT_TIMEOUT: Duration = Duration::from_secs(2);

/// The warning threshold of the monthly budget (owner decision D18).
pub const BUDGET_WARN_AT_PERCENT: u8 = 80;

/// The default monthly budget for API keys: US$5 (owner decision D18), in micro-USD.
pub const DEFAULT_MONTHLY_BUDGET_MICRO_USD: u64 = 5_000_000;

impl App {
    /// The providers PageLamp can set up, with their data-policy line (no network call).
    pub fn model_provider_presets(&self) -> Vec<ProviderPreset> {
        profile::presets().iter().map(provider_preset).collect()
    }

    /// Ollama and LM Studio on this computer: which are running (a quick loopback call each),
    /// and which the student already added.
    pub async fn detect_local_servers(&self) -> Result<Vec<LocalServer>> {
        let added = self.read_store()?.model_providers()?;
        let mut servers = Vec::new();
        for (preset_id, kind) in [
            ("ollama", LocalServerKind::Ollama),
            ("lm_studio", LocalServerKind::LmStudio),
        ] {
            let Some(preset) = profile::preset(preset_id) else {
                continue;
            };
            let base_url = preset
                .base_url
                .as_ref()
                .map(|url| url.as_str().trim_end_matches('/').to_string())
                .unwrap_or_default();
            let running = match HttpDriver::new(preset.clone(), None) {
                Ok(driver) => {
                    let backend = Backend::Http(driver);
                    let cancel = CancellationToken::new();
                    matches!(
                        tokio::time::timeout(DETECT_TIMEOUT, backend.list_models(&cancel)).await,
                        Ok(Ok(_))
                    )
                }
                Err(_) => false,
            };
            let provider_id = added
                .iter()
                .find(|row| row.preset == preset_id && same_address(&row.base_url, &base_url))
                .map(|row| row.id.clone());
            servers.push(LocalServer {
                kind,
                preset: preset_id.to_string(),
                base_url,
                running,
                provider_id,
            });
        }
        Ok(servers)
    }

    // ----- status and providers -----------------------------------------------------------------

    /// Providers, the routing of this build's features (`AI_FEATURES`), backends with their
    /// disclosure facts, and the budget. No network call (local servers: `detect_local_servers`).
    pub fn ai_status(&self) -> Result<AiStatus> {
        let store = self.read_store()?;
        let acks = settings::disclosures(&store)?;
        let mut providers = Vec::new();
        let mut backends = Vec::new();
        // What this build doesn't run asks for no note and no provider.
        let routing = settings::routing_here(&store)?;
        // The ChatGPT plan first (design §2.1's order), once it is set up or chosen.
        let codex_chosen = routing
            .0
            .values()
            .any(|choice| choice.backend == BackendRef::Codex);
        // Not offered in this build: no Codex backend at all (the UIs hide the card).
        if self.chatgpt_plan_offered() && (self.codex_installed() || codex_chosen) {
            let disclosure = self.disclosure(&BackendRef::Codex)?;
            let acknowledged = acks
                .get(&settings::backend_key(&BackendRef::Codex))
                .map(|a| a.version);
            let mut problems = Vec::new();
            if !self.codex_installed() {
                problems.push(BackendProblem::RuntimeMissing);
            }
            if self.codex_login_cached() != Some(CodexLoginState::Chatgpt) {
                problems.push(BackendProblem::NotSignedIn);
            }
            if acknowledged.is_some_and(|version| version != disclosure.version) {
                problems.push(BackendProblem::DisclosureChanged);
            }
            let state = if problems.contains(&BackendProblem::RuntimeMissing)
                || problems.contains(&BackendProblem::NotSignedIn)
            {
                BackendState::NeedsSetup
            } else if acknowledged != Some(disclosure.version) {
                BackendState::NeedsDisclosure
            } else {
                BackendState::Ready
            };
            backends.push(AiBackendStatus {
                backend: BackendRef::Codex,
                label: codex::CODEX_LABEL.to_string(),
                kind: BackendKind::Codex,
                state,
                problems,
                disclosure,
                disclosure_acknowledged: acknowledged,
                cloud_disclosure: None,
                cloud_disclosure_acknowledged: None,
            });
        }
        for (record, provider) in self.provider_records(&store)? {
            let backend = BackendRef::Provider {
                provider_id: record.provider_id.clone(),
            };
            let profile = &provider.profile;
            let disclosure = disclosure_for(profile);
            let acknowledged = acks
                .get(&settings::backend_key(&backend))
                .map(|a| a.version);
            // A server here may run a model in the cloud (any but LM Studio): such a model has
            // a note of its own. Only Ollama and LM Studio say a model runs here.
            let here_note =
                !profile.on_device() || matches!(profile.id.as_str(), "ollama" | "lm_studio");
            let cloud_disclosure = (profile.on_device() && profile.id != "lm_studio")
                .then(|| cloud_via_local_disclosure(profile));
            let cloud_acknowledged = cloud_disclosure
                .as_ref()
                .and_then(|_| acks.get(&settings::cloud_key(&backend)))
                .map(|a| a.version);
            let here_ok = here_note && acknowledged == Some(disclosure.version);
            let cloud_ok = cloud_disclosure
                .as_ref()
                .is_some_and(|facts| cloud_acknowledged == Some(facts.version));
            // Each routed model needs the note a run checks for it (`disclosure_and_key`, as
            // `other_blocks` does), placed as an estimate places it (a run asks the server
            // again); with none routed, either note the backend has.
            let mut routed = false;
            let mut notes_ok = true;
            for choice in routing
                .0
                .values()
                .filter(|choice| choice.backend == backend)
            {
                routed = true;
                let runs_here = self.estimate_profile(choice)?.1 == Destination::OnDevice;
                let (facts, key) = self.disclosure_and_key(&backend, runs_here)?;
                notes_ok &= acks
                    .get(&key)
                    .is_some_and(|ack| ack.version == facts.version);
            }
            if !routed {
                notes_ok = here_ok || cloud_ok;
            }
            let mut problems = Vec::new();
            if provider.key_asks {
                problems.push(BackendProblem::KeychainAsks);
            } else if provider.needs_key() && provider.key.is_none() {
                problems.push(BackendProblem::KeyMissing);
            }
            if acknowledged.is_some_and(|version| version != disclosure.version)
                || cloud_disclosure.as_ref().is_some_and(|facts| {
                    cloud_acknowledged.is_some_and(|version| version != facts.version)
                })
            {
                problems.push(BackendProblem::DisclosureChanged);
            }
            let state = if problems.contains(&BackendProblem::KeyMissing) {
                BackendState::NeedsSetup
            } else if !notes_ok {
                BackendState::NeedsDisclosure
            } else {
                BackendState::Ready
            };
            backends.push(AiBackendStatus {
                backend,
                label: record.label.clone(),
                kind: if record.on_device {
                    BackendKind::Local
                } else {
                    BackendKind::ApiKey
                },
                state,
                problems,
                disclosure,
                disclosure_acknowledged: acknowledged,
                cloud_disclosure,
                cloud_disclosure_acknowledged: cloud_acknowledged,
            });
            providers.push(record);
        }
        let features = AI_FEATURES
            .iter()
            .map(|feature| FeatureRouting {
                feature: *feature,
                choice: routing.0.get(feature).cloned(),
            })
            .collect();
        Ok(AiStatus {
            chatgpt_plan_offered: self.chatgpt_plan_offered(),
            backends,
            providers,
            features,
            budget: usage::budget_status(&store)?,
        })
    }

    /// Add an API-key or local provider: checks the address (HTTPS unless this computer), refuses
    /// coding-plan endpoints and keys, validates the key with a free model-list call, and keeps
    /// the key in the keychain (`llm:<provider_id>`). Nothing is saved when a check fails.
    pub async fn add_model_provider(
        &self,
        preset: &str,
        base_url: Option<&str>,
        api_key: Option<&str>,
    ) -> Result<ModelProviderRecord> {
        self.add_provider(preset, base_url, api_key).await
    }

    /// Replace a provider's key (validated first; the old key stays if the new one fails).
    pub async fn update_model_provider_key(
        &self,
        provider_id: &str,
        api_key: &str,
    ) -> Result<ModelProviderRecord> {
        self.replace_provider_key(provider_id, api_key).await
    }

    /// Remove a provider: its row, its keychain entry, and every feature routed to it.
    pub fn remove_model_provider(&self, provider_id: &str) -> Result<()> {
        self.delete_provider(provider_id)
    }

    /// The models a backend offers: its live list with PageLamp's price and capability data.
    pub async fn list_models(&self, backend: &BackendRef) -> Result<Vec<ModelInfo>> {
        self.list_models_with(backend, &CancellationToken::new())
            .await
    }

    /// `list_models`, stopped by `cancel`. A server on this computer says which models it runs
    /// here only if it is LM Studio or Ollama (Ollama marks its cloud models); any other server
    /// here can't say, so its models count as in the cloud, without a known price. Ollama's
    /// list is kept for estimates (`settings::LISTED_MODELS`).
    pub(crate) async fn list_models_with(
        &self,
        backend: &BackendRef,
        cancel: &CancellationToken,
    ) -> Result<Vec<ModelInfo>> {
        if *backend == BackendRef::Codex {
            self.require_chatgpt_plan()?;
            return Ok(self.codex_models());
        }
        let provider = self.provider_for(backend)?;
        let provider_id = provider.row.id.clone();
        let profile = provider.profile.clone();
        let local = profile.on_device();
        let models = provider.backend()?.list_models(cancel).await?;
        let models: Vec<ModelInfo> = models
            .into_iter()
            .map(|model| listed_model(&profile, model))
            .collect();
        if local && profile.id == "ollama" {
            // For estimates only: a run asks the daemon itself, so a failed write changes
            // nothing but the next estimate.
            if let Err(err) = self.keep_listed_models(&provider_id, backend, &models) {
                tracing::warn!(target: "pagelamp::ai", "keeping the model list failed: {:?}", err.kind);
            }
        }
        Ok(models)
    }

    /// Keep Ollama's list for estimates (`ai.listed_models`), in one transaction and only while
    /// the provider is still there: a list that arrives after `ai remove` isn't written back.
    fn keep_listed_models(
        &self,
        provider_id: &str,
        backend: &BackendRef,
        models: &[ModelInfo],
    ) -> Result<()> {
        let store = self.write_store()?;
        store.in_transaction(|store| {
            if store.model_provider(provider_id)?.is_none() {
                return Ok(());
            }
            let mut listed: settings::ListedModels =
                store.setting(settings::LISTED_MODELS)?.unwrap_or_default();
            listed.insert(
                settings::backend_key(backend),
                models.iter().map(|m| (m.id.clone(), m.on_device)).collect(),
            );
            store.set_setting(settings::LISTED_MODELS, &listed)
        })?;
        Ok(())
    }

    /// "Test": a tiny request with no course data. A model that answers badly or refuses the
    /// key is a report with `ok: false`, not an error; the last test is kept with the provider.
    pub async fn test_model(&self, backend: &BackendRef, model: &str) -> Result<ProbeReport> {
        if *backend == BackendRef::Codex {
            return self.codex_test(model).await;
        }
        let provider = self.provider_for(backend)?;
        let provider_id = provider.row.id.clone();
        let thinking = provider.profile.model_quirks(model).thinking_always_on;
        let started = std::time::Instant::now();
        let report = match provider
            .backend()?
            .probe(model, CancellationToken::new())
            .await
        {
            Ok(probe) => ProbeReport {
                ok: true,
                latency_ms: u32::try_from(probe.latency.as_millis()).unwrap_or(u32::MAX),
                structured_output_tier: Some(tier(probe.json_tier)),
                thinking_always_on: probe.thinking_always_on,
                error: None,
            },
            Err(pagelamp_llm::LlmError::Model(error)) => ProbeReport {
                ok: false,
                latency_ms: u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX),
                structured_output_tier: None,
                thinking_always_on: thinking,
                error: Some(error.kind),
            },
            Err(other) => return Err(other.into()),
        };
        let json = serde_json::to_string(&report).ok();
        self.write_store()?
            .set_model_provider_probe(&provider_id, json.as_deref())?;
        Ok(report)
    }

    // ----- choices and acknowledgements ------------------------------------------------------------

    /// Which model a feature uses (`None`: none). The backend must exist.
    pub fn set_feature_model(&self, feature: AiFeature, choice: Option<ModelChoice>) -> Result<()> {
        if let Some(choice) = &choice {
            if choice.backend == BackendRef::Codex {
                self.require_chatgpt_plan()?;
                codex::check_codex_model(&choice.model)?;
            } else {
                self.provider_profile(&choice.backend)?;
            }
            if choice.model.trim().is_empty() {
                return Err(AppError::new(AppErrorKind::Invalid, "Choose a model."));
            }
        }
        let store = self.write_store()?;
        let mut routing = settings::routing(&store)?;
        match choice {
            Some(choice) => routing.0.insert(feature, choice),
            None => routing.0.remove(&feature),
        };
        store.set_setting(settings::ROUTING, &routing)?;
        Ok(())
    }

    /// The student read a backend's disclosure. `version` must be the one currently shown:
    /// facts that changed since are asked again.
    pub fn acknowledge_ai_disclosure(&self, backend: &BackendRef, version: u32) -> Result<()> {
        if *backend == BackendRef::Codex {
            self.require_chatgpt_plan()?;
        }
        let current = self.disclosure(backend)?.version;
        if version != current {
            return Err(AppError::new(
                AppErrorKind::Invalid,
                "What this service does with your data changed; please read it again.",
            ));
        }
        let store = self.write_store()?;
        let mut acks = settings::disclosures(&store)?;
        acks.insert(
            settings::backend_key(backend),
            settings::Acknowledgement {
                version,
                at: chrono::Utc::now(),
            },
        );
        store.set_setting(settings::DISCLOSURES, &acks)?;
        Ok(())
    }

    /// "The budget is not enforced for this model": needed before the first run of a model
    /// without a known price.
    pub fn acknowledge_unpriced_model(&self, backend: &BackendRef, model: &str) -> Result<()> {
        if *backend == BackendRef::Codex {
            return Err(AppError::new(
                AppErrorKind::Invalid,
                "Runs with the ChatGPT plan have no price to acknowledge.",
            ));
        }
        self.provider_profile(backend)?;
        let store = self.write_store()?;
        let mut acks = settings::unpriced(&store)?;
        let models = acks.entry(settings::backend_key(backend)).or_default();
        if !models.iter().any(|m| m == model) {
            models.push(model.to_string());
        }
        store.set_setting(settings::UNPRICED, &acks)?;
        Ok(())
    }

    /// The monthly soft cap for API keys, in micro-USD (`None`: no cap).
    pub fn set_monthly_budget(&self, micro_usd: Option<u64>) -> Result<()> {
        self.write_store()?.set_setting(
            settings::BUDGET,
            &settings::BudgetSetting {
                monthly_micro_usd: micro_usd,
            },
        )?;
        Ok(())
    }

    // ----- estimate and usage ---------------------------------------------------------------------

    /// "≈ $x" before Generate (an upper bound), and what would block the run. Local and cheap:
    /// no network call.
    pub fn estimate_generation(&self, request: &EstimateRequest) -> Result<CostEstimate> {
        self.estimate_generation_at(AsOf::now_local(), request)
    }

    /// `estimate_generation` as if it were `at` (the evaluation of the prompts: a case has a day
    /// of its own).
    #[doc(hidden)]
    pub fn estimate_generation_at(
        &self,
        at: AsOf,
        request: &EstimateRequest,
    ) -> Result<CostEstimate> {
        self.estimate(at, request)
    }

    /// Token counts and estimated cost of a month (default: this month).
    pub fn usage_summary(&self, month: Option<NaiveDate>) -> Result<UsageSummary> {
        self.usage(month)
    }

    /// The student's answer to "may this course's materials be shared with an AI service?".
    /// Any answer but "allowed" stops this app's runs that send the course's materials to a
    /// cloud model (`stop_course_runs`); a model on this computer may go on.
    pub fn set_course_material_sharing(&self, course: &str, answer: MaterialSharing) -> Result<()> {
        let store = self.write_store()?;
        let course = store.resolve_course_with(course, true)?;
        store.set_course_material_sharing(&course.id, answer)?;
        if answer != MaterialSharing::Allowed {
            self.stop_course_runs(&course.id, true);
        }
        Ok(())
    }

    /// Delete generated content (design §8): the runs of `course` (its explanations and
    /// syllabus readings), or with `None` every run, study plan drafts included. Calendars keep
    /// their dates and label, and an accepted plan stays with its label. How many were deleted;
    /// `NotFound` for an unknown course.
    pub fn delete_generated(&self, course: Option<&str>) -> Result<u32> {
        let store = self.write_store()?;
        let course_id = match course {
            Some(course) => Some(store.resolve_course_with(course, true)?.id),
            None => None,
        };
        Ok(store.delete_generations(course_id.as_deref())?)
    }

    /// Keys, providers, generations, the usage ledger, AI settings and the pre-update backup
    /// (from schema 4 on it holds AI data too; the result says it was removed).
    pub fn remove_all_ai_data(&self) -> Result<RemoveAiDataReport> {
        // Codex first: its sign-in ends before its folder goes (Busy if Codex is running).
        self.forget_codex()?;
        // This process's runs stop; a run elsewhere keeps nothing once its provider is gone.
        self.state.runs.cancel_all();
        let store = self.write_store()?;
        // Keys first: a provider whose key can't be deleted stays, with its key, and the
        // removal ends as an error that names it (after removing everything else).
        let keyless = settings::keyless(&store)?;
        let mut handled = Vec::new();
        let mut handled_rows = Vec::new();
        let mut keys_left = Vec::new();
        let mut key_error = None;
        for row in store.model_providers()? {
            let row_keyless = keyless.contains(&row.id);
            match providers::forget_key(&*self.secrets, &row, row_keyless) {
                Ok(()) => {
                    handled.push(row.id.clone());
                    handled_rows.push((row, row_keyless));
                }
                Err(err) => {
                    tracing::warn!(target: "pagelamp::ai", "{}", err.message);
                    keys_left.push(row.id);
                    key_error.get_or_insert(err);
                }
            }
        }
        // Only the providers whose keys are gone: one added meanwhile (another process) stays,
        // with its key, and is named below.
        let removed = store.remove_all_ai_data(&handled)?;
        let added_meanwhile = store.in_transaction(|store| {
            let left: Vec<String> = store
                .model_providers()?
                .into_iter()
                .map(|row| row.id)
                .collect();
            // A keyless provider that stays stays keyless: its keychain entry is never read.
            let still_keyless: std::collections::BTreeSet<String> = settings::keyless(store)?
                .into_iter()
                .filter(|id| left.contains(id))
                .collect();
            for key in settings::ALL_KEYS {
                if key == settings::KEYLESS && !still_keyless.is_empty() {
                    store.set_setting(key, &still_keyless)?;
                } else {
                    store.remove_setting(key)?;
                }
            }
            Ok(left
                .into_iter()
                .filter(|id| !keys_left.contains(id))
                .collect::<Vec<String>>())
        })?;
        // So that no copy of it stays in the database's files either.
        store.checkpoint_after_purge();
        drop(store);
        // Once more, now that the rows are gone: a key an update stored meanwhile goes too.
        let keys_orphaned: Vec<(String, &'static str)> = handled_rows
            .iter()
            .filter_map(|(row, row_keyless)| {
                providers::forget_key_after(&*self.secrets, row, *row_keyless)
                    .map(|left| (row.id.clone(), left.where_))
            })
            .collect();
        let backup_removed = pagelamp_core::store::database_backup(&self.db_path()).is_some();
        if backup_removed {
            pagelamp_core::store::delete_database_backups(&self.db_path()).map_err(|err| {
                AppError::new(
                    AppErrorKind::Internal,
                    format!("could not delete the pre-update backup: {err}"),
                )
            })?;
        }
        let report = RemoveAiDataReport {
            providers_removed: removed.providers,
            generations_removed: removed.generations,
            usage_rows_removed: removed.usage_rows,
            backup_removed,
        };
        if key_error.is_none() && added_meanwhile.is_empty() && keys_orphaned.is_empty() {
            return Ok(report);
        }
        let mut message = format!(
            "Removed {} provider(s), {} usage record(s) and {} generated text(s){}",
            report.providers_removed,
            report.usage_rows_removed,
            report.generations_removed,
            if report.backup_removed {
                ", and the pre-update database backup"
            } else {
                ""
            },
        );
        if !keys_left.is_empty() {
            let entries: Vec<String> = keys_left.iter().map(|id| format!("`llm:{id}`")).collect();
            message.push_str(&format!(
                ", but the keychain didn't let PageLamp delete the API key of {}: it is still \
                 there ({}), and so is that provider",
                keys_left.join(", "),
                entries.join(", ")
            ));
        }
        if !added_meanwhile.is_empty() {
            message.push_str(&format!(
                "{} {} was added while this ran and stays, with its key",
                if keys_left.is_empty() {
                    ", but"
                } else {
                    "; and"
                },
                added_meanwhile.join(", ")
            ));
        }
        for (id, where_) in &keys_orphaned {
            message.push_str(&format!(
                "{} an API key stored for {id} while this ran couldn't be deleted from the \
                 keychain: it {where_} under `llm:{id}`, so delete it there",
                if keys_left.is_empty() && added_meanwhile.is_empty() {
                    ", but"
                } else {
                    "; and"
                },
            ));
        }
        message.push_str(if !keys_left.is_empty() {
            ". Run this again when the keychain can be reached."
        } else if !added_meanwhile.is_empty() {
            ". Run this again to remove it."
        } else {
            "."
        });
        let mut err = key_error.unwrap_or_else(|| {
            let kind = if keys_orphaned.is_empty() {
                AppErrorKind::Busy
            } else {
                AppErrorKind::Internal
            };
            AppError::new(kind, String::new())
        });
        err.message = message;
        Err(err)
    }

    /// At a sync's start: usage lines older than the ledger's 13 months, and calendar
    /// proposals dismissed more than 30 days ago with the runs that wrote them, for a student
    /// who no longer uses the AI features. Problems are logged; they never stop the sync.
    pub(crate) fn prune_ai_records_at_sync_start(&self) {
        let now = chrono::Utc::now();
        let result = self.write_store().and_then(|store| -> Result<()> {
            store.prune_ai_usage(pagelamp_core::store::usage_cutoff(now))?;
            store.prune_dismissed_calendars(now)?;
            Ok(())
        });
        if let Err(err) = result {
            tracing::warn!(target: "pagelamp::ai", "pruning AI records failed: {:?}", err.kind);
        }
    }
}

fn tier(tier: pagelamp_llm::request::JsonTier) -> StructuredOutputTier {
    match tier {
        pagelamp_llm::request::JsonTier::NativeSchema => StructuredOutputTier::NativeSchema,
        pagelamp_llm::request::JsonTier::JsonObject => StructuredOutputTier::JsonObject,
        pagelamp_llm::request::JsonTier::PromptOnly => StructuredOutputTier::PromptOnly,
    }
}

fn provider_preset(preset: &ProviderProfile) -> ProviderPreset {
    ProviderPreset {
        id: preset.id.clone(),
        label: preset.display_name.clone(),
        wire: provider_wire(preset.wire),
        default_base_url: preset
            .base_url
            .as_ref()
            .map(|url| url.as_str().trim_end_matches('/').to_string()),
        needs_key: preset.auth != profile::Auth::None,
        base_url_editable: preset.base_url_editable,
        local: preset.local,
        data_policy: disclosure_for(preset),
    }
}

pub(crate) fn provider_wire(wire: Wire) -> ProviderWire {
    match wire {
        Wire::OpenAiResponses => ProviderWire::OpenaiResponses,
        Wire::OpenAiChat => ProviderWire::OpenaiChat,
        Wire::AnthropicMessages => ProviderWire::AnthropicMessages,
        Wire::OllamaNative => ProviderWire::OllamaNative,
    }
}

/// `doctor`'s AI facts (`AiDoctor`). Local only: the keychain is asked whether each key is
/// there, and servers on this computer whether they accept connections; nothing is sent.
pub(crate) fn doctor_checks(
    store: Option<&pagelamp_core::store::Store>,
    secrets: &dyn pagelamp_core::secrets::SecretBackend,
) -> AiDoctor {
    let rows = store
        .and_then(|store| store.model_providers().ok())
        .unwrap_or_default();
    let keyless = store
        .and_then(|store| settings::keyless(store).ok())
        .unwrap_or_default();
    let providers = rows
        .iter()
        .map(|row| {
            let profile = providers::profile_from_row(row).ok();
            let on_device = profile.as_ref().is_some_and(ProviderProfile::on_device);
            // A server here that may go without a key has none missing; one added without a
            // key uses none, and its keychain entry isn't read.
            let key_optional = profile.as_ref().is_some_and(providers::key_optional);
            AiProviderCheck {
                preset: row.preset.clone(),
                on_device,
                key_present: (providers::uses_key(row) && !keyless.contains(&row.id))
                    .then(|| matches!(secrets.get(&providers::key_account(&row.id)), Ok(Some(_))))
                    .filter(|present| *present || !key_optional),
                reachable: profile
                    .and_then(|profile| profile.base_url)
                    .filter(|_| on_device)
                    .map(|url| accepts_connections(&url)),
            }
        })
        .collect();
    let local_servers = [
        ("ollama", LocalServerKind::Ollama),
        ("lm_studio", LocalServerKind::LmStudio),
    ]
    .into_iter()
    .filter_map(|(preset_id, kind)| {
        let url = profile::preset(preset_id)?.base_url.clone()?;
        Some(LocalServer {
            kind,
            preset: preset_id.to_string(),
            base_url: url.as_str().trim_end_matches('/').to_string(),
            running: accepts_connections(&url),
            // Doctor output is shared in issues: no provider ids.
            provider_id: None,
        })
    })
    .collect();
    AiDoctor {
        providers,
        local_servers,
    }
}

/// Whether two addresses name the same server: a trailing `/`, and `localhost` for
/// `127.0.0.1`, don't matter.
fn same_address(a: &str, b: &str) -> bool {
    let normal = |url: &str| {
        url.trim_end_matches('/')
            .replacen("//localhost", "//127.0.0.1", 1)
    };
    normal(a) == normal(b)
}

/// Whether something on this computer accepts connections at `url`'s port (loopback
/// addresses only; anything else is not contacted).
fn accepts_connections(url: &url::Url) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    if !pagelamp_llm::is_loopback(url) {
        return false;
    }
    let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (host, port).to_socket_addrs().is_ok_and(|mut addrs| {
        addrs.any(|addr| {
            addr.ip().is_loopback()
                && TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
        })
    })
}

impl App {
    /// The disclosure to read before using a model of `backend`, and whether its current
    /// version is acknowledged. `runs_here`: the model runs on this computer, as a run decides
    /// it (`model_runs_here`). A model that a server on this computer may run in the cloud has a
    /// disclosure of its own, acknowledged apart from the server's ("nothing leaves it").
    pub fn model_disclosure(
        &self,
        backend: &BackendRef,
        runs_here: bool,
    ) -> Result<(DisclosureFacts, bool)> {
        let (facts, key) = self.disclosure_and_key(backend, runs_here)?;
        let acknowledged = settings::disclosures(&self.read_store()?)?
            .get(&key)
            .is_some_and(|ack| ack.version == facts.version);
        Ok((facts, acknowledged))
    }

    /// The student read `model_disclosure(backend, runs_here)`; `version` must be the one shown.
    pub fn acknowledge_model_disclosure(
        &self,
        backend: &BackendRef,
        runs_here: bool,
        version: u32,
    ) -> Result<()> {
        let (facts, key) = self.disclosure_and_key(backend, runs_here)?;
        if *backend == BackendRef::Codex {
            self.require_chatgpt_plan()?;
        }
        if version != facts.version {
            return Err(AppError::new(
                AppErrorKind::Invalid,
                "What this service does with your data changed; please read it again.",
            ));
        }
        let store = self.write_store()?;
        let mut acks = settings::disclosures(&store)?;
        acks.insert(
            key,
            settings::Acknowledgement {
                version,
                at: chrono::Utc::now(),
            },
        );
        store.set_setting(settings::DISCLOSURES, &acks)?;
        Ok(())
    }

    /// The disclosure for a model of `backend` and the key its acknowledgement is kept under.
    pub(crate) fn disclosure_and_key(
        &self,
        backend: &BackendRef,
        runs_here: bool,
    ) -> Result<(DisclosureFacts, String)> {
        if *backend == BackendRef::Codex {
            return Ok((self.disclosure(backend)?, settings::backend_key(backend)));
        }
        let profile = self.provider_profile(backend)?;
        Ok(if profile.on_device() && !runs_here {
            (
                cloud_via_local_disclosure(&profile),
                settings::cloud_key(backend),
            )
        } else {
            (disclosure_for(&profile), settings::backend_key(backend))
        })
    }

    /// The disclosure facts of any backend (Codex: with the plan type as far as known).
    pub(crate) fn disclosure(&self, backend: &BackendRef) -> Result<DisclosureFacts> {
        match backend {
            BackendRef::Codex => Ok(codex::codex_disclosure(None)),
            _ => Ok(disclosure_for(&self.provider_profile(backend)?)),
        }
    }
}

/// A model of a provider's live list with PageLamp's price and capability data, and the features
/// this release suggests it for (D22). One that a local app runs in the cloud is never
/// suggested: the suggestions for this computer are models that run on it.
fn listed_model(profile: &ProviderProfile, model: pagelamp_llm::request::ModelInfo) -> ModelInfo {
    let local = profile.on_device();
    let says_where = matches!(profile.id.as_str(), "ollama" | "lm_studio");
    let here = model.on_device && (!local || says_where);
    let runs_in_cloud = local && !here;
    ModelInfo {
        price_known: here || pagelamp_llm::catalog::lookup(&profile.id, &model.id).is_some(),
        runs_in_cloud,
        on_device: here,
        context_window: model.context_window,
        reasoning_always_on: profile.model_quirks(&model.id).thinking_always_on,
        label: model.display_name,
        suggested_for: if runs_in_cloud {
            Vec::new()
        } else {
            suggested_in(AI_FEATURES, &profile.id, &model.id)
        },
        id: model.id,
    }
}

/// Those of `features` (this build's, `AI_FEATURES`) that the release suggests `model` of
/// `preset` for: never one the student can't use here.
fn suggested_in(features: &[AiFeature], preset: &str, model: &str) -> Vec<AiFeature> {
    let mut suggested = pagelamp_llm::suggest::suggested_for(preset, model);
    suggested.retain(|feature| features.contains(feature));
    suggested
}

/// The disclosure facts of an API-key or local provider.
pub(crate) fn disclosure_for(provider: &ProviderProfile) -> DisclosureFacts {
    let policy = &provider.data_policy;
    // By address, like the gate: a local app (Ollama, LM Studio) on another computer is not on
    // this device, and what happens to the data there is up to whoever runs it.
    let on_device = provider.on_device();
    let elsewhere = provider.local && !on_device;
    let facts = DisclosureFacts {
        version: 0,
        sends: vec![SentData::Structure, SentData::MaterialText],
        recipient: Recipient {
            name: provider.display_name.clone(),
            terms_url: policy.terms_url.clone(),
        },
        training: match policy.training {
            _ if elsewhere => TrainingFact::Unknown,
            Training::NoTraining => TrainingFact::NoTraining,
            Training::MayTrainFreeTier => TrainingFact::MayTrainFreeTier,
            Training::MayTrain => TrainingFact::MayTrain {
                how_to_turn_off_url: None,
            },
            Training::Unknown => TrainingFact::Unknown,
        },
        retention: match policy.retention {
            _ if elsewhere => RetentionFact::ProviderTerms,
            Retention::NotStored => RetentionFact::NotStored,
            Retention::StoredDays(days) => RetentionFact::StoredDays { days },
            Retention::ProviderTerms => RetentionFact::ProviderTerms,
            Retention::OnDevice => RetentionFact::OnDevice,
        },
        admin_visibility: AdminVisibility::No,
        min_age: policy.min_age,
        guardian_permission: policy.guardian_permission,
        cost: if on_device {
            CostKind::FreeOnDevice
        } else if elsewhere {
            CostKind::SelfHosted
        } else {
            CostKind::ApiBilling
        },
        on_device,
        location: policy.location.clone(),
    };
    with_version(facts)
}

/// The disclosure for a model that a server on this computer may run in the cloud: PageLamp can't
/// confirm where it runs, what is kept or whether it is trained on, and doesn't know its price.
pub(crate) fn cloud_via_local_disclosure(provider: &ProviderProfile) -> DisclosureFacts {
    let mut facts = disclosure_for(provider);
    facts.training = TrainingFact::Unknown;
    facts.retention = RetentionFact::ProviderTerms;
    facts.cost = CostKind::CloudViaLocal;
    facts.on_device = false;
    with_version(facts)
}

/// `facts` with `version` set to a hash of everything else and of the fixed wording.
pub(crate) fn with_version(mut facts: DisclosureFacts) -> DisclosureFacts {
    facts.version = 0;
    let serialized = serde_json::to_string(&facts).unwrap_or_default();
    let digest = sha256_hex(format!("{DISCLOSURE_WORDING_VERSION}:{serialized}").as_bytes());
    facts.version = u32::from_str_radix(&digest[..8], 16).unwrap_or(0);
    facts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_carry_their_data_policy_and_a_stable_version() {
        let presets: Vec<ProviderPreset> = profile::presets().iter().map(provider_preset).collect();
        let openai = presets.iter().find(|p| p.id == "openai").unwrap();
        assert!(openai.needs_key && !openai.local);
        assert_eq!(
            openai.data_policy.retention,
            RetentionFact::StoredDays { days: 30 }
        );
        assert_eq!(openai.data_policy.min_age, Some(13));
        assert_eq!(openai.data_policy.cost, CostKind::ApiBilling);
        let gemini = presets.iter().find(|p| p.id == "gemini").unwrap();
        assert_eq!(gemini.data_policy.training, TrainingFact::MayTrainFreeTier);
        assert_eq!(gemini.data_policy.min_age, Some(18));
        let ollama = presets.iter().find(|p| p.id == "ollama").unwrap();
        assert!(!ollama.needs_key && ollama.local && ollama.data_policy.on_device);
        assert_eq!(ollama.data_policy.cost, CostKind::FreeOnDevice);
        // The version is a hash: the same facts give the same number, others another.
        let again = disclosure_for(profile::preset("openai").unwrap());
        assert_eq!(again.version, openai.data_policy.version);
        assert_ne!(openai.data_policy.version, gemini.data_policy.version);
        assert_ne!(openai.data_policy.version, 0);
    }

    /// The mark reaches the models of an API key, under the id the provider lists.
    #[test]
    fn a_listed_model_says_what_this_release_suggests_it_for() {
        let listed = |preset: &str, id: &str| {
            listed_model(
                profile::preset(preset).unwrap(),
                pagelamp_llm::request::ModelInfo {
                    id: id.into(),
                    display_name: None,
                    context_window: None,
                    on_device: false,
                },
            )
        };
        let calendars: &[AiFeature] = &[AiFeature::CourseCalendar];
        let and_notes = &[AiFeature::WeeklyNote, AiFeature::CourseCalendar];
        let plans = &[AiFeature::StudyPlan, AiFeature::WeeklyExplanation];
        for (preset, id, features) in [
            ("openai", "gpt-6-luna", calendars),
            ("anthropic", "claude-haiku-5-5-20261007", and_notes),
            ("anthropic", "claude-sonnet-5-5", plans),
            ("gemini", "gemini-3.5-flash-lite", calendars),
            ("openrouter", "openai/gpt-6-luna", calendars),
        ] {
            let model = listed(preset, id);
            assert_eq!(model.suggested_for, features, "{id}");
            assert!(model.price_known && !model.runs_in_cloud, "{id}");
        }
        assert!(listed("openai", "gpt-6-astra").suggested_for.is_empty());
    }

    /// A build without any of a model's features marks it for nothing.
    #[test]
    fn nothing_is_suggested_for_a_feature_this_build_does_not_have() {
        let luna = |features: &[AiFeature]| suggested_in(features, "openai", "gpt-6-luna");
        assert_eq!(luna(&AiFeature::ALL), [AiFeature::CourseCalendar]);
        assert_eq!(
            luna(&[AiFeature::WeeklyExplanation, AiFeature::WeeklyNote]),
            []
        );
        let haiku = suggested_in(&[AiFeature::WeeklyNote], "anthropic", "claude-haiku-5-5");
        assert_eq!(haiku, [AiFeature::WeeklyNote]);
    }

    /// Ollama on this computer, set up without asking it anything.
    fn app_with_ollama(dir: &std::path::Path) -> (App, BackendRef) {
        let secrets = std::sync::Arc::new(pagelamp_core::secrets::MemorySecrets::new());
        let app = App::open_at_with_secrets(dir.join("data"), secrets).unwrap();
        app.write_store()
            .unwrap()
            .insert_model_provider(&pagelamp_core::ai::ProviderRow {
                id: "ollama".into(),
                preset: "ollama".into(),
                label: "Ollama".into(),
                wire: "ollama_native".into(),
                base_url: "http://127.0.0.1:11434".into(),
                created_at: chrono::Utc::now(),
                last_probe_json: None,
            })
            .unwrap();
        let backend = BackendRef::Provider {
            provider_id: "ollama".into(),
        };
        (app, backend)
    }

    /// A model stored for a feature this build doesn't run counts for nothing: the status
    /// doesn't list it or ask for its note, and it goes with its provider.
    #[test]
    fn a_choice_for_a_feature_this_build_does_not_run_is_ignored() {
        let Some(other) = AiFeature::ALL
            .into_iter()
            .find(|feature| !AI_FEATURES.contains(feature))
        else {
            return; // this build runs every feature
        };
        let temp = tempfile::tempdir().unwrap();
        let (app, backend) = app_with_ollama(temp.path());
        let choice = |model: &str| ModelChoice {
            backend: backend.clone(),
            model: model.into(),
            effort: pagelamp_core::ai::Effort::Lowest,
        };
        // As Ollama listed them: one model runs here, the other in the cloud.
        let listed = settings::ListedModels::from([(
            settings::backend_key(&backend),
            [("here".to_string(), true), ("big-cloud".to_string(), false)].into(),
        )]);
        app.write_store()
            .unwrap()
            .set_setting(settings::LISTED_MODELS, &listed)
            .unwrap();
        app.set_feature_model(AI_FEATURES[0], Some(choice("here")))
            .unwrap();
        app.set_feature_model(other, Some(choice("big-cloud")))
            .unwrap();
        let (facts, _) = app.model_disclosure(&backend, true).unwrap();
        app.acknowledge_model_disclosure(&backend, true, facts.version)
            .unwrap();

        let status = app.ai_status().unwrap();
        let listed: Vec<AiFeature> = status.features.iter().map(|f| f.feature).collect();
        assert_eq!(listed, AI_FEATURES);
        assert_eq!(
            status.backends[0].state,
            BackendState::Ready,
            "the cloud models' note is only the other feature's to ask for"
        );
        // Kept for a version that has the feature, until its provider goes.
        let stored = || settings::routing(&app.read_store().unwrap()).unwrap().0;
        assert_eq!(stored().get(&other), Some(&choice("big-cloud")));
        app.remove_model_provider("ollama").unwrap();
        assert!(stored().is_empty());
    }

    /// Both notes of a server on this computer (its own, and its cloud models'), accepted in the
    /// first wording: neither counts any more, and each is asked again on its own.
    #[test]
    fn notes_accepted_in_an_earlier_wording_are_asked_again() {
        let first_wording = |facts: &DisclosureFacts| {
            let mut facts = facts.clone();
            facts.version = 0;
            let serialized = serde_json::to_string(&facts).unwrap();
            let digest = sha256_hex(format!("1:{serialized}").as_bytes());
            u32::from_str_radix(&digest[..8], 16).unwrap()
        };
        let temp = tempfile::tempdir().unwrap();
        let (app, backend) = app_with_ollama(temp.path());
        let store = app.write_store().unwrap();
        let acks: std::collections::BTreeMap<String, settings::Acknowledgement> = [true, false]
            .into_iter()
            .map(|runs_here| {
                let (facts, key) = app.disclosure_and_key(&backend, runs_here).unwrap();
                let ack = settings::Acknowledgement {
                    version: first_wording(&facts),
                    at: chrono::Utc::now(),
                };
                (key, ack)
            })
            .collect();
        assert_eq!(acks.len(), 2);
        store.set_setting(settings::DISCLOSURES, &acks).unwrap();
        drop(store);

        let status = || app.ai_status().unwrap().backends.remove(0);
        assert_eq!(status().state, BackendState::NeedsDisclosure);
        assert_eq!(status().problems, [BackendProblem::DisclosureChanged]);
        for runs_here in [true, false] {
            let (facts, acknowledged) = app.model_disclosure(&backend, runs_here).unwrap();
            assert!(!acknowledged);
            app.acknowledge_model_disclosure(&backend, runs_here, facts.version)
                .unwrap();
            assert!(app.model_disclosure(&backend, runs_here).unwrap().1);
        }
        assert_eq!(status().state, BackendState::Ready);
        assert_eq!(status().problems, []);
    }
}
