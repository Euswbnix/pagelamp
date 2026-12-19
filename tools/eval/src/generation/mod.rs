//! Measures what PageLamp's other AI features write: the explanation of a week, the study plan
//! and the weekly note (docs/design/v0.3-model-access.md §5).
//!
//! - It runs PageLamp's own path, not a copy of it: the case's course folders are written to
//!   disk and its deadlines served as a calendar feed on this computer, both are added and
//!   synced in a fresh data folder, and then the facade writes the answer with its gate, prompt,
//!   driver, checks, scheduler and store.
//! - What code can decide, code decides (`score`). Every fault says whose it is: the model's, or
//!   PageLamp's own, when it was wrong before any model saw it.
//! - The rest is asked of a judge (`judge`): yes/no questions from a fixed list, with the
//!   answer's own words as evidence, never of the model that wrote the answer. A judge counts
//!   only where it found the mistakes planted in answers whose verdicts are known.
//!
//! Layout: `case` (the cases and what is right for them), `setup` (a case as a data folder),
//! `text` (dates, names and quotes in an answer), `record` (what an answer and a verdict leave),
//! `stated` (the few sentences code may call wrong), `score`, `judge`, `run` (the answers, the
//! verdicts and the cost ceiling), `mock` (a rehearsal server) and `report`.

pub mod case;
pub mod judge;
pub mod mock;
pub mod record;
pub mod report;
pub mod run;
pub mod score;
pub mod setup;
pub mod stated;
pub mod text;

use pagelamp_core::ai::AiFeature;
use serde::{Deserialize, Serialize};

/// What is measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    Explanation,
    Plan,
    Note,
}

impl Feature {
    pub const ALL: [Feature; 3] = [Feature::Explanation, Feature::Plan, Feature::Note];

    /// Its name on the command line, in the records, and as the folder of its cases.
    pub fn as_str(self) -> &'static str {
        match self {
            Feature::Explanation => "explanation",
            Feature::Plan => "plan",
            Feature::Note => "note",
        }
    }

    pub fn parse(text: &str) -> Option<Feature> {
        Feature::ALL.into_iter().find(|f| f.as_str() == text)
    }

    pub fn title(self) -> &'static str {
        match self {
            Feature::Explanation => "weekly explanations",
            Feature::Plan => "study plans",
            Feature::Note => "weekly notes",
        }
    }

    pub(crate) fn ai_feature(self) -> AiFeature {
        match self {
            Feature::Explanation => AiFeature::WeeklyExplanation,
            Feature::Plan => AiFeature::StudyPlan,
            Feature::Note => AiFeature::WeeklyNote,
        }
    }
}
