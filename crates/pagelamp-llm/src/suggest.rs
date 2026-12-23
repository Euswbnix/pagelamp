//! The models this release suggests for each feature (`data/suggested-models.toml`; design
//! decision D22). Data, not code, and only a mark in the model list: the student picks. Not every
//! feature has one at every provider; the file says why.

use std::sync::LazyLock;

use pagelamp_core::ai::AiFeature;
use serde::Deserialize;

use crate::catalog::same_model;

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

/// The models this release suggests for `feature` at `preset`, under the ids of the file: one at
/// most where PageLamp has prices, several on this computer.
pub fn models_for(preset: &str, feature: AiFeature) -> Vec<&'static str> {
    let suggestions = SUGGESTIONS.iter();
    let of = suggestions.filter(|s| s.preset == preset && s.features.contains(&feature));
    of.map(|s| s.model.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::catalog::lookup;
    use crate::profile;

    #[test]
    fn the_file_names_each_model_of_a_preset_once() {
        let mut seen = HashSet::new();
        for s in SUGGESTIONS.iter() {
            assert!(profile::preset(&s.preset).is_some(), "{}", s.preset);
            assert!(seen.insert((&s.preset, &s.model)), "{} twice", s.model);
            assert!(!s.features.is_empty(), "{}", s.model);
        }
    }

    /// The presets PageLamp has prices for.
    const PRICED: [&str; 4] = ["openai", "anthropic", "gemini", "openrouter"];

    /// Every date read from a course is checked against the course's own words, so a small model
    /// is marked for it everywhere. What a student reads has no such check: a mark for it is the
    /// exception, and each one is named here.
    #[test]
    fn a_feature_can_be_suggested_at_one_provider_and_not_at_another() {
        let text = |feature: &&AiFeature| **feature != AiFeature::CourseCalendar;
        let mut marks = Vec::new();
        for s in SUGGESTIONS.iter() {
            for feature in s.features.iter().filter(text) {
                marks.push((s.preset.as_str(), s.model.as_str(), *feature));
            }
        }
        assert_eq!(
            marks,
            [
                ("anthropic", "claude-haiku-5-5", AiFeature::WeeklyNote),
                ("anthropic", "claude-sonnet-5-5", AiFeature::StudyPlan),
                (
                    "anthropic",
                    "claude-sonnet-5-5",
                    AiFeature::WeeklyExplanation
                ),
            ]
        );
    }

    /// At a provider with prices a feature has one model at most, course calendars exactly one.
    /// Each is current (the refreshed snapshot still has it) and takes a JSON schema.
    #[test]
    fn a_priced_provider_has_at_most_one_current_model_per_feature() {
        for preset in PRICED {
            assert_eq!(
                models_for(preset, AiFeature::CourseCalendar).len(),
                1,
                "{preset}"
            );
            for feature in AiFeature::ALL {
                let models = models_for(preset, feature);
                assert!(models.len() <= 1, "{preset} {feature:?}: {models:?}");
                for model in models {
                    let entry = lookup(preset, model);
                    let entry = entry.unwrap_or_else(|| panic!("no price: {model}"));
                    assert!(entry.structured_output, "{model}");
                }
            }
        }
    }

    #[test]
    fn a_model_is_suggested_by_its_preset_and_id() {
        let calendars = [AiFeature::CourseCalendar];
        assert_eq!(suggested_for("openai", "gpt-6-luna"), calendars);
        // A dated id of the same model, and never one that only starts like it.
        assert_eq!(
            suggested_for("anthropic", "claude-haiku-5-5-20261007"),
            [AiFeature::WeeklyNote, AiFeature::CourseCalendar]
        );
        assert_eq!(
            suggested_for("anthropic", "claude-sonnet-5-5"),
            [AiFeature::StudyPlan, AiFeature::WeeklyExplanation]
        );
        // Pulled without a tag, Ollama lists one of them under another name.
        for id in ["gemma4:latest", "qwen3.5:latest", "gpt-oss:latest"] {
            assert_eq!(suggested_for("ollama", id), calendars, "{id}");
        }
        assert!(suggested_for("openai", "gpt-6-luna-healthcare").is_empty());
        assert!(suggested_for("ollama", "gpt-oss:20b-cloud").is_empty());
        assert!(suggested_for("ollama", "llama9:latest").is_empty());
        // Another provider's id, and a server PageLamp knows nothing about.
        assert!(suggested_for("openrouter", "gpt-6-luna").is_empty());
        assert!(suggested_for("custom", "gpt-6-luna").is_empty());
    }
}
