//! From the records, the cases and the known answers to one report, as JSON and as Markdown.
//! Pure and deterministic: nothing here reads the clock, and the order of the records doesn't
//! matter.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use pagelamp_core::ai::Effort;
use serde::{Deserialize, Serialize};

use super::Feature;
use super::case::Case;
use super::judge::{self, KnownAnswer};
use super::record::{About, AnswerRecord, JUDGED, Outcome, VerdictRecord};
use super::run::latest;
use super::score::{By, Fault, Finder, Score, Verdict, Weight, pagelamp_faults, score};
use crate::report::{Share, Spread, header, inline, row, strings};
use crate::run::dollars;

/// How many of a model's wrong answers the report shows in full, for each feature.
const WORST: usize = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// A mock server answered: the numbers say nothing about any model.
    pub rehearsal: bool,
    /// How many cases of each feature are covered.
    pub cases: BTreeMap<Feature, u32>,
    pub models: Vec<ModelReport>,
    /// The judges as they were named, the one that decides first. The report is made again in the
    /// same order.
    #[serde(default)]
    pub judge_order: Vec<String>,
    pub judges: Vec<JudgeReport>,
    /// How the other judges differ from the one whose word counted.
    pub others: Vec<OtherJudge>,
    /// What PageLamp itself did wrong, whatever the model answered.
    pub pagelamp: Vec<OwnFault>,
    /// Records left out: their case changed since, or isn't asked for.
    pub out_of_date: u32,
    pub not_covered: u32,
    /// Verdicts left out because they are on other words than today's: an answer, its case, a known
    /// answer or a question changed since, and no later one replaces them.
    pub outdated_verdicts: u32,
    /// How many of each model's answers are to which version of PageLamp's prompts.
    pub prompt_versions: BTreeMap<String, BTreeMap<u32, u32>>,
    /// Cases whose answers here are to prompts in different words: they don't compare models.
    pub mixed_prompts: BTreeSet<String>,
    /// Everything that counts against the ceiling, by what it was spent on.
    pub charged_micro_usd: BTreeMap<String, u64>,
    pub answers: Vec<Scored>,
}

impl Report {
    /// Whether its answers are to different prompts, so that its rows can't be compared.
    pub fn mixes_prompts(&self) -> bool {
        let versions = self.prompt_versions.values();
        let versions: BTreeSet<u32> = versions.flat_map(|v| v.keys().copied()).collect();
        versions.len() > 1 || !self.mixed_prompts.is_empty()
    }

    /// The judges that decide though nobody said which of several is the first: they began first.
    pub fn guessed(&self) -> Vec<&JudgeReport> {
        let has_second = |feature| {
            let mut judges = self.judges.iter();
            judges.any(|judge| judge.feature == feature && judge.place > Some(1))
        };
        let first = self.judges.iter().filter(|judge| judge.place == Some(1));
        first
            .filter(|judge| has_second(judge.feature) && !self.judge_order.contains(&judge.judge))
            .collect()
    }
}

/// One model at one effort, for one feature.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelReport {
    pub feature: Feature,
    /// The model, with its effort unless that is the lowest, and its preset unless it is the only
    /// one.
    pub name: String,
    pub answers: u32,
    pub right: u32,
    pub wrong: u32,
    /// Code found nothing wrong, and no judge that counts decided the rest.
    pub undecided: u32,
    pub not_answered: u32,
    /// Of those, calls that failed: `--resume` makes them again.
    pub failed: u32,
    /// PageLamp sent nothing: no answer of the model's.
    pub not_sent: u32,
    /// How the runs without an answer ended, by code.
    pub endings: BTreeMap<String, u32>,
    /// What made answers wrong, by who found it. An answer can be in both.
    pub code: Against,
    pub judge: Against,
    /// Answers by the judge whose word counted.
    pub judged_by: BTreeMap<String, u32>,
    /// Answers that stay open because their judge gave no verdict. Another one's doesn't count
    /// instead: all models are measured by the same judge.
    pub without_verdict: u32,
    /// Answers with a smaller fault of the model's, by what was checked.
    pub untidy_by_check: BTreeMap<String, u32>,
    /// Answers with something of the model's that is worth a look.
    pub notices_by_check: BTreeMap<String, u32>,
    /// Explanations: those that only repeat their materials, of those a judge looked at for it.
    pub only_repeats: Share,
    /// Explanations: percent of an answer that stands in its materials word for word.
    pub copied: Option<Spread>,
    /// Cases asked more than once that ended the same every time (right, wrong, …).
    pub same_every_time: Share,
    /// Questions on which the words in an answer and the judge say different things.
    pub disagreements: u32,
    pub cost_micro_usd: Option<Spread>,
    pub charged_micro_usd: u64,
    /// Runs that cost more than PageLamp's estimate.
    pub over_estimate: u32,
    pub output_tokens: Option<Spread>,
    pub seconds: Option<Spread>,
}

/// Wrong answers in which one of the two, code or a judge, found something.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Against {
    pub answers: u32,
    /// Those in which only it did: without it they wouldn't be wrong.
    pub alone: u32,
    /// Answers by what was checked.
    pub by_check: BTreeMap<String, u32>,
}

/// One judge, and whether its word counts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JudgeReport {
    pub judge: String,
    pub feature: Feature,
    pub counts: bool,
    /// Its place among those whose word counts for the feature. The first decides.
    pub place: Option<u32>,
    /// Planted mistakes it found.
    pub found: Share,
    /// Good answers it left alone.
    pub left_alone: Share,
    pub missed: Vec<String>,
    /// Good answers in which it found something untidy.
    pub untidy: Vec<String>,
    /// Answers it looked at, and those it found something wrong in.
    pub judged: u32,
    pub condemned: Share,
    /// Calls that brought no verdict.
    pub no_verdict: u32,
    /// Replies without the words that show them.
    pub void: Share,
    pub cost_micro_usd: Option<Spread>,
}

/// What a judge says of answers that another one decided: how far two of them differ.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OtherJudge {
    pub judge: String,
    pub feature: Feature,
    /// Answers that would end the same (right, wrong, …) with its word instead.
    pub same_end: Share,
    /// Findings by what was checked: by both, by the judge that decided alone, by this one alone.
    pub by_check: BTreeMap<String, [u32; 3]>,
}

/// Something PageLamp itself did wrong.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OwnFault {
    pub feature: Feature,
    pub case: String,
    pub check: String,
    /// `Notice`: it may be as it should be.
    pub weight: Weight,
    pub detail: String,
}

/// One scored answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scored {
    pub feature: Feature,
    pub case: String,
    pub model: String,
    pub repeat: u32,
    pub outcome: String,
    /// The tokens of the model's calls for it, thinking included, and the most PageLamp lets one
    /// have.
    pub output_tokens: Option<u64>,
    pub output_limit: Option<u64>,
    /// Who judged it, if that judge counts.
    pub judge: Option<String>,
    /// Whose word it waits for, if that judge gave none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<String>,
    pub score: Score,
    /// Where another judge says something else: the judge, and what.
    pub differs: Vec<String>,
    /// The answer as the student saw it.
    pub shown: Option<String>,
}

/// `order`: the judges, the one that decides first. Those it doesn't name follow in the order in
/// which they began.
pub fn report(
    cases: &[Case],
    known: &[KnownAnswer],
    answers: &[AnswerRecord],
    verdicts: &[VerdictRecord],
    order: &[String],
) -> Report {
    let mut records: Vec<&AnswerRecord> = answers.iter().collect();
    records.sort_by_key(|r| (r.key(), r.started_at));
    let mut verdicts: Vec<&VerdictRecord> = verdicts.iter().collect();
    verdicts.sort_by_key(|v| (&v.preset, &v.judge, v.started_at));

    let mut charged: BTreeMap<String, u64> = BTreeMap::new();
    for record in &records {
        *charged.entry("answers".into()).or_default() += record.charged_micro_usd;
    }
    for verdict in &verdicts {
        let on = match verdict.about {
            About::Known { .. } => "the check of the judges",
            About::Answer { .. } => "verdicts",
        };
        *charged.entry(on.into()).or_default() += verdict.charged_micro_usd;
    }

    let case_of = |record: &AnswerRecord| {
        let mut cases = cases.iter();
        cases.find(|c| (c.feature, c.id.as_str()) == (record.feature, record.case.as_str()))
    };
    let (mut out_of_date, mut not_covered) = (0, 0);
    records.retain(|record| match case_of(record) {
        None => {
            not_covered += 1;
            false
        }
        Some(case) if case.hash() != record.case_hash => {
            out_of_date += 1;
            false
        }
        Some(_) => true,
    });

    // Whose word counts, for which feature.
    let checks: BTreeMap<(&str, &str), BTreeMap<Feature, judge::Check>> = verdicts
        .iter()
        .map(|v| (v.preset.as_str(), v.judge.as_str()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|judge| (judge, judge::check(judge, known, &verdicts)))
        .collect();
    let is_by = |verdict: &VerdictRecord, (preset, judge): (&str, &str)| {
        (verdict.preset.as_str(), verdict.judge.as_str()) == (preset, judge)
    };
    let mut ranked: Vec<(&str, &str)> = checks.keys().copied().collect();
    ranked.sort_by_key(|&by| {
        let named = order.iter().position(|judge| judge == by.1);
        let own = verdicts.iter().filter(|verdict| is_by(verdict, by));
        let began = own.map(|verdict| verdict.started_at).min();
        (named.unwrap_or(order.len()), began, by.1, by.0)
    });
    // Those that count for a feature, the one that decides first.
    let counting = |feature: Feature| -> Vec<(&str, &str)> {
        let mut all = ranked.clone();
        all.retain(|by| checks[by].get(&feature).is_some_and(judge::Check::passes));
        all
    };

    let presets: BTreeSet<&str> = records.iter().map(|r| r.preset.as_str()).collect();
    let name = |record: &AnswerRecord| {
        let mut name = record.model.clone();
        if presets.len() > 1 {
            let _ = write!(name, " ({})", record.preset);
        }
        if record.effort != Effort::Lowest {
            let _ = write!(name, ", {} effort", record.effort.as_str());
        }
        name
    };

    let mut charged_to: BTreeMap<(Feature, String), u64> = BTreeMap::new();
    for record in &records {
        *charged_to
            .entry((record.feature, name(record)))
            .or_default() += record.charged_micro_usd;
    }
    let mut prompt_versions: BTreeMap<String, BTreeMap<u32, u32>> = BTreeMap::new();
    let mut prompts: BTreeMap<String, BTreeSet<(u32, String)>> = BTreeMap::new();
    let mut scored = Vec::new();
    let mut own: BTreeSet<OwnFault> = BTreeSet::new();
    let mut groups: BTreeMap<(Feature, String), Vec<(&AnswerRecord, Scored)>> = BTreeMap::new();
    let mut others: BTreeMap<(String, Feature), OtherJudge> = BTreeMap::new();
    let mut condemned: BTreeMap<(String, Feature), Share> = BTreeMap::new();
    // What a judge is asked today, and about what.
    let on_known = known.iter();
    let mut now: Vec<(About, String)> = on_known
        .map(|known| (known.about(), judge::asked(&known.on, known.text())))
        .collect();
    for record in latest(records.iter().copied()) {
        let case = case_of(record).expect("the others are left out");
        let version = record.prompt_version;
        let versions = prompt_versions.entry(name(record)).or_default();
        *versions.entry(version).or_default() += 1;
        let prompt = (version, record.facts.prompt_shape());
        prompts.entry(case.name()).or_default().insert(prompt);
        let (about, asked) = (About::answer(record), judge::asked_about(case, record));
        now.push((about.clone(), asked.clone()));
        let last_word = |by: (&str, &str)| {
            let own = verdicts.iter().filter(|verdict| is_by(verdict, by));
            own.copied()
                .rfind(|v| v.about == about && v.asked == asked && v.outcome == JUDGED)
        };
        // The judges that may have a word on it. The first decides, and where it gave no verdict,
        // nobody does.
        let judges = counting(case.feature).into_iter();
        let mut judges = judges.filter(|by| !judge::same_model(by.1, &record.model));
        let decides = judges.next();
        let verdict = decides.and_then(last_word);
        let score = score(case, record, verdict.map(|v| v.replies.as_slice()));
        let mut differs = Vec::new();
        if let Some(verdict) = verdict {
            let name = (verdict.judge.clone(), case.feature);
            let wrong = found_by(&score, Finder::Judge);
            condemned.entry(name).or_default().add(wrong);
        }
        for other in judges.filter_map(last_word) {
            let says = self::score(case, record, Some(&other.replies));
            let name = (other.judge.clone(), case.feature);
            let wrong = found_by(&says, Finder::Judge);
            condemned.entry(name.clone()).or_default().add(wrong);
            if verdict.is_none() {
                continue;
            }
            let all = others.entry(name).or_insert_with(|| OtherJudge {
                judge: other.judge.clone(),
                feature: case.feature,
                same_end: Share::default(),
                by_check: BTreeMap::new(),
            });
            all.same_end.add(says.verdict == score.verdict);
            let (first, second) = (judged(&score), judged(&says));
            let questions: BTreeSet<&str> = first.keys().chain(second.keys()).copied().collect();
            for question in questions {
                let (which, word, fault) = match (first.get(question), second.get(question)) {
                    (Some(_), Some(fault)) => (0, "finds", fault),
                    (Some(fault), None) => (1, "doesn't find", fault),
                    (None, Some(fault)) => (2, "finds", fault),
                    (None, None) => continue,
                };
                let (check, detail) = (&fault.check, &fault.detail);
                all.by_check.entry(check.clone()).or_default()[which] += 1;
                if which > 0 {
                    differs.push(format!("{} {word} {check}: {detail}", other.judge));
                }
            }
        }
        let in_the_answer = score.faults.iter().filter(|f| f.by == By::PageLamp);
        for fault in pagelamp_faults(case, record).iter().chain(in_the_answer) {
            own.insert(OwnFault {
                feature: case.feature,
                case: case.id.clone(),
                check: fault.check.clone(),
                weight: fault.weight,
                detail: fault.detail.clone(),
            });
        }
        let one = Scored {
            feature: case.feature,
            case: case.id.clone(),
            model: name(record),
            repeat: record.repeat,
            outcome: record.outcome.code(),
            output_tokens: record.usage.map(|usage| usage.output_tokens),
            output_limit: record.estimate.map(|estimate| estimate.output_tokens),
            judge: verdict.map(|v| v.judge.clone()),
            waits_for: decides
                .filter(|_| verdict.is_none() && record.answer.is_some())
                .map(|(_, judge)| judge.to_string()),
            score,
            differs,
            shown: record.answer.as_ref().map(|a| a.show(record.facts.today)),
        };
        let group = groups.entry((case.feature, one.model.clone())).or_default();
        group.push((record, one.clone()));
        scored.push(one);
    }
    let mut by_feature = BTreeMap::new();
    for case in cases {
        *by_feature.entry(case.feature).or_default() += 1;
    }
    Report {
        rehearsal: answers.iter().any(|r| r.rehearsal),
        cases: by_feature,
        models: groups
            .iter()
            .map(|(key, answers)| model_report(key, answers, charged_to[key]))
            .collect(),
        judge_order: order.to_vec(),
        judges: checks
            .iter()
            .flat_map(|(judge, checks)| checks.iter().map(move |(f, c)| (judge, *f, c)))
            .filter_map(|(judge, feature, check)| {
                let condemned = condemned.get(&(judge.1.to_string(), feature));
                let condemned = condemned.copied().unwrap_or_default();
                let place = counting(feature).iter().position(|by| by == judge);
                let place = place.and_then(|place| u32::try_from(place + 1).ok());
                judge_report(*judge, feature, check, &verdicts, (condemned, place))
            })
            .collect(),
        others: others.into_values().collect(),
        pagelamp: own.into_iter().collect(),
        out_of_date,
        not_covered,
        outdated_verdicts: u32::try_from(judge::outdated(&verdicts, &now)).unwrap_or(u32::MAX),
        prompt_versions,
        mixed_prompts: prompts
            .into_iter()
            .filter(|(_, prompts)| prompts.len() > 1)
            .map(|(case, _)| case)
            .collect(),
        charged_micro_usd: charged,
        answers: scored,
    }
}

/// Whether `finder` found something in an answer that makes it wrong.
fn found_by(score: &Score, finder: Finder) -> bool {
    let mut faults = score.faults.iter();
    faults.any(|f| (f.by, f.weight, f.found_by) == (By::Model, Weight::Wrong, finder))
}

/// What a judge found, by its questions: two points that are missing are two findings, though both
/// are called "a key point".
fn judged(score: &Score) -> BTreeMap<&str, &Fault> {
    let faults = score.faults.iter();
    faults
        .filter_map(|fault| Some((fault.question.as_deref()?, fault)))
        .collect()
}

fn model_report(
    (feature, name): &(Feature, String),
    answers: &[(&AnswerRecord, Scored)],
    charged_micro_usd: u64,
) -> ModelReport {
    let count = |verdict: Verdict| {
        let many = answers
            .iter()
            .filter(|(_, one)| one.score.verdict == verdict);
        u32::try_from(many.count()).unwrap_or(u32::MAX)
    };
    let mut endings = BTreeMap::new();
    let (mut code, mut judge) = (Against::default(), Against::default());
    let (mut untidy_by_check, mut notices_by_check) = (BTreeMap::new(), BTreeMap::new());
    let (mut judged_by, mut without_verdict) = (BTreeMap::new(), 0);
    let mut only_repeats = Share::default();
    let mut by_case: BTreeMap<&str, Vec<Verdict>> = BTreeMap::new();
    let mut disagreements = 0;
    for (record, one) in answers {
        if record.answer.is_none() {
            *endings.entry(record.outcome.code()).or_default() += 1;
        }
        // An answer with three wrong days has one kind of fault.
        let kinds: BTreeSet<(Weight, Finder, &str)> = one
            .score
            .faults
            .iter()
            .filter(|fault| fault.by == By::Model)
            .map(|fault| (fault.weight, fault.found_by, fault.check.as_str()))
            .collect();
        for (weight, finder, check) in kinds {
            let by_check = match (weight, finder) {
                (Weight::Wrong, Finder::Code) => &mut code.by_check,
                (Weight::Wrong, Finder::Judge) => &mut judge.by_check,
                (Weight::Untidy, _) => &mut untidy_by_check,
                (Weight::Notice, _) => &mut notices_by_check,
            };
            *by_check.entry(check.to_string()).or_default() += 1;
        }
        let by = [Finder::Code, Finder::Judge].map(|finder| found_by(&one.score, finder));
        for (against, own, other) in [(&mut code, by[0], by[1]), (&mut judge, by[1], by[0])] {
            against.answers += u32::from(own);
            against.alone += u32::from(own && !other);
        }
        if let Some(judge) = &one.judge {
            *judged_by.entry(judge.clone()).or_default() += 1;
        }
        without_verdict += u32::from(one.waits_for.is_some());
        if let Some(adds) = one.score.adds {
            only_repeats.add(!adds);
        }
        by_case
            .entry(&one.case)
            .or_default()
            .push(one.score.verdict);
        disagreements += one.score.disagreements;
    }
    let mut same_every_time = Share::default();
    for verdicts in by_case.values().filter(|verdicts| verdicts.len() > 1) {
        same_every_time.add(verdicts.iter().all(|v| *v == verdicts[0]));
    }
    let sent = || {
        let all = answers.iter().map(|(record, _)| record);
        all.filter(|r| !matches!(r.outcome, Outcome::Blocked { .. }))
    };
    let over = |record: &&&AnswerRecord| {
        let upper = record.estimate.and_then(|estimate| estimate.micro_usd);
        record
            .cost_micro_usd
            .zip(upper)
            .is_some_and(|(cost, upper)| cost > upper)
    };
    ModelReport {
        feature: *feature,
        name: name.clone(),
        answers: u32::try_from(answers.len()).unwrap_or(u32::MAX),
        right: count(Verdict::Right),
        wrong: count(Verdict::Wrong),
        undecided: count(Verdict::Undecided),
        not_answered: count(Verdict::NotAnswered),
        failed: u32::try_from(
            answers
                .iter()
                .filter(|(record, _)| matches!(record.outcome, Outcome::Error { .. }))
                .count(),
        )
        .unwrap_or(u32::MAX),
        not_sent: count(Verdict::NotSent),
        endings,
        code,
        judge,
        judged_by,
        without_verdict,
        untidy_by_check,
        notices_by_check,
        only_repeats,
        copied: Spread::of(
            answers
                .iter()
                .filter_map(|(_, one)| Some(f64::from(one.score.copied?)))
                .collect(),
        ),
        same_every_time,
        disagreements,
        cost_micro_usd: Spread::of(
            sent()
                .filter_map(|r| Some(r.cost_micro_usd? as f64))
                .collect(),
        ),
        charged_micro_usd,
        over_estimate: u32::try_from(sent().filter(over).count()).unwrap_or(u32::MAX),
        output_tokens: Spread::of(
            sent()
                .filter_map(|r| Some(r.usage?.output_tokens as f64))
                .collect(),
        ),
        seconds: Spread::of(sent().map(|r| r.latency_ms as f64 / 1000.0).collect()),
    }
}

/// `None` for a judge that was never asked about the feature.
fn judge_report(
    (preset, judge): (&str, &str),
    feature: Feature,
    check: &judge::Check,
    verdicts: &[&VerdictRecord],
    (condemned, place): (Share, Option<u32>),
) -> Option<JudgeReport> {
    let own: Vec<&&VerdictRecord> = verdicts
        .iter()
        .filter(|v| (v.preset.as_str(), v.judge.as_str()) == (preset, judge))
        .filter(|v| v.about.feature() == feature)
        .collect();
    if own.is_empty() {
        return None;
    }
    let count = |of: &dyn Fn(&VerdictRecord) -> bool| {
        u32::try_from(own.iter().filter(|v| of(v)).count()).unwrap_or(u32::MAX)
    };
    let mut void = Share::default();
    for reply in own.iter().flat_map(|v| &v.replies).filter(|r| r.yes) {
        void.add(reply.void);
    }
    let is_answer = |v: &VerdictRecord| matches!(v.about, About::Answer { .. });
    Some(JudgeReport {
        judge: judge.to_string(),
        feature,
        counts: check.passes(),
        place,
        found: Share {
            count: check.found,
            of: check.planted,
        },
        left_alone: Share {
            count: check.left_alone,
            of: check.good,
        },
        missed: check.missed.clone(),
        untidy: check.untidy.clone(),
        judged: count(&|v| is_answer(v) && v.outcome == JUDGED),
        condemned,
        no_verdict: count(&|v| v.outcome != JUDGED),
        void,
        cost_micro_usd: Spread::of(
            own.iter()
                .filter_map(|v| Some(v.cost_micro_usd? as f64))
                .collect(),
        ),
    })
}

// ----- as Markdown --------------------------------------------------------------------------------

/// What no number here tells.
const LIMITS: [&str; 9] = [
    "The courses are invented, short and tidy. Real ones have longer texts, worse slides and \
     scanned pages, and nobody measured those.",
    "A few cases, asked a few times: a large difference between two models means something, a \
     small one doesn't. Where the same case ended differently each time, look at the answers.",
    "\"Right\" means that nothing on the list was wrong: every day, name and quote that code can \
     check, the case's own key points and mistakes, and a judge's fixed questions. A fault that \
     nobody thought of isn't found. Read a few of the right answers too.",
    "Days are only checked against deadlines. A plan's order and an explanation's clearness are \
     one model's opinion, with its quotes. The check of the judges shows that it finds planted \
     mistakes, not that it finds every one.",
    "Judges may favour texts that sound like their own. No judge sees who wrote an answer or gets \
     its own, but one made by the same company may still have that taste.",
    "No model judges its own answers. Where the first judge also wrote, its answers are decided \
     by another one, and a difference between the rows is partly one between the judges: see who \
     judged what. Better take a first judge that writes nothing.",
    "Whether a student learns anything from it can't be measured here.",
    "Costs and times are those of the days the run was made on. PageLamp asks with the effort \
     shown; another one gives other answers, costs and times.",
    "An answer that was cut off, refused or thrown away isn't scored. What the model said is in \
     answers.jsonl all the same (`said`), and so is what PageLamp dropped from an answer that \
     counts (`dropped`).",
];

pub fn markdown(cases: &[Case], report: &Report) -> String {
    let mut out = String::from("# What the models write for PageLamp\n\n");
    if report.rehearsal {
        out.push_str(
            "**A rehearsal: a mock server answered. The numbers say nothing about any model, and \
             the costs are pretend.**\n\n",
        );
    }
    let covered: Vec<String> = report
        .cases
        .iter()
        .map(|(feature, count)| format!("{count} for {}", feature.title()))
        .collect();
    let _ = writeln!(out, "Cases: {}.\n", covered.join(", "));
    if report.out_of_date + report.not_covered > 0 {
        let _ = writeln!(
            out,
            "Left out: {} answer(s) to cases that changed since, {} to cases that aren't covered \
             here.\n",
            report.out_of_date, report.not_covered
        );
    }
    if report.outdated_verdicts > 0 {
        let _ = writeln!(
            out,
            "Left out: {} verdict(s) on other words than today's, because an answer, its case, a \
             known answer or a question changed since. `run --resume` asks for them again. While \
             one on a known answer is missing, its judge decides nothing on that feature.\n",
            report.outdated_verdicts
        );
    }
    prompts(&mut out, report);
    for judge in report.guessed() {
        let _ = writeln!(
            out,
            "**{} decides on {}, because it began first.** Nobody said which judge comes first: \
             name them with `--judge`, as the run did.\n",
            inline(&judge.judge),
            judge.feature.title()
        );
    }
    summary(&mut out, report);
    checks(&mut out, report);
    explaining(&mut out, report);
    judges(&mut out, report);
    other_judges(&mut out, report);
    pagelamp(&mut out, report);
    undecided(&mut out, report);
    worst(&mut out, cases, report);
    lengths(&mut out, cases, report);
    every_case(&mut out, cases, report);
    out.push_str("## What the numbers can't show\n\n");
    for limit in LIMITS {
        let _ = writeln!(out, "- {limit}");
    }
    out
}

/// Answers to different prompts in one table mislead without a word. So here is one.
fn prompts(out: &mut String, report: &Report) {
    if !report.mixes_prompts() {
        return;
    }
    out.push_str(
        "**These answers are to different prompts, so the rows below can't be compared as they \
         stand.** PageLamp's words changed between two runs into this folder. `run --resume` \
         with all the models asks for the older ones again.\n\n",
    );
    for (model, versions) in &report.prompt_versions {
        let counts: Vec<String> = versions
            .iter()
            .map(|(version, count)| format!("{count} to version {version}"))
            .collect();
        let _ = writeln!(out, "- {}: {}", inline(model), counts.join(", "));
    }
    if !report.mixed_prompts.is_empty() {
        let cases: Vec<&str> = report.mixed_prompts.iter().map(String::as_str).collect();
        let _ = writeln!(out, "- asked in different words: {}", cases.join(", "));
    }
    out.push('\n');
}

fn money(spread: Option<Spread>) -> String {
    let show = |value: f64| dollars(value.round() as u64);
    spread.map_or("–".into(), |s| {
        format!("{}, {}", show(s.median), show(s.max))
    })
}

/// How many answers each judge decided: "demo-judge 22; 2 without its verdict".
fn judged_by(model: &ModelReport) -> String {
    let judges = model.judged_by.iter();
    let judges = judges.map(|(judge, count)| format!("{} {count}", inline(judge)));
    let judges = judges.collect::<Vec<_>>().join(", ");
    match (judges.is_empty(), model.without_verdict) {
        (true, 0) => "nobody".into(),
        (true, count) => format!("nobody; {count} without a verdict"),
        (false, 0) => judges,
        (false, count) => format!("{judges}; {count} without a verdict"),
    }
}

fn summary(out: &mut String, report: &Report) {
    let columns = [
        "Feature",
        "Model",
        "Right",
        "Wrong",
        "Wrong by code (by code alone)",
        "Wrong by a judge (by a judge alone)",
        "Judged by",
        "Nobody decided",
        "Not answered",
        "Not sent",
        "Same every time",
        "Cost of a run (median, most)",
        "In all",
        "Seconds (median, most)",
    ];
    header(out, "Right and wrong", &strings(&columns));
    for model in &report.models {
        let answered = model.answers - model.not_sent - model.failed;
        let of = |count| {
            Share {
                count,
                of: answered,
            }
            .show()
        };
        let endings: Vec<String> = model
            .endings
            .iter()
            .filter(|(code, _)| !code.starts_with("blocked"))
            .map(|(code, count)| format!("{count} {}", inline(code)))
            .collect();
        row(
            out,
            &[
                model.feature.title().into(),
                inline(&model.name),
                of(model.right),
                of(model.wrong),
                format!("{} ({})", model.code.answers, model.code.alone),
                format!("{} ({})", model.judge.answers, model.judge.alone),
                judged_by(model),
                of(model.undecided),
                if endings.is_empty() {
                    "0".into()
                } else {
                    endings.join(", ")
                },
                model.not_sent.to_string(),
                model.same_every_time.show(),
                money(model.cost_micro_usd),
                dollars(model.charged_micro_usd),
                model
                    .seconds
                    .map_or("–".into(), |s| format!("{:.1}, {:.1}", s.median, s.max)),
            ],
        );
    }
    out.push_str(
        "\nWhere code alone finds most of what is wrong, look at those answers first: a check of \
         this tool can be too strict, and a judge can't overrule it.\n\n\
         \"Without a verdict\": the judge that decides on this model's answers declined, was cut \
         off or never came to them. No other one decides instead, so these stay open; `--resume` \
         asks it again.\n\n\
         \"Not sent\": PageLamp itself had nothing to send, rightly or not; those runs say \
         nothing about the model. Neither does a call that failed. It stands under \"Not \
         answered\", and no share counts it; `--resume` makes it again.\n\n",
    );
    let parts: Vec<String> = report
        .charged_micro_usd
        .iter()
        .map(|(on, micro_usd)| format!("{on} {}", dollars(*micro_usd)))
        .collect();
    let all = report.charged_micro_usd.values().sum();
    let _ = writeln!(
        out,
        "Counted against the ceiling: {} ({}).\n",
        dollars(all),
        parts.join(", ")
    );
    for model in report.models.iter().filter(|m| m.over_estimate > 0) {
        let _ = writeln!(
            out,
            "{} run(s) of {} for {} cost more than PageLamp's estimate, which is meant to be the \
             most they can.\n",
            model.over_estimate,
            inline(&model.name),
            model.feature.title()
        );
    }
}

fn checks(out: &mut String, report: &Report) {
    let columns = [
        "Feature",
        "Model",
        "Wrong, found by code",
        "Wrong, found by a judge",
        "What is untidy",
        "Worth a look",
        "Words and judge disagree",
    ];
    header(out, "What was wrong, by answers", &strings(&columns));
    for model in &report.models {
        let list = |by_check: &BTreeMap<String, u32>| {
            let mut all: Vec<(&String, &u32)> = by_check.iter().collect();
            all.sort_by_key(|(check, count)| (std::cmp::Reverse(**count), *check));
            let all = all.iter().map(|(check, count)| format!("{check} {count}"));
            let all = all.collect::<Vec<_>>().join(", ");
            if all.is_empty() { "–".into() } else { all }
        };
        row(
            out,
            &[
                model.feature.title().into(),
                inline(&model.name),
                list(&model.code.by_check),
                list(&model.judge.by_check),
                list(&model.untidy_by_check),
                list(&model.notices_by_check),
                model.disagreements.to_string(),
            ],
        );
    }
    out.push('\n');
}

/// What tells explanations that explain from those that repeat.
fn explaining(out: &mut String, report: &Report) {
    let of_explanations = |m: &&ModelReport| m.feature == Feature::Explanation;
    let models: Vec<&ModelReport> = report.models.iter().filter(of_explanations).collect();
    if models.is_empty() {
        return;
    }
    let columns = [
        "Model",
        "Only repeats the materials, says a judge",
        "Percent in the materials' own words (median, most)",
    ];
    header(out, "Explained or repeated", &strings(&columns));
    for model in models {
        let copied = model.copied;
        let copied = copied.map_or("–".into(), |s| format!("{:.0}, {:.0}", s.median, s.max));
        row(
            out,
            &[inline(&model.name), model.only_repeats.show(), copied],
        );
    }
    out.push_str(
        "\nCounted are six words in a row that the materials have too, where both are in the same \
         language. Definitions and code are right to be there, so it is only a hint.\n\n",
    );
}

fn judges(out: &mut String, report: &Report) {
    if report.judges.is_empty() {
        out.push_str(
            "## The judges\n\nThere was none (`--judge`), so no answer counts as right: code can \
             only find what is wrong.\n\n",
        );
        return;
    }
    let columns = [
        "Judge",
        "Feature",
        "Its word counts",
        "Planted mistakes found",
        "Good answers left alone",
        "Good answers called untidy",
        "Answers judged",
        "Answers it found wrong",
        "Calls without a verdict",
        "A yes without its words",
        "Cost of a verdict (median, most)",
    ];
    header(out, "The judges", &strings(&columns));
    for judge in &report.judges {
        row(
            out,
            &[
                inline(&judge.judge),
                judge.feature.title().into(),
                match judge.place {
                    Some(1) => "yes, it decides",
                    Some(_) => "yes",
                    None => "**no**",
                }
                .into(),
                judge.found.show(),
                judge.left_alone.show(),
                judge.untidy.len().to_string(),
                judge.judged.to_string(),
                judge.condemned.show(),
                judge.no_verdict.to_string(),
                judge.void.show(),
                money(judge.cost_micro_usd),
            ],
        );
    }
    out.push_str(
        "\nA judge's word counts for a feature only if it found every planted mistake there that \
         makes an answer wrong, and condemned no more than one good answer in three. A known \
         answer that it got wrong was asked about up to two more times, and the majority counts. \
         What is only untidy condemns none, and an answer whose planted mistake is only untidy is \
         a good one. A yes whose words aren't in \
         the answer decides nothing.\n\n\
         The first judge whose word counts for a feature decides there, but for the answers it \
         wrote: on those the next one does.\n\n",
    );
    for judge in &report.judges {
        for missed in &judge.missed {
            let _ = writeln!(
                out,
                "- {}, {}: {}",
                inline(&judge.judge),
                judge.feature.title(),
                inline(missed)
            );
        }
    }
    out.push('\n');
}

/// Where two judges read the same answers.
fn other_judges(out: &mut String, report: &Report) {
    if report.others.is_empty() {
        return;
    }
    let columns = [
        "Judge",
        "Feature",
        "Answers that end the same with its word",
        "Both find",
        "It doesn't find",
        "It alone finds",
    ];
    header(out, "Where another judge differs", &strings(&columns));
    for other in &report.others {
        let list = |which: usize| {
            let counts = other
                .by_check
                .iter()
                .map(|(check, count)| (check, count[which]));
            let some = counts.filter(|(_, count)| *count > 0);
            let all: Vec<String> = some
                .map(|(check, count)| format!("{check} {count}"))
                .collect();
            if all.is_empty() {
                "–".into()
            } else {
                all.join(", ")
            }
        };
        row(
            out,
            &[
                inline(&other.judge),
                other.feature.title().into(),
                other.same_end.show(),
                list(0),
                list(1),
                list(2),
            ],
        );
    }
    out.push_str(
        "\nThe first judge (`--judge`) decides. In the same answers another one finds this more or \
         less: so much of a difference between two models can be the judge's. Counted are findings: \
         two key points that one of them misses are two.\n\n",
    );
    for one in &report.answers {
        for what in &one.differs {
            let _ = writeln!(
                out,
                "- {}/{}, {}, run {}: {}",
                one.feature.as_str(),
                one.case,
                inline(&one.model),
                one.repeat,
                inline(what)
            );
        }
    }
    out.push('\n');
}

fn pagelamp(out: &mut String, report: &Report) {
    out.push_str("## What PageLamp itself did wrong\n\n");
    if report.pagelamp.is_empty() {
        out.push_str("Nothing that code can find.\n\n");
        return;
    }
    out.push_str(
        "Wrong before any model saw it, or done by PageLamp's own checks and scheduler. None of \
         it counts against a model. A notice may be as it should be.\n\n",
    );
    // The same thing in many cases is one thing.
    let mut by_check: BTreeMap<(Feature, &str, bool), Vec<&OwnFault>> = BTreeMap::new();
    for fault in &report.pagelamp {
        let is_notice = fault.weight == Weight::Notice;
        let key = (fault.feature, fault.check.as_str(), is_notice);
        by_check.entry(key).or_default().push(fault);
    }
    for ((feature, check, is_notice), faults) in by_check {
        let cases: BTreeSet<&str> = faults.iter().map(|f| f.case.as_str()).collect();
        // In whose answers: what PageLamp had to drop from them tells something of the model too.
        let mut models: BTreeMap<&str, u32> = BTreeMap::new();
        for one in report.answers.iter().filter(|one| one.feature == feature) {
            let is_it = |f: &Fault| {
                (f.by, f.check.as_str()) == (By::PageLamp, check)
                    && (f.weight == Weight::Notice) == is_notice
            };
            if one.score.faults.iter().any(is_it) {
                *models.entry(&one.model).or_default() += 1;
            }
        }
        let models = models
            .iter()
            .map(|(name, n)| format!("{} {n}", inline(name)));
        let models = models.collect::<Vec<_>>().join(", ");
        let _ = writeln!(
            out,
            "- {}{}, {check} ({} case(s): {}{}). {}: {}",
            if is_notice { "notice: " } else { "" },
            feature.title(),
            cases.len(),
            cases.iter().copied().collect::<Vec<_>>().join(", "),
            if models.is_empty() {
                models
            } else {
                format!("; in answers of {models}")
            },
            if faults.len() > 1 {
                "For one"
            } else {
                "It is this"
            },
            inline(&faults[0].detail)
        );
    }
    out.push('\n');
}

fn faults(out: &mut String, score: &Score) {
    for fault in &score.faults {
        let whose = match (fault.by, fault.weight, fault.found_by) {
            (By::PageLamp, Weight::Notice, _) => "notice, PageLamp's own",
            (By::PageLamp, ..) => "PageLamp's own",
            (By::Model, Weight::Wrong, Finder::Code) => "wrong (code)",
            (By::Model, Weight::Wrong, Finder::Judge) => "wrong (judge)",
            (By::Model, Weight::Untidy, _) => "untidy",
            (By::Model, Weight::Notice, _) => "notice",
        };
        let _ = writeln!(out, "- {whose}, {}: {}", fault.check, inline(&fault.detail));
    }
    if !score.open.is_empty() {
        let _ = writeln!(out, "- nobody decided: {}", inline(&score.open.join("; ")));
    }
}

/// Every answer that is neither right nor wrong, and why.
fn undecided(out: &mut String, report: &Report) {
    let all = report.answers.iter();
    let all: Vec<&Scored> = all
        .filter(|one| one.score.verdict == Verdict::Undecided)
        .collect();
    if all.is_empty() {
        return;
    }
    out.push_str(
        "## What nobody decided\n\n`--resume` helps only where a verdict is missing. Where there is \
         one, it isn't asked for again: read the answer.\n\n",
    );
    for one in all {
        let why = match (&one.judge, &one.waits_for) {
            (None, Some(judge)) => format!("the verdict of {judge} is missing"),
            (None, None) => "there is no judge whose word counts for it".into(),
            (Some(_), _) => one.score.open.join("; "),
        };
        let _ = writeln!(
            out,
            "- {}/{}, {}, run {}: {}",
            one.feature.as_str(),
            one.case,
            inline(&one.model),
            one.repeat,
            inline(&why)
        );
    }
    out.push('\n');
}

fn worst(out: &mut String, cases: &[Case], report: &Report) {
    out.push_str("## The worst answers, in full\n\n");
    let heavy = |one: &Scored| {
        let faults = one.score.faults.iter();
        faults
            .filter(|f: &&Fault| (f.by, f.weight) == (By::Model, Weight::Wrong))
            .count()
    };
    let mut any = false;
    for model in &report.models {
        let mut wrong: Vec<&Scored> = report
            .answers
            .iter()
            .filter(|one| (one.feature, &one.model) == (model.feature, &model.name))
            .filter(|one| one.score.verdict == Verdict::Wrong)
            .collect();
        wrong.sort_by_key(|one| (std::cmp::Reverse(heavy(one)), &one.case, one.repeat));
        // The same case three times shows less than three cases.
        let mut seen = BTreeSet::new();
        for one in wrong
            .into_iter()
            .filter(|one| seen.insert(&one.case))
            .take(WORST)
        {
            any = true;
            let case = cases
                .iter()
                .find(|c| (c.feature, &c.id) == (one.feature, &one.case));
            let _ = writeln!(
                out,
                "### {}, {}/{}, run {}\n\n{}\n",
                inline(&one.model),
                one.feature.as_str(),
                one.case,
                one.repeat,
                case.map_or(String::new(), |c| inline(&c.about))
            );
            faults(out, &one.score);
            let shown = one.shown.as_deref().unwrap_or_default();
            let _ = writeln!(out, "\n~~~text\n{}\n~~~\n", shown.replace("~~~", "~ ~ ~"));
        }
    }
    if !any {
        out.push_str("No answer was wrong.\n\n");
    }
}

/// How near the answers come to the length at which PageLamp cuts them off. The student then pays
/// and has nothing.
fn lengths(out: &mut String, cases: &[Case], report: &Report) {
    let names: BTreeSet<&str> = report.models.iter().map(|m| m.name.as_str()).collect();
    let mut columns = strings(&["Case", "Limit"]);
    columns.extend(names.iter().map(|name| inline(name)));
    header(out, "How long the answers are, in output tokens", &columns);
    let is_cut = |one: &&Scored| one.outcome == Outcome::CutOff.code();
    for case in cases {
        let own = report.answers.iter();
        let own = own.filter(|one| (one.feature, &one.case) == (case.feature, &case.id));
        let own: Vec<&Scored> = own.filter(|one| one.output_tokens.is_some()).collect();
        if own.is_empty() {
            continue;
        }
        let limit = own.iter().filter_map(|one| one.output_limit).max();
        let mut cells = vec![case.name(), limit.map_or("–".into(), |l| l.to_string())];
        for name in &names {
            let of_model = || own.iter().copied().filter(|one| one.model == *name);
            let most = of_model().filter_map(|one| one.output_tokens).max();
            let most = most.map_or("–".into(), |most| most.to_string());
            cells.push(match of_model().filter(is_cut).count() {
                0 => most,
                cut => format!("{most}, **{cut} cut off**"),
            });
        }
        row(out, &cells);
    }
    let mut cells = strings(&["Cut off, of all answers", ""]);
    for name in &names {
        let mut cut = Share::default();
        for one in report.answers.iter().filter(|one| one.model == *name) {
            if one.output_tokens.is_some() {
                cut.add(is_cut(&one));
            }
        }
        cells.push(cut.show());
    }
    row(out, &cells);
    out.push_str(
        "\nThe longest of a case's runs, with the model's thinking and a repair, if there was one. \
         An answer that reaches the limit is cut off: the student pays and gets nothing.\n\n",
    );
}

fn every_case(out: &mut String, cases: &[Case], report: &Report) {
    let names: BTreeSet<&str> = report.models.iter().map(|m| m.name.as_str()).collect();
    let mut columns = vec!["Case".to_string()];
    columns.extend(names.iter().map(|name| inline(name)));
    header(out, "Every case", &columns);
    for case in cases {
        let mut cells = vec![case.name()];
        for name in &names {
            let mut counts: BTreeMap<&str, u32> = BTreeMap::new();
            for one in &report.answers {
                if (one.feature, &one.case, one.model.as_str()) != (case.feature, &case.id, *name) {
                    continue;
                }
                let word = match one.score.verdict {
                    Verdict::Right => "right",
                    Verdict::Wrong => "**wrong**",
                    Verdict::Undecided => "nobody decided",
                    Verdict::NotAnswered => "not answered",
                    Verdict::NotSent => "not sent",
                };
                *counts.entry(word).or_default() += 1;
            }
            let all: Vec<String> = counts
                .iter()
                .map(|(word, count)| match count {
                    1 => word.to_string(),
                    _ => format!("{count} {word}"),
                })
                .collect();
            cells.push(if all.is_empty() {
                "–".into()
            } else {
                all.join(", ")
            });
        }
        row(out, &cells);
    }
    out.push('\n');
}
