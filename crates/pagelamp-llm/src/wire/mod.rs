//! One module per wire dialect: how a `GenerateRequest` becomes a request body, how the stream
//! becomes `Step`s, and how an error response becomes a `ModelError`. The backend runs them
//! (`backend.rs`); nothing here does I/O.

pub(crate) mod anthropic;
pub(crate) mod ollama;
pub(crate) mod openai_chat;
pub(crate) mod openai_responses;

use std::borrow::Cow;

use pagelamp_core::ai::ModelErrorKind;
use reqwest::header::HeaderMap;

use crate::error::ModelError;
use crate::estimate::{cjk_tenths, count_tokens_upper, input_tokens};
use crate::profile::{ProviderProfile, Wire};
use crate::request::{GenerateRequest, JsonTier, OutputSpec, StopReason, Usage};
use crate::sse::{Framing, RawEvent};

/// The static repair instruction: sent after an answer that didn't match the format, with that
/// answer as the model's own previous turn. This and `FORMAT_INSTRUCTION` are all the text ever
/// added to a prompt.
pub(crate) const REPAIR_INSTRUCTION: &str = "Your previous answer did not match the required \
     JSON format. Reply again with only the JSON object, exactly in the required format.";

/// Added to the instructions, with the schema after it, where the provider doesn't enforce the
/// schema: the model would never see the format otherwise.
pub(crate) const FORMAT_INSTRUCTION: &str = "Answer with one JSON object and nothing else: no \
     explanation, no code fence. It must match this JSON schema:";

/// The instructions to send for `req` at `tier`: the prompt's own, and below the native tier the
/// answer's schema with them (built from its type: no course data).
pub(crate) fn instructions(req: &GenerateRequest, tier: JsonTier) -> Cow<'_, str> {
    let own = req.prompt.instructions();
    match &req.output {
        OutputSpec::Json { schema, .. } if tier != JsonTier::NativeSchema => {
            Cow::Owned(format!("{own}\n\n{FORMAT_INSTRUCTION}\n{schema}"))
        }
        _ => Cow::Borrowed(own),
    }
}

/// How to build one request body beyond the `GenerateRequest` itself.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BodyOptions<'a> {
    /// How the JSON answer is asked for (ignored for text).
    pub tier: JsonTier,
    /// The model's previous answer, when asking it to repair that answer.
    pub repair: Option<&'a str>,
}

/// The input tokens of the request for `req` with `options`, as estimated.
pub(crate) fn request_tokens(wire: Wire, req: &GenerateRequest, options: BodyOptions<'_>) -> u64 {
    let previous = options
        .repair
        .map_or(0, |text| count_tokens_upper(text, cjk_tenths(wire)));
    input_tokens(wire, &req.prompt, &req.output) + previous
}

/// The output limit to send with it: the estimate counts with the same.
pub(crate) fn output_limit(
    req: &GenerateRequest,
    profile: &ProviderProfile,
    options: BodyOptions<'_>,
) -> u32 {
    let input = request_tokens(profile.wire, req, options);
    profile.output_limit(&req.model, req.max_output_tokens, input)
}

/// One entry of a provider's model list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ListedModel {
    pub id: String,
    pub display_name: Option<String>,
    pub context_window: Option<u32>,
    /// The provider says it runs elsewhere (Ollama cloud models).
    pub remote: bool,
}

/// What one stream event means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Text(String),
    /// Thinking the service shows: billed as output, and only counted.
    Thinking(String),
    Usage(Usage),
    /// What the provider says the call cost, in micro-dollars.
    Cost(u64),
    /// The answer is complete.
    Done {
        stop: StopReason,
        model: Option<String>,
    },
}

/// A wire dialect.
pub(crate) trait Dialect {
    const FRAMING: Framing;
    /// Per-stream parsing state.
    type State: Default;

    /// The path under the base URL that generates.
    fn generate_path(model: &str) -> String;
    /// Headers every request of this wire needs (not the key).
    fn headers() -> HeaderMap {
        HeaderMap::new()
    }
    fn request_body(
        req: &GenerateRequest,
        profile: &ProviderProfile,
        options: BodyOptions<'_>,
    ) -> serde_json::Value;
    fn on_event(state: &mut Self::State, event: &RawEvent) -> Result<Vec<Step>, ModelError>;
    /// The stream ended without a `Done` step: what it means (`None`: it broke off).
    fn on_end(_state: &mut Self::State) -> Option<Result<Step, ModelError>> {
        None
    }
    /// An error response (`status` ≥ 400) as a model error.
    fn map_error(status: u16, body: &str) -> ModelError;
    /// The path under the base URL that lists models (a free call; also checks the key).
    fn models_path() -> &'static str;
    /// The models in a list response.
    fn parse_models(body: &serde_json::Value) -> Vec<ListedModel>;
}

/// The `data: [{id, …}]` list of the OpenAI-style APIs.
pub(crate) fn openai_style_models(body: &serde_json::Value) -> Vec<ListedModel> {
    body["data"]
        .as_array()
        .map(|models| {
            models
                .iter()
                .filter_map(|model| {
                    let id = model["id"].as_str()?;
                    Some(ListedModel {
                        // Gemini's compatible endpoint lists `models/<id>`.
                        id: id.strip_prefix("models/").unwrap_or(id).to_string(),
                        display_name: model["name"]
                            .as_str()
                            .or(model["display_name"].as_str())
                            .map(str::to_string),
                        context_window: model["context_length"]
                            .as_u64()
                            .or(model["context_window"].as_u64())
                            .and_then(|n| u32::try_from(n).ok()),
                        remote: false,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The kind an HTTP status means when the body says nothing more specific.
pub(crate) fn kind_for_status(status: u16) -> ModelErrorKind {
    match status {
        401 | 403 => ModelErrorKind::AuthRejected,
        402 => ModelErrorKind::BillingOrQuota,
        404 => ModelErrorKind::ModelNotFound,
        408 => ModelErrorKind::Timeout,
        413 => ModelErrorKind::ContextTooLong,
        429 => ModelErrorKind::RateLimited,
        500..=599 => ModelErrorKind::Overloaded,
        _ => ModelErrorKind::InvalidRequest,
    }
}

/// Parse an event's JSON data (a broken event is the provider's bad output).
pub(crate) fn event_json(event: &RawEvent) -> Result<serde_json::Value, ModelError> {
    serde_json::from_str(&event.data).map_err(|_| {
        ModelError::new(
            ModelErrorKind::BadOutput,
            "the service sent a stream event that isn't valid JSON",
        )
    })
}

/// A JSON number as u64 (missing or negative → 0).
pub(crate) fn count(value: &serde_json::Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// Generic text for a status when the provider gave no message.
pub(crate) fn status_message(status: u16) -> String {
    format!("the service answered with HTTP {status}")
}
