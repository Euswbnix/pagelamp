//! What a model call takes and gives back.

use pagelamp_core::ai::{Effort, ModelErrorKind};
use pagelamp_core::ai_gate::RenderedPrompt;

use crate::error::ModelError;

/// One model call. The prompt is the ONLY text sent (the policy gate's `RenderedPrompt`).
#[derive(Debug)]
pub struct GenerateRequest {
    pub model: String,
    pub prompt: RenderedPrompt,
    pub output: OutputSpec,
    pub effort: Effort,
    /// The most the model may write (thinking included where the provider counts it so).
    pub max_output_tokens: u32,
}

/// What kind of answer is wanted.
#[derive(Clone, Debug, PartialEq)]
pub enum OutputSpec {
    Text,
    /// JSON matching `schema` (a lowest-common-denominator schema, built from a Rust type).
    Json {
        name: &'static str,
        schema: serde_json::Value,
    },
}

/// How a JSON answer is asked for, best first. A server that rejects one tier (HTTP 400)
/// is asked again with the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum JsonTier {
    /// The provider enforces the schema (strict JSON schema).
    NativeSchema,
    /// The provider guarantees JSON, not the schema.
    JsonObject,
    /// Only the instructions ask for the format.
    PromptOnly,
}

impl JsonTier {
    pub fn as_str(self) -> &'static str {
        match self {
            JsonTier::NativeSchema => "native_schema",
            JsonTier::JsonObject => "json_object",
            JsonTier::PromptOnly => "prompt_only",
        }
    }

    /// The next tier down, if any.
    pub(crate) fn next(self) -> Option<JsonTier> {
        match self {
            JsonTier::NativeSchema => Some(JsonTier::JsonObject),
            JsonTier::JsonObject => Some(JsonTier::PromptOnly),
            JsonTier::PromptOnly => None,
        }
    }
}

/// Something worth telling the student while the model answers (codes the UIs translate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The server didn't take the JSON format; asked again with a weaker one.
    JsonFallback,
    /// The answer didn't match the format; the model is asked once to correct it.
    Repairing,
}

/// Something that happened while the model answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    /// More answer text.
    TextDelta(String),
    /// A call ended: what the run has used so far, all its calls together (a repair, a retry
    /// after a call that broke off). The last one stands, also for a run that fails or is
    /// cancelled.
    Usage(Usage),
    Notice(Notice),
}

/// Token counts of one call, or of all calls of a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Input tokens neither read from a cache nor written to one.
    pub input_uncached: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Output tokens, reasoning included.
    pub output: u64,
    /// Of `output`, the tokens spent thinking, if the provider says.
    pub reasoning: Option<u64>,
    /// Estimated by us, at least in part (a call was cancelled or broke off before the
    /// provider reported all it used).
    pub estimated: bool,
    /// What the calls cost, in micro-dollars, each priced by itself as it ended
    /// (`estimate::call_cost`); `None` if no call had a price.
    pub micro_usd: Option<u64>,
}

/// Why the model stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReason {
    Complete,
    /// Hit `max_output_tokens`.
    MaxTokens,
    /// The model declined; the text is its explanation, if any.
    Refusal(String),
    ContentFilter,
    /// Ended for a reason PageLamp doesn't know (the service's own word for it). Such an answer
    /// isn't taken as complete, but for a JSON answer that is valid (it isn't cut).
    Other(String),
}

impl StopReason {
    /// Why the answer can't be used, if the model stopped before it was complete.
    pub fn failure(&self) -> Option<ModelError> {
        let (kind, message) = match self {
            StopReason::Complete => return None,
            StopReason::MaxTokens => (
                ModelErrorKind::CutOff,
                "the answer was cut off: it was longer than the limit for one answer",
            ),
            // Not the model's own words: they may quote what a material told it.
            StopReason::Refusal(_) => (ModelErrorKind::Refused, "the model declined to answer"),
            StopReason::ContentFilter => (
                ModelErrorKind::ContentFiltered,
                "the provider's content filter stopped the answer",
            ),
            StopReason::Other(reason) => {
                return Some(
                    ModelError::new(
                        ModelErrorKind::BadOutput,
                        "the service ended the answer for a reason PageLamp doesn't know",
                    )
                    .with_code(Some(reason.clone())),
                );
            }
        };
        Some(ModelError::new(kind, message))
    }
}

impl Usage {
    /// All input tokens, cached ones included.
    pub fn input(&self) -> u64 {
        self.input_uncached + self.cache_read + self.cache_write
    }

    /// Both calls' counts.
    pub(crate) fn plus(self, other: Usage) -> Usage {
        let sum = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
        };
        Usage {
            input_uncached: self.input_uncached + other.input_uncached,
            cache_read: self.cache_read + other.cache_read,
            cache_write: self.cache_write + other.cache_write,
            output: self.output + other.output,
            reasoning: sum(self.reasoning, other.reasoning),
            estimated: self.estimated || other.estimated,
            micro_usd: sum(self.micro_usd, other.micro_usd),
        }
    }
}

/// A finished call.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub text: String,
    /// The parsed answer for `OutputSpec::Json`.
    pub json: Option<serde_json::Value>,
    pub stop: StopReason,
    /// What the whole run used: a repair, and retried calls that broke off, included.
    pub usage: Usage,
    pub request_id: Option<String>,
    /// The model id the provider reports (may differ from the requested alias).
    pub model_reported: Option<String>,
    /// How the JSON answer was asked for (`None` for text).
    pub json_tier: Option<JsonTier>,
    /// A repair call was made.
    pub repaired: bool,
}

/// A model a provider offers (from its live list).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub display_name: Option<String>,
    /// Input context in tokens, if the provider says.
    pub context_window: Option<u32>,
    /// Runs on this computer: a loopback provider, and for Ollama not a cloud model
    /// (`remote_host`, a `-cloud` tag).
    pub on_device: bool,
}

/// What a "Test" of a model found out.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeReport {
    pub latency: std::time::Duration,
    /// The JSON tier the model answered in.
    pub json_tier: JsonTier,
    /// Thinking can't be turned off for this model ("lowest" still thinks).
    pub thinking_always_on: bool,
    pub usage: Usage,
    pub model_reported: Option<String>,
}
