//! The models this release suggests for each feature (`data/suggested-models.toml`; design
//! decision D22). Data, not code, and only a mark in the model list: the student picks.

use std::sync::LazyLock;

use pagelamp_core::ai::AiFeature;
use serde::Deserialize;

use crate::catalog::same_model;

/// The features a model is marked as suggested for, in any list (the ChatGPT plan's too): reading
/// course calendars, where every date is checked against the course's own words. Which model
/// writes an explanation, a plan or a weekly note well enough for its price isn't measured yet.
pub const SUGGESTED_FEATURES: &[AiFeature] = &[AiFeature::CourseCalendar];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Suggestion {
    /// The preset (`data/presets.toml`) whose live list names the model.
    preset: String,
    model: String,
    features: Vec<AiFeature>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SuggestionFile {
    suggestion: Vec<Suggestion>,
}

static SUGGESTIONS: LazyLock<Vec<Suggestion>> = LazyLock::new(|| {
    toml::from_str::<SuggestionFile>(include_str!("../data/suggested-models.toml"))
        .expect("data/suggested-models.toml is valid (tested)")
        .suggestion
});

/// The features this release suggests `model` of `preset` for; a provider's dated id counts as
/// the model it names.
pub fn suggested_for(preset: &str, model: &str) -> Vec<AiFeature> {
    let Some(suggestion) = SUGGESTIONS
        .iter()
        .find(|s| s.preset == preset && same_model(model, &s.model))
    else {
        return Vec::new();
    };
    AiFeature::ALL
        .into_iter()
        .filter(|feature| suggestion.features.contains(feature))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::catalog::{cost_micro_usd, lookup};
    use crate::profile;
    use crate::request::Usage;

    #[test]
    fn the_file_names_each_model_of_a_preset_once() {
        let mut seen = HashSet::new();
        for s in SUGGESTIONS.iter() {
            assert!(profile::preset(&s.preset).is_some(), "{}", s.preset);
            assert!(seen.insert((&s.preset, &s.model)), "{} twice", s.model);
            assert!(!s.features.is_empty(), "{}", s.model);
        }
    }

    #[test]
    fn models_are_suggested_for_course_calendars_only_until_the_others_are_measured() {
        assert_eq!(SUGGESTED_FEATURES, [AiFeature::CourseCalendar]);
        for s in SUGGESTIONS.iter() {
            assert_eq!(s.features, SUGGESTED_FEATURES, "{} {}", s.preset, s.model);
        }
    }

    /// Each provider with a price list has exactly one suggestion for each of them: current
    /// (the refreshed snapshot still has it), read with a JSON schema, and cheap enough that a
    /// realistic month (design §3.5: 2.3M input and 0.15M output tokens) stays inside the
    /// default budget of US$5.
    #[test]
    fn every_priced_provider_has_one_small_current_model_per_feature() {
        for preset in ["openai", "anthropic", "gemini", "openrouter"] {
            for feature in SUGGESTED_FEATURES {
                let models: Vec<&str> = SUGGESTIONS
                    .iter()
                    .filter(|s| s.preset == preset && s.features.contains(feature))
                    .map(|s| s.model.as_str())
                    .collect();
                let [model] = models[..] else {
                    panic!("{preset} {feature:?}: {models:?}");
                };
                let entry = lookup(preset, model).unwrap_or_else(|| panic!("no price: {model}"));
                assert!(entry.structured_output, "{model}");
                let month = Usage {
                    input_uncached: 2_300_000,
                    output: 150_000,
                    ..Usage::default()
                };
                // Its price for the largest prompt PageLamp sends (200,000 characters of
                // material, at most 1.5 tokens each).
                let cost = cost_micro_usd(entry.prices(300_000), &month);
                assert!(cost <= 5_000_000, "{model}: {cost} micro-USD a month");
            }
        }
    }

    #[test]
    fn a_model_is_suggested_by_its_preset_and_id() {
        assert_eq!(suggested_for("openai", "gpt-6-luna"), SUGGESTED_FEATURES);
        // A dated id of the same model, and never one that only starts like it.
        assert_eq!(
            suggested_for("anthropic", "claude-haiku-5-5-20261007"),
            SUGGESTED_FEATURES
        );
        // Pulled without a tag, Ollama lists one of them under another name.
        for id in ["gemma4:latest", "qwen3.5:latest", "gpt-oss:latest"] {
            assert_eq!(suggested_for("ollama", id), SUGGESTED_FEATURES, "{id}");
        }
        assert!(suggested_for("openai", "gpt-6-luna-healthcare").is_empty());
        assert!(suggested_for("ollama", "gpt-oss:20b-cloud").is_empty());
        assert!(suggested_for("ollama", "llama9:latest").is_empty());
        // Another provider's id, and a server PageLamp knows nothing about.
        assert!(suggested_for("openrouter", "gpt-6-luna").is_empty());
        assert!(suggested_for("custom", "gpt-6-luna").is_empty());
    }
}
