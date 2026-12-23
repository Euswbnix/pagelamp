//! The readings: every outline by every model, `repeats` times, until the cost ceiling.
//!
//! - Each reading gets a data folder of its own (`course`), so no reading sees another's
//!   proposal, and the facade's ledger holds that reading alone.
//! - The ceiling covers everything `runs.jsonl` holds. Before a reading, what was spent plus the
//!   most a call and a repair can cost must fit, else the evaluation stops there; and a reading
//!   whose calls keep failing is stopped before another one that might not fit. Calls that may
//!   have been billed without PageLamp recording their tokens count at the most they can cost
//!   (`calls`).
//! - Records are written as they come, so an evaluation that stopped goes on with `--resume`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use chrono::{SubsecRound, TimeDelta, Utc};
use pagelamp_app::ai::{
    BackendRef, CostEstimate, EstimateRequest, GenEvent, GenNoticeCode, GenStage, ModelChoice,
    prompts,
};
use pagelamp_app::{App, AppError, AppErrorKind, ReadCalendarOptions};
use pagelamp_core::ai::{AiFeature, BlockReason, Effort, ModelErrorKind, ProviderRow, UsageRecord};
use pagelamp_core::model::{CalendarOrigin, Timestamp};
use pagelamp_core::store::Store;
use pagelamp_core::views::AsOf;
use pagelamp_llm::catalog::{self, Prices, cost_micro_usd};
use pagelamp_llm::request::Usage;
use pagelamp_llm::{check_base_url, is_loopback, profile};

use crate::calls::{self, CallCosts, Charge, LastCall, Meter, may_be_billed};
use crate::course::Course;
use crate::key::{EvalKey, EvalSecrets};
use crate::record::{Estimate, Outcome, PricedBy, RunRecord, SCAN, UsageCounts};
use crate::truth::Fixture;

/// The file the records go to, in the output folder.
pub const RUNS_FILE: &str = "runs.jsonl";

/// This many failed calls in a row (busy, offline, too slow) end a run.
const MAX_FAILURES_IN_A_ROW: u32 = 5;

/// How long a run waits after the first of them, for what passes by itself. Then twice as long
/// each time.
const FIRST_WAIT: Duration = Duration::from_secs(30);

/// The ceiling counts this many times the estimated input tokens: the estimate has come out as
/// much as a quarter below what Claude models were billed for.
pub(crate) const INPUT_MARGIN: u64 = 2;

/// The code of a reading that was stopped because another call might not have fitted.
pub(crate) const NO_ROOM: &str = "ceiling";

/// What to run.
#[derive(Clone, Debug)]
pub struct Settings {
    pub preset: String,
    pub models: Vec<String>,
    pub effort: Effort,
    pub repeats: u32,
    pub ceiling_micro_usd: u64,
    /// Prices of models PageLamp's table doesn't have (`--price`).
    pub prices: BTreeMap<String, Prices>,
    /// The provider's address, for presets that have none or let it be changed, and for a mock
    /// server on this computer.
    pub base_url: Option<String>,
    /// A mock server answers.
    pub rehearsal: bool,
    pub out: PathBuf,
    /// Go on with the records already in `out`.
    pub resume: bool,
}

/// The calls that failed in a row.
#[derive(Default)]
pub(crate) struct Failures(u32);

impl Failures {
    /// A call worked.
    pub(crate) fn none(&mut self) {
        self.0 = 0;
    }

    /// One more failed, with `code`. What passes by itself gets the time to, but for a rehearsal.
    /// Returns why the run is over, if it is.
    pub(crate) async fn another(
        &mut self,
        code: &str,
        rehearsal: bool,
        say: &(dyn Fn(&str) + Send + Sync),
    ) -> Option<String> {
        self.0 += 1;
        if self.0 >= MAX_FAILURES_IN_A_ROW {
            return Some(format!("{} calls failed in a row ({code})", self.0));
        }
        let passes = ["overloaded", "network", "timeout", "rate_limited"].contains(&code);
        if passes && !rehearsal {
            let wait = FIRST_WAIT * 2_u32.pow(self.0 - 1);
            say(&format!("  the next call is in {} s", wait.as_secs()));
            tokio::time::sleep(wait).await;
        }
        None
    }
}

/// How the evaluation ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub readings: u32,
    pub charged_micro_usd: u64,
    /// Why it ended before every reading was made.
    pub stopped: Option<String>,
}

/// Make every reading that isn't recorded yet. `say` gets a line per reading.
pub async fn run(
    settings: &Settings,
    fixtures: &[Fixture],
    key: Arc<EvalKey>,
    say: &(dyn Fn(&str) + Send + Sync),
) -> Result<Summary> {
    let today = AsOf::now_local().today;
    if let Some(fixture) = fixtures.iter().find(|f| !f.readable_on(today)) {
        bail!(
            "{} can't be read on {today}: its dates are too far away, so PageLamp would drop \
             them whatever the model answers (see \"When to run it\" in tools/eval/README.md)",
            fixture.id
        );
    }
    calls::listen()?;
    let mut log = RunLog::open(settings, &key, say)?;
    for fixture in fixtures {
        if !log.has_scan(fixture) {
            let record = scan(settings, fixture).await?;
            log.append(record, &key)?;
        }
    }
    let secrets = Arc::new(EvalSecrets(key.clone()));
    let provider = connect(settings, &key).await?;
    let mut summary = Summary {
        readings: 0,
        charged_micro_usd: log.charged(),
        stopped: None,
    };
    let total = settings.repeats as usize * fixtures.len() * settings.models.len();
    let mut number = 0;
    let mut given_up: BTreeSet<&str> = BTreeSet::new();
    let mut failures = Failures::default();
    // Models side by side: an evaluation that stops early still compares them fairly.
    for repeat in 1..=settings.repeats {
        for fixture in fixtures {
            for model in &settings.models {
                number += 1;
                if given_up.contains(model.as_str()) || log.has(settings, fixture, model, repeat) {
                    continue;
                }
                let course = Course::prepare(fixture, secrets.clone()).await?;
                let reading = Reading::set_up(settings, &course, &provider, model)?;
                let (estimate, costs) = reading.estimate()?;
                let costs = costs.ok_or_else(|| no_price(model))?;
                let room = settings
                    .ceiling_micro_usd
                    .saturating_sub(summary.charged_micro_usd);
                if costs.reading() > room {
                    summary.stopped = Some(format!(
                        "the next reading ({} by {model}) may cost up to {} if its answer needs \
                         a repair, and {} of the {} ceiling is used",
                        fixture.id,
                        dollars(costs.reading()),
                        dollars(summary.charged_micro_usd),
                        dollars(settings.ceiling_micro_usd),
                    ));
                    return Ok(summary);
                }
                let meter = Meter::new(costs, room);
                let record = reading.read(fixture, repeat, estimate, &meter).await?;
                summary.readings += 1;
                summary.charged_micro_usd += record.charged_micro_usd;
                say(&format!(
                    "[{number}/{total}] {model} · {} · {} · {:.1} s · {} ({} in all)",
                    fixture.id,
                    record.outcome.code(),
                    record.latency_ms as f64 / 1000.0,
                    dollars(record.charged_micro_usd),
                    dollars(summary.charged_micro_usd),
                ));
                let outcome = record.outcome.clone();
                log.append(record, &key)?;
                let Outcome::Error { code, message } = outcome else {
                    failures.none();
                    continue;
                };
                say(&format!("  {message}"));
                match code.as_str() {
                    NO_ROOM => {
                        summary.stopped = Some(format!(
                            "a call for {} by {model} failed, and trying it again might not fit: \
                             {} of the {} ceiling is used",
                            fixture.id,
                            dollars(summary.charged_micro_usd),
                            dollars(settings.ceiling_micro_usd),
                        ));
                        return Ok(summary);
                    }
                    "auth_rejected" | "billing_or_quota" => {
                        summary.stopped = Some(format!("the provider refused the key ({code})"));
                        return Ok(summary);
                    }
                    // The same for every outline.
                    "model_not_found" | "invalid_request" | "unsupported" => {
                        say(&format!("  {model} is left out from here on"));
                        given_up.insert(model);
                        summary.stopped = Some(format!("{model} was left out ({code})"));
                    }
                    code => {
                        let over = failures.another(code, settings.rehearsal, say).await;
                        if over.is_some() {
                            summary.stopped = over;
                            return Ok(summary);
                        }
                    }
                }
            }
        }
    }
    Ok(summary)
}

/// One model's part of a planned evaluation (no key, no network).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub model: String,
    pub readings: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// PageLamp's estimates together: the most it costs when every call works the first time.
    /// `None` without a price.
    pub micro_usd: Option<u64>,
    /// What a run keeps free under the ceiling for one reading, at most: a call and its repair.
    pub room_micro_usd: u64,
}

/// What PageLamp estimates for the whole evaluation, per model.
pub async fn plan(settings: &Settings, fixtures: &[Fixture]) -> Result<Vec<Plan>> {
    let provider = provider_row(settings)?;
    let secrets = Arc::new(EvalSecrets(Arc::new(EvalKey::default())));
    let repeats = u64::from(settings.repeats);
    let mut plans: Vec<Plan> = settings
        .models
        .iter()
        .map(|model| Plan {
            model: model.clone(),
            readings: 0,
            input_tokens: 0,
            output_tokens: 0,
            micro_usd: Some(0),
            room_micro_usd: 0,
        })
        .collect();
    for fixture in fixtures {
        let course = Course::prepare(fixture, secrets.clone()).await?;
        insert_provider(&course.app, &provider)?;
        for plan in &mut plans {
            let reading = Reading::route(settings, &course, &provider, &plan.model)?;
            let (estimate, costs) = reading.estimate()?;
            plan.readings += repeats;
            plan.input_tokens += repeats * estimate.input_tokens;
            plan.output_tokens += repeats * estimate.output_tokens;
            plan.micro_usd = plan
                .micro_usd
                .zip(estimate.micro_usd)
                .map(|(sum, one)| sum + repeats * one);
            let room = costs.unwrap_or_default().reading();
            plan.room_micro_usd = plan.room_micro_usd.max(room);
        }
    }
    Ok(plans)
}

/// "$0.0123".
pub fn dollars(micro_usd: u64) -> String {
    let usd = micro_usd as f64 / 1_000_000.0;
    if usd < 1.0 {
        format!("${usd:.4}")
    } else {
        format!("${usd:.2}")
    }
}

pub(crate) fn no_price(model: &str) -> anyhow::Error {
    anyhow!(
        "PageLamp's price table doesn't have {model}, so the ceiling can't be kept. Give its \
         price with --price {model}=<input>/<output> (US dollars per million tokens)."
    )
}

// ----- the provider ----------------------------------------------------------------------------

/// The provider the readings use, checked once: its free model list accepts the key and names
/// every model.
pub(crate) async fn connect(settings: &Settings, key: &Arc<EvalKey>) -> Result<ProviderRow> {
    let temp = tempfile::tempdir()?;
    let secrets = Arc::new(EvalSecrets(key.clone()));
    let app = App::open_at_with_secrets(temp.path().join("data"), secrets)?;
    let row = if has_fixed_address(&settings.preset)? && settings.base_url.is_some() {
        // A mock of a provider whose address can't be changed in PageLamp.
        let row = provider_row(settings)?;
        insert_provider(&app, &row)?;
        row
    } else {
        let record = app
            .add_model_provider(&settings.preset, settings.base_url.as_deref(), key.expose())
            .await
            .map_err(|err| plain(&err))?;
        Store::open(&app.db_path())?
            .model_provider(&record.provider_id)?
            .context("the provider was just added")?
    };
    let listed = app
        .list_models(&backend(&row))
        .await
        .map_err(|err| plain(&err))?;
    for model in &settings.models {
        // Some ids are listed with their date only ("…-20251001").
        let known = listed
            .iter()
            .any(|m| m.id == *model || m.id.strip_prefix(model).is_some_and(is_version));
        if !known {
            bail!(
                "{} doesn't list {model}; it lists: {}",
                row.label,
                listed
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    Ok(row)
}

/// "-20251001" or ":latest" after a model id.
fn is_version(rest: &str) -> bool {
    rest == ":latest"
        || rest
            .strip_prefix('-')
            .is_some_and(|date| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
}

fn has_fixed_address(preset: &str) -> Result<bool> {
    let preset = profile::preset(preset)
        .ok_or_else(|| anyhow!("there is no provider preset named {preset}"))?;
    Ok(!preset.base_url_editable)
}

/// The provider's row as PageLamp would store it. A provider with a fixed address may only be
/// replaced by a server on this computer: the key never goes to another host.
pub(crate) fn provider_row(settings: &Settings) -> Result<ProviderRow> {
    let preset = profile::preset(&settings.preset)
        .ok_or_else(|| anyhow!("there is no provider preset named {}", settings.preset))?;
    let url = match (&settings.base_url, &preset.base_url) {
        (Some(url), _) => {
            let url = check_base_url(url).context("--base-url")?;
            if !preset.base_url_editable && !is_loopback(&url) {
                bail!(
                    "{} has a fixed address: --base-url may only name a server on this computer",
                    preset.display_name
                );
            }
            url
        }
        (None, Some(url)) => url.clone(),
        (None, None) => bail!("{} needs --base-url", preset.display_name),
    };
    Ok(ProviderRow {
        id: settings.preset.clone(),
        preset: settings.preset.clone(),
        label: preset.display_name.clone(),
        wire: preset.wire.as_str().to_string(),
        base_url: url.as_str().trim_end_matches('/').to_string(),
        created_at: Utc::now().trunc_subsecs(0),
        last_probe_json: None,
    })
}

pub(crate) fn insert_provider(app: &App, row: &ProviderRow) -> Result<()> {
    Ok(Store::open(&app.db_path())?.insert_model_provider(row)?)
}

pub(crate) fn backend(row: &ProviderRow) -> BackendRef {
    BackendRef::Provider {
        provider_id: row.id.clone(),
    }
}

fn plain(err: &AppError) -> anyhow::Error {
    anyhow!("{}", err.message)
}

// ----- what calls cost -------------------------------------------------------------------------

/// The most one request can take: what the facade's estimate and a judge's have in common.
#[derive(Clone, Copy)]
pub(crate) struct Upper {
    pub(crate) input_tokens: u64,
    pub(crate) max_output_tokens: u64,
    pub(crate) reasoning_allowance: u64,
    pub(crate) repair_possible: bool,
    /// `None`: the estimate knew no price.
    pub(crate) micro_usd: Option<u64>,
}

impl From<CostEstimate> for Upper {
    fn from(facade: CostEstimate) -> Upper {
        Upper {
            input_tokens: facade.input_tokens,
            max_output_tokens: facade.max_output_tokens,
            reasoning_allowance: facade.reasoning_allowance,
            repair_possible: facade.repair_possible,
            micro_usd: facade.micro_usd_upper,
        }
    }
}

/// A model's prices: PageLamp's table, else `--price`.
#[derive(Clone, Copy)]
pub(crate) struct Pricing<'a> {
    settings: &'a Settings,
    model: &'a str,
}

impl<'a> Pricing<'a> {
    pub(crate) fn of(settings: &'a Settings, model: &'a str) -> Pricing<'a> {
        Pricing { settings, model }
    }

    pub(crate) fn is_known(&self) -> bool {
        self.prices(0).is_some()
    }

    /// PageLamp's estimate (its tokens are priced here where it has no price), and the most each
    /// call can cost. `None`: no price is known.
    pub(crate) fn estimate(&self, upper: &Upper) -> (Estimate, Option<CallCosts>) {
        let output_tokens = upper.max_output_tokens + upper.reasoning_allowance;
        // One call with `input` tokens and the longest answer.
        let cost = |input: u64| {
            self.cost(&Usage {
                input_uncached: input,
                output: output_tokens,
                ..Usage::default()
            })
        };
        let repair_input = upper.input_tokens + upper.max_output_tokens;
        let costs = if upper.micro_usd == Some(0) {
            // A model on this computer, or an outline that won't be sent.
            Some(CallCosts::default())
        } else {
            cost(upper.input_tokens * INPUT_MARGIN)
                .zip(cost(repair_input * INPUT_MARGIN))
                .map(|(first, repair)| CallCosts { first, repair })
        };
        let (micro_usd, priced_by) = match (upper.micro_usd, self.prices(0)) {
            (Some(known), _) => (Some(known), PricedBy::Pagelamp),
            (None, Some((_, priced_by))) => {
                // As `pagelamp_llm::estimate` counts a possible repair call.
                let repair = if upper.repair_possible {
                    cost(repair_input).unwrap_or(0)
                } else {
                    0
                };
                (
                    cost(upper.input_tokens).map(|first| first + repair),
                    priced_by,
                )
            }
            (None, None) => (None, PricedBy::Nothing),
        };
        let estimate = Estimate {
            input_tokens: upper.input_tokens,
            output_tokens,
            micro_usd,
            priced_by,
        };
        (estimate, costs)
    }

    /// The model's prices for a prompt of `input_tokens`: PageLamp's table, else `--price`.
    fn prices(&self, input_tokens: u64) -> Option<(Prices, PricedBy)> {
        match catalog::lookup(&self.settings.preset, self.model) {
            Some(entry) => Some((entry.prices(input_tokens), PricedBy::Table)),
            None => {
                let prices = self.settings.prices.get(self.model)?;
                Some((*prices, PricedBy::CommandLine))
            }
        }
    }

    pub(crate) fn cost(&self, usage: &Usage) -> Option<u64> {
        let input = usage.input_uncached + usage.cache_read + usage.cache_write;
        let (prices, _) = self.prices(input)?;
        Some(cost_micro_usd(prices, usage))
    }
}

/// What a run of the facade left: how it ended, its tokens and what it counts.
pub(crate) struct Settled {
    pub outcome: Outcome,
    pub usage: Option<UsageCounts>,
    pub cost_micro_usd: Option<u64>,
    pub charge: Charge,
}

/// Tell `meter` what an event of a run says about its calls.
pub(crate) fn hear(meter: &Meter, event: &GenEvent) {
    match event {
        GenEvent::Started { .. } => meter.started(),
        GenEvent::Stage {
            stage: GenStage::Repairing,
        } => meter.repairing(),
        _ => {}
    }
}

/// Wait for `run`, and stop it when another call might not fit under the ceiling.
pub(crate) async fn within_the_ceiling<T>(
    app: &App,
    generation_id: &str,
    meter: &Meter,
    run: impl Future<Output = pagelamp_app::Result<T>>,
) -> Result<pagelamp_app::Result<T>> {
    let mut run = std::pin::pin!(run);
    Ok(tokio::select! {
        biased;
        result = &mut run => result,
        // The driver waits half a second or more before it tries again: time to stop it.
        () = meter.no_room_left() => {
            app.cancel_generation(generation_id)?;
            run.await
        }
    })
}

/// What a run that started at `started_at` left in the facade's ledger. `err`: how it failed.
pub(crate) fn settle(
    app: &App,
    started_at: Timestamp,
    err: Option<&AppError>,
    meter: &Meter,
    pricing: Pricing<'_>,
) -> Result<Settled> {
    let hour = TimeDelta::hours(1);
    let ledger =
        Store::open(&app.db_path())?.ai_usage_between(started_at - hour, Utc::now() + hour)?;
    let ledger = ledger.last();
    let mut outcome = outcome_of(err, ledger);
    // Where the provider gave no count for one of the calls, PageLamp guesses it: too little to
    // hold a ceiling with, so every call of that run counts at the most it can cost.
    let ledger = ledger.filter(|row| !row.estimated);
    if meter.stopped() && outcome.code() == "error:cancelled" {
        outcome = Outcome::Error {
            code: NO_ROOM.into(),
            message: "stopped: another try might not have fitted under the ceiling".into(),
        };
    }
    let cost_micro_usd = ledger.filter(|row| has_tokens(row)).and_then(|row| {
        row.micro_usd.or_else(|| {
            pricing.cost(&Usage {
                input_uncached: row.input_uncached,
                cache_read: row.cache_read,
                cache_write: row.cache_write,
                output: row.output,
                ..Usage::default()
            })
        })
    });
    let charge = meter.charge(cost_micro_usd, last_call(&outcome, meter));
    Ok(Settled {
        usage: ledger.map(|row| UsageCounts {
            input_tokens: row.input_uncached + row.cache_read + row.cache_write,
            output_tokens: row.output,
            reasoning_tokens: row.reasoning,
            micro_usd: row.micro_usd,
        }),
        outcome,
        cost_micro_usd,
        charge,
    })
}

// ----- one reading -----------------------------------------------------------------------------

/// One outline about to be read by one model.
struct Reading<'a> {
    settings: &'a Settings,
    course: &'a Course,
    model: &'a str,
}

impl<'a> Reading<'a> {
    /// What a student does once: the provider added, the model chosen for syllabus reading, its
    /// note accepted, a budget set.
    fn set_up(
        settings: &'a Settings,
        course: &'a Course,
        provider: &ProviderRow,
        model: &'a str,
    ) -> Result<Reading<'a>> {
        insert_provider(&course.app, provider)?;
        let reading = Reading::route(settings, course, provider, model)?;
        let app = &course.app;
        let backend = backend(provider);
        for runs_here in [true, false] {
            let (facts, acknowledged) = app.model_disclosure(&backend, runs_here)?;
            if !acknowledged {
                app.acknowledge_model_disclosure(&backend, runs_here, facts.version)?;
            }
        }
        app.set_monthly_budget(Some(settings.ceiling_micro_usd))?;
        let would_block = reading.facade_estimate()?.would_block;
        if would_block == Some(BlockReason::PriceUnknownNotAcknowledged) {
            app.acknowledge_unpriced_model(&backend, model)?;
        }
        Ok(reading)
    }

    /// Choose `model` for syllabus reading.
    fn route(
        settings: &'a Settings,
        course: &'a Course,
        provider: &ProviderRow,
        model: &'a str,
    ) -> Result<Reading<'a>> {
        course.app.set_feature_model(
            AiFeature::CourseCalendar,
            Some(ModelChoice {
                backend: backend(provider),
                model: model.to_string(),
                effort: settings.effort,
            }),
        )?;
        Ok(Reading {
            settings,
            course,
            model,
        })
    }

    fn facade_estimate(&self) -> Result<CostEstimate> {
        Ok(self
            .course
            .app
            .estimate_generation(&EstimateRequest::CourseCalendar {
                courses: vec![self.course.course_id.clone()],
            })?)
    }

    /// PageLamp's estimate, and the most each call can cost (`Pricing::estimate`).
    fn estimate(&self) -> Result<(Estimate, Option<CallCosts>)> {
        Ok(self.pricing().estimate(&self.facade_estimate()?.into()))
    }

    fn pricing(&self) -> Pricing<'a> {
        Pricing::of(self.settings, self.model)
    }

    /// Read the outline through the facade, and note what it left behind. `meter` counts the
    /// calls, and stops the reading when another one might not fit.
    async fn read(
        &self,
        fixture: &Fixture,
        repeat: u32,
        estimate: Estimate,
        meter: &Arc<Meter>,
    ) -> Result<RunRecord> {
        let app = &self.course.app;
        let generation_id = format!("eval-{}-{repeat}", fixture.id);
        let events: Mutex<Vec<GenEvent>> = Mutex::new(Vec::new());
        let started_at = Utc::now();
        let today = AsOf::now_local().today;
        let clock = Instant::now();
        let watching = meter.watch();
        let reading = app.read_course_calendar(
            &self.course.course_id,
            &generation_id,
            ReadCalendarOptions::default(),
            |event: GenEvent| {
                hear(meter, &event);
                events.lock().unwrap_or_else(|e| e.into_inner()).push(event);
            },
        );
        let result = within_the_ceiling(app, &generation_id, meter, reading).await?;
        drop(watching);
        let latency_ms = u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        let events = events.into_inner().unwrap_or_else(|e| e.into_inner());

        let err = result.as_ref().err();
        let settled = settle(app, started_at, err, meter, self.pricing())?;
        let answer = Store::open(&app.db_path())?
            .generation(&generation_id)?
            .and_then(|row| row.output_json)
            .and_then(|json| serde_json::from_str(&json).ok());
        let proposal = result.ok();
        let model_reported = proposal
            .as_ref()
            .and_then(|p| p.ai_label.as_ref())
            .map(|label| label.model.clone());
        Ok(RunRecord {
            model: self.model.to_string(),
            model_reported,
            repeat,
            outcome: settled.outcome,
            notices: notices(&events),
            latency_ms,
            proposal: proposal.map(Into::into),
            answer,
            estimate: Some(estimate),
            usage: settled.usage,
            cost_micro_usd: settled.cost_micro_usd,
            charged_micro_usd: settled.charge.micro_usd,
            unrecorded_calls: settled.charge.unrecorded_calls,
            started_at,
            today,
            ..blank(self.settings, fixture)
        })
    }
}

/// A record with everything but the reading itself.
fn blank(settings: &Settings, fixture: &Fixture) -> RunRecord {
    RunRecord {
        outline: fixture.id.clone(),
        outline_hash: fixture.outline_hash(),
        preset: settings.preset.clone(),
        model: String::new(),
        model_reported: None,
        effort: settings.effort,
        rehearsal: settings.rehearsal,
        repeat: 1,
        started_at: Utc::now(),
        today: AsOf::now_local().today,
        prompt_version: prompts::PROMPT_VERSION,
        pagelamp_version: env!("CARGO_PKG_VERSION").to_string(),
        outcome: Outcome::NoDates,
        notices: Vec::new(),
        latency_ms: 0,
        proposal: None,
        answer: None,
        estimate: None,
        usage: None,
        cost_micro_usd: None,
        charged_micro_usd: 0,
        unrecorded_calls: 0,
    }
}

/// PageLamp's own scan of the outline (it runs with every sync), for comparison.
async fn scan(settings: &Settings, fixture: &Fixture) -> Result<RunRecord> {
    let secrets = Arc::new(EvalSecrets(Arc::new(EvalKey::default())));
    let course = Course::prepare(fixture, secrets).await?;
    let view = course.app.course_calendar(&course.course_id)?;
    let proposal = view
        .proposals
        .into_iter()
        .find(|p| p.origin == CalendarOrigin::Scan);
    Ok(RunRecord {
        preset: "pagelamp".into(),
        model: SCAN.into(),
        effort: Effort::Lowest,
        outcome: match proposal {
            Some(_) => Outcome::Proposal,
            None => Outcome::NoDates,
        },
        proposal: proposal.map(Into::into),
        ..blank(settings, fixture)
    })
}

/// How a reading ended, from the facade's error and the ledger's row. PageLamp reports an answer
/// without usable dates and one in the wrong format as `bad_output`; the ledger tells them apart
/// (the second counts as failed). A model that declined gave an answer too, one without dates. The
/// provider's filter is not the model's answer: a reading it stopped is an error, to make again.
fn outcome_of(err: Option<&AppError>, ledger: Option<&UsageRecord>) -> Outcome {
    let Some(err) = err else {
        return Outcome::Proposal;
    };
    if let Some(reason) = err.blocked {
        return Outcome::Blocked {
            code: reason.as_str().to_string(),
        };
    }
    match err.model_error {
        Some(ModelErrorKind::BadOutput) => {
            return match ledger {
                Some(row) if row.outcome == "ok" => Outcome::NoDates,
                _ => Outcome::BadFormat,
            };
        }
        Some(ModelErrorKind::CutOff) => return Outcome::CutOff,
        Some(ModelErrorKind::Refused) => return Outcome::NoDates,
        _ => {}
    }
    let code = match (err.model_error, err.kind) {
        (Some(kind), _) => kind.as_str().to_string(),
        (None, AppErrorKind::Cancelled) => "cancelled".to_string(),
        (None, _) => "internal".to_string(),
    };
    Outcome::Error {
        code,
        message: err.message.clone(),
    }
}

/// How the last call of a reading ended, from how the reading did.
fn last_call(outcome: &Outcome, meter: &Meter) -> LastCall {
    match outcome {
        // Too long to be an answer (the driver gave up on it), or not in the format.
        Outcome::BadFormat if meter.last_failure_was("bad_output") => LastCall::Failed,
        Outcome::Proposal | Outcome::NoDates | Outcome::CutOff | Outcome::BadFormat => {
            LastCall::Answered
        }
        Outcome::Blocked { .. } => LastCall::Failed,
        // Stopped between two tries.
        Outcome::Error { code, .. } if code == NO_ROOM => LastCall::Failed,
        Outcome::Error { code, .. } if meter.last_failure_was(code) || !may_be_billed(code) => {
            LastCall::Failed
        }
        Outcome::Error { .. } => LastCall::Unknown,
    }
}

fn has_tokens(row: &UsageRecord) -> bool {
    row.input_uncached + row.cache_read + row.cache_write + row.output > 0
}

pub(crate) fn notices(events: &[GenEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            GenEvent::Notice {
                code: GenNoticeCode::JsonFallback,
            } => Some("json_fallback".to_string()),
            GenEvent::Stage {
                stage: GenStage::Repairing,
            } => Some("repairing".to_string()),
            _ => None,
        })
        .collect()
}

// ----- the records -----------------------------------------------------------------------------

/// The records of an output folder, kept in `runs.jsonl`.
struct RunLog {
    path: PathBuf,
    records: Vec<RunRecord>,
}

impl RunLog {
    fn open(settings: &Settings, key: &EvalKey, say: &dyn Fn(&str)) -> Result<RunLog> {
        std::fs::create_dir_all(&settings.out)
            .with_context(|| format!("could not make {}", settings.out.display()))?;
        let path = settings.out.join(RUNS_FILE);
        if settings.resume {
            mend(&path, say)?;
        }
        let records = if path.exists() {
            if !settings.resume {
                bail!(
                    "{} has results already: go on with --resume, or choose another folder",
                    key.redact(&settings.out.display().to_string())
                );
            }
            read_records(&settings.out)?
        } else {
            Vec::new()
        };
        if records.iter().any(|r| r.rehearsal != settings.rehearsal) {
            bail!("rehearsals and real readings can't share an output folder");
        }
        Ok(RunLog { path, records })
    }

    fn charged(&self) -> u64 {
        self.records.iter().map(|r| r.charged_micro_usd).sum()
    }

    fn has_scan(&self, fixture: &Fixture) -> bool {
        let versions = fixture.versions();
        self.records.iter().any(|r| {
            r.model == SCAN && r.outline == fixture.id && versions.contains(&r.outline_hash)
        })
    }

    /// Whether this reading is done: it gave an answer, or PageLamp itself refuses it.
    fn has(&self, settings: &Settings, fixture: &Fixture, model: &str, repeat: u32) -> bool {
        let versions = fixture.versions();
        self.records.iter().any(|r| {
            (r.preset.as_str(), r.model.as_str()) == (settings.preset.as_str(), model)
                && (r.effort, r.repeat) == (settings.effort, repeat)
                && r.outline == fixture.id
                && versions.contains(&r.outline_hash)
                && !matches!(r.outcome, Outcome::Error { .. })
        })
    }

    fn append(&mut self, record: RunRecord, key: &EvalKey) -> Result<()> {
        append_line(&self.path, &key.redact(&serde_json::to_string(&record)?))?;
        self.records.push(record);
        Ok(())
    }
}

/// Adds a record to a log, in one piece with its newline.
pub(crate) fn append_line(path: &Path, line: &str) -> Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(format!("{line}\n").as_bytes())?;
    Ok(())
}

/// Puts right the end of a log whose last record wasn't written completely (a full disk, a power
/// cut): a newline that is missing is added, and half a record goes to a file of its own.
pub(crate) fn mend(path: &Path, say: &dyn Fn(&str)) -> Result<()> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("could not read {}", path.display()));
        }
    };
    if bytes.is_empty() || bytes.ends_with(b"\n") {
        return Ok(());
    }
    let start = bytes.iter().rposition(|byte| *byte == b'\n');
    let start = start.map_or(0, |at| at + 1);
    if serde_json::from_slice::<serde_json::Value>(&bytes[start..]).is_ok() {
        return append_line(path, "");
    }
    let half = path.with_extension("half.jsonl");
    let mut aside = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&half)?;
    aside.write_all(&[&bytes[start..], b"\n"].concat())?;
    // (Windows cuts no file that is open for appending only.)
    let log = std::fs::OpenOptions::new().write(true).open(path)?;
    log.set_len(u64::try_from(start)?)?;
    let name = |path: &Path| path.file_name().map(|name| name.display().to_string());
    say(&format!(
        "The last record of {} was only half written. It is in {} now, and its call is made again. \
         What that one cost isn't counted: lower --max-usd by it.",
        name(path).unwrap_or_default(),
        name(&half).unwrap_or_default()
    ));
    Ok(())
}

/// Every record of an output folder, in the order they were made.
pub fn read_records(out: &Path) -> Result<Vec<RunRecord>> {
    let path = out.join(RUNS_FILE);
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("could not read {}", path.display()))?;
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            serde_json::from_str(line).with_context(|| format!("{RUNS_FILE}, line {}", index + 1))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A provider that is busy for a minute, or a network that comes back, doesn't end a run of
    /// hours. What doesn't pass by itself isn't waited for, nor is anything in a rehearsal.
    #[tokio::test(start_paused = true)]
    async fn a_run_waits_for_what_passes() {
        async fn waits(code: &str, rehearsal: bool) -> (Vec<u64>, Option<String>) {
            let mut failures = Failures::default();
            // (One that worked in between begins the count again.)
            failures.another(code, true, &|_| ()).await;
            failures.none();
            let mut waits = Vec::new();
            loop {
                let before = tokio::time::Instant::now();
                let over = failures.another(code, rehearsal, &|_| ()).await;
                if over.is_some() {
                    return (waits, over);
                }
                waits.push(before.elapsed().as_secs());
            }
        }
        for code in ["overloaded", "network", "timeout", "rate_limited"] {
            let over = Some(format!("5 calls failed in a row ({code})"));
            assert_eq!(waits(code, false).await, (vec![30, 60, 120, 240], over));
            assert_eq!(waits(code, true).await.0, [0; 4]);
        }
        assert_eq!(waits("bad_output", false).await.0, [0; 4]);
    }

    /// A full disk or a power cut can leave half a record at the end of a log.
    #[test]
    fn a_log_is_put_right_before_more_is_added() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("runs.jsonl");
        let mended = |text: &str| {
            std::fs::write(&path, text).unwrap();
            let said = std::cell::RefCell::new(Vec::new());
            mend(&path, &|line| said.borrow_mut().push(line.to_string())).unwrap();
            append_line(&path, "{\"a\":3}").unwrap();
            (std::fs::read_to_string(&path).unwrap(), said.into_inner())
        };
        let whole = "{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n";
        assert_eq!(mended("{\"a\":1}\n{\"a\":2}\n"), (whole.into(), vec![]));
        // Only the newline is missing.
        assert_eq!(mended("{\"a\":1}\n{\"a\":2}"), (whole.into(), vec![]));
        assert_eq!(mended(""), ("{\"a\":3}\n".into(), vec![]));
        let half = dir.path().join("runs.half.jsonl");
        assert!(!half.exists());
        // Half a record is kept, but not among the others. (A cut can go through a letter.)
        let (left, said) = mended("{\"a\":1}\n{\"a\":\"hal");
        assert_eq!(left, "{\"a\":1}\n{\"a\":3}\n");
        assert!(said[0].contains("runs.half.jsonl") && said[0].contains("--max-usd"));
        assert_eq!(said.len(), 1);
        assert_eq!(std::fs::read_to_string(&half).unwrap(), "{\"a\":\"hal\n");
        assert_eq!(mended("{\"a").0, "{\"a\":3}\n");
        std::fs::write(&path, b"{\"a\":\"\xe4\xbd").unwrap();
        mend(&path, &|_| {}).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        mend(&dir.path().join("none.jsonl"), &|_| {
            panic!("nothing to say")
        })
        .unwrap();
    }

    fn row(outcome: &str, output: u64) -> UsageRecord {
        UsageRecord {
            at: Utc::now(),
            backend: "provider:anthropic".into(),
            model: "demo-model".into(),
            feature: AiFeature::CourseCalendar,
            input_uncached: 900,
            cache_read: 0,
            cache_write: 0,
            output,
            reasoning: None,
            micro_usd: None,
            cost_basis: "unpriced".into(),
            estimated: false,
            outcome: outcome.into(),
        }
    }

    fn model_error(kind: ModelErrorKind) -> AppError {
        AppError {
            model_error: Some(kind),
            ..AppError::new(AppErrorKind::Model, "demo")
        }
    }

    #[test]
    fn an_unusable_answer_is_told_apart_by_the_ledger() {
        let bad = model_error(ModelErrorKind::BadOutput);
        let of = |row: UsageRecord| outcome_of(Some(&bad), Some(&row));
        assert_eq!(of(row("ok", 310)), Outcome::NoDates);
        assert_eq!(of(row("failed", 310)), Outcome::BadFormat);
        let cut_off = model_error(ModelErrorKind::CutOff);
        let cut_off = outcome_of(Some(&cut_off), Some(&row("cut_off", 4000)));
        assert_eq!(cut_off, Outcome::CutOff);
        let declined = model_error(ModelErrorKind::Refused);
        let declined = outcome_of(Some(&declined), Some(&row("refused", 40)));
        assert_eq!(declined, Outcome::NoDates);
        // Stopped by the provider's filter, in the answer or before it.
        let filtered = model_error(ModelErrorKind::ContentFiltered);
        for row in [row("content_filtered", 40), row("failed", 0)] {
            let filtered = outcome_of(Some(&filtered), Some(&row));
            assert_eq!(filtered.code(), "error:content_filtered");
            assert!(!filtered.is_answer());
        }
        assert_eq!(outcome_of(None, None), Outcome::Proposal);
        let blocked = AppError::blocked(BlockReason::BudgetReached, "demo");
        assert_eq!(
            outcome_of(Some(&blocked), None).code(),
            "blocked:budget_reached"
        );
        let busy = model_error(ModelErrorKind::Overloaded);
        assert_eq!(
            outcome_of(Some(&busy), Some(&row("failed", 0))).code(),
            "error:overloaded"
        );
    }

    /// Which calls are charged without tokens depends on how the last one ended.
    #[test]
    fn the_last_call_is_counted_once() {
        let meter = Meter::new(CallCosts::default(), 0);
        let error = |code: &str| Outcome::Error {
            code: code.into(),
            message: String::new(),
        };
        assert_eq!(last_call(&Outcome::BadFormat, &meter), LastCall::Answered);
        assert_eq!(last_call(&error("internal"), &meter), LastCall::Unknown);
        // Refused before the driver sent anything, so it never spoke of it.
        assert_eq!(last_call(&error("auth_rejected"), &meter), LastCall::Failed);
        assert_eq!(last_call(&error("timeout"), &meter), LastCall::Unknown);
        meter.failed("timeout", false);
        assert_eq!(last_call(&error("timeout"), &meter), LastCall::Failed);
        assert_eq!(last_call(&error(NO_ROOM), &meter), LastCall::Failed);
        meter.failed("bad_output", false);
        assert_eq!(last_call(&Outcome::BadFormat, &meter), LastCall::Failed);
        assert_eq!(last_call(&Outcome::NoDates, &meter), LastCall::Answered);

        // A prompt that the provider's filter refused: one call, perhaps billed.
        let costs = CallCosts {
            first: 10,
            repair: 15,
        };
        let meter = Meter::new(costs, 100);
        meter.started();
        meter.failed("content_filtered", true);
        let filtered = model_error(ModelErrorKind::ContentFiltered);
        let filtered = outcome_of(Some(&filtered), Some(&row("failed", 0)));
        let charge = meter.charge(None, last_call(&filtered, &meter));
        assert_eq!((charge.micro_usd, charge.unrecorded_calls), (10, 1));
    }

    #[test]
    fn a_mock_may_replace_a_fixed_address_only_on_this_computer() {
        let mut settings = Settings {
            preset: "anthropic".into(),
            models: vec!["demo-model".into()],
            effort: Effort::Lowest,
            repeats: 1,
            ceiling_micro_usd: 1,
            prices: BTreeMap::new(),
            base_url: Some("https://api.example.com".into()),
            rehearsal: false,
            out: PathBuf::new(),
            resume: false,
        };
        assert!(provider_row(&settings).is_err());
        settings.base_url = Some("http://127.0.0.1:9".into());
        assert_eq!(
            provider_row(&settings).unwrap().base_url,
            "http://127.0.0.1:9"
        );
        settings.base_url = None;
        assert_eq!(
            provider_row(&settings).unwrap().base_url,
            "https://api.anthropic.com"
        );
    }

    #[test]
    fn dated_ids_of_a_model_are_the_model() {
        assert!(is_version("-20251001") && is_version(":latest"));
        assert!(!is_version("-5") && !is_version("") && !is_version("-2025100x"));
    }
}
