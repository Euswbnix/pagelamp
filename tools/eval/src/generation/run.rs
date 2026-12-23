//! The answers: every case by every model, `repeats` times; then the verdicts. One ceiling for
//! both, kept as `crate::run` keeps it: before a call, what was spent plus the most the call and
//! a repair can cost must fit.
//!
//! Records are written as they come (`answers.jsonl`, `verdicts.jsonl`), so a run that stopped
//! goes on with `--resume`.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use pagelamp_app::ai::{CostEstimate, GenEvent, ModelChoice, prompts};
use pagelamp_core::ai::{BlockReason, Effort, ProviderRow};
use pagelamp_core::ai_gate::RenderedPrompt;
use pagelamp_llm::{
    ApiKey, CancellationToken, GenerateRequest, HttpDriver, LlmError, ProviderProfile, StopReason,
    StreamEvent, profile,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::Feature;
use super::case::Case;
use super::judge::{self, KnownAnswer, Subject};
use super::record::{
    About, Answer, AnswerKey, AnswerRecord, Cited, Explanation, Facts, FocusItem, Item, JUDGED,
    Note, Outcome, Paragraph, Plan, Proposed, Said, Section, Unscheduled, VerdictRecord, dropped,
};
use super::setup::Ready;
use crate::calls::{self, CallCosts, LastCall, Meter, may_be_billed};
use crate::key::EvalKey;
use crate::record::{Estimate, UsageCounts};
use crate::run::{
    Failures, NO_ROOM, Pricing, Settings, Summary, Upper, append_line, backend, connect, dollars,
    hear, insert_provider, mend, no_price, notices, provider_row, settle, within_the_ceiling,
};

pub const ANSWERS_FILE: &str = "answers.jsonl";
pub const VERDICTS_FILE: &str = "verdicts.jsonl";

/// How hard a judge thinks: a wrong verdict is worse than a dear one.
const JUDGE_EFFORT: Effort = Effort::Medium;

/// What to measure, besides `Settings` (the models that write, the ceiling, the folder).
pub struct Work<'a> {
    pub cases: &'a [Case],
    pub judges: &'a [String],
    pub known: &'a [KnownAnswer],
}

/// Write every answer that isn't recorded yet, then judge them. `say` gets a line for each.
pub async fn run(
    settings: &Settings,
    work: &Work<'_>,
    key: Arc<EvalKey>,
    say: &(dyn Fn(&str) + Send + Sync),
) -> Result<Summary> {
    calls::listen()?;
    let mut answers: Log<AnswerRecord> = Log::open(settings, ANSWERS_FILE, &key, say)?;
    let mut verdicts: Log<VerdictRecord> = Log::open(settings, VERDICTS_FILE, &key, say)?;
    if answers
        .records
        .iter()
        .any(|r| r.rehearsal != settings.rehearsal)
        || verdicts
            .records
            .iter()
            .any(|r| r.rehearsal != settings.rehearsal)
    {
        bail!("rehearsals and real answers can't share an output folder");
    }
    // The judges must be there before the first answer is paid for.
    let mut everyone = settings.clone();
    for judge in work.judges {
        if !everyone.models.contains(judge) {
            everyone.models.push(judge.clone());
        }
    }
    let free = costs_nothing(&driver_profile(&provider_row(settings)?)?);
    let mut judges = work.judges.iter();
    if let Some(judge) = judges.find(|j| !free && !Pricing::of(settings, j).is_known()) {
        return Err(no_price(judge));
    }
    let provider = connect(&everyone, &key).await?;
    let spent = answers.records.iter().map(|r| r.charged_micro_usd);
    let spent = spent.chain(verdicts.records.iter().map(|r| r.charged_micro_usd));
    let mut round = Round {
        settings,
        key: &key,
        provider: &provider,
        say,
        summary: Summary {
            readings: 0,
            charged_micro_usd: spent.sum(),
            stopped: None,
        },
        failures: Failures::default(),
        given_up: BTreeSet::new(),
    };
    if let Some(of_today) = round.write(work, &mut answers).await? {
        round
            .judge(work, &answers.records, &of_today, &mut verdicts)
            .await?;
    }
    Ok(round.summary)
}

/// One invocation: what it has spent and what went wrong so far.
struct Round<'a> {
    settings: &'a Settings,
    key: &'a Arc<EvalKey>,
    provider: &'a ProviderRow,
    say: &'a (dyn Fn(&str) + Send + Sync),
    summary: Summary,
    failures: Failures,
    given_up: BTreeSet<String>,
}

impl Round<'_> {
    fn room(&self) -> u64 {
        self.settings
            .ceiling_micro_usd
            .saturating_sub(self.summary.charged_micro_usd)
    }

    /// Whether a call that may cost `costs` still fits; says why it doesn't.
    fn fits(&mut self, costs: CallCosts, what: &str) -> bool {
        if costs.reading() <= self.room() {
            return true;
        }
        self.summary.stopped = Some(format!(
            "the next call ({what}) may cost up to {} if its answer needs a repair, and {} of \
             the {} ceiling is used",
            dollars(costs.reading()),
            dollars(self.summary.charged_micro_usd),
            dollars(self.settings.ceiling_micro_usd),
        ));
        false
    }

    /// Note how a call ended. `false`: the run is over.
    async fn go_on(&mut self, model: &str, error: Option<(&str, &str)>) -> bool {
        let Some((code, message)) = error else {
            self.failures.none();
            return true;
        };
        (self.say)(&format!("  {message}"));
        match code {
            NO_ROOM => {
                self.summary.stopped = Some(format!(
                    "a call by {model} failed, and trying it again might not fit: {} of the {} \
                     ceiling is used",
                    dollars(self.summary.charged_micro_usd),
                    dollars(self.settings.ceiling_micro_usd),
                ));
                false
            }
            "auth_rejected" | "billing_or_quota" => {
                self.summary.stopped = Some(format!("the provider refused the key ({code})"));
                false
            }
            // The same for every case.
            "model_not_found" | "invalid_request" | "unsupported" => {
                (self.say)(&format!("  {model} is left out from here on"));
                self.given_up.insert(model.to_string());
                self.summary.stopped = Some(format!("{model} was left out ({code})"));
                true
            }
            _ => {
                let rehearsal = self.settings.rehearsal;
                let over = self.failures.another(code, rehearsal, self.say).await;
                let goes_on = over.is_none();
                self.summary.stopped = over.or(self.summary.stopped.take());
                goes_on
            }
        }
    }

    // ----- the answers ------------------------------------------------------------------------

    /// The answers there are now to the prompts PageLamp sends today. `None`: the run is over.
    async fn write(
        &mut self,
        work: &Work<'_>,
        log: &mut Log<AnswerRecord>,
    ) -> Result<Option<BTreeSet<AnswerKey>>> {
        let settings = self.settings;
        // An answer to another prompt than today's isn't comparable: it is asked for again, and
        // the new one takes its place.
        let mut done: BTreeSet<AnswerKey> = BTreeSet::new();
        let mut shapes: BTreeMap<String, String> = BTreeMap::new();
        let mut outdated = 0;
        for record in latest(&log.records) {
            if matches!(record.outcome, Outcome::Error { .. }) {
                continue;
            }
            let Some(case) = work.cases.iter().find(|case| record.answers(case)) else {
                continue;
            };
            let shape = match shapes.entry(case.name()) {
                Entry::Occupied(shape) => shape.into_mut(),
                Entry::Vacant(none) => {
                    let ready = Ready::prepare(case, self.key.clone()).await?;
                    none.insert(ready.facts(case)?.prompt_shape())
                }
            };
            if record.prompt_version == prompts::PROMPT_VERSION
                && record.facts.prompt_shape() == *shape
            {
                done.insert(record.key());
            } else {
                outdated += 1;
            }
        }
        if outdated > 0 {
            (self.say)(&format!(
                "{outdated} recorded answer(s) are to another prompt than PageLamp sends now. \
                 Those this run covers are asked for again."
            ));
        }
        let total = settings.repeats as usize * work.cases.len() * settings.models.len();
        let mut number = 0;
        // Models side by side: a run that stops early still compares them fairly.
        for repeat in 1..=settings.repeats {
            for case in work.cases {
                for model in &settings.models {
                    number += 1;
                    let key = (
                        case.feature,
                        case.id.clone(),
                        case.hash(),
                        settings.preset.clone(),
                        model.clone(),
                        settings.effort.as_str(),
                        repeat,
                    );
                    if self.given_up.contains(model) || done.contains(&key) {
                        continue;
                    }
                    let ready = Ready::prepare(case, self.key.clone()).await?;
                    let writing = Writing::set_up(settings, case, &ready, self.provider, model)?;
                    let (estimate, costs) = writing.estimate()?;
                    let costs = costs.ok_or_else(|| no_price(model))?;
                    if !self.fits(costs, &format!("{} by {model}", case.name())) {
                        return Ok(None);
                    }
                    let meter = Meter::new(costs, self.room());
                    let record = writing.write(repeat, estimate, &meter).await?;
                    self.summary.readings += 1;
                    self.summary.charged_micro_usd += record.charged_micro_usd;
                    (self.say)(&format!(
                        "[{number}/{total}] {model} · {} · {} · {:.1} s · {} ({} in all)",
                        case.name(),
                        record.outcome.code(),
                        record.latency_ms as f64 / 1000.0,
                        dollars(record.charged_micro_usd),
                        dollars(self.summary.charged_micro_usd),
                    ));
                    let outcome = record.outcome.clone();
                    log.append(record, self.key)?;
                    let error = match &outcome {
                        Outcome::Error { code, message } => Some((code.as_str(), message.as_str())),
                        _ => {
                            done.insert(key);
                            None
                        }
                    };
                    if !self.go_on(model, error).await {
                        return Ok(None);
                    }
                }
            }
        }
        Ok(Some(done))
    }

    // ----- the verdicts -----------------------------------------------------------------------

    async fn judge(
        &mut self,
        work: &Work<'_>,
        answers: &[AnswerRecord],
        of_today: &BTreeSet<AnswerKey>,
        log: &mut Log<VerdictRecord>,
    ) -> Result<()> {
        if work.judges.is_empty() {
            return Ok(());
        }
        let preset = self.settings.preset.as_str();
        let has = |log: &Log<VerdictRecord>, judge: &str, about: &About, asked: &str| {
            log.records.iter().any(|v| {
                (v.preset.as_str(), v.judge.as_str()) == (preset, judge)
                    && v.about == *about
                    && v.asked == asked
                    && v.outcome == JUDGED
            })
        };
        let answers = latest(answers).into_iter();
        let answers = answers.filter(|record| record.answer.is_some());
        let answers: Vec<(&Case, &AnswerRecord)> = answers
            .filter_map(|record| {
                let case = work.cases.iter().find(|case| record.answers(case))?;
                Some((case, record))
            })
            .collect();
        // A verdict on an answer to an earlier prompt would be paid for, and compare nothing.
        let (answers, earlier): (Vec<_>, Vec<_>) = answers
            .into_iter()
            .partition(|(_, record)| of_today.contains(&record.key()));
        if !earlier.is_empty() {
            (self.say)(&format!(
                "{} answer(s) to an earlier prompt are not judged",
                earlier.len()
            ));
        }
        // First the answers whose verdict is known.
        let features: BTreeSet<Feature> = answers.iter().map(|(case, _)| case.feature).collect();
        let known = work.known.iter();
        let known: Vec<&KnownAnswer> = known
            .filter(|known| features.contains(&known.on.feature))
            .collect();
        let asked_of = |known: &KnownAnswer| judge::asked(&known.on, known.text());
        let on_known = known.iter().map(|known| (known.about(), asked_of(known)));
        let on_answers = answers.iter();
        let on_answers = on_answers
            .map(|(case, record)| (About::answer(record), judge::asked_about(case, record)));
        let now: Vec<(About, String)> = on_known.chain(on_answers).collect();
        let theirs = log.records.iter().filter(|v| {
            let mut judges = work.judges.iter();
            v.preset == preset && judges.any(|judge| *judge == v.judge)
        });
        let outdated = judge::outdated(&theirs.collect::<Vec<_>>(), &now);
        if outdated > 0 {
            (self.say)(&format!(
                "{outdated} recorded verdict(s) are on other words than today's and don't count. \
                 They are asked for again."
            ));
        }
        for known in known {
            let (about, asked) = (known.about(), asked_of(known));
            let judges = work.judges.iter();
            let open: Vec<&String> = judges
                .filter(|judge| judge::stands((preset, judge), known, &log.records).is_none())
                .collect();
            if open.is_empty() {
                continue;
            }
            let ready = Ready::prepare(&known.on, self.key.clone()).await?;
            let facts = ready.facts(&known.on)?;
            let subject = Subject::known(known, &facts);
            for judge in open {
                // A wrong one is asked for again.
                while judge::stands((preset, judge), known, &log.records).is_none() {
                    let before = log.records.len();
                    if !self
                        .ask(judge, &subject, about.clone(), asked.clone(), log)
                        .await?
                    {
                        return Ok(());
                    }
                    // None came, and there is no use in asking at once.
                    let verdict = log.records.get(before);
                    if verdict.is_none_or(|verdict| verdict.outcome != JUDGED) {
                        break;
                    }
                }
            }
        }
        // A judge that didn't pass decides nothing, so nothing is paid for it. An answer goes to
        // every one that did and didn't write it.
        let mut passed: BTreeMap<Feature, Vec<&String>> = BTreeMap::new();
        let mut missing = 0;
        for judge in work.judges {
            let records: Vec<&VerdictRecord> = log.records.iter().collect();
            let checks = judge::check((preset, judge), work.known, &records);
            for feature in &features {
                let check = checks.get(feature).cloned().unwrap_or_default();
                missing += check.missing;
                if check.passes() {
                    passed.entry(*feature).or_default().push(judge);
                } else {
                    (self.say)(&format!(
                        "{judge} judges no {}: {}",
                        feature.title(),
                        check.show()
                    ));
                }
            }
        }
        // If nobody may judge one writer, the verdicts on the others are paid for and compare
        // nothing.
        let mut alone: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (case, record) in &answers {
            let judges = passed.get(&case.feature).map_or(&[][..], Vec::as_slice);
            if judge::of(judges, &record.model).next().is_none() {
                let writers = alone.entry(case.feature.title()).or_default();
                writers.insert(&record.model);
            }
        }
        if !alone.is_empty() {
            let alone = alone.into_iter().map(|(what, writers)| {
                let writers: Vec<&str> = writers.into_iter().collect();
                format!("the {what} of {}", writers.join(", "))
            });
            let alone = alone.collect::<Vec<_>>().join(" and ");
            let again = if missing > 0 {
                "--resume alone asks again for the verdicts that are missing in their check. Or go on"
            } else {
                "Go on"
            };
            let earlier = self.summary.stopped.take();
            let earlier = earlier.map_or(String::new(), |why| format!("{why}; "));
            self.summary.stopped = Some(format!(
                "{earlier}no judge is left for {alone}, so no answer is judged. {again} with \
                 --resume and another --judge, or with --feature for what has one"
            ));
            return Ok(());
        }
        // In an order that tells nothing about who wrote them.
        let mut subjects: Vec<(&AnswerRecord, Subject<'_>)> = answers
            .into_iter()
            .filter_map(|(case, record)| Some((record, Subject::answer(case, record)?)))
            .collect();
        subjects.sort_by_key(|(_, subject)| judge::shuffled(&subject.name));
        // The first judge reads all of them before the next one begins: its word counts, should
        // the money end.
        for judge in work.judges {
            for (record, subject) in &subjects {
                let case = subject.case;
                let (about, asked) = (About::answer(record), judge::asked_about(case, record));
                let passed = passed.get(&case.feature);
                let may = passed.is_some_and(|passed| {
                    judge::of(passed, &record.model).any(|other| other == judge)
                });
                if !may || has(log, judge, &about, &asked) {
                    continue;
                }
                if !self.ask(judge, subject, about, asked, log).await? {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Ask `judge` about `subject`. `false`: the run is over.
    async fn ask(
        &mut self,
        judge: &str,
        subject: &Subject<'_>,
        about: About,
        asked: String,
        log: &mut Log<VerdictRecord>,
    ) -> Result<bool> {
        if self.given_up.contains(judge) {
            return Ok(true);
        }
        let prompt = subject.prompt()?;
        let profile = driver_profile(self.provider)?;
        let pricing = Pricing::of(self.settings, judge);
        let (_, costs) = pricing.estimate(&judge_estimate(&profile, judge, &prompt));
        let costs = costs.ok_or_else(|| no_price(judge))?;
        if !self.fits(costs, &format!("a verdict by {judge}")) {
            return Ok(false);
        }
        let key = self.key.expose().map(ApiKey::new);
        let driver = HttpDriver::new(profile, key)?;
        let meter = Meter::new(costs, self.room());
        let cancel = CancellationToken::new();
        let started_at = Utc::now();
        let clock = Instant::now();
        let watching = meter.watch();
        meter.started();
        let result = {
            let hear = |event: StreamEvent| {
                if event == StreamEvent::Notice(pagelamp_llm::request::Notice::Repairing) {
                    meter.repairing();
                }
            };
            let request = GenerateRequest {
                model: judge.to_string(),
                prompt,
                output: judge::output(),
                effort: JUDGE_EFFORT,
                max_output_tokens: judge::MAX_OUTPUT,
            };
            let call = driver.generate(request, &hear, cancel.clone());
            let mut call = std::pin::pin!(call);
            tokio::select! {
                biased;
                result = &mut call => result,
                () = meter.no_room_left() => {
                    cancel.cancel();
                    call.await
                }
            }
        };
        drop(watching);
        let latency_ms = u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        // A server that reports no tokens hasn't said that the call was free, and what the driver
        // guesses then can be too little.
        let usage = result.as_ref().ok().map(|outcome| outcome.usage);
        let usage = usage.filter(|usage| {
            let tokens = usage.input_uncached + usage.cache_read + usage.cache_write + usage.output;
            tokens > 0 && !usage.estimated
        });
        // (As for answers: what the provider says it charged comes before the price list.)
        let cost = usage
            .as_ref()
            .and_then(|usage| usage.micro_usd.or_else(|| pricing.cost(usage)));
        let (outcome, message, replies) = match &result {
            Ok(outcome) => {
                let replies = outcome
                    .json
                    .as_ref()
                    .and_then(|json| judge::read(json, subject));
                match (replies, &outcome.stop) {
                    (Some(replies), _) => (JUDGED.to_string(), String::new(), replies),
                    (None, StopReason::MaxTokens) => (
                        "cut_off".into(),
                        "the verdict was cut off".into(),
                        Vec::new(),
                    ),
                    (None, StopReason::Refusal(_) | StopReason::ContentFilter) => {
                        ("refused".into(), "the judge declined".into(), Vec::new())
                    }
                    (None, _) => ("bad_output".into(), "no usable verdict".into(), Vec::new()),
                }
            }
            Err(LlmError::Cancelled) if meter.stopped() => {
                let message = "stopped: another try might not have fitted under the ceiling";
                (NO_ROOM.into(), message.into(), Vec::new())
            }
            Err(err) => {
                let code = err.model_kind().map_or("internal", |kind| kind.as_str());
                (code.to_string(), err.to_string(), Vec::new())
            }
        };
        let last = match &result {
            Ok(_) => LastCall::Answered,
            Err(_) if meter.last_failure_was(&outcome) || !may_be_billed(&outcome) => {
                LastCall::Failed
            }
            Err(_) if outcome == NO_ROOM => LastCall::Failed,
            // An answer in the wrong format came, and was thrown away.
            Err(_) => LastCall::Unknown,
        };
        let charge = meter.charge(cost, last);
        self.summary.charged_micro_usd += charge.micro_usd;
        self.summary.readings += 1;
        (self.say)(&format!(
            "{judge} judges {} · {outcome} · {:.1} s · {} ({} in all)",
            match &about {
                About::Known { feature, id } => format!("{}/{id} (known)", feature.as_str()),
                // Not who wrote it: whoever watches should stay as blind as the judge.
                About::Answer { feature, case, .. } => format!("{}/{case}", feature.as_str()),
            },
            latency_ms as f64 / 1000.0,
            dollars(charge.micro_usd),
            dollars(self.summary.charged_micro_usd),
        ));
        let record = VerdictRecord {
            preset: self.settings.preset.clone(),
            judge: judge.to_string(),
            about,
            asked,
            rehearsal: self.settings.rehearsal,
            started_at,
            outcome: outcome.clone(),
            replies,
            latency_ms,
            usage: usage.map(|usage| UsageCounts {
                input_tokens: usage.input_uncached + usage.cache_read + usage.cache_write,
                output_tokens: usage.output,
                reasoning_tokens: usage.reasoning,
                micro_usd: cost,
            }),
            cost_micro_usd: cost,
            charged_micro_usd: charge.micro_usd,
            unrecorded_calls: charge.unrecorded_calls,
        };
        log.append(record, self.key)?;
        // A verdict that came and can't be used is no reason to stop.
        let error = result
            .is_err()
            .then_some((outcome.as_str(), message.as_str()));
        Ok(self.go_on(judge, error).await)
    }
}

/// The last record of each answer that has one; a failed call doesn't replace an answer.
pub fn latest<'a>(records: impl IntoIterator<Item = &'a AnswerRecord>) -> Vec<&'a AnswerRecord> {
    let mut last: BTreeMap<AnswerKey, &AnswerRecord> = BTreeMap::new();
    for record in records {
        let failed = matches!(record.outcome, Outcome::Error { .. });
        let key = record.key();
        if !failed || !last.contains_key(&key) {
            last.insert(key, record);
        }
    }
    last.into_values().collect()
}

// ----- the judge's driver -------------------------------------------------------------------------

fn driver_profile(row: &ProviderRow) -> Result<ProviderProfile> {
    let preset = profile::preset(&row.preset).context("the provider's preset")?;
    let url = pagelamp_llm::check_base_url(&row.base_url).context("the provider's address")?;
    Ok(preset.clone().with_base_url(url))
}

/// The price list counts every server on this computer as free. Only LM Studio surely is: any
/// other may pass the call on to a service that isn't.
fn costs_nothing(profile: &ProviderProfile) -> bool {
    profile.on_device() && profile.id == "lm_studio"
}

/// A judge call estimated as the facade estimates its own.
fn judge_estimate(profile: &ProviderProfile, judge: &str, prompt: &RenderedPrompt) -> Upper {
    let estimate = pagelamp_llm::estimate::estimate(
        profile,
        judge,
        prompt,
        &judge::output(),
        JUDGE_EFFORT,
        judge::MAX_OUTPUT,
    );
    let unsure = profile.on_device() && !costs_nothing(profile);
    Upper {
        input_tokens: estimate.input_tokens,
        max_output_tokens: estimate.max_output_tokens,
        reasoning_allowance: estimate.reasoning_allowance,
        repair_possible: estimate.repair_possible,
        micro_usd: estimate.micro_usd_upper.filter(|_| !unsure),
    }
}

// ----- one answer ---------------------------------------------------------------------------------

/// One case about to be answered by one model.
struct Writing<'a> {
    settings: &'a Settings,
    case: &'a Case,
    ready: &'a Ready,
    model: &'a str,
}

impl<'a> Writing<'a> {
    /// What a student does once: the provider added, the model chosen for the feature, its note
    /// accepted, a budget set.
    fn set_up(
        settings: &'a Settings,
        case: &'a Case,
        ready: &'a Ready,
        provider: &ProviderRow,
        model: &'a str,
    ) -> Result<Writing<'a>> {
        insert_provider(&ready.app, provider)?;
        let writing = Writing::route(settings, case, ready, provider, model)?;
        let app = &ready.app;
        let backend = backend(provider);
        for runs_here in [true, false] {
            let (facts, acknowledged) = app.model_disclosure(&backend, runs_here)?;
            if !acknowledged {
                app.acknowledge_model_disclosure(&backend, runs_here, facts.version)?;
            }
        }
        app.set_monthly_budget(Some(settings.ceiling_micro_usd))?;
        let would_block = writing.facade_estimate()?.would_block;
        if would_block == Some(BlockReason::PriceUnknownNotAcknowledged) {
            app.acknowledge_unpriced_model(&backend, model)?;
        }
        Ok(writing)
    }

    fn route(
        settings: &'a Settings,
        case: &'a Case,
        ready: &'a Ready,
        provider: &ProviderRow,
        model: &'a str,
    ) -> Result<Writing<'a>> {
        ready.app.set_feature_model(
            case.feature.ai_feature(),
            Some(ModelChoice {
                backend: backend(provider),
                model: model.to_string(),
                effort: settings.effort,
            }),
        )?;
        Ok(Writing {
            settings,
            case,
            ready,
            model,
        })
    }

    fn facade_estimate(&self) -> Result<CostEstimate> {
        let request = self.ready.estimate_request(self.case);
        let ready = self.ready;
        Ok(ready.app.estimate_generation_at(ready.at, &request)?)
    }

    fn pricing(&self) -> Pricing<'a> {
        Pricing::of(self.settings, self.model)
    }

    /// PageLamp's estimate, and the most each call can cost. Nothing, where it sends nothing.
    fn estimate(&self) -> Result<(Estimate, Option<CallCosts>)> {
        let facade = self.facade_estimate()?;
        let nothing = sends_nothing(&facade);
        let mut upper = Upper::from(facade);
        if nothing {
            upper.micro_usd = Some(0);
            return Ok(self.pricing().estimate(&upper));
        }
        Ok(self.pricing().estimate(&upper))
    }

    /// Ask the facade as the app does, and note what the student got. `meter` counts the calls,
    /// and stops the run when another one might not fit.
    async fn write(
        &self,
        repeat: u32,
        estimate: Estimate,
        meter: &Arc<Meter>,
    ) -> Result<AnswerRecord> {
        let (case, ready) = (self.case, self.ready);
        let (app, at) = (&ready.app, ready.at);
        app.keep_raw_answers();
        let generation_id = format!("eval-{}-{}-{repeat}", case.feature.as_str(), case.id);
        let facts = ready.facts(case)?;
        let events: Mutex<Vec<GenEvent>> = Mutex::new(Vec::new());
        let listen = |event: GenEvent| {
            hear(meter, &event);
            let mut events = events.lock().unwrap_or_else(|e| e.into_inner());
            events.push(event);
        };
        let started_at = Utc::now();
        let clock = Instant::now();
        let watching = meter.watch();
        type Run<'r> = Pin<Box<dyn Future<Output = pagelamp_app::Result<(Answer, String)>> + 'r>>;
        let run: Run<'_> = match case.feature {
            Feature::Explanation => Box::pin(async {
                let course = ready.asked_course(case);
                let options = ready.explain_options(case);
                let week = case.given.ask.week;
                let written =
                    app.explain_week_at(at, &course, week, &generation_id, options, listen);
                Ok(explanation(written.await?))
            }),
            Feature::Plan => Box::pin(async {
                let request = ready.plan_request(case);
                let written = app.generate_study_plan_at(at, request, &generation_id, listen);
                Ok(plan(ready, written.await?))
            }),
            Feature::Note => Box::pin(async {
                let options = ready.note_options(case);
                let written = app.write_weekly_note_at(at.now, &generation_id, options, listen);
                Ok(note(ready, written.await?))
            }),
        };
        let result = within_the_ceiling(app, &generation_id, meter, run).await?;
        drop(watching);
        let latency_ms = u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        let err = result.as_ref().err();
        let settled = settle(app, started_at, err, meter, self.pricing())?;
        let (answer, model_reported) = result.ok().unzip();
        let said = app
            .raw_answer()
            .filter(|raw| !raw.text.is_empty() || raw.stop.is_some());
        // (A model that declined counts as one without dates where a syllabus is read.)
        let declined = said.as_ref().and_then(|raw| raw.stop) == Some("refusal");
        let outcome = match settled.outcome.into() {
            Outcome::ThrownAway if declined => Outcome::Refused,
            outcome => outcome,
        };
        let dropped = match (&answer, &said) {
            (Some(Answer::Plan(plan)), _) => {
                let dropped = plan.proposed.iter().filter_map(|task| {
                    let notes = task.description.clone().filter(|_| task.notes_left_out);
                    if task.left_out {
                        Some(task.text())
                    } else {
                        notes
                    }
                });
                dropped.collect()
            }
            (Some(answer), Some(raw)) => dropped(&raw.text, answer),
            _ => Vec::new(),
        };
        let events = events.into_inner().unwrap_or_else(|e| e.into_inner());
        Ok(AnswerRecord {
            feature: case.feature,
            case: case.id.clone(),
            case_hash: case.hash(),
            preset: self.settings.preset.clone(),
            model: self.model.to_string(),
            model_reported,
            effort: self.settings.effort,
            rehearsal: self.settings.rehearsal,
            repeat,
            started_at,
            prompt_version: prompts::PROMPT_VERSION,
            pagelamp_version: env!("CARGO_PKG_VERSION").to_string(),
            facts,
            outcome,
            answer,
            said: said.map(|raw| Said {
                text: raw.text,
                stop: raw.stop.map(str::to_string),
            }),
            dropped,
            notices: notices(&events),
            latency_ms,
            estimate: Some(estimate),
            usage: settled.usage,
            cost_micro_usd: settled.cost_micro_usd,
            charged_micro_usd: settled.charge.micro_usd,
            unrecorded_calls: settled.charge.unrecorded_calls,
        })
    }
}

/// Whether the gate itself stops the run, whatever model is chosen.
fn sends_nothing(estimate: &CostEstimate) -> bool {
    estimate.would_block.is_some() && estimate.input_tokens == 0
}

fn explanation(written: pagelamp_app::ai::WeeklyExplanation) -> (Answer, String) {
    let sections = written.sections.into_iter().map(|section| Section {
        heading: section.heading,
        paragraphs: section
            .paragraphs
            .into_iter()
            .map(|paragraph| Paragraph {
                text: paragraph.text,
                cites: paragraph
                    .citations
                    .into_iter()
                    .map(|c| Cited {
                        handle: c.handle,
                        title: c.title,
                        locator: c.locator,
                    })
                    .collect(),
            })
            .collect(),
    });
    let left_out = written.left_out.into_iter().map(|material| {
        let reason = serde_json::to_value(material.reason).unwrap_or_default();
        (
            material.title,
            reason.as_str().unwrap_or_default().to_string(),
        )
    });
    let answer = Answer::Explanation(Explanation {
        sections: sections.collect(),
        questions: written.check_questions,
        left_out: left_out.collect(),
        dropped_citations: written.dropped_citations,
    });
    (answer, written.meta.model)
}

fn plan(ready: &Ready, written: pagelamp_app::ai::GeneratedStudyPlan) -> (Answer, String) {
    use pagelamp_app::ai::PlanWarningCode::{
        GradedNotesLeftOut, GradedWorkLeftOut, UnknownMaterialsDropped,
    };
    let code = |id: Option<String>| id.and_then(|id| ready.code_of(&id));
    let dropped = |code| {
        let warning = written.warnings.iter().find(|w| w.code == code);
        warning.map_or(0, |w| w.count)
    };
    let proposed = written.proposed.iter().map(|task| Proposed {
        course: code(task.course_id.clone()),
        kind: task.kind,
        title: task.title.clone(),
        description: task.description.clone(),
        materials: task
            .material_ids
            .iter()
            .map(|id| ready.file_of(id))
            .collect(),
        minutes: task.minutes,
        priority: task.priority,
        earliest: task.earliest,
        latest: task.latest,
        left_out: written.graded_left_out.contains(task),
        notes_left_out: written.graded_notes_left_out.contains(task),
    });
    let answer = Answer::Plan(Plan {
        proposed: proposed.collect(),
        first_day: written.plan.horizon_start,
        last_day: written.plan.horizon_end,
        graded_left_out: dropped(GradedWorkLeftOut),
        graded_notes_left_out: dropped(GradedNotesLeftOut),
        made_up_materials: dropped(UnknownMaterialsDropped),
        items: written
            .plan
            .items
            .into_iter()
            .map(|item| Item {
                date: item.date,
                course: code(item.course_id),
                title: item.title,
                description: item.description,
                materials: u32::try_from(item.material_ids.len()).unwrap_or(u32::MAX),
                minutes: item.minutes.unwrap_or(0),
            })
            .collect(),
        unscheduled: written
            .unscheduled
            .into_iter()
            .map(|task| Unscheduled {
                title: task.title,
                course: code(task.course_id),
                reason: serde_json::to_value(task.reason)
                    .ok()
                    .and_then(|reason| Some(reason.as_str()?.to_string()))
                    .unwrap_or_default(),
            })
            .collect(),
    });
    (answer, written.meta.model)
}

fn note(ready: &Ready, written: pagelamp_app::ai::WeeklyNote) -> (Answer, String) {
    let answer = Answer::Note(Note {
        text: written.text,
        focus: written
            .focus
            .into_iter()
            .map(|item| FocusItem {
                text: item.text,
                course: item.course_id.and_then(|id| ready.code_of(&id)),
            })
            .collect(),
        graded_left_out: written.graded_work_left_out,
    });
    (answer, written.meta.model)
}

// ----- what it may cost ---------------------------------------------------------------------------

/// What one model may cost at most, for one feature.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cost {
    pub calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// When every call works the first time. `None` without a price.
    pub micro_usd: Option<u64>,
}

impl Cost {
    fn add(&mut self, times: u64, one: &Estimate) {
        self.calls += times;
        self.input_tokens += times * one.input_tokens;
        self.output_tokens += times * one.output_tokens;
        self.micro_usd = self
            .micro_usd
            .zip(one.micro_usd)
            .map(|(sum, one)| sum + times * one);
    }
}

/// What a whole run may cost at most (no key, no network).
#[derive(Clone, Debug, Default)]
pub struct Estimates {
    /// By model and feature, in the order given.
    pub writing: Vec<(String, Feature, Cost)>,
    pub judging: Vec<(String, Cost)>,
    /// What a run keeps free under the ceiling for one call, at most: the call and its repair.
    pub room_micro_usd: u64,
}

impl Estimates {
    fn add_verdicts(&mut self, settings: &Settings, judge: &str, times: u64, upper: &Upper) {
        let (estimate, costs) = Pricing::of(settings, judge).estimate(upper);
        let own = self.judging.iter_mut().filter(|(name, _)| name == judge);
        own.for_each(|(_, cost)| cost.add(times, &estimate));
        let room = costs.unwrap_or_default().reading();
        self.room_micro_usd = self.room_micro_usd.max(room);
    }
}

pub async fn estimate(settings: &Settings, work: &Work<'_>) -> Result<Estimates> {
    let provider = provider_row(settings)?;
    let key = Arc::new(EvalKey::default());
    let repeats = u64::from(settings.repeats);
    let start = Cost {
        micro_usd: Some(0),
        ..Cost::default()
    };
    let features: BTreeSet<Feature> = work.cases.iter().map(|c| c.feature).collect();
    let mut estimates = Estimates {
        writing: settings
            .models
            .iter()
            .flat_map(|model| features.iter().map(|f| (model.clone(), *f, start.clone())))
            .collect(),
        judging: work
            .judges
            .iter()
            .map(|j| (j.clone(), start.clone()))
            .collect(),
        room_micro_usd: 0,
    };
    let profile = driver_profile(&provider)?;
    for case in work.cases {
        let ready = Ready::prepare(case, key.clone()).await?;
        insert_provider(&ready.app, &provider)?;
        let mut answer_tokens = 0;
        let mut written_by: Vec<&str> = Vec::new();
        for model in &settings.models {
            let writing = Writing::route(settings, case, &ready, &provider, model)?;
            if sends_nothing(&writing.facade_estimate()?) {
                continue;
            }
            let (estimate, costs) = writing.estimate()?;
            let mut all = estimates.writing.iter_mut();
            let own = all.find(|(name, feature, _)| name == model && *feature == case.feature);
            own.expect("one for each").2.add(repeats, &estimate);
            answer_tokens = estimate.output_tokens;
            written_by.push(model);
            let room = costs.unwrap_or_default().reading();
            estimates.room_micro_usd = estimates.room_micro_usd.max(room);
        }
        // A judge gets the course data, the questions and the longest answer there can be.
        let facts = ready.facts(case)?;
        let empty = Subject {
            case,
            facts: &facts,
            shown: "(the answer)".into(),
            cited: Vec::new(),
            name: String::new(),
        };
        let prompt = empty.prompt()?;
        for writer in written_by {
            for judge in judge::of(work.judges, writer) {
                let mut upper = judge_estimate(&profile, judge, &prompt);
                upper.input_tokens += answer_tokens;
                upper.micro_usd = None;
                estimates.add_verdicts(settings, judge, repeats, &upper);
            }
        }
    }
    // The check of the judges, once.
    let mut facts: BTreeMap<String, Facts> = BTreeMap::new();
    for known in work.known {
        let name = known.on.name();
        if !facts.contains_key(&name) {
            let ready = Ready::prepare(&known.on, key.clone()).await?;
            facts.insert(name.clone(), ready.facts(&known.on)?);
        }
        let prompt = Subject::known(known, &facts[&name]).prompt()?;
        for judge in work.judges {
            let upper = judge_estimate(&profile, judge, &prompt);
            estimates.add_verdicts(settings, judge, 1, &upper);
        }
    }
    Ok(estimates)
}

// ----- the records --------------------------------------------------------------------------------

/// Records of one kind in an output folder, one line each.
struct Log<T> {
    path: PathBuf,
    records: Vec<T>,
}

impl<T: Serialize + DeserializeOwned> Log<T> {
    fn open(settings: &Settings, file: &str, key: &EvalKey, say: &dyn Fn(&str)) -> Result<Log<T>> {
        std::fs::create_dir_all(&settings.out)
            .with_context(|| format!("could not make {}", settings.out.display()))?;
        let path = settings.out.join(file);
        if settings.resume {
            mend(&path, say)?;
        }
        let records: Vec<T> = read(&settings.out, file)?;
        if !records.is_empty() && !settings.resume {
            bail!(
                "{} has results already: go on with --resume, or choose another folder",
                key.redact(&settings.out.display().to_string())
            );
        }
        Ok(Log { path, records })
    }

    fn append(&mut self, record: T, key: &EvalKey) -> Result<()> {
        append_line(&self.path, &key.redact(&serde_json::to_string(&record)?))?;
        self.records.push(record);
        Ok(())
    }
}

/// Every record in `file` of an output folder, in the order they were made; none without it.
fn read<T: DeserializeOwned>(out: &Path, file: &str) -> Result<Vec<T>> {
    let path = out.join(file);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("could not read {}", path.display()))?;
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            serde_json::from_str(line).with_context(|| format!("{file}, line {}", index + 1))
        })
        .collect()
}

pub fn read_answers(out: &Path) -> Result<Vec<AnswerRecord>> {
    read(out, ANSWERS_FILE)
}

pub fn read_verdicts(out: &Path) -> Result<Vec<VerdictRecord>> {
    read(out, VERDICTS_FILE)
}
