//! What one reading leaves behind: one line of `runs.jsonl`. The report is made from these
//! lines and the truth files alone.

use chrono::NaiveDate;
use pagelamp_core::ai::Effort;
use pagelamp_core::calendar::CourseCalendar;
use pagelamp_core::calendar::assemble::{CalendarConflict, ProposedDate};
use pagelamp_core::calendar::extraction::CalendarExtraction;
use pagelamp_core::calendar::proof::NotShown;
use pagelamp_core::calendar::proposal::CalendarProposal;
use pagelamp_core::calendar::validate::DropCount;
use pagelamp_core::model::Timestamp;
use serde::{Deserialize, Serialize};

/// The "model" of PageLamp's own scan (no model), recorded for comparison.
pub const SCAN: &str = "scan";

/// One reading of one outline by one model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub outline: String,
    /// `Fixture::outline_hash` when it was read.
    pub outline_hash: String,
    /// The provider preset (`anthropic`, …), or `pagelamp` for the scan.
    pub preset: String,
    /// The model id asked for, or `SCAN`.
    pub model: String,
    /// The model id the provider says answered.
    pub model_reported: Option<String>,
    pub effort: Effort,
    /// A mock server answered, not a model.
    pub rehearsal: bool,
    /// 1-based.
    pub repeat: u32,
    pub started_at: Timestamp,
    /// The day the reading took as today.
    pub today: NaiveDate,
    pub prompt_version: u32,
    pub pagelamp_version: String,
    pub outcome: Outcome,
    /// Codes of what happened on the way: `json_fallback`, `repairing`.
    pub notices: Vec<String>,
    pub latency_ms: u64,
    pub proposal: Option<Proposal>,
    /// The model's answer, as PageLamp kept it (it keeps none of a failed reading).
    pub answer: Option<CalendarExtraction>,
    pub estimate: Option<Estimate>,
    pub usage: Option<UsageCounts>,
    /// What the recorded tokens cost; `None` when no tokens were recorded or no price is known.
    pub cost_micro_usd: Option<u64>,
    /// What the reading counts against the ceiling: its cost, and the most that each of
    /// `unrecorded_calls` can have cost.
    pub charged_micro_usd: u64,
    /// Calls of this reading that may have been billed without PageLamp recording their tokens:
    /// tries that broke off, and answers it threw away. (Records made before this was counted
    /// don't have it.)
    #[serde(default)]
    pub unrecorded_calls: u32,
}

/// How a reading ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    /// A proposal was stored.
    Proposal,
    /// The answer came, but held no first day of classes that PageLamp could check (also what a
    /// model that declined looks like: PageLamp doesn't keep why a model stopped).
    NoDates,
    /// The same, with every allowed output token used: the answer was cut off.
    CutOff,
    /// The answer wasn't in the asked-for format.
    BadFormat,
    /// PageLamp refused before sending anything.
    Blocked { code: String },
    /// The call failed.
    Error { code: String, message: String },
}

impl Outcome {
    /// A short code for counting.
    pub fn code(&self) -> String {
        match self {
            Outcome::Proposal => "proposal".into(),
            Outcome::NoDates => "no_dates".into(),
            Outcome::CutOff => "cut_off".into(),
            Outcome::BadFormat => "bad_format".into(),
            Outcome::Blocked { code } => format!("blocked:{code}"),
            Outcome::Error { code, .. } => format!("error:{code}"),
        }
    }

    /// The model answered, so the reading says something about it. A call that failed and an
    /// outline PageLamp didn't send are neither right nor wrong.
    pub fn is_answer(&self) -> bool {
        matches!(
            self,
            Outcome::Proposal | Outcome::NoDates | Outcome::CutOff | Outcome::BadFormat
        )
    }
}

/// The stored proposal, without what names this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub calendar: CourseCalendar,
    pub dates: Vec<ProposedDate>,
    pub conflicts: Vec<CalendarConflict>,
    /// Records of before it was listed have none.
    #[serde(default)]
    pub not_shown: Vec<NotShown>,
    pub dropped: Vec<DropCount>,
    pub low_quality: bool,
    pub passing: bool,
}

impl From<CalendarProposal> for Proposal {
    fn from(proposal: CalendarProposal) -> Proposal {
        let mut dates = proposal.dates;
        let mut conflicts = proposal.conflicts;
        let mut not_shown = proposal.not_shown;
        // A folder file's address is a path on this computer.
        let evidence = dates
            .iter_mut()
            .flat_map(|date| {
                date.evidence
                    .iter_mut()
                    .chain(date.alternatives.iter_mut().flat_map(|a| &mut a.evidence))
            })
            .chain(
                conflicts
                    .iter_mut()
                    .flat_map(|c| &mut c.options)
                    .flat_map(|o| &mut o.evidence),
            )
            .chain(not_shown.iter_mut().flat_map(|what| &mut what.evidence));
        for item in evidence {
            item.url = None;
        }
        Proposal {
            calendar: proposal.calendar,
            dates,
            conflicts,
            not_shown,
            dropped: proposal.dropped,
            low_quality: proposal.low_quality,
            passing: proposal.passing,
        }
    }
}

/// PageLamp's estimate before the reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Estimate {
    pub input_tokens: u64,
    /// The most the answer may take, thinking included.
    pub output_tokens: u64,
    /// An upper bound; `None` when no price is known.
    pub micro_usd: Option<u64>,
    pub priced_by: PricedBy,
}

/// Where a price came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PricedBy {
    /// The facade's own estimate.
    Pagelamp,
    /// PageLamp's price table, applied here: the facade has no price for a server on this
    /// computer (the rehearsal).
    Table,
    /// `--price`: the model isn't in PageLamp's table.
    CommandLine,
    Nothing,
}

/// The reading's line in PageLamp's usage ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageCounts {
    /// All input tokens, cached ones included.
    pub input_tokens: u64,
    /// All output tokens, thinking included.
    pub output_tokens: u64,
    pub reasoning_tokens: Option<u64>,
    /// What PageLamp's ledger says it cost (`None`: unpriced).
    pub micro_usd: Option<u64>,
}
