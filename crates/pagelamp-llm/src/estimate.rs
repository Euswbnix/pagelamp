//! The pre-flight estimate of what one generation can cost at most (design §3.5): close enough
//! to be shown as "≈ $x" before Generate, with a margin on top for the check against the
//! monthly budget. Deliberately not "characters ÷ 4", which runs low for Chinese text, numbers
//! and code.

use pagelamp_core::ai::Effort;
use pagelamp_core::ai_gate::RenderedPrompt;

use crate::catalog::{self, cost_micro_usd};
use crate::profile::{ProviderProfile, Wire};
use crate::request::{OutputSpec, Usage};

/// Tokens added per request for message framing and the repair instruction [estimate; tune
/// against recorded usage].
const REQUEST_OVERHEAD_TOKENS: u64 = 100;
/// Tokens a provider adds to explain the JSON format to the model, besides the schema itself.
/// [53 syllabus readings with Claude models, December 2026: the estimate is 1 to 13% above the
/// billed input, and 22% for the two longest, which are prose.]
const JSON_FORMAT_TOKENS: u64 = 100;
/// How much more input than estimated the budget check allows for, in percent: text unlike the
/// recorded one, and tokenizers with no recording yet.
const BUDGET_INPUT_MARGIN_PERCENT: u64 = 25;

/// What one generation can cost at most, if no call of it has to be made again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Estimate {
    pub input_tokens: u64,
    pub max_output_tokens: u64,
    /// Output tokens a model may spend thinking beyond `max_output_tokens`.
    pub reasoning_allowance: u64,
    /// A repair call may follow (JSON below the native tier): everything counted twice.
    pub repair_possible: bool,
    /// `None` when the model's price is unknown (the budget can't be enforced for it).
    pub micro_usd_upper: Option<u64>,
    /// The same with a margin on the input: what the budget is checked against, so a count
    /// that is too low doesn't take a run past it.
    pub micro_usd_budget: Option<u64>,
    /// And its dearest call alone, with the margin: what making one again can add.
    pub micro_usd_call: Option<u64>,
    pub price_known: bool,
}

/// Tokens per CJK character, in tenths, by the tokenizer family behind a wire
/// [estimate; tune against recorded usage]: OpenAI's o200k needs about one per common
/// character; for the others (Anthropic, Gemini, open models behind compatible servers) PageLamp
/// has no measurement yet, so it assumes half as much again.
pub fn cjk_tenths(wire: Wire) -> u64 {
    match wire {
        Wire::OpenAiResponses => 10,
        Wire::AnthropicMessages | Wire::OpenAiChat | Wire::OllamaNative => 15,
    }
}

/// A conservative token count of `text`: `cjk_tenths / 10` per CJK character (one more outside
/// the Basic Multilingual Plane); what a schedule is full of, one per digit, ASCII punctuation
/// mark and tab and two per line break; one per 3 UTF-8 bytes of everything else.
pub fn count_tokens_upper(text: &str, cjk_tenths: u64) -> u64 {
    let mut count = TokenCount::default();
    count.add(text);
    count.total(cjk_tenths)
}

/// The same count of a text that comes in pieces, which aren't kept.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TokenCount {
    cjk: u64,
    marks: u64,
    other_bytes: u64,
}

impl TokenCount {
    pub(crate) fn add(&mut self, piece: &str) {
        for ch in piece.chars() {
            match ch {
                '\n' => self.marks += 2,
                '\t' => self.marks += 1,
                mark if mark.is_ascii_digit() || mark.is_ascii_punctuation() => self.marks += 1,
                ch if is_cjk(ch) => {
                    self.cjk += 1;
                    self.marks += u64::from(u32::from(ch) > 0xFFFF);
                }
                other => self.other_bytes += other.len_utf8() as u64,
            }
        }
    }

    pub(crate) fn total(self, cjk_tenths: u64) -> u64 {
        (self.cjk * cjk_tenths).div_ceil(10) + self.marks + self.other_bytes.div_ceil(3)
    }
}

/// The input tokens of a first request with `prompt` over `wire`.
pub fn input_tokens(wire: Wire, prompt: &RenderedPrompt, output: &OutputSpec) -> u64 {
    let cjk = cjk_tenths(wire);
    let format = match output {
        OutputSpec::Json { schema, .. } => {
            count_tokens_upper(&schema.to_string(), cjk) + JSON_FORMAT_TOKENS
        }
        OutputSpec::Text => 0,
    };
    count_tokens_upper(prompt.instructions(), cjk)
        + count_tokens_upper(prompt.user_text(), cjk)
        + format
        + REQUEST_OVERHEAD_TOKENS
}

fn is_cjk(ch: char) -> bool {
    matches!(u32::from(ch),
        0x2E80..=0x2FDF      // CJK radicals
        | 0x3000..=0x303F    // CJK symbols and punctuation
        | 0x3040..=0x30FF    // Hiragana, Katakana
        | 0x3100..=0x31FF    // Bopomofo, Hangul compatibility, Kanbun
        | 0x3400..=0x4DBF    // CJK extension A
        | 0x4E00..=0x9FFF    // CJK unified ideographs
        | 0xAC00..=0xD7AF    // Hangul syllables
        | 0xF900..=0xFAFF    // CJK compatibility ideographs
        | 0xFF00..=0xFFEF    // full-width forms
        | 0x20000..=0x3134F  // CJK extensions B–G
    )
}

/// What sending `prompt` to `model` of `profile` can cost at most.
pub fn estimate(
    profile: &ProviderProfile,
    model: &str,
    prompt: &RenderedPrompt,
    output: &OutputSpec,
    effort: Effort,
    max_output_tokens: u32,
) -> Estimate {
    let quirks = profile.model_quirks(model);
    let entry = catalog::lookup(&profile.id, model);
    let input_tokens = input_tokens(profile.wire, prompt, output);
    let max_output = u64::from(profile.output_limit(model, max_output_tokens, input_tokens));
    // Responses, Messages and Ollama count thinking inside the output cap; a generic
    // compatible server may not.
    let cap_includes_thinking = !matches!(profile.wire, Wire::OpenAiChat);
    let thinks = quirks.thinking_always_on || effort != Effort::Lowest;
    let reasoning_allowance = if thinks && !cap_includes_thinking {
        max_output
    } else {
        0
    };
    let repair_possible = matches!(output, OutputSpec::Json { .. })
        && (profile.quirks.json_object_only
            || profile.quirks.no_json_mode
            || entry.is_some_and(|model| !model.structured_output));
    // One call.
    let call = |input: u64| {
        if profile.on_device() {
            return Some(0);
        }
        let usage = Usage {
            output: max_output + reasoning_allowance,
            ..estimated_prompt(profile.wire, model, input)
        };
        Some(cost_micro_usd(entry?.prices(input), &usage))
    };
    // A repair re-sends the prompt plus the first answer.
    let dearest = |input: u64| call(input + if repair_possible { max_output } else { 0 });
    let cost = |input: u64| match repair_possible {
        true => Some(call(input)?.saturating_add(dearest(input)?)),
        false => call(input),
    };
    let micro_usd_upper = cost(input_tokens);
    let margin = (input_tokens * BUDGET_INPUT_MARGIN_PERCENT).div_ceil(100);
    Estimate {
        input_tokens,
        max_output_tokens: max_output,
        reasoning_allowance,
        repair_possible,
        micro_usd_upper,
        micro_usd_budget: cost(input_tokens + margin),
        micro_usd_call: dearest(input_tokens + margin),
        price_known: micro_usd_upper.is_some(),
    }
}

/// Whether the provider writes a prompt to its cache without being asked, at a price of its
/// own: OpenAI does, natively and through OpenRouter. From GPT-5.6 on a write costs 1.25 times
/// the input price; earlier models have no such price in the list. Anthropic and Qwen cache only
/// what they are asked to, and PageLamp doesn't ask; the others' writes cost no more than input.
/// [https://developers.openai.com/api/docs/guides/prompt-caching and
/// https://openrouter.ai/docs/features/prompt-caching, read 2026-12-18]
fn caches_unasked(wire: Wire, model: &str) -> bool {
    match wire {
        Wire::OpenAiResponses => true,
        // (`~openai/…-latest` is OpenRouter's name for the newest of a family.)
        Wire::OpenAiChat => model.trim_start_matches('~').starts_with("openai/"),
        Wire::AnthropicMessages | Wire::OllamaNative => false,
    }
}

/// A prompt of `tokens` as the provider bills it: as a cache write where it makes one unasked.
pub(crate) fn estimated_prompt(wire: Wire, model: &str, tokens: u64) -> Usage {
    let (input_uncached, cache_write) = match caches_unasked(wire, model) {
        true => (0, tokens),
        false => (tokens, 0),
    };
    Usage {
        input_uncached,
        cache_write,
        ..Usage::default()
    }
}

/// What one call of `model` cost, in micro-dollars, if it can be told: by the price list, or what
/// the provider says it `charged` where that is more (OpenRouter's charge depends on the host it
/// chose). One call, never the sum of several: a provider sets the price by the length of each
/// prompt.
pub fn call_cost(
    profile: &ProviderProfile,
    model: &str,
    call: &Usage,
    charged: Option<u64>,
) -> Option<u64> {
    let listed = catalog::lookup(&profile.id, model)
        .map(|entry| cost_micro_usd(entry.prices(call.input()), call));
    listed.max(charged.filter(|charged| *charged > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_digits_marks_and_line_breaks_count_one_by_one_and_the_rest_by_its_bytes() {
        assert_eq!(count_tokens_upper("", 10), 0);
        assert_eq!(count_tokens_upper("abc", 10), 1);
        assert_eq!(count_tokens_upper("abcd", 10), 2);
        assert_eq!(count_tokens_upper("光合作用", 10), 4);
        assert_eq!(count_tokens_upper("光合作用", 15), 6);
        assert_eq!(count_tokens_upper("光合作用 is photosynthesis", 10), 4 + 6);
        assert_eq!(count_tokens_upper("𠀀", 10), 2, "outside the BMP");
        assert_eq!(count_tokens_upper("é", 10), 1);
        assert_eq!(count_tokens_upper("2026-09-16", 10), 8 + 2);
        assert_eq!(count_tokens_upper("7\tSep 8\nRain\n", 10), 3 + 4 + 3);
        // In pieces, however they are cut.
        let mut pieces = TokenCount::default();
        for piece in ["ab", "cd", "光", "合 ", "9"] {
            pieces.add(piece);
        }
        assert_eq!(pieces.total(15), count_tokens_upper("abcd光合 9", 15));
    }
}
