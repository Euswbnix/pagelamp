//! The closed set of backends (enum dispatch; no plugin surface) and the HTTP driver that runs a
//! request: retries before the first byte, time limits, cancellation, streaming.

use std::sync::Arc;
use std::time::Duration;

use pagelamp_core::ai::{BlockReason, ModelErrorKind};
use pagelamp_core::brand;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::client::{
    auth_headers, build_client, join_path, request_id, retry_after, transport_error,
};
use crate::error::{LlmError, ModelError};
use crate::estimate::{TokenCount, call_cost, cjk_tenths, estimated_prompt};
use crate::profile::{ApiKey, EndpointCheck, ProviderProfile, Wire, check_endpoint};
use crate::request::{
    GenerateRequest, JsonTier, ModelInfo, Notice, Outcome, OutputSpec, ProbeReport, StopReason,
    StreamEvent, Usage,
};
use crate::retry::delay_before_retry;
use crate::sse::EventParser;
use crate::wire::anthropic::AnthropicMessages;
use crate::wire::ollama::OllamaNative;
use crate::wire::openai_chat::OpenAiChat;
use crate::wire::openai_responses::OpenAiResponses;
use crate::wire::{BodyOptions, Dialect, Step, request_tokens};

/// The most answer text accepted from one call.
const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
/// The most error-response body read (it only carries a code and a message).
const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;
/// The most model-list body read (OpenRouter lists hundreds of models).
const MAX_LIST_BYTES: usize = 16 * 1024 * 1024;
/// How long a model list may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
/// The fixed wording of a "Test": no course data, a tiny JSON answer.
const PROBE_INSTRUCTIONS: &str = "This is a connection test from PageLamp. Answer with the JSON \
     object {\"ok\": true} and nothing else.";
/// The probe's own (static) user text, sent through the gate like a student's note.
const PROBE_NOTE: &str = "Connection test.";
/// Output budget of a probe: room for a little thinking on models that always think.
const PROBE_MAX_OUTPUT_TOKENS: u32 = 1024;

/// The probe's answer.
#[allow(dead_code)]
#[derive(schemars::JsonSchema)]
struct ProbeAnswer {
    ok: bool,
}

/// How long a call may be silent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// Until the first byte of the answer: reasoning models can think for minutes first.
    pub first_byte: Duration,
    /// Between two pieces of the stream after that.
    pub idle: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            first_byte: Duration::from_secs(10 * 60),
            idle: Duration::from_secs(3 * 60),
        }
    }
}

/// Whether a prompt may (still) be sent. A wait between two tries can be a minute long, and what
/// the prompt holds may no longer be sent after it.
pub type MaySend = Arc<dyn Fn() -> bool + Send + Sync>;

/// Asked before every request that carries a run's prompt (the first, a retry, another answer
/// format, a repair), with what the run has used so far.
pub type BeforeCall = Arc<dyn Fn(&Usage) -> NextCall + Send + Sync>;

/// What `BeforeCall` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextCall {
    Send,
    /// The prompt may no longer be sent: the run ends as cancelled.
    Cancel,
    /// Another call could cost too much: the run ends with the error of its last one (as
    /// cancelled if there was none).
    Stop,
}

/// Where a model runs. v0.3.0 M1 has the HTTP drivers; the Codex runtime joins in M2.
#[derive(Debug)]
pub enum Backend {
    Http(HttpDriver),
}

impl Backend {
    /// The same backend, asking `before_call` before each request of a run.
    pub fn with_before_call(self, before_call: BeforeCall) -> Backend {
        match self {
            Backend::Http(driver) => Backend::Http(driver.with_before_call(before_call)),
        }
    }

    /// Run one request, reporting text and usage through `on_event` as they arrive.
    pub async fn generate(
        &self,
        request: GenerateRequest,
        on_event: &(dyn Fn(StreamEvent) + Send + Sync),
        cancel: CancellationToken,
    ) -> Result<Outcome, LlmError> {
        match self {
            Backend::Http(driver) => driver.generate(request, on_event, cancel).await,
        }
    }

    /// The models on offer (a free call that also checks the key).
    pub async fn list_models(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<ModelInfo>, LlmError> {
        match self {
            Backend::Http(driver) => driver.list_models(cancel).await,
        }
    }

    /// Try `model` with a tiny JSON request ("Test").
    pub async fn probe(
        &self,
        model: &str,
        cancel: CancellationToken,
    ) -> Result<ProbeReport, LlmError> {
        match self {
            Backend::Http(driver) => driver.probe(model, cancel).await,
        }
    }
}

/// A provider reached over HTTP with one of the wire dialects.
pub struct HttpDriver {
    profile: ProviderProfile,
    base_url: Url,
    key: Option<ApiKey>,
    client: reqwest::Client,
    timeouts: Timeouts,
    before_call: Option<BeforeCall>,
}

impl std::fmt::Debug for HttpDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpDriver")
            .field("provider", &self.profile.id)
            .field("wire", &self.profile.wire)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl HttpDriver {
    /// A driver for `profile` (its base URL must be set) with `key`. Refuses coding-plan
    /// endpoints and keys (`BlockReason::CodingPlanKey`, quoting the vendor).
    pub fn new(profile: ProviderProfile, key: Option<ApiKey>) -> Result<HttpDriver, LlmError> {
        let base_url = profile.base_url.clone().ok_or_else(|| {
            LlmError::Model(ModelError::new(
                ModelErrorKind::InvalidRequest,
                "this provider has no address",
            ))
        })?;
        if let EndpointCheck::Blocked {
            vendor, sentence, ..
        } = check_endpoint(&base_url, key.as_ref())
        {
            return Err(LlmError::Blocked {
                reason: BlockReason::CodingPlanKey,
                message: format!("{vendor}: “{sentence}”"),
            });
        }
        Ok(HttpDriver {
            client: build_client(&base_url).map_err(LlmError::Model)?,
            profile,
            base_url,
            key,
            timeouts: Timeouts::default(),
            before_call: None,
        })
    }

    /// The same driver with other time limits (tests).
    pub fn with_timeouts(mut self, timeouts: Timeouts) -> HttpDriver {
        self.timeouts = timeouts;
        self
    }

    /// See `Backend::with_before_call`.
    pub fn with_before_call(mut self, before_call: BeforeCall) -> HttpDriver {
        self.before_call = Some(before_call);
        self
    }

    pub fn profile(&self) -> &ProviderProfile {
        &self.profile
    }

    pub async fn generate(
        &self,
        request: GenerateRequest,
        on_event: &(dyn Fn(StreamEvent) + Send + Sync),
        cancel: CancellationToken,
    ) -> Result<Outcome, LlmError> {
        match self.profile.wire {
            Wire::OpenAiResponses => {
                self.generate_with::<OpenAiResponses>(&request, on_event, &cancel)
                    .await
            }
            Wire::AnthropicMessages => {
                self.generate_with::<AnthropicMessages>(&request, on_event, &cancel)
                    .await
            }
            Wire::OpenAiChat => {
                self.generate_with::<OpenAiChat>(&request, on_event, &cancel)
                    .await
            }
            Wire::OllamaNative => {
                self.generate_with::<OllamaNative>(&request, on_event, &cancel)
                    .await
            }
        }
    }

    /// The models this provider offers, minus the hidden ones (embeddings, speech, …).
    pub async fn list_models(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<ModelInfo>, LlmError> {
        match self.profile.wire {
            Wire::OpenAiResponses => self.list_with::<OpenAiResponses>(cancel).await,
            Wire::AnthropicMessages => self.list_with::<AnthropicMessages>(cancel).await,
            Wire::OpenAiChat => self.list_with::<OpenAiChat>(cancel).await,
            Wire::OllamaNative => self.list_with::<OllamaNative>(cancel).await,
        }
    }

    async fn list_with<D: Dialect>(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<ModelInfo>, LlmError> {
        let path = D::models_path();
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let mut url = join_path(&self.base_url, path);
        if !query.is_empty() {
            url.set_query(Some(query));
        }
        let request = self.client.get(url).headers(self.headers::<D>()?).send();
        let mut response = tokio::select! {
            _ = cancel.cancelled() => return Err(LlmError::Cancelled),
            result = tokio::time::timeout(LIST_TIMEOUT, request) => match result {
                Err(_) => return Err(timed_out().into()),
                Ok(Err(error)) => return Err(transport_error(&error).into()),
                Ok(Ok(response)) => response,
            },
        };
        let status = response.status().as_u16();
        let body = match read_body(&mut response, LIST_TIMEOUT, MAX_LIST_BYTES, cancel).await {
            Ok(body) => body,
            Err(Attempt::Cancelled) => return Err(LlmError::Cancelled),
            Err(Attempt::Failed(error)) => return Err(error.into()),
        };
        if !response.status().is_success() {
            return Err(D::map_error(status, &body).into());
        }
        let parsed: serde_json::Value = serde_json::from_str(&body).map_err(|_| {
            ModelError::new(
                ModelErrorKind::BadOutput,
                "the model list is not valid JSON",
            )
        })?;
        let local = self.profile.on_device();
        let mut models: Vec<ModelInfo> = D::parse_models(&parsed)
            .into_iter()
            .filter(|model| !self.profile.quirks.hides(&model.id))
            .map(|model| ModelInfo {
                on_device: local && !model.remote,
                id: model.id,
                display_name: model.display_name,
                context_window: model.context_window,
            })
            .collect();
        models.sort_by(|a, b| a.id.cmp(&b.id));
        models.dedup_by(|a, b| a.id == b.id);
        Ok(models)
    }

    /// "Test": a tiny JSON request with no course data, through the gate like any other.
    pub async fn probe(
        &self,
        model: &str,
        cancel: CancellationToken,
    ) -> Result<ProbeReport, LlmError> {
        let note = pagelamp_core::ai_gate::StudentNote::new(PROBE_NOTE);
        let prompt = pagelamp_core::ai_gate::assemble(
            PROBE_INSTRUCTIONS,
            &pagelamp_core::ai_gate::GatedContext::empty(),
            note.as_ref(),
        );
        let output = OutputSpec::for_type::<ProbeAnswer>("connection_test").map_err(|_| {
            ModelError::new(ModelErrorKind::Unsupported, "the test format is not usable")
        })?;
        let request = GenerateRequest {
            model: model.to_string(),
            prompt,
            output,
            effort: pagelamp_core::ai::Effort::Lowest,
            max_output_tokens: PROBE_MAX_OUTPUT_TOKENS,
        };
        let started = std::time::Instant::now();
        let outcome = self.generate(request, &|_| {}, cancel).await?;
        if let Some(error) = outcome.stop.failure() {
            return Err(error.into());
        }
        let json_tier = outcome.json_tier.unwrap_or(JsonTier::PromptOnly);
        if outcome.json.is_none() {
            return Err(ModelError::new(
                ModelErrorKind::BadOutput,
                "the model answered, but not in the requested format",
            )
            .into());
        }
        Ok(ProbeReport {
            latency: started.elapsed(),
            json_tier,
            thinking_always_on: self.profile.model_quirks(model).thinking_always_on,
            usage: outcome.usage,
            model_reported: outcome.model_reported,
        })
    }

    /// The full request body for `request` on this provider, as first sent (also used by the
    /// per-wire golden tests: exactly these bytes are sent).
    pub fn request_body(&self, request: &GenerateRequest) -> serde_json::Value {
        let options = BodyOptions {
            tier: self.first_tier(),
            repair: None,
        };
        match self.profile.wire {
            Wire::OpenAiResponses => self.body::<OpenAiResponses>(request, options),
            Wire::AnthropicMessages => self.body::<AnthropicMessages>(request, options),
            Wire::OpenAiChat => self.body::<OpenAiChat>(request, options),
            Wire::OllamaNative => self.body::<OllamaNative>(request, options),
        }
    }

    /// The best JSON tier this provider is known to take.
    fn first_tier(&self) -> JsonTier {
        let quirks = &self.profile.quirks;
        if quirks.no_json_mode {
            JsonTier::PromptOnly
        } else if quirks.json_object_only {
            JsonTier::JsonObject
        } else {
            JsonTier::NativeSchema
        }
    }

    /// Run `request` and report what all its calls used together.
    async fn generate_with<D: Dialect>(
        &self,
        request: &GenerateRequest,
        on_event: &(dyn Fn(StreamEvent) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<Outcome, LlmError> {
        let mut used = Tally {
            on_event,
            total: Usage::default(),
            last_error: None,
            stopped: false,
        };
        let outcome = self.answer::<D>(request, &mut used, cancel).await?;
        Ok(Outcome {
            usage: used.total,
            ..outcome
        })
    }

    /// One answer to `request`; for JSON, fall back a tier when the server rejects the format,
    /// then validate the answer locally and, below the native tier, ask once for a repair.
    async fn answer<D: Dialect>(
        &self,
        request: &GenerateRequest,
        used: &mut Tally<'_>,
        cancel: &CancellationToken,
    ) -> Result<Outcome, LlmError> {
        let on_event = used.on_event;
        let OutputSpec::Json { schema, .. } = &request.output else {
            let options = BodyOptions {
                tier: JsonTier::NativeSchema,
                repair: None,
            };
            return self.run::<D>(request, options, used, cancel).await;
        };
        let validator = jsonschema::validator_for(schema).map_err(|_| {
            ModelError::new(
                ModelErrorKind::Unsupported,
                "the answer format is not usable",
            )
        })?;
        let mut tier = self.first_tier();
        let first = loop {
            let options = BodyOptions { tier, repair: None };
            match self.run::<D>(request, options, used, cancel).await {
                // (Not the same refusal again, where no further call may be made.)
                Err(LlmError::Model(error)) if rejects_format(&error) && !used.stopped => {
                    match tier.next() {
                        Some(next) => {
                            tracing::info!(
                                target: "pagelamp::llm",
                                provider = %self.profile.id,
                                from = tier.as_str(),
                                to = next.as_str(),
                                "JSON format refused; trying the next"
                            );
                            on_event(StreamEvent::Notice(Notice::JsonFallback));
                            tier = next;
                        }
                        None => return Err(LlmError::Model(error)),
                    }
                }
                other => break other?,
            }
        };
        let mut outcome = Outcome {
            json_tier: Some(tier),
            ..first
        };
        take_json(&mut outcome, &validator);
        if outcome.json.is_some() || outcome.stop != StopReason::Complete {
            return Ok(outcome); // an answer, or one that says why it isn't (cut off, refused, …)
        }
        if tier == JsonTier::NativeSchema {
            return Err(bad_json().into());
        }
        used.last_error = Some(bad_json());
        on_event(StreamEvent::Notice(Notice::Repairing));
        let options = BodyOptions {
            tier,
            repair: Some(&outcome.text),
        };
        let mut second = self.run::<D>(request, options, used, cancel).await?;
        take_json(&mut second, &validator);
        if second.json.is_none() && second.stop == StopReason::Complete {
            return Err(bad_json().into());
        }
        Ok(Outcome {
            json_tier: Some(tier),
            repaired: true,
            ..second
        })
    }

    fn body<D: Dialect>(
        &self,
        request: &GenerateRequest,
        options: BodyOptions<'_>,
    ) -> serde_json::Value {
        let mut body = D::request_body(request, &self.profile, options);
        if let Some(extra) = &self.profile.quirks.extra_body
            && let Ok(extra) = serde_json::to_value(extra)
        {
            merge(&mut body, extra);
        }
        body
    }

    fn headers<D: Dialect>(&self) -> Result<HeaderMap, ModelError> {
        let mut headers = auth_headers(self.profile.auth, self.key.as_ref())?;
        headers.extend(D::headers());
        for (name, value) in &self.profile.quirks.extra_headers {
            let value = value.replace("{product}", brand::PRODUCT_NAME);
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(&value),
            ) {
                headers.insert(name, value);
            }
        }
        Ok(headers)
    }

    /// One request with retries before the first byte, each only if `before_call` allows it.
    async fn run<D: Dialect>(
        &self,
        request: &GenerateRequest,
        options: BodyOptions<'_>,
        used: &mut Tally<'_>,
        cancel: &CancellationToken,
    ) -> Result<Outcome, LlmError> {
        let url = join_path(&self.base_url, &D::generate_path(&request.model));
        let body = self.body::<D>(request, options);
        let wire = self.profile.wire;
        let tokens = request_tokens(wire, request, options);
        let prompt = estimated_prompt(wire, &request.model, tokens);
        let headers = self.headers::<D>()?;
        let mut tries = 0;
        loop {
            tries += 1;
            match self.before_call.as_ref().map(|ask| ask(&used.total)) {
                None | Some(NextCall::Send) => {}
                Some(NextCall::Cancel) => return Err(LlmError::Cancelled),
                Some(NextCall::Stop) => {
                    used.stopped = true;
                    let last = used.last_error.take();
                    return Err(last.map_or(LlmError::Cancelled, LlmError::Model));
                }
            }
            let mut call = Call::default();
            let result = self
                .attempt::<D>(&url, &headers, &body, &mut call, used.on_event, cancel)
                .await;
            let mut counts = call.counts(result.is_ok(), prompt, cjk_tenths(wire));
            let charged = call.cost.filter(|_| self.profile.quirks.cost_in_usage);
            counts.micro_usd = call_cost(&self.profile, &request.model, &counts, charged);
            used.add(counts);
            let error = match result {
                Ok(outcome) => return Ok(outcome),
                Err(Attempt::Cancelled) => return Err(LlmError::Cancelled),
                Err(Attempt::Failed(error)) => error,
            };
            tracing::info!(
                target: "pagelamp::llm",
                provider = %self.profile.id,
                kind = error.kind.as_str(),
                status = ?error.http_status,
                code = ?error.provider_code,
                tries,
                "model call failed"
            );
            used.last_error = Some(error.clone());
            let Some(wait) = delay_before_retry(&error, tries) else {
                return Err(LlmError::Model(error));
            };
            tokio::select! {
                _ = cancel.cancelled() => return Err(LlmError::Cancelled),
                _ = tokio::time::sleep(wait) => {}
            }
        }
    }

    /// One try: send, then read the stream to its end. `call` keeps what came of it, also when
    /// it breaks off.
    async fn attempt<D: Dialect>(
        &self,
        url: &Url,
        headers: &HeaderMap,
        body: &serde_json::Value,
        call: &mut Call,
        on_event: &(dyn Fn(StreamEvent) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<Outcome, Attempt> {
        if cancel.is_cancelled() {
            return Err(Attempt::Cancelled); // nothing was sent
        }
        let send = self
            .client
            .post(url.clone())
            .headers(headers.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_string())
            .send();
        call.billed = true; // until we know better: a service may work on it without a word
        let mut response = tokio::select! {
            _ = cancel.cancelled() => return Err(Attempt::Cancelled),
            result = tokio::time::timeout(self.timeouts.first_byte, send) => match result {
                Err(_) => return Err(timed_out().into()),
                Ok(Err(error)) => {
                    call.billed = !error.is_connect();
                    return Err(transport_error(&error).into());
                }
                Ok(Ok(response)) => response,
            },
        };
        let status = response.status().as_u16();
        let request_id = request_id(response.headers());
        if !response.status().is_success() {
            call.billed = false;
            let wait = retry_after(response.headers());
            let body = read_body(
                &mut response,
                self.timeouts.idle,
                MAX_ERROR_BODY_BYTES,
                cancel,
            )
            .await?;
            return Err(D::map_error(status, &body)
                .with_retry_after(wait)
                .with_request_id(request_id)
                .into());
        }

        let mut parser = EventParser::new(D::FRAMING);
        let mut state = D::State::default();
        let mut finished: Option<(StopReason, Option<String>)> = None;
        let mut first = true;
        while finished.is_none() {
            let limit = if first {
                self.timeouts.first_byte
            } else {
                self.timeouts.idle
            };
            let chunk = tokio::select! {
                _ = cancel.cancelled() => return Err(Attempt::Cancelled),
                result = tokio::time::timeout(limit, response.chunk()) => result,
            };
            let ended = matches!(chunk, Ok(Ok(None)));
            let events = match chunk {
                Err(_) => return Err(after(timed_out(), &call.text).into()),
                Ok(Err(error)) => return Err(after(transport_error(&error), &call.text).into()),
                Ok(Ok(Some(bytes))) => {
                    first = false;
                    parser
                        .feed(&bytes)
                        .map_err(|_| after(too_long(), &call.text))?
                }
                Ok(Ok(None)) => parser.finish().map_err(|_| after(too_long(), &call.text))?,
            };
            // Event by event, so an error event knows whether text came before it.
            for event in &events {
                let steps =
                    D::on_event(&mut state, event).map_err(|error| after(error, &call.text))?;
                for step in steps {
                    apply(step, call, &mut finished, on_event)?;
                }
            }
            if ended
                && finished.is_none()
                && let Some(step) = D::on_end(&mut state)
            {
                let step = step.map_err(|error| after(error, &call.text))?;
                apply(step, call, &mut finished, on_event)?;
            }
            if ended && finished.is_none() {
                let error = ModelError::new(
                    ModelErrorKind::Network,
                    "the connection ended before the answer was complete",
                );
                return Err(after(error, &call.text).into());
            }
        }
        let (stop, model_reported) = finished.expect("loop ends only when finished");
        let text = call.text.clone();
        let stop = match stop {
            StopReason::Refusal(reason) if reason.is_empty() => StopReason::Refusal(text.clone()),
            other => other,
        };
        Ok(Outcome {
            text,
            json: None,
            stop,
            usage: call.usage,
            request_id,
            model_reported,
            json_tier: None,
            repaired: false,
        })
    }
}

/// What a run has used so far over all its calls, reported as each one ends, however it ends:
/// a run that fails or is cancelled leaves its counts behind too.
struct Tally<'a> {
    on_event: &'a (dyn Fn(StreamEvent) + Send + Sync),
    total: Usage,
    /// Why its last call brought no answer.
    last_error: Option<ModelError>,
    /// `NextCall::Stop` ended it.
    stopped: bool,
}

impl Tally<'_> {
    /// A call ended, having used `call`.
    fn add(&mut self, call: Usage) {
        self.total = self.total.plus(call);
        (self.on_event)(StreamEvent::Usage(self.total));
    }
}

/// What came of one call so far.
#[derive(Default)]
struct Call {
    text: String,
    /// The tokens of the text and of the thinking that came, as estimated.
    written: TokenCount,
    /// The provider's latest counts.
    usage: Usage,
    /// What the provider says it cost, in micro-dollars.
    cost: Option<u64>,
    /// It may be billed: sent, and not refused with an error status.
    billed: bool,
}

impl Call {
    /// What the call counts for: nothing if it was never accepted, and the provider's counts if
    /// it ended well. One that broke off, or a server that reports no counts: the input as
    /// estimated (`prompt`) and the output by the text and the thinking that came, where the
    /// provider's counts are missing or lower (it counts the output at the end; thinking that it
    /// doesn't show can't be counted).
    fn counts(&self, ended_well: bool, prompt: Usage, cjk_tenths: u64) -> Usage {
        if !self.billed {
            return Usage::default();
        }
        if ended_well && self.usage.input() > 0 {
            return self.usage;
        }
        let mut usage = self.usage;
        if usage.input() == 0 {
            usage.input_uncached = prompt.input_uncached;
            usage.cache_write = prompt.cache_write;
        }
        usage.output = usage.output.max(self.written.total(cjk_tenths));
        usage.estimated = true;
        usage
    }
}

/// Take one step of the stream into the answer so far.
fn apply(
    step: Step,
    call: &mut Call,
    finished: &mut Option<(StopReason, Option<String>)>,
    on_event: &(dyn Fn(StreamEvent) + Send + Sync),
) -> Result<(), ModelError> {
    match step {
        Step::Text(delta) => {
            if call.text.len() + delta.len() > MAX_OUTPUT_BYTES {
                return Err(after(too_long(), &call.text));
            }
            call.text.push_str(&delta);
            call.written.add(&delta);
            on_event(StreamEvent::TextDelta(delta));
        }
        Step::Thinking(piece) => call.written.add(&piece),
        Step::Usage(new) => call.usage = new,
        Step::Cost(new) => call.cost = Some(new),
        Step::Done { stop, model } => *finished = Some((stop, model)),
    }
    Ok(())
}

/// How one try ended when it didn't produce an outcome.
enum Attempt {
    Cancelled,
    Failed(ModelError),
}

impl From<ModelError> for Attempt {
    fn from(error: ModelError) -> Self {
        Attempt::Failed(error)
    }
}

/// A 400/422 before any output while a JSON format was asked for: the server may not know the
/// format (the next tier is tried).
fn rejects_format(error: &ModelError) -> bool {
    error.kind == ModelErrorKind::InvalidRequest
        && !error.after_output
        && matches!(error.http_status, Some(400 | 422))
}

/// `text` parsed and valid against the schema (a code fence around it is tolerated).
fn valid_json(text: &str, validator: &jsonschema::Validator) -> Option<serde_json::Value> {
    let trimmed = text.trim();
    let unfenced = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .unwrap_or(trimmed);
    let value: serde_json::Value = serde_json::from_str(unfenced.trim()).ok()?;
    validator.is_valid(&value).then_some(value)
}

/// Take the JSON of an answer the model finished, if it is valid. That also settles one that
/// ended for a reason PageLamp doesn't know: a valid answer is a whole one.
fn take_json(outcome: &mut Outcome, validator: &jsonschema::Validator) {
    if matches!(outcome.stop, StopReason::Complete | StopReason::Other(_))
        && let Some(value) = valid_json(&outcome.text, validator)
    {
        outcome.json = Some(value);
        outcome.stop = StopReason::Complete;
    }
}

fn bad_json() -> ModelError {
    ModelError::new(
        ModelErrorKind::BadOutput,
        "the answer did not match the required format",
    )
}

fn timed_out() -> ModelError {
    ModelError::new(
        ModelErrorKind::Timeout,
        "the service took too long to answer",
    )
}

fn too_long() -> ModelError {
    ModelError::new(ModelErrorKind::BadOutput, "the answer was far too long")
}

/// `error`, marked as happening after answer text was shown (then it isn't retried).
fn after(mut error: ModelError, text: &str) -> ModelError {
    error.after_output = !text.is_empty();
    error
}

/// A response body, capped at `max` bytes (an error body only carries a code and a message).
async fn read_body(
    response: &mut reqwest::Response,
    limit: Duration,
    max: usize,
    cancel: &CancellationToken,
) -> Result<String, Attempt> {
    let mut body = Vec::new();
    loop {
        let chunk = tokio::select! {
            _ = cancel.cancelled() => return Err(Attempt::Cancelled),
            result = tokio::time::timeout(limit, response.chunk()) => result,
        };
        match chunk {
            Ok(Ok(Some(bytes))) => {
                body.extend_from_slice(&bytes);
                if body.len() >= max {
                    break;
                }
            }
            // The status is enough without a body.
            Ok(Ok(None)) | Ok(Err(_)) | Err(_) => break,
        }
    }
    body.truncate(max);
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Merge `extra` into `body`: objects key by key, anything else replaced.
fn merge(body: &mut serde_json::Value, extra: serde_json::Value) {
    match (body, extra) {
        (serde_json::Value::Object(body), serde_json::Value::Object(extra)) => {
            for (key, value) in extra {
                merge(body.entry(key).or_insert(serde_json::Value::Null), value);
            }
        }
        (body, extra) => *body = extra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extra_body_merges_into_nested_objects() {
        let mut body = json!({ "model": "m", "provider": { "order": ["a"] } });
        merge(
            &mut body,
            json!({ "provider": { "data_collection": "deny" }, "x": 1 }),
        );
        assert_eq!(
            body,
            json!({ "model": "m", "provider": { "order": ["a"], "data_collection": "deny" }, "x": 1 })
        );
    }
}
