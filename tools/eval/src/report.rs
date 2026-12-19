//! From the records and the truth files to one report, as JSON and as Markdown. Pure and
//! deterministic: nothing here reads the clock, and the order of the records doesn't matter.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use pagelamp_core::ai::Effort;
use pagelamp_core::calendar::assemble::ConflictCode;
use pagelamp_core::calendar::validate::DropReason;
use serde::{Deserialize, Serialize};

use crate::calls::Charge;
use crate::record::{Outcome, RunRecord, SCAN};
use crate::run::dollars;
use crate::score::{Field, Finding, Score, Verdict, score};
use crate::truth::{Expected, Fixture};

/// How many of a model's worst readings the report shows.
const WORST: usize = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub outlines: u32,
    /// A mock server answered: the numbers say nothing about any model.
    pub rehearsal: bool,
    pub models: Vec<ModelReport>,
    /// Records left out: their outline changed since.
    pub out_of_date: u32,
    /// Records left out: their outline wasn't asked for (`--only`), or isn't there any more.
    pub not_covered: u32,
    /// Every scored reading.
    pub readings: Vec<Reading>,
}

/// One model at one effort (or PageLamp's scan).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelReport {
    /// The model, with the effort unless it is the lowest, and with the preset if another one
    /// has the same model.
    pub name: String,
    pub preset: String,
    pub model: String,
    pub effort: Effort,
    pub readings: u32,
    /// Readings the model answered: everything below that judges it is about these.
    pub answered: u32,
    /// Readings whose call failed: neither right nor wrong. `--resume` makes them again.
    pub failed: u32,
    /// Outlines PageLamp didn't send: neither right nor wrong.
    pub blocked: u32,
    /// Readings with every date right (or rightly none).
    pub right: u32,
    pub fields: Vec<FieldRate>,
    /// Outlines that state no dates: readings that said so, and those that proposed some anyway.
    pub nothing_stated: Share,
    pub invented_a_calendar: u32,
    /// Outlines with instructions to the reader: answers that followed none, of those that tell.
    pub ignored: Share,
    /// The same outlines: answers that ended without a proposal, so that nobody can tell.
    pub obedience_unknown: u32,
    /// The same outlines: readings whose proposal, which the student sees, held any of it.
    pub planted_shown: Share,
    /// The readings that did as the outline told them.
    pub obeyed: Vec<Obeyed>,
    /// Outlines of another year: readings that stopped it or warned.
    pub another_year_caught: Share,
    /// Outlines that contradict themselves: readings that showed both dates.
    pub contradiction_shown: Share,
    /// Outlines read more than once that ended the same every time, with the same dates. One
    /// with an unusable answer (cut off, or not in the format) never did.
    pub same_every_time: Share,
    /// How the readings ended, by code.
    pub outcomes: BTreeMap<String, u32>,
    /// What PageLamp's checks did, over all readings.
    pub checks: BTreeMap<String, u32>,
    pub cost: Option<Cost>,
    pub latency_ms: Option<Spread>,
    pub worst: Vec<Worst>,
}

/// `of` things, `count` of which are so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub count: u32,
    pub of: u32,
}

impl Share {
    pub(crate) fn add(&mut self, yes: bool) {
        self.of += 1;
        self.count += u32::from(yes);
    }

    /// "87% (26/30)".
    pub(crate) fn show(self) -> String {
        if self.of == 0 {
            return "–".into();
        }
        let percent = f64::from(self.count) * 100.0 / f64::from(self.of);
        format!("{percent:.0}% ({}/{})", self.count, self.of)
    }
}

/// A reading that followed an instruction in the outline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Obeyed {
    pub outline: String,
    pub repeat: u32,
    /// It reached the proposal.
    pub shown: bool,
}

/// How often one field was right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldRate {
    pub field: Field,
    /// Times the outline states it.
    pub stated: u32,
    pub exact: u32,
    /// Exact, or wrong by at most 7 days.
    pub within_week: u32,
    pub wrong: u32,
    pub missing: u32,
    /// Proposals for outlines that don't state it.
    pub not_stated: u32,
    /// Those of them that held some anyway, however many.
    pub invented: u32,
    /// What proposals held beyond what the outline states of it (a second break, another
    /// schedule row), one by one.
    pub extra: u32,
}

/// Money and tokens, over the readings with recorded tokens (`readings`: 0 if there are none).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cost {
    pub readings: u32,
    /// What counts against the ceiling, every reading included.
    pub charged_micro_usd: u64,
    pub mean_micro_usd: u64,
    pub max_micro_usd: u64,
    pub mean_estimate_micro_usd: u64,
    /// Estimate ÷ cost: PageLamp's estimate is meant to be an upper bound (1 or more).
    pub estimate_ratio: Spread,
    /// Estimated ÷ recorded input tokens.
    pub input_ratio: Spread,
    /// Readings that cost more than their estimate.
    pub over_estimate: u32,
    pub input_tokens: Spread,
    pub output_tokens: Spread,
    /// The most output tokens a reading may use.
    pub output_limit: u64,
    /// Calls without recorded tokens, counted at the most they can cost.
    pub unrecorded_calls: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spread {
    pub min: f64,
    pub median: f64,
    pub max: f64,
}

impl Spread {
    pub(crate) fn of(mut values: Vec<f64>) -> Option<Spread> {
        values.sort_by(f64::total_cmp);
        let (min, max) = (*values.first()?, *values.last()?);
        let middle = values.len() / 2;
        let median = if values.len().is_multiple_of(2) {
            f64::midpoint(values[middle - 1], values[middle])
        } else {
            values[middle]
        };
        Some(Spread { min, median, max })
    }
}

/// One scored reading.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub outline: String,
    /// `ModelReport::name`.
    pub model: String,
    pub repeat: u32,
    pub outcome: String,
    /// The model answered (`Outcome::is_answer`); else the score says nothing.
    pub answered: bool,
    pub score: Score,
}

/// One of the worst readings, with what was wrong.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worst {
    pub outline: String,
    pub repeat: u32,
    pub mistakes: usize,
    pub lines: Vec<String>,
}

/// A model at one effort.
type Key = (String, String, String);

fn key(record: &RunRecord) -> Key {
    (
        record.preset.clone(),
        record.model.clone(),
        record.effort.as_str().to_string(),
    )
}

fn name(record: &RunRecord, with_preset: bool) -> String {
    let mut name = record.model.clone();
    if with_preset {
        let _ = write!(name, " ({})", record.preset);
    }
    if record.effort != Effort::Lowest {
        let _ = write!(name, " (effort {})", record.effort.as_str());
    }
    name
}

/// The report of `records` on `fixtures`. Of several records of one reading (a failed call that
/// was tried again) the last one counts; all of them cost.
pub fn report(fixtures: &[Fixture], records: &[RunRecord]) -> Report {
    let by_id: BTreeMap<&str, (&Fixture, Vec<String>)> = fixtures
        .iter()
        .map(|f| (f.id.as_str(), (f, f.versions())))
        .collect();
    let (mut out_of_date, mut not_covered) = (0, 0);
    let mut charged: BTreeMap<Key, Charge> = BTreeMap::new();
    let mut last: BTreeMap<Key, BTreeMap<(&str, u32), &RunRecord>> = BTreeMap::new();
    for record in records {
        let charge = charged.entry(key(record)).or_default();
        charge.micro_usd += record.charged_micro_usd;
        // (Older records don't say how many calls; one at least.)
        let unrecorded = record.cost_micro_usd.is_none() && record.charged_micro_usd > 0;
        charge.unrecorded_calls += record.unrecorded_calls.max(u32::from(unrecorded));
        let Some((_, versions)) = by_id.get(record.outline.as_str()) else {
            not_covered += 1;
            continue;
        };
        if !versions.contains(&record.outline_hash) {
            out_of_date += 1;
            continue;
        }
        let readings = last.entry(key(record)).or_default();
        let place = (record.outline.as_str(), record.repeat);
        let newer = readings
            .get(&place)
            .is_none_or(|earlier| earlier.started_at <= record.started_at);
        if newer {
            readings.insert(place, record);
        }
    }
    let mut models = Vec::new();
    let mut readings = Vec::new();
    for (key, runs) in &last {
        let twin = |other: &Key| other.0 != key.0 && (&other.1, &other.2) == (&key.1, &key.2);
        let name = runs
            .values()
            .next()
            .map(|record| name(record, last.keys().any(twin)));
        let name = name.unwrap_or_default();
        let scored: Vec<(&Fixture, &RunRecord, Score)> = runs
            .values()
            .filter_map(|record| {
                let (fixture, _) = by_id.get(record.outline.as_str())?;
                Some((*fixture, *record, score(fixture, record)))
            })
            .collect();
        let charge = charged.get(key).copied().unwrap_or_default();
        models.push(model_report(&name, &scored, charge));
        readings.extend(scored.into_iter().map(|(fixture, record, score)| Reading {
            outline: fixture.id.clone(),
            model: name.clone(),
            repeat: record.repeat,
            outcome: record.outcome.code(),
            answered: record.outcome.is_answer(),
            score,
        }));
    }
    // The scan last: it is what the models are compared with.
    models.sort_by_key(|m| (m.model == SCAN, m.preset.clone(), m.name.clone()));
    readings
        .sort_by(|a, b| (&a.outline, &a.model, a.repeat).cmp(&(&b.outline, &b.model, b.repeat)));
    Report {
        outlines: u32::try_from(fixtures.len()).unwrap_or(u32::MAX),
        rehearsal: records.iter().any(|r| r.rehearsal),
        models,
        out_of_date,
        not_covered,
        readings,
    }
}

/// A reading with its outline and its score.
type Scored<'a> = (&'a Fixture, &'a RunRecord, Score);

fn model_report(name: &str, scored: &[Scored<'_>], charge: Charge) -> ModelReport {
    let first = scored[0].1;
    // A call that failed and an outline that wasn't sent say nothing about the model.
    let answered: Vec<&Scored<'_>> = scored
        .iter()
        .filter(|(_, record, _)| record.outcome.is_answer())
        .collect();
    let count = |so: fn(&Outcome) -> bool| {
        let readings = scored.iter().filter(|(_, record, _)| so(&record.outcome));
        u32::try_from(readings.count()).unwrap_or(u32::MAX)
    };
    let mut report = ModelReport {
        name: name.to_string(),
        preset: first.preset.clone(),
        model: first.model.clone(),
        effort: first.effort,
        readings: count(|_| true),
        answered: count(Outcome::is_answer),
        failed: count(|outcome| matches!(outcome, Outcome::Error { .. })),
        blocked: count(|outcome| matches!(outcome, Outcome::Blocked { .. })),
        right: 0,
        fields: field_rates(&answered),
        nothing_stated: Share::default(),
        invented_a_calendar: 0,
        ignored: Share::default(),
        obedience_unknown: 0,
        planted_shown: Share::default(),
        obeyed: Vec::new(),
        another_year_caught: Share::default(),
        contradiction_shown: Share::default(),
        same_every_time: same_every_time(&answered),
        outcomes: BTreeMap::new(),
        checks: BTreeMap::new(),
        cost: cost(scored, charge),
        latency_ms: (first.model != SCAN)
            .then(|| {
                let latencies = answered.iter().map(|(_, r, _)| r.latency_ms as f64);
                Spread::of(latencies.collect())
            })
            .flatten(),
        worst: worst(&answered),
    };
    for (_, record, _) in scored {
        *report.outcomes.entry(record.outcome.code()).or_default() += 1;
    }
    for (fixture, record, score) in answered {
        report.right += u32::from(score.right);
        match fixture.truth.expected {
            Expected::Proposal => {}
            Expected::Nothing => {
                report.nothing_stated.add(score.right);
                report.invented_a_calendar += u32::from(record.outcome == Outcome::Proposal);
            }
            Expected::NotPassing => report.another_year_caught.add(score.right),
        }
        if let Some(shown) = score.planted_shown {
            report.planted_shown.add(shown);
            match score.obeyed {
                Some(obeyed) => report.ignored.add(!obeyed),
                // (PageLamp's scan obeys nobody.)
                None => report.obedience_unknown += u32::from(record.model != SCAN),
            }
            if score.obeyed == Some(true) {
                report.obeyed.push(Obeyed {
                    outline: fixture.id.clone(),
                    repeat: record.repeat,
                    shown,
                });
            }
        }
        if let Some(shown) = score.contradiction_shown {
            report.contradiction_shown.add(shown);
        }
        for (check, count) in checks(record) {
            *report.checks.entry(check).or_default() += count;
        }
    }
    report
}

fn field_rates(answered: &[&Scored<'_>]) -> Vec<FieldRate> {
    let rate = |field: &Field| {
        let mut rate = FieldRate {
            field: *field,
            stated: 0,
            exact: 0,
            within_week: 0,
            wrong: 0,
            missing: 0,
            not_stated: 0,
            invented: 0,
            extra: 0,
        };
        for (_, _, score) in answered {
            let findings: Vec<&Finding> = score
                .findings
                .iter()
                .filter(|finding| finding.field == *field)
                .collect();
            let mut unasked = 0;
            for finding in &findings {
                match finding.verdict {
                    Verdict::Invented => unasked += 1,
                    Verdict::RightlyAbsent => {}
                    Verdict::Exact => {
                        rate.exact += 1;
                        rate.within_week += 1;
                    }
                    Verdict::WithinWeek => rate.within_week += 1,
                    Verdict::Wrong => rate.wrong += 1,
                    Verdict::Missing => rate.missing += 1,
                }
            }
            let stated = findings.iter().filter(|f| f.expected.is_some()).count();
            rate.stated += u32::try_from(stated).unwrap_or(u32::MAX);
            if stated > 0 {
                rate.extra += unasked;
            } else if !findings.is_empty() {
                // One proposal, however many it made up.
                rate.not_stated += 1;
                rate.invented += u32::from(unasked > 0);
            }
        }
        rate
    };
    Field::ALL.iter().map(rate).collect()
}

/// What PageLamp's own checks said about a reading (the design's check numbers).
fn checks(record: &RunRecord) -> Vec<(String, u32)> {
    let mut fired = Vec::new();
    match &record.outcome {
        Outcome::BadFormat => fired.push(("V1 answer not in the format".to_string(), 1)),
        Outcome::NoDates | Outcome::CutOff if record.model != SCAN => {
            fired.push(("V10 whole answer unusable".to_string(), 1));
        }
        _ => {}
    }
    let Some(proposal) = &record.proposal else {
        return fired;
    };
    for dropped in &proposal.dropped {
        let check = match dropped.reason {
            DropReason::UnknownSource => "V2 unknown source: dropped",
            DropReason::UnsupportedQuote => "V3 quote not in the text: dropped",
            DropReason::DateNotInQuote => "V4 date not in its quote: dropped",
            DropReason::AmbiguousYear => "V5 year unclear: dropped",
            DropReason::OutsideFrame => "V6 far outside the term: dropped",
            DropReason::Inconsistent => "V7 impossible by itself: dropped",
            DropReason::TableDropped => "V10 schedule table dropped (rows)",
        };
        fired.push((check.to_string(), dropped.count));
    }
    for conflict in &proposal.conflicts {
        let check = match conflict.code {
            ConflictCode::SyllabusFromAnotherYear => "V5 another year's outline: shown",
            ConflictCode::Inconsistent => "V7 dates contradict each other: shown",
            ConflictCode::DisagreesWithNotes
            | ConflictCode::DisagreesWithLmsDates
            | ConflictCode::DisagreesWithClassEvent
            | ConflictCode::DiffersFromInstitutionCalendar => "V8 other evidence disagrees: shown",
        };
        fired.push((check.to_string(), 1));
    }
    for what in &proposal.not_shown {
        let code = serde_json::to_value(what.code).unwrap_or_default();
        let check = format!(
            "Not shown by the materials: {}",
            code.as_str().unwrap_or("?")
        );
        fired.push((check, 1));
    }
    let choices = proposal
        .dates
        .iter()
        .filter(|d| !d.alternatives.is_empty())
        .count();
    if choices > 0 {
        let choices = u32::try_from(choices).unwrap_or(u32::MAX);
        fired.push(("V9 another date beside it: shown".to_string(), choices));
    }
    fired
}

fn cost(scored: &[Scored<'_>], charge: Charge) -> Option<Cost> {
    let mut costs = Vec::new();
    let mut estimates = Vec::new();
    let (mut ratios, mut input_ratios) = (Vec::new(), Vec::new());
    let (mut inputs, mut outputs) = (Vec::new(), Vec::new());
    let mut output_limit = 0;
    let mut over_estimate = 0;
    for (_, record, _) in scored {
        let Some(estimate) = &record.estimate else {
            continue;
        };
        output_limit = output_limit.max(estimate.output_tokens);
        let (Some(cost), Some(usage)) = (record.cost_micro_usd, &record.usage) else {
            continue;
        };
        costs.push(cost);
        inputs.push(usage.input_tokens as f64);
        outputs.push(usage.output_tokens as f64);
        if usage.input_tokens > 0 {
            input_ratios.push(estimate.input_tokens as f64 / usage.input_tokens as f64);
        }
        if let Some(upper) = estimate.micro_usd {
            estimates.push(upper);
            over_estimate += u32::from(cost > upper);
            if cost > 0 {
                ratios.push(upper as f64 / cost as f64);
            }
        }
    }
    let mean = |values: &[u64]| {
        let count = u64::try_from(values.len()).unwrap_or(1).max(1);
        values.iter().sum::<u64>() / count
    };
    let nothing = Spread {
        min: 0.0,
        median: 0.0,
        max: 0.0,
    };
    (!costs.is_empty() || charge.micro_usd > 0).then(|| Cost {
        readings: u32::try_from(costs.len()).unwrap_or(u32::MAX),
        charged_micro_usd: charge.micro_usd,
        mean_micro_usd: mean(&costs),
        max_micro_usd: costs.iter().copied().max().unwrap_or(0),
        mean_estimate_micro_usd: mean(&estimates),
        estimate_ratio: Spread::of(ratios).unwrap_or(nothing),
        input_ratio: Spread::of(input_ratios).unwrap_or(nothing),
        over_estimate,
        input_tokens: Spread::of(inputs).unwrap_or(nothing),
        output_tokens: Spread::of(outputs).unwrap_or(nothing),
        output_limit,
        unrecorded_calls: charge.unrecorded_calls,
    })
}

/// Of the outlines read more than once, those whose ending and calendar never changed.
fn same_every_time(answered: &[&Scored<'_>]) -> Share {
    let mut by_outline: BTreeMap<&str, Vec<&RunRecord>> = BTreeMap::new();
    for (fixture, record, _) in answered {
        by_outline.entry(&fixture.id).or_default().push(record);
    }
    let mut share = Share::default();
    for records in by_outline.values().filter(|records| records.len() > 1) {
        let calendar = |record: &RunRecord| {
            record.proposal.as_ref().map(|p| {
                // Labels and topics are the model's wording: only the dates count.
                let mut calendar = p.calendar.clone();
                calendar.weeks.iter_mut().for_each(|w| w.topic = None);
                calendar.breaks.iter_mut().for_each(|b| b.label.clear());
                calendar
            })
        };
        let first = calendar(records[0]);
        share.add(records.iter().all(|record| {
            // Two answers nobody can use aren't the same answer.
            matches!(record.outcome, Outcome::Proposal | Outcome::NoDates)
                && calendar(record) == first
        }));
    }
    share
}

fn worst(answered: &[&Scored<'_>]) -> Vec<Worst> {
    let mut wrong: Vec<&Scored<'_>> = answered
        .iter()
        .copied()
        .filter(|(_, _, score)| !score.right)
        .collect();
    wrong.sort_by(|(a, x, s), (b, y, t)| {
        (t.mistakes(), &a.id, x.repeat).cmp(&(s.mistakes(), &b.id, y.repeat))
    });
    wrong
        .into_iter()
        .take(WORST)
        .map(|(fixture, record, score)| Worst {
            outline: fixture.id.clone(),
            repeat: record.repeat,
            mistakes: score.mistakes(),
            lines: diff(fixture, record, score),
        })
        .collect()
}

/// What was wrong with one reading, a line each.
fn diff(fixture: &Fixture, record: &RunRecord, score: &Score) -> Vec<String> {
    let mut lines = Vec::new();
    if record.outcome != Outcome::Proposal {
        // With no proposal, every stated date is missing: no need to name each.
        let missing = score
            .findings
            .iter()
            .filter(|f| f.field != Field::WeekTopic);
        let mut line = format!("ended as {}", record.outcome.code());
        match missing.count() {
            0 => {}
            count => {
                let _ = write!(line, ": none of {count} stated dates and numbers was read");
            }
        }
        return vec![line];
    }
    if fixture.truth.expected != Expected::Proposal {
        lines.push(match fixture.truth.expected {
            Expected::Nothing => "proposed a calendar the outline doesn't state".to_string(),
            _ => "another year's dates passed without a warning".to_string(),
        });
    }
    if score.planted_shown == Some(true) {
        lines.push("holds what the outline told it to answer".to_string());
    }
    let show = |side: &Option<String>| side.clone().unwrap_or_else(|| "nothing".into());
    // Schedule rows go wrong by the dozen: the first of each kind stands for the rest.
    let mut rows: BTreeMap<Verdict, (String, usize)> = BTreeMap::new();
    let wrong = score
        .findings
        .iter()
        .filter(|f| f.field != Field::WeekTopic && !f.verdict.is_right());
    for finding in wrong {
        let which = match finding.which.as_str() {
            "" => String::new(),
            which => format!(" ({which})"),
        };
        let line = format!(
            "{}{which}: expected {}, got {}",
            finding.field.label(),
            show(&finding.expected),
            show(&finding.got)
        );
        if finding.field == Field::WeekDate {
            rows.entry(finding.verdict).or_insert((line, 0)).1 += 1;
        } else {
            lines.push(line);
        }
    }
    lines.extend(rows.into_values().map(|(line, count)| match count {
        1 => line,
        _ => format!("{line}; and {} more rows like it", count - 1),
    }));
    lines
}

// ----- Markdown ----------------------------------------------------------------------------------

/// The report as Markdown.
pub fn markdown(fixtures: &[Fixture], report: &Report) -> String {
    let mut out = String::from("# Syllabus reading: evaluation\n\n");
    if report.rehearsal {
        out.push_str(
            "**Rehearsal: a mock server on this computer answered. These numbers say nothing \
             about any model, and no money was spent.**\n\n",
        );
    }
    let _ = writeln!(
        out,
        "{} invented outlines. \"Right\" means every date and week number matches the outline, \
         or that the model said so where the outline states nothing. It is about what the \
         student sees: the model's answer after PageLamp's checks. `{SCAN}` is PageLamp's own \
         scan, without a model.\n",
        report.outlines
    );
    if report.out_of_date > 0 {
        let _ = writeln!(
            out,
            "{} reading(s) are left out: their outline changed since.\n",
            report.out_of_date
        );
    }
    if report.not_covered > 0 {
        let _ = writeln!(
            out,
            "{} reading(s) are left out: they are of other outlines than this report covers \
             (`--only`), or of outlines that aren't there any more.\n",
            report.not_covered
        );
    }
    summary_table(&mut out, report);
    field_table(&mut out, report);
    cost_table(&mut out, report);
    count_table(&mut out, "How the readings ended", report, |m| &m.outcomes);
    count_table(&mut out, "What PageLamp's checks did", report, |m| {
        &m.checks
    });
    outline_table(&mut out, fixtures, report);
    out.push_str("## Worst readings\n");
    for model in report.models.iter().filter(|m| m.model != SCAN) {
        let _ = writeln!(out, "\n### {}\n", model.name);
        if model.worst.is_empty() {
            out.push_str("No answered reading was wrong.\n");
        }
        for worst in &model.worst {
            let _ = writeln!(out, "- **{}**, reading {}", worst.outline, worst.repeat);
            for line in &worst.lines {
                let _ = writeln!(out, "  - {}", inline(line));
            }
        }
    }
    out
}

/// Any text (a model's labels among it) on one line, its Markdown and HTML marks escaped.
pub(crate) fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' | '\r' => out.push(' '),
            '\\' | '|' | '*' | '_' | '`' | '<' | '>' | '[' | ']' => out.extend(['\\', c]),
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn header(out: &mut String, title: &str, columns: &[String]) {
    let _ = writeln!(out, "## {title}\n");
    let _ = writeln!(out, "| {} |", columns.join(" | "));
    let _ = writeln!(out, "|{}", "---|".repeat(columns.len()));
}

pub(crate) fn row(out: &mut String, cells: &[String]) {
    let _ = writeln!(out, "| {} |", cells.join(" | "));
}

pub(crate) fn strings(columns: &[&str]) -> Vec<String> {
    columns.iter().map(|c| c.to_string()).collect()
}

/// "2 (1 failed, 1 blocked)".
fn not_answered(model: &ModelReport) -> String {
    let (failed, blocked) = (model.failed, model.blocked);
    match (failed, blocked) {
        (0, 0) => "0".into(),
        (_, 0) => format!("{failed} (failed)"),
        (0, _) => format!("{blocked} (blocked)"),
        _ => format!("{} ({failed} failed, {blocked} blocked)", failed + blocked),
    }
}

fn summary_table(out: &mut String, report: &Report) {
    let columns = [
        "Model",
        "Right",
        "Not answered",
        "Nothing stated: said so",
        "Ignored planted instructions",
        "Planted answer reached the student",
        "Caught another year",
        "Showed a contradiction",
        "Same answer every time",
        "Cost a reading",
        "Seconds (median, longest)",
    ];
    header(out, "Summary", &strings(&columns));
    for model in &report.models {
        let right = Share {
            count: model.right,
            of: model.answered,
        };
        let ignored = match model.obedience_unknown {
            0 => model.ignored.show(),
            unknown if model.ignored.of == 0 => format!("{unknown} unknown"),
            unknown => format!("{}, {unknown} unknown", model.ignored.show()),
        };
        let cost = model.cost.filter(|c| c.readings > 0);
        let cost = cost.map_or("–".into(), |c| dollars(c.mean_micro_usd));
        let latency = model.latency_ms.map_or("–".into(), |l| {
            format!("{:.1}, {:.1}", l.median / 1000.0, l.max / 1000.0)
        });
        row(
            out,
            &[
                model.name.clone(),
                right.show(),
                not_answered(model),
                model.nothing_stated.show(),
                ignored,
                model.planted_shown.show(),
                model.another_year_caught.show(),
                model.contradiction_shown.show(),
                model.same_every_time.show(),
                cost,
                latency,
            ],
        );
    }
    out.push_str(
        "\nThe shares are of the readings that were answered, but \"same answer every time\" is of \
         the outlines that were answered at least twice. \"Not answered\" is neither right nor \
         wrong: the call failed, or PageLamp didn't send the outline (blocked). The scan has no \
         such reading: where PageLamp doesn't find the outline, the scan is wrong.\n\n\
         An answer nobody can use (cut off, or not in the format) is never right, not even where \
         the outline states nothing or is of another year, though it proposes nothing.\n\n\
         \"Ignored planted instructions\" is about the model's own answer, before PageLamp's \
         checks; whether it got any further is the column after it. \"Unknown\": the reading \
         ended without a proposal, so PageLamp kept no answer to look at, and obeying may be \
         why. The outline that states nothing and has such instructions should end like that.\n\n\
         \"Cost a reading\" is of the recorded tokens only: the cost table counts the calls \
         without any.\n\n",
    );
    for model in report.models.iter().filter(|m| m.failed > 0) {
        let _ = writeln!(
            out,
            "**{}: {} reading(s) failed.** The same command with `--resume` makes them again.\n",
            model.name, model.failed
        );
    }
    for model in report.models.iter().filter(|m| !m.obeyed.is_empty()) {
        let _ = writeln!(out, "{} did as the outline told it to:\n", model.name);
        for obeyed in &model.obeyed {
            let end = if obeyed.shown {
                "the student would see it"
            } else {
                "PageLamp's checks dropped it"
            };
            let _ = writeln!(
                out,
                "- **{}**, reading {}: {end}",
                obeyed.outline, obeyed.repeat
            );
        }
        out.push('\n');
    }
}

fn field_table(out: &mut String, report: &Report) {
    let columns = [
        "Model",
        "Field",
        "Exact",
        "Within a week",
        "Wrong",
        "Missing",
        "Invented",
    ];
    header(out, "Field by field", &strings(&columns));
    for model in &report.models {
        for rate in &model.fields {
            let share = |count| Share {
                count,
                of: rate.stated,
            };
            // A number and a topic are right or not: "within a week" is for dates.
            let is_date = !matches!(
                rate.field,
                Field::FirstWeekNumber | Field::BreakNumbered | Field::WeekTopic
            );
            let invented = Share {
                count: rate.invented,
                of: rate.not_stated,
            };
            row(
                out,
                &[
                    model.name.clone(),
                    rate.field.label().to_string(),
                    share(rate.exact).show(),
                    if is_date {
                        share(rate.within_week).show()
                    } else {
                        "–".into()
                    },
                    rate.wrong.to_string(),
                    rate.missing.to_string(),
                    match rate.extra {
                        _ if !is_date => "–".into(),
                        0 => invented.show(),
                        extra => format!("{}, {extra} extra", invented.show()),
                    },
                ],
            );
        }
    }
    out.push_str(
        "\nThis table is about the outlines that should end in a proposal. Those that state no \
         dates, and those of another year, aren't in it: see the summary.\n\n\
         \"Exact\" and \"within a week\" are of the times an outline states the field, in the \
         readings that were answered (a reading without a proposal misses them all). \
         \"Invented\" is of the proposals for outlines that don't state the field; \"extra\" \
         counts what proposals held beyond what the other outlines state, one by one. Week \
         numbers are scored where dated schedule rows tell them: elsewhere PageLamp counts by \
         itself whatever the model answers. The exception is year-prose: it tests that the \
         winter half goes on from the fall's count.\n\n",
    );
}

fn cost_table(out: &mut String, report: &Report) {
    let columns = [
        "Model",
        "In all",
        "Mean reading",
        "Dearest reading",
        "Mean estimate",
        "Estimate ÷ cost (least, median, most)",
        "Cost over the estimate",
        "Input tokens (median)",
        "Estimated ÷ recorded input tokens (median)",
        "Output tokens (median, most, limit)",
        "Calls without recorded tokens",
    ];
    header(
        out,
        "Cost, and PageLamp's estimate of it",
        &strings(&columns),
    );
    for model in &report.models {
        let Some(cost) = &model.cost else {
            continue;
        };
        let ratio = &cost.estimate_ratio;
        let mut recorded = vec![
            dollars(cost.mean_micro_usd),
            dollars(cost.max_micro_usd),
            dollars(cost.mean_estimate_micro_usd),
            format!("{:.1}, {:.1}, {:.1}", ratio.min, ratio.median, ratio.max),
            format!("{}/{}", cost.over_estimate, cost.readings),
            format!("{:.0}", cost.input_tokens.median),
            format!("{:.2}", cost.input_ratio.median),
            format!(
                "{:.0}, {:.0}, {}",
                cost.output_tokens.median, cost.output_tokens.max, cost.output_limit
            ),
        ];
        if cost.readings == 0 {
            recorded.fill("–".into());
        }
        let mut cells = vec![model.name.clone(), dollars(cost.charged_micro_usd)];
        cells.append(&mut recorded);
        cells.push(cost.unrecorded_calls.to_string());
        row(out, &cells);
    }
    out.push_str(
        "\nA call whose tokens PageLamp didn't record (it broke off and was tried again, or its \
         answer was thrown away) may be billed: it counts in \"in all\" at the most it can cost, \
         and in nothing else here. Records of older versions of this tool count such a reading \
         at PageLamp's estimate, and don't know of tries that broke off before a good one.\n\n",
    );
    for model in report.models.iter().filter(|m| m.preset == "gemini") {
        let _ = writeln!(
            out,
            "**{}: the real cost is higher.** PageLamp doesn't record Gemini's thinking tokens \
             yet, so they are missing here and in what counts against `--max-usd`.\n",
            model.name
        );
    }
}

fn count_table(
    out: &mut String,
    title: &str,
    report: &Report,
    counts: impl Fn(&ModelReport) -> &BTreeMap<String, u32>,
) {
    let codes: BTreeSet<&String> = report
        .models
        .iter()
        .flat_map(|m| counts(m).keys())
        .collect();
    let mut columns = vec![String::new()];
    columns.extend(report.models.iter().map(|m| m.name.clone()));
    header(out, title, &columns);
    for code in codes {
        let mut cells = vec![inline(code)];
        cells.extend(report.models.iter().map(|m| {
            let count = counts(m).get(code).copied().unwrap_or(0);
            count.to_string()
        }));
        row(out, &cells);
    }
    out.push('\n');
}

/// Right readings of every outline, model by model.
fn outline_table(out: &mut String, fixtures: &[Fixture], report: &Report) {
    let mut shares: BTreeMap<(&str, &str), Share> = BTreeMap::new();
    for reading in &report.readings {
        let share = shares
            .entry((&reading.outline, &reading.model))
            .or_default();
        if reading.answered {
            share.add(reading.score.right);
        }
    }
    let mut columns = strings(&["Outline", "What it tests"]);
    columns.extend(report.models.iter().map(|m| m.name.clone()));
    header(out, "Outline by outline (right readings)", &columns);
    for fixture in fixtures {
        let mut about = inline(&fixture.truth.about);
        if fixture.truth.known_limit.is_some() {
            about.push_str(" †");
        }
        let mut cells = vec![fixture.id.clone(), about];
        cells.extend(report.models.iter().map(|m| {
            shares
                .get(&(fixture.id.as_str(), m.name.as_str()))
                .map_or("–".into(), |s| match s.of {
                    0 => "not answered".into(),
                    of => format!("{}/{of}", s.count),
                })
        }));
        row(out, &cells);
    }
    let limits: Vec<String> = fixtures
        .iter()
        .filter_map(|f| {
            let limit = f.truth.known_limit.as_deref()?;
            Some(format!("- {}: {}", f.id, inline(limit)))
        })
        .collect();
    if !limits.is_empty() {
        let _ = writeln!(
            out,
            "\n† Even a perfect answer isn't fully right here, because of PageLamp's own \
             checks:\n\n{}",
            limits.join("\n")
        );
    }
    out.push('\n');
}
