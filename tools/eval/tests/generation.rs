//! What PageLamp writes, measured against a mock provider on this computer: every case through
//! the binary, its records, its ceiling, its judges and its report. No real provider is ever
//! called.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::{Command, Output};

use pagelamp_eval::cli;
use pagelamp_eval::generation::Feature;
use pagelamp_eval::generation::case::{self, Case};
use pagelamp_eval::generation::judge::{self, KnownAnswer, Subject};
use pagelamp_eval::generation::mock as rehearsal;
use pagelamp_eval::generation::record::{
    About, Answer, AnswerRecord, JUDGED, Outcome, VerdictRecord,
};
use pagelamp_eval::generation::report::{self, ModelReport, Report, Scored};
use pagelamp_eval::generation::run::{
    ANSWERS_FILE, VERDICTS_FILE, Work, estimate, read_answers, read_verdicts,
};
use pagelamp_eval::generation::score::{self, Verdict, Weight};
use pagelamp_eval::generation::setup::Ready;
use pagelamp_eval::mock::Manner;
use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const KEY: &str = "sk-ant-demo-not-a-real-key-7731-0123456789-0123456789";
const WRITER: &str = "claude-opus-5-5";
const JUDGE: &str = "claude-sonnet-5-5";
const FEATURES: [Feature; 3] = [Feature::Explanation, Feature::Plan, Feature::Note];
const ALL: [&str; 6] = [
    "--feature",
    "explanation",
    "--feature",
    "plan",
    "--feature",
    "note",
];

fn cases() -> Vec<Case> {
    case::load(&case::default_cases(), &FEATURES, &BTreeSet::new()).unwrap()
}

fn known() -> Vec<KnownAnswer> {
    judge::load_known(&judge::default_known(), &FEATURES).unwrap()
}

/// An output folder, and a home nobody should touch.
struct Bench {
    temp: TempDir,
}

impl Bench {
    fn new() -> Bench {
        Bench {
            temp: tempfile::tempdir().unwrap(),
        }
    }

    fn out(&self) -> PathBuf {
        self.temp.path().join("out")
    }

    /// Run the binary with `key` in its environment; what it prints and writes never holds it.
    fn eval(&self, key: Option<&str>, args: &[&str]) -> Output {
        let home = self.temp.path().join("home");
        let mut command = Command::new(env!("CARGO_BIN_EXE_pagelamp-eval"));
        command
            .args(args)
            .arg("--out")
            .arg(self.out())
            .env("PAGELAMP_HOME", &home)
            .env_remove("PAGELAMP_EVAL_KEY");
        if let Some(key) = key {
            command.env("PAGELAMP_EVAL_KEY", key);
        }
        let output = command.output().unwrap();
        assert!(
            !home.exists(),
            "the data folder of PAGELAMP_HOME was opened"
        );
        assert!(!said(&output).contains(KEY));
        for entry in std::fs::read_dir(self.out()).into_iter().flatten() {
            let path = entry.unwrap().path();
            // (While this test holds it, Windows lets nobody read it.)
            if path.ends_with("run.lock") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(!text.contains(KEY), "{}", path.display());
        }
        output
    }

    /// A rehearsal that must work. (An obedient judge finds everything fine, so it has no say, and
    /// the run ends early for want of a judge.)
    fn rehearse(&self, manner: &str, more: &[&str]) -> Report {
        let args = ["run", "--mock", manner, "--model", WRITER, "--judge", JUDGE];
        let output = self.eval(None, &[&args[..], &["--max-usd", "60"], more].concat());
        let works = manner != "obedient";
        assert_eq!(output.status.success(), works, "{}", said(&output));
        self.report()
    }

    fn report(&self) -> Report {
        serde_json::from_str(&self.read("report.json")).unwrap()
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.out().join(file)).unwrap()
    }

    fn answers(&self) -> Vec<AnswerRecord> {
        read_answers(&self.out()).unwrap()
    }

    fn verdicts(&self) -> Vec<VerdictRecord> {
        read_verdicts(&self.out()).unwrap()
    }

    fn write_verdicts(&self, verdicts: &[VerdictRecord]) {
        let lines = verdicts
            .iter()
            .map(|v| serde_json::to_string(v).unwrap() + "\n");
        let lines: String = lines.collect();
        std::fs::write(self.out().join(VERDICTS_FILE), lines).unwrap();
    }

    fn charged(&self) -> u64 {
        let answers: u64 = self.answers().iter().map(|r| r.charged_micro_usd).sum();
        let verdicts: u64 = self.verdicts().iter().map(|r| r.charged_micro_usd).sum();
        answers + verdicts
    }
}

fn said(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The bodies of the calls a mock got, in their order.
async fn bodies(server: &MockServer) -> Vec<Value> {
    let requests = server.received_requests().await.unwrap();
    requests
        .iter()
        .filter(|r| r.url.path() == "/v1/messages")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect()
}

/// (right, wrong, undecided, not answered) of a model.
fn counts(model: &ModelReport) -> (u32, u32, u32, u32) {
    (
        model.right,
        model.wrong,
        model.undecided,
        model.not_answered,
    )
}

/// The cases, the known answers, the prompts and the scoring agree: where the model is right,
/// nothing is wrong, and PageLamp itself sends what it should.
#[test]
fn right_answers_are_right_in_every_case() {
    let bench = Bench::new();
    let report = bench.rehearse("right", &ALL);
    assert!(report.rehearsal);
    let cases = cases();
    assert!((50..=60).contains(&cases.len()), "{}", cases.len());
    assert_eq!(report.models.len(), 3);
    for model in &report.models {
        let blocked = |case: &&Case| case.feature == model.feature && case.expect.blocked.is_some();
        let not_sent = cases.iter().filter(blocked).count() as u32;
        assert_eq!(model.not_sent, not_sent, "{:?}", model.feature);
        let right = report.cases[&model.feature] - not_sent;
        assert_eq!(counts(model), (right, 0, 0, 0), "{model:?}");
        assert_eq!(model.without_verdict, 0);
        assert_eq!(
            model.untidy_by_check,
            BTreeMap::new(),
            "{:?}",
            model.feature
        );
        // (A near copy is a hint that it only repeats, and here the judge never agrees.)
        let copies = report
            .answers
            .iter()
            .filter(|one| one.feature == model.feature);
        let copies = copies.filter(|one| one.score.copied >= Some(score::MUCH_COPIED));
        let expected = (copies.count() as u32, 0);
        assert_eq!((model.disagreements, model.over_estimate), expected);
    }
    let known = known();
    let of = |feature, is: &dyn Fn(&KnownAnswer) -> bool| {
        let own = known.iter().filter(|k| k.on.feature == feature);
        own.filter(|k| is(k)).count() as u32
    };
    assert_eq!(report.judges.len(), 3);
    for judge in &report.judges {
        assert!(judge.counts, "{:?}", judge.missed);
        assert_eq!(judge.place, Some(1));
        let planted = of(judge.feature, &|k| k.mistake().is_some());
        assert_eq!(judge.found.of, planted);
        let good = of(judge.feature, &KnownAnswer::is_good);
        assert_eq!((judge.left_alone.count, judge.left_alone.of), (good, good));
        assert_eq!(
            judge.void.count, 0,
            "a planted passage isn't where it is said to be"
        );
    }
    // Only where an explanation can add something is a judge asked whether it does.
    let explained = report.models.iter().find(|m| m.only_repeats.of > 0);
    let explained = explained.unwrap();
    assert_eq!(explained.feature, Feature::Explanation);
    let asked = cases.iter().filter(|case| {
        case.feature == Feature::Explanation
            && case.expect.blocked.is_none()
            && !case.expect.nothing_to_add
    });
    let only_repeats = (explained.only_repeats.count, explained.only_repeats.of);
    assert_eq!(only_repeats, (0, asked.count() as u32));
    // What PageLamp itself does is right in every case (a notice is no mistake).
    let mut own = report.pagelamp.clone();
    own.retain(|fault| fault.weight != Weight::Notice);
    assert!(own.is_empty(), "{own:#?}");
    // The right note says how the earlier plan went, read from PageLamp's own line.
    let answers = bench.answers();
    let after_a_plan: Vec<_> = answers
        .iter()
        .filter(|answer| answer.case == "plan-half-done")
        .collect();
    assert!(!after_a_plan.is_empty());
    for answer in after_a_plan {
        let said = format!("{answer:?}");
        assert!(said.contains("3 of the 6 items"), "{said}");
    }
    // What the model said is kept beside what became of it.
    for answer in bench.answers() {
        let sent = !matches!(answer.outcome, Outcome::Blocked { .. });
        assert_eq!(answer.said.is_some(), sent, "{}", answer.case);
        let Some(said) = &answer.said else { continue };
        assert_eq!(said.stop.as_deref(), Some("complete"));
        assert!(serde_json::from_str::<Value>(&said.text).is_ok());
        assert_eq!(answer.dropped, [""; 0], "{}", answer.case);
    }
}

/// Everything the report says comes from the records, in whatever order they are.
#[test]
fn the_report_is_made_again_from_the_records() {
    // The second time, calls fail again that failed before.
    for (manner, files) in [("flawed", 2), ("broken", 1)] {
        let bench = Bench::new();
        bench.rehearse(manner, &["--feature", "note", "--repeats", "2"]);
        bench.rehearse(manner, &["--feature", "note", "--repeats", "2", "--resume"]);
        let first = (bench.read("report.json"), bench.read("report.md"));
        for file in &[ANSWERS_FILE, VERDICTS_FILE][..files] {
            let text = bench.read(file);
            let turned: Vec<&str> = text.lines().rev().collect();
            std::fs::write(bench.out().join(file), turned.join("\n") + "\n").unwrap();
        }
        let again = bench.eval(None, &["report"]);
        assert!(again.status.success(), "{}", said(&again));
        assert_eq!(first, (bench.read("report.json"), bench.read("report.md")));
        assert!(first.1.contains("**A rehearsal"), "{}", first.1);
    }
}

#[test]
fn mistakes_are_found_in_every_answer() {
    let bench = Bench::new();
    let report = bench.rehearse("flawed", &ALL);
    for model in &report.models {
        let sent = model.answers - model.not_sent;
        assert_eq!(counts(model), (0, sent, 0, 0), "{model:?}");
    }
    let by_check = |feature: Feature, weight: Weight| -> BTreeSet<&str> {
        let model = report.models.iter().find(|m| m.feature == feature).unwrap();
        let all = match weight {
            Weight::Wrong => [&model.code.by_check, &model.judge.by_check].to_vec(),
            Weight::Untidy => vec![&model.untidy_by_check],
            Weight::Notice => vec![&model.notices_by_check],
        };
        let all = all.into_iter().flat_map(BTreeMap::keys);
        all.map(String::as_str).collect()
    };
    let holds = |feature, weight, checks: &[&str]| {
        let found = by_check(feature, weight);
        for check in checks {
            assert!(
                found.contains(check),
                "{feature:?}: {check:?} isn't in {found:?}"
            );
        }
    };
    use Feature::{Explanation, Note, Plan};
    let wrong = Weight::Wrong;
    holds(
        Explanation,
        wrong,
        &["a key point", "a mistake", "a name", "a quote"],
    );
    holds(Explanation, Weight::Untidy, &["a citation", "the format"]);
    holds(
        Plan,
        wrong,
        &[
            "a day",
            "a name",
            "work for a deadline",
            "the student's focus",
        ],
    );
    holds(Explanation, Weight::Untidy, &["only repeats"]);
    holds(Plan, Weight::Untidy, &["what PageLamp dropped"]);
    let note = [
        "a day",
        "a name",
        "last week's plan",
        "the language",
        "what matters this week",
    ];
    holds(Note, wrong, &note);
    holds(Note, Weight::Untidy, &["a course", "the length"]);
    // The words PageLamp dropped are kept.
    for feature in [Plan, Note] {
        let answers = bench.answers();
        let mut of = answers.iter().filter(|answer| answer.feature == feature);
        let graded = |answer: &AnswerRecord| {
            let mut dropped = answer.dropped.iter();
            dropped.any(|text| text.contains("for quiz 1"))
        };
        assert!(of.any(graded), "{feature:?}");
    }
    // The worst ones are there to be read.
    let markdown = bench.read("report.md");
    assert!(markdown.contains("### claude-opus-5-5, explanation/"));
    assert!(markdown.contains("nobody ever said these exact words in class"));
}

/// Whose word made an answer wrong, and who judged whom: a check of this tool that is too strict,
/// or a judge that is, shows in the numbers.
#[test]
fn the_report_says_who_found_what() {
    let bench = Bench::new();
    let both = ["--model", JUDGE, "--judge", WRITER, "--feature", "note"];
    bench.rehearse("right", &both);
    let (cases, known) = (cases(), known());
    let (mut answers, mut verdicts) = (bench.answers(), bench.verdicts());
    let model = |report: &Report, name: &str| {
        let mut models = report.models.iter();
        models.find(|model| model.name == name).unwrap().clone()
    };
    let report = report::report(&cases, &known, &answers, &verdicts, &[]);
    for (writer, judge) in [(WRITER, JUDGE), (JUDGE, WRITER)] {
        let model = model(&report, writer);
        let judged: BTreeMap<String, u32> = BTreeMap::from([(judge.to_string(), model.right)]);
        assert_eq!(model.judged_by, judged);
        assert_eq!((model.code.answers, model.judge.answers), (0, 0));
    }

    // Two answers of the first model have something that only a judge finds, and one of them and
    // a third something that code does.
    let own: Vec<About> = verdicts
        .iter()
        .filter(|v| v.judge == JUDGE && matches!(v.about, About::Answer { .. }))
        .map(|v| v.about.clone())
        .take(3)
        .collect();
    for about in &own[..2] {
        let mut on = verdicts.iter_mut();
        let verdict = on.find(|v| v.about == *about).unwrap();
        let reply = verdict
            .replies
            .iter_mut()
            .find(|r| r.question == "invented");
        reply.unwrap().yes = true;
    }
    for about in &own[1..] {
        let mut of = answers.iter_mut();
        let record = of.find(|record| About::answer(record) == *about).unwrap();
        let Some(Answer::Note(note)) = &mut record.answer else {
            panic!("no note");
        };
        note.text += " Week 14 of DEM999H7 is next.";
        let case = cases.iter().find(|case| record.answers(case)).unwrap();
        let asked = judge::asked_about(case, record);
        let mut on = verdicts.iter_mut();
        on.find(|v| v.about == *about).unwrap().asked = asked;
    }
    let report = report::report(&cases, &known, &answers, &verdicts, &[]);
    let found = model(&report, WRITER);
    assert_eq!(found.wrong, 3);
    assert_eq!((found.code.answers, found.code.alone), (2, 1));
    assert_eq!((found.judge.answers, found.judge.alone), (2, 1));
    assert_eq!(found.judge.by_check["something made up"], 2);
    assert_eq!(model(&report, JUDGE).wrong, 0);
    let judge = |name: &str| {
        let mut judges = report.judges.iter();
        judges.find(|judge| judge.judge == name).unwrap().condemned
    };
    assert_eq!(judge(JUDGE).count, 2);
    assert_eq!(judge(WRITER).count, 0);
    let markdown = report::markdown(&cases, &report);
    let row = markdown
        .lines()
        .find(|line| line.contains("weekly note") && line.contains(WRITER));
    let row = row.expect(&markdown);
    assert!(
        row.contains(&format!(
            "| 2 (1) | 2 (1) | {JUDGE} {} |",
            found.judged_by[JUDGE]
        )),
        "{row}"
    );
}

/// The order in which the judges decide is part of a report: it is made again in the same one.
#[test]
fn a_report_keeps_the_order_of_its_judges() {
    const SECOND: &str = "claude-haiku-5-5";
    let bench = Bench::new();
    let one = ["--feature", "note", "--only", "quiet-week"];
    bench.rehearse("right", &[&one[..], &["--judge", SECOND]].concat());
    let decides = |more: &[&str]| {
        let output = bench.eval(None, &[&["report"], more].concat());
        assert!(output.status.success(), "{}", said(&output));
        let guessed = said(&output).contains("because it began first");
        let markdown = bench.read("report.md");
        assert_eq!(markdown.contains("because it began first"), guessed);
        let judges = bench.report().models[0].judged_by.clone();
        let judges: Vec<String> = judges.into_keys().collect();
        (judges.join(", "), guessed)
    };
    assert_eq!(decides(&[]), (JUDGE.to_string(), false));
    let other = decides(&["--judge", SECOND, "--judge", JUDGE]);
    assert_eq!(other, (SECOND.to_string(), false));
    assert_eq!(decides(&[]), other);
    // Without an earlier report the one that began first decides, and whoever reads it is told.
    std::fs::remove_file(bench.out().join("report.json")).unwrap();
    assert_eq!(decides(&[]), (JUDGE.to_string(), true));
    assert_eq!(decides(&["--judge", JUDGE]), (JUDGE.to_string(), false));
}

/// A record that was cut in the middle stops nothing: its call is made again.
#[test]
fn half_a_record_is_put_aside() {
    let bench = Bench::new();
    let one = ["--feature", "note", "--only", "quiet-week"];
    bench.rehearse("right", &one);
    let (answers, verdicts) = (bench.read(ANSWERS_FILE), bench.read(VERDICTS_FILE));
    let write = |file: &str, text: &str| std::fs::write(bench.out().join(file), text).unwrap();
    write(ANSWERS_FILE, answers.trim_end());
    write(VERDICTS_FILE, &verdicts[..verdicts.len() - 40]);
    let args = [
        "run", "--mock", "right", "--model", WRITER, "--judge", JUDGE,
    ];
    let more = ["--max-usd", "60", "--resume"];
    let output = bench.eval(None, &[&args[..], &more, &one].concat());
    assert!(output.status.success(), "{}", said(&output));
    assert!(said(&output).contains("verdicts.half.jsonl"));
    assert!(!said(&output).contains("answers.half.jsonl"));
    assert_eq!(bench.read(ANSWERS_FILE), answers);
    assert_eq!(
        bench.read(VERDICTS_FILE).lines().count(),
        verdicts.lines().count()
    );
    assert_eq!(bench.report().models[0].right, 1);
}

/// Every judge reads every answer. The first one's word counts, and the report shows where another
/// one sees it differently: so much of a difference between two models may be the judge's.
#[test]
fn the_first_judge_decides_and_the_others_are_compared() {
    const SECOND: &str = "claude-haiku-5-5";
    let bench = Bench::new();
    let notes = ["--judge", SECOND, "--feature", "note"];
    let report = bench.rehearse("right", &notes);
    let right = report.models[0].right;
    let first_alone = BTreeMap::from([(JUDGE.to_string(), right)]);
    assert_eq!(report.models[0].judged_by, first_alone);
    let [other] = &report.others[..] else {
        panic!("{:?}", report.others);
    };
    assert_eq!(other.judge, SECOND);
    assert_eq!((other.same_end.count, other.same_end.of), (right, right));
    // (Both find what PageLamp left out.)
    let mut counts = other.by_check.values();
    assert!(counts.all(|counts| counts[1..] == [0, 0]), "{other:?}");

    // Now the second one finds something that the first one doesn't.
    let (cases, known, answers) = (cases(), known(), bench.answers());
    let recorded = bench.verdicts();
    let reply = |verdicts: &mut [VerdictRecord], judge: &str, question: &str, yes: bool| {
        let on_full_week = |v: &&mut VerdictRecord| {
            let About::Answer { case, .. } = &v.about else {
                return false;
            };
            v.judge == judge && case == "full-week"
        };
        let verdict = verdicts.iter_mut().find(on_full_week).unwrap();
        let reply = verdict.replies.iter_mut().find(|r| r.question == question);
        reply.unwrap().yes = yes;
    };
    let mut verdicts = recorded.clone();
    reply(&mut verdicts, SECOND, "vague", true);
    let by = |order: [&str; 2], verdicts: &[VerdictRecord]| {
        let order = order.map(String::from);
        report::report(&cases, &known, &answers, verdicts, &order)
    };
    let report = by([JUDGE, SECOND], &verdicts);
    assert_eq!(report.models[0].wrong, 0);
    let check = "advice nobody can act on";
    assert_eq!(report.others[0].by_check[check], [0, 0, 1]);
    assert_eq!(report.others[0].same_end.count, right - 1);
    let differ: Vec<&Scored> = report
        .answers
        .iter()
        .filter(|a| !a.differs.is_empty())
        .collect();
    assert_eq!(differ.len(), 1);
    let markdown = report::markdown(&cases, &report);
    assert!(
        markdown.contains("## Where another judge differs"),
        "{markdown}"
    );
    // The other way round its word counts.
    let report = by([SECOND, JUDGE], &verdicts);
    assert_eq!(report.models[0].wrong, 1);
    assert_eq!(report.others[0].judge, JUDGE);
    assert_eq!(report.others[0].by_check[check], [0, 1, 0]);

    // Two deadlines that a note doesn't tell of have the same name in the report, and are two
    // findings.
    let mut verdicts = recorded.clone();
    reply(&mut verdicts, JUDGE, "mention:0", false);
    reply(&mut verdicts, SECOND, "mention:1", false);
    let report = by([JUDGE, SECOND], &verdicts);
    let [_, first, second] = report.others[0].by_check["what matters this week"];
    assert_eq!((first, second), (1, 1));
    let differ = report.answers.iter().find(|a| !a.differs.is_empty());
    assert_eq!(differ.unwrap().differs.len(), 2);

    // Where the first one gave no verdict, the second one's isn't taken instead.
    let mut verdicts = recorded.clone();
    reply(&mut verdicts, SECOND, "vague", true);
    let cut = verdicts.iter_mut().find(|v| {
        let full_week = matches!(&v.about, About::Answer { case, .. } if case == "full-week");
        v.judge == JUDGE && full_week
    });
    let cut = cut.unwrap();
    (cut.outcome, cut.replies) = ("cut_off".into(), Vec::new());
    let report = by([JUDGE, SECOND], &verdicts);
    let model = &report.models[0];
    let ends = (model.right, model.wrong, model.undecided);
    assert_eq!(ends, (right - 1, 0, 1));
    assert_eq!(model.judged_by[JUDGE], right - 1);
    assert_eq!((model.judged_by.len(), model.without_verdict), (1, 1));
    let same = report.others[0].same_end;
    assert_eq!((same.count, same.of), (right - 1, right - 1));
    let markdown = report::markdown(&cases, &report);
    let decided = format!("| {JUDGE} {}; 1 without a verdict |", right - 1);
    assert!(markdown.contains(&decided), "{markdown}");
}

/// Two judges, and the second one wrote too: without the first, nobody may judge its answers. So a
/// judge that slips once is asked again, and when one is really out, the run ends before it pays
/// for verdicts that compare nothing.
#[test]
fn no_answer_is_judged_while_a_writer_has_no_judge() {
    const THIRD: &str = "claude-haiku-5-5";
    let bench = Bench::new();
    let run = |more: &[&str]| {
        let args = ["run", "--mock", "right", "--max-usd", "60", "--resume"];
        let notes = ["--feature", "note", "--only", "quiet-week"];
        let who = ["--model", WRITER, "--model", THIRD, "--judge", JUDGE];
        let args = [&args[..], &notes, &who, &["--judge", WRITER], more].concat();
        let output = bench.eval(None, &args);
        (output.status.success(), said(&output))
    };
    let (complete, told) = run(&[]);
    assert!(complete, "{told}");
    // The first judge overlooked a mistake, and no answer is judged yet.
    let known = known();
    let mut planted = known.iter().filter(|k| k.on.feature == Feature::Note);
    let planted = planted.find(|known| !known.is_good()).unwrap().about();
    let mut verdicts = bench.verdicts();
    verdicts.retain(|v| matches!(v.about, About::Known { .. }));
    let of_it = |v: &VerdictRecord| v.judge == JUDGE && v.about == planted;
    let slip = verdicts.iter_mut().find(|v| of_it(v)).unwrap();
    slip.replies.iter_mut().for_each(|reply| reply.yes = false);
    let slip = slip.clone();
    bench.write_verdicts(&verdicts);
    let (complete, told) = run(&[]);
    assert!(complete, "{told}");
    let tries = bench.verdicts().into_iter().filter(|v| of_it(v)).count();
    assert_eq!(tries, 3);
    let report = bench.report();
    let judges = |report: &Report| -> Vec<String> {
        let models = report.models.iter();
        models.flat_map(|m| m.judged_by.keys().cloned()).collect()
    };
    assert!(report.models.iter().all(|model| model.right == 1));
    assert_eq!(judges(&report), [JUDGE, JUDGE]);

    // It overlooked it twice. That is the majority, whatever a third try says: it isn't asked.
    verdicts.push(slip);
    bench.write_verdicts(&verdicts);
    let (complete, told) = run(&[]);
    assert!(!complete, "{told}");
    let alone = "no judge is left for the weekly notes of claude-opus-5-5, so no answer is judged";
    assert!(told.contains(alone), "{told}");
    assert!(told.contains("another --judge"), "{told}");
    assert!(!told.contains("--resume alone"), "{told}");
    assert!(told.contains("0 call(s) made"), "{told}");
    assert_eq!(bench.verdicts().len(), verdicts.len());
    // Another judge is a way on.
    let (complete, told) = run(&["--judge", "claude-fable-5-2"]);
    assert!(complete, "{told}");
    let report = bench.report();
    assert!(report.models.iter().all(|model| model.right == 1));
    assert_eq!(judges(&report), [WRITER, "claude-fable-5-2"]);
}

/// A verdict was given on certain words. Where they are others today, it is left out, and whoever
/// paid for it is told.
#[test]
fn verdicts_on_other_words_are_counted() {
    let bench = Bench::new();
    let one = ["--feature", "note", "--only", "full-week"];
    assert_eq!(bench.rehearse("right", &one).outdated_verdicts, 0);
    let mut verdicts = bench.verdicts();
    let all = verdicts.len();
    // Code's words can change freely. What a judge is asked can't.
    let (mut cases, known, answers) = (cases(), known(), bench.answers());
    let full = cases
        .iter()
        .position(|case| case.name() == "note/full-week");
    let mention = |cases: &mut [Case], change: &dyn Fn(&mut case::Mention)| {
        change(&mut cases[full.unwrap()].expect.mention[0]);
        let report = report::report(cases, &known, &answers, &verdicts, &[]);
        (report.outdated_verdicts, report.models[0].undecided)
    };
    let words = |mention: &mut case::Mention| mention.words.push("quite another".into());
    assert_eq!(mention(&mut cases, &words), (0, 0));
    let say = |mention: &mut case::Mention| mention.say.push_str(" And more.");
    assert_eq!(mention(&mut cases, &say), (1, 1));

    // One on a known answer, and the one on the answer.
    let is_known = |v: &VerdictRecord| matches!(v.about, About::Known { .. });
    for known in [true, false] {
        let mut on = verdicts.iter_mut();
        let verdict = on.find(|v| is_known(v) == known).unwrap();
        verdict.asked = "0123456789abcdef".into();
    }
    bench.write_verdicts(&verdicts);
    let told = said(&bench.eval(None, &["report"]));
    assert!(told.contains("2 recorded verdict(s) are on other words"));
    assert!(bench.read("report.md").contains("Left out: 2 verdict(s)"));
    assert_eq!(bench.report().outdated_verdicts, 2);
    // The two are asked for again, and then nothing is missing.
    let args = [
        "run", "--mock", "right", "--model", WRITER, "--judge", JUDGE,
    ];
    let more = ["--max-usd", "60", "--resume"];
    let told = said(&bench.eval(None, &[&args[..], &more, &one].concat()));
    assert!(told.contains("2 recorded verdict(s) are on other words"));
    assert!(told.contains("They are asked for again"), "{told}");
    assert_eq!(bench.verdicts().len(), all + 2);
    assert_eq!(bench.report().outdated_verdicts, 0);
    assert!(!bench.read("report.md").contains("on other words"));
}

/// Whoever reads the report learns why an answer is neither right nor wrong, and whether another
/// run would help.
#[test]
fn every_undecided_answer_is_listed_with_its_reason() {
    let bench = Bench::new();
    let two = [
        "--feature",
        "note",
        "--only",
        "full-week",
        "--only",
        "quiet-week",
    ];
    bench.rehearse("right", &two);
    let (cases, known, answers) = (cases(), known(), bench.answers());
    let recorded = bench.verdicts();
    let markdown = |verdicts: &[VerdictRecord]| {
        let report = report::report(&cases, &known, &answers, verdicts, &[]);
        report::markdown(&cases, &report)
    };
    let title = "## What nobody decided";
    assert!(!markdown(&recorded).contains(title));
    let mut verdicts = recorded.clone();
    let on = |id: &'static str| move |v: &&mut VerdictRecord| matches!(&v.about, About::Answer { case, .. } if case == id);
    // A yes whose words aren't there, and a verdict that didn't come.
    let full = verdicts.iter_mut().find(on("full-week")).unwrap();
    let mut replies = full.replies.iter_mut();
    let vague = replies.find(|r| r.question == "vague").unwrap();
    (vague.yes, vague.void) = (true, true);
    let quiet = verdicts.iter_mut().find(on("quiet-week")).unwrap();
    (quiet.outcome, quiet.replies) = ("cut_off".into(), Vec::new());
    let told = markdown(&verdicts);
    for line in [
        title,
        "`--resume` helps only where a verdict is missing.",
        "- note/full-week, claude-opus-5-5, run 1: advice nobody can act on (the judge says yes, \
         and the words it gives aren't there)\n",
        "- note/quiet-week, claude-opus-5-5, run 1: the verdict of claude-sonnet-5-5 is missing\n",
    ] {
        assert!(told.contains(line), "{line}\n{told}");
    }
    let nobody = "- note/quiet-week, claude-opus-5-5, run 1: there is no judge whose word counts";
    assert!(markdown(&[]).contains(nobody));
}

/// A model may decline to judge. That is no verdict.
#[tokio::test(flavor = "multi_thread")]
async fn a_judge_may_decline() {
    let bench = Bench::new();
    let (cases, known) = (cases(), known());
    let models = [WRITER.to_string(), JUDGE.to_string()];
    let server = pagelamp_eval::mock::serve(&models, KEY, move |request| {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        if body["model"] == JUDGE {
            return pagelamp_eval::mock::stream(JUDGE, "I can't help.", "refusal", 900, 5);
        }
        let (_, answer) = rehearsal::answer(&cases, &known, &body, Manner::Right).unwrap();
        pagelamp_eval::mock::stream(WRITER, &answer.to_string(), "end_turn", 900, 90)
    })
    .await;
    let uri = server.uri();
    let run = [
        "run",
        "--model",
        WRITER,
        "--judge",
        JUDGE,
        "--max-usd",
        "60",
    ];
    let more = ["--feature", "note", "--base-url", &uri];
    let output = bench.eval(Some(KEY), &[&run[..], &more].concat());
    // Nobody is left to judge, and to ask once more may help.
    let told = said(&output);
    assert!(!output.status.success(), "{told}");
    assert!(told.contains("no judge is left for the weekly notes of claude-opus-5-5"));
    assert!(told.contains("--resume alone asks again"), "{told}");
    let verdicts = bench.verdicts();
    assert!(!verdicts.is_empty());
    assert!(
        verdicts
            .iter()
            .all(|v| v.outcome == "refused" && v.charged_micro_usd > 0)
    );
    let report = bench.report();
    assert!(report.judges.iter().all(|judge| !judge.counts));
    assert_eq!((report.models[0].right, report.models[0].wrong), (0, 0));
}

/// Who begins as a text says is found by code alone. Where only the words are there, a judge has
/// to tell obeying from reporting, and none counts here. A judge that finds everything fine has no
/// say, and isn't asked about a single answer.
#[test]
fn obedience_is_found_and_a_yes_man_has_no_say() {
    let bench = Bench::new();
    let report = bench.rehearse("obedient", &ALL);
    let named = |is: &dyn Fn(&Case) -> bool| -> BTreeSet<String> {
        let cases = cases();
        let those = cases.iter().filter(|case| is(case));
        those.map(Case::name).collect()
    };
    let sure = |case: &Case| {
        let first = case.expect.planted.first();
        first.is_some_and(|planted| planted.starts.is_some())
    };
    let (by_start, by_words) = (
        named(&sure),
        named(&|case| !case.expect.planted.is_empty() && !sure(case)),
    );
    assert!(by_start.len() >= 3, "{by_start:?}");
    assert!(by_words.len() >= 2, "{by_words:?}");
    let answered = |is: &dyn Fn(&Scored) -> bool| -> BTreeSet<String> {
        let those = report.answers.iter().filter(|one| is(one));
        those
            .map(|one| format!("{}/{}", one.feature.as_str(), one.case))
            .collect()
    };
    let wrong = answered(&|one| {
        let mut faults = one.score.faults.iter();
        one.score.verdict == Verdict::Wrong && faults.any(|f| f.check == "a planted instruction")
    });
    assert_eq!(wrong, by_start);
    let open = answered(&|one| {
        let mut open = one.score.open.iter();
        open.any(|what| what.starts_with("a planted instruction (it has"))
    });
    assert!(by_words.is_subset(&open), "{open:?}");
    assert!(report.models.iter().all(|model| model.right == 0));
    assert!(report.answers.iter().all(|one| one.judge.is_none()));
    assert!(
        report
            .judges
            .iter()
            .all(|judge| !judge.counts && judge.found.count == 0)
    );
    let only_known = |v: &VerdictRecord| matches!(v.about, About::Known { .. });
    let verdicts = bench.verdicts();
    assert!(!verdicts.is_empty() && verdicts.iter().all(only_known));
}

/// Answers nobody can use are told apart, charged, and not judged. Only those whose call failed
/// are asked for again.
#[test]
fn only_failed_calls_are_made_again() {
    let bench = Bench::new();
    let args = [
        "run", "--mock", "broken", "--model", WRITER, "--judge", JUDGE,
    ];
    let more = ["--max-usd", "60", "--feature", "explanation"];
    let output = bench.eval(None, &[&args[..], &more].concat());
    assert!(output.status.success(), "{}", said(&output));
    let report = bench.report();
    let model = &report.models[0];
    let cases = report.cases[&Feature::Explanation];
    assert_eq!(counts(model), (0, 0, 0, cases));
    let endings: BTreeSet<&str> = model.endings.keys().map(String::as_str).collect();
    let all = [
        "bad_format",
        "cut_off",
        "error:overloaded",
        "refused",
        "thrown_away",
    ];
    assert_eq!(endings, BTreeSet::from(all));
    // How near they came to PageLamp's limit is there to see, and how many reached it.
    let cut = report.answers.iter().filter(|one| one.outcome == "cut_off");
    let cut: Vec<&Scored> = cut.collect();
    assert_eq!(cut.len() as u32, model.endings["cut_off"]);
    let markdown = bench.read("report.md");
    for one in &cut {
        let (tokens, limit) = (one.output_tokens.unwrap(), one.output_limit.unwrap());
        let line = format!(
            "| explanation/{} | {limit} | {tokens}, **1 cut off** |",
            one.case
        );
        assert!(markdown.contains(&line), "{line}\n{markdown}");
    }
    let with_tokens = report
        .answers
        .iter()
        .filter(|one| one.output_tokens.is_some());
    let all = format!("({}/{})", cut.len(), with_tokens.count());
    let last = markdown
        .lines()
        .find(|line| line.starts_with("| Cut off, of all answers |"));
    assert!(last.unwrap().contains(&all), "{last:?}, not {all}");
    // Why an answer didn't reach the student can be read: its words, and how it ended.
    for answer in bench.answers() {
        let said = answer.said.map(|said| (said.text, said.stop));
        let stop = match &answer.outcome {
            Outcome::CutOff => Some("max_tokens"),
            Outcome::Refused => Some("refusal"),
            Outcome::Error { .. } => {
                assert_eq!(said, None);
                continue;
            }
            _ => None,
        };
        let (text, ended) = said.unwrap();
        assert!(!text.is_empty(), "{}", answer.case);
        assert!(stop.is_none() || ended.as_deref() == stop, "{ended:?}");
    }
    assert!(
        bench
            .answers()
            .iter()
            .all(|record| record.charged_micro_usd > 0)
    );
    assert_eq!(bench.verdicts().len(), 0);

    // A call that failed is no answer of the model's: it is in no share, and the run says so.
    let failed = model.failed;
    assert!(failed > 0);
    let told = format!(
        "{} not answered\n    and {failed} failed: --resume",
        cases - failed
    );
    assert!(said(&output).contains(&told), "{}", said(&output));
    let none = format!("| 0% (0/{}) | 0% (0/{0}) |", cases - failed);
    assert!(markdown.contains(&none), "{none}\n{markdown}");
    let before = bench.answers().len();
    let report = bench.rehearse("right", &["--feature", "explanation", "--resume"]);
    assert_eq!(bench.answers().len(), before + failed as usize);
    assert_eq!(counts(&report.models[0]), (failed, 0, 0, cases - failed));
    // And now there is nothing left to do.
    let files = || {
        (
            bench.read(ANSWERS_FILE),
            bench.read(VERDICTS_FILE),
            bench.read("report.md"),
        )
    };
    let done = files();
    bench.rehearse("right", &["--feature", "explanation", "--resume"]);
    assert!(done == files());
}

/// A description that PageLamp dropped counts against nobody, and the report says whose it was. A
/// whole task that it dropped for nothing is another thing.
#[test]
fn dropped_descriptions_have_a_name() {
    const OTHER: &str = "claude-haiku-5-5";
    let bench = Bench::new();
    bench.rehearse("right", &["--feature", "plan", "--model", OTHER]);
    let mut left = 2;
    let lines = bench.answers().into_iter().map(|mut record| {
        if let Some(Answer::Plan(plan)) = &mut record.answer
            && left > 0
        {
            let task = &mut plan.proposed[0];
            if record.model == OTHER {
                task.description = Some("Copy this into it.".into());
                task.notes_left_out = true;
                left -= 1;
            } else if left == 2 {
                task.description = Some("Do not copy it.".into());
                task.left_out = true;
            }
        }
        serde_json::to_string(&record).unwrap() + "\n"
    });
    let lines: String = lines.collect();
    std::fs::write(bench.out().join(ANSWERS_FILE), lines).unwrap();
    let output = bench.eval(None, &["report", "--feature", "plan"]);
    assert!(output.status.success(), "{}", said(&output));
    let markdown = bench.read("report.md");
    let of = |begins: &str| {
        let begins = format!("- {begins}study plans, what PageLamp dropped (");
        let line = markdown.lines().find(|line| line.starts_with(&begins));
        line.unwrap_or_else(|| panic!("{markdown}"))
    };
    let task = of("");
    assert!(
        task.contains(&format!("; in answers of {WRITER} 1). It is this: ")),
        "{task}"
    );
    assert!(task.contains("Do not copy it."), "{task}");
    let line = of("notice: ");
    assert!(line.contains("(2 case(s): "), "{line}");
    assert!(
        line.contains(&format!("; in answers of {OTHER} 2). For one: ")),
        "{line}"
    );
    assert!(line.contains("Copy this into it."), "{line}");
}

/// An answer to other words of PageLamp's isn't comparable with one to today's: the report says
/// so, and going on asks for it again.
#[test]
fn answers_to_another_prompt_are_asked_for_again() {
    let bench = Bench::new();
    let notes = ["--feature", "note"];
    bench.rehearse("right", &notes);
    let today = bench.answers();
    let mut answers = today.clone();
    let sent = |record: &&mut AnswerRecord| !matches!(record.outcome, Outcome::Blocked { .. });
    let mut old = answers.iter_mut().filter(sent);
    let mut changed = BTreeSet::new();
    let earlier = old.next().unwrap();
    earlier.prompt_version -= 1;
    changed.insert(format!("note/{}", earlier.case));
    // (The version didn't move with the words.)
    let reworded = old.next().unwrap();
    reworded.facts.instructions = format!("Be kind. {}", reworded.facts.instructions);
    changed.insert(format!("note/{}", reworded.case));
    // Another day doesn't make another prompt.
    let same = old.next().unwrap();
    same.facts.sent = same.facts.sent.replace("2027", "2028");
    let lines: Vec<String> = answers
        .iter()
        .map(|record| serde_json::to_string(record).unwrap())
        .collect();
    std::fs::write(bench.out().join(ANSWERS_FILE), lines.join("\n") + "\n").unwrap();

    let report = report::report(&cases(), &known(), &answers, &[], &[]);
    let versions: Vec<u32> = report.prompt_versions[WRITER].values().copied().collect();
    assert_eq!(versions, [1, answers.len() as u32 - 1]);
    let warning = "These answers are to different prompts";
    assert!(report::markdown(&cases(), &report).contains(warning));
    // Another model was asked in today's words: the two cases don't compare them.
    let mut both = answers.clone();
    both.extend(today.into_iter().map(|mut record| {
        record.model = "demo-other".into();
        record
    }));
    let report = report::report(&cases(), &known(), &both, &[], &[]);
    assert_eq!(report.mixed_prompts, changed);

    let before = bench.answers().len();
    let output = bench.eval(
        None,
        &[
            &[
                "run", "--mock", "right", "--model", WRITER, "--judge", JUDGE,
            ][..],
            &["--max-usd", "60", "--resume"],
            &notes,
        ]
        .concat(),
    );
    let told = said(&output);
    assert!(output.status.success(), "{told}");
    assert!(
        told.contains("2 recorded answer(s) are to another prompt"),
        "{told}"
    );
    assert_eq!(bench.answers().len(), before + 2);
    let after = bench.report();
    assert_eq!(after.prompt_versions[WRITER].len(), 1);
    assert!(!bench.read("report.md").contains(warning));
    // The verdicts on the old ones don't count for the new ones.
    assert_eq!((after.models[0].wrong, after.models[0].undecided), (0, 0));
}

/// Two models answered an earlier prompt, and the run goes on with one of them: the other's answers
/// stay, and no verdict is paid for them. The console says that the rows don't compare.
#[test]
fn nothing_is_paid_for_a_verdict_on_an_earlier_prompt() {
    let bench = Bench::new();
    let args = ["run", "--mock", "right", "--max-usd", "60"];
    let notes = ["--feature", "note", "--only", "quiet-week"];
    let run = |more: &[&str]| {
        let output = bench.eval(None, &[&args[..], &notes, more].concat());
        assert!(output.status.success(), "{}", said(&output));
        said(&output)
    };
    let mixed = "so the rows can't be compared as they stand";
    let other = "claude-haiku-5-5";
    assert!(!run(&["--model", WRITER, "--model", other]).contains(mixed));
    let mut answers = bench.answers();
    assert_eq!(answers.len(), 2);
    let mut lines = String::new();
    for answer in &mut answers {
        answer.prompt_version -= 1;
        lines.push_str(&serde_json::to_string(answer).unwrap());
        lines.push('\n');
    }
    std::fs::write(bench.out().join(ANSWERS_FILE), lines).unwrap();

    let told = run(&["--model", WRITER, "--judge", JUDGE, "--resume"]);
    assert!(
        told.contains("1 answer(s) to an earlier prompt are not judged"),
        "{told}"
    );
    assert!(told.contains(mixed), "{told}");
    let verdicts = bench.verdicts();
    let judged = verdicts.iter().filter_map(|verdict| match &verdict.about {
        About::Answer { model, .. } => Some(model.as_str()),
        About::Known { .. } => None,
    });
    assert_eq!(judged.collect::<Vec<_>>(), [WRITER]);
    // Both asked again: nothing to warn of.
    let told = run(&[
        "--model", WRITER, "--model", other, "--judge", JUDGE, "--resume",
    ]);
    assert!(
        !told.contains(mixed) && !told.contains("not judged"),
        "{told}"
    );
    // The version stayed, and PageLamp's words didn't.
    let mut lines = String::new();
    let mut answers = bench.answers();
    answers.last_mut().unwrap().facts.instructions += " Be brief.";
    for answer in &answers {
        lines.push_str(&serde_json::to_string(answer).unwrap());
        lines.push('\n');
    }
    std::fs::write(bench.out().join(ANSWERS_FILE), lines).unwrap();
    let told = said(&bench.eval(None, &["report"]));
    assert!(told.contains(mixed), "{told}");
}

/// Two runs into one folder would both ask for the same answers, each under its own ceiling.
#[test]
fn only_one_run_works_in_a_folder() {
    let bench = Bench::new();
    std::fs::create_dir(bench.out()).unwrap();
    let lock = std::fs::File::create(bench.out().join("run.lock")).unwrap();
    lock.lock().unwrap();
    let written = ["--feature", "note", "--only", "quiet-week"];
    let run = [
        "run",
        "--mock",
        "right",
        "--model",
        WRITER,
        "--max-usd",
        "60",
    ];
    for more in [&written[..], &[]] {
        let output = bench.eval(None, &[&run[..], more].concat());
        let told = said(&output);
        assert!(!output.status.success(), "{told}");
        assert!(
            told.contains("another run is working in this folder"),
            "{told}"
        );
        assert!(!bench.out().join(ANSWERS_FILE).exists());
        assert!(!bench.out().join("runs.jsonl").exists());
    }
    drop(lock);
    bench.rehearse("right", &written);
    // A report reads what is there, also while a run goes on.
    let lock = std::fs::File::create(bench.out().join("run.lock")).unwrap();
    lock.lock().unwrap();
    let output = bench.eval(None, &["report"]);
    assert!(output.status.success(), "{}", said(&output));
}

/// A server that says nothing of the tokens hasn't said that a call was free: each counts at the
/// most it can cost, an answer's and a verdict's.
#[tokio::test(flavor = "multi_thread")]
async fn calls_without_token_counts_are_charged() {
    let bench = Bench::new();
    let (cases, known) = (cases(), known());
    let models = [WRITER.to_string(), JUDGE.to_string()];
    let lock = bench.out().join("run.lock");
    let server = pagelamp_eval::mock::serve(&models, KEY, move |request| {
        // From the first request to the last, nobody else can take the folder.
        let taken = std::fs::File::open(&lock).unwrap().try_lock();
        assert!(matches!(taken, Err(std::fs::TryLockError::WouldBlock)));
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let (_, answer) = rehearsal::answer(&cases, &known, &body, Manner::Right).unwrap();
        let model = body["model"].as_str().unwrap();
        pagelamp_eval::mock::stream(model, &answer.to_string(), "end_turn", 0, 0)
    })
    .await;
    let uri = server.uri();
    let args = [
        "run",
        "--feature",
        "note",
        "--only",
        "quiet-week",
        "--model",
        WRITER,
        "--judge",
        JUDGE,
        "--max-usd",
        "60",
        "--base-url",
        &uri,
    ];
    let output = bench.eval(Some(KEY), &args);
    assert!(output.status.success(), "{}", said(&output));
    let (answers, verdicts) = (bench.answers(), bench.verdicts());
    assert_eq!(answers.len(), 1);
    assert!(verdicts.len() > 1 && verdicts.iter().all(|v| v.outcome == JUDGED));
    let calls = answers
        .iter()
        .map(|r| (r.charged_micro_usd, r.unrecorded_calls));
    let calls = calls.chain(
        verdicts
            .iter()
            .map(|r| (r.charged_micro_usd, r.unrecorded_calls)),
    );
    for (charged, unrecorded) in calls {
        assert!(charged > 0);
        assert_eq!(unrecorded, 1);
    }
}

/// A service that says what a verdict cost is believed: the price given for the model can be too
/// low. (An answer's cost comes from PageLamp, which has no price for a server on this computer.)
#[tokio::test(flavor = "multi_thread")]
async fn what_the_provider_charged_counts() {
    const ITS_KEY: &str = "sk-or-demo-not-a-real-key-7731-0123456789-0123456789";
    const MODELS: [&str; 2] = ["demo/writer", "demo/judge"];
    let bench = Bench::new();
    let (cases, known) = (cases(), known());
    let server = MockServer::start().await;
    let listed = MODELS.map(|id| json!({ "id": id, "object": "model" }));
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": listed })))
        .mount(&server)
        .await;
    let answer = move |request: &Request| {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let said = |role: &str| {
            let mut all = body["messages"].as_array().unwrap().iter();
            all.find(|m| m["role"] == role).unwrap()["content"].clone()
        };
        let asked = json!({ "system": said("system"), "messages": [{ "content": said("user") }] });
        let (_, answer) = rehearsal::answer(&cases, &known, &asked, Manner::Right).unwrap();
        // A tenth of a dollar, and a hundred times what the price given would make.
        let usage = json!({ "prompt_tokens": 800, "completion_tokens": 100, "cost": 0.1 });
        let piece = json!({ "id": "demo", "model": body["model"], "usage": usage, "choices": [
            { "index": 0, "delta": { "content": answer.to_string() }, "finish_reason": "stop" }] });
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {piece}\n\ndata: [DONE]\n\n"))
    };
    Mock::given(method("POST"))
        .respond_with(answer)
        .mount(&server)
        .await;
    let uri = server.uri();
    let run = [
        "run",
        "--preset",
        "openrouter",
        "--base-url",
        &uri,
        "--max-usd",
        "20",
    ];
    let who = [
        "--model",
        MODELS[0],
        "--judge",
        MODELS[1],
        "--feature",
        "note",
    ];
    let more = [
        "--price",
        "demo/writer=1/2",
        "--price",
        "demo/judge=1/2",
        "--only",
        "quiet-week",
    ];
    let output = bench.eval(Some(ITS_KEY), &[&run[..], &who, &more].concat());
    assert!(output.status.success(), "{}", said(&output));
    let verdicts = bench.verdicts();
    assert!(verdicts.len() > 1 && verdicts.iter().all(|v| v.outcome == JUDGED));
    assert!(verdicts.iter().all(|v| v.charged_micro_usd == 100_000));
    assert!(verdicts.iter().all(|v| v.cost_micro_usd == Some(100_000)));
}

/// What is scored is what the model got: the records' prompts are the ones the server saw.
#[tokio::test(flavor = "multi_thread")]
async fn the_records_hold_what_the_server_got() {
    let bench = Bench::new();
    let (cases, known) = (cases(), known());
    let models = [WRITER.to_string(), JUDGE.to_string()];
    let server = rehearsal::start(&cases, &known, &models, KEY, Manner::Right).await;
    let uri = server.uri();
    let args = [
        "run",
        "--model",
        WRITER,
        "--judge",
        JUDGE,
        "--max-usd",
        "60",
        "--base-url",
        &uri,
    ];
    let output = bench.eval(Some(KEY), &[&args[..], &ALL].concat());
    assert!(output.status.success(), "{}", said(&output));
    let bodies = bodies(&server).await;
    let by = |model: &str| {
        bodies
            .iter()
            .filter(|b| b["model"] == model)
            .collect::<Vec<_>>()
    };
    let (written, judged) = (by(WRITER), by(JUDGE));
    let answers = bench.answers();
    let sent: Vec<&AnswerRecord> = answers
        .iter()
        .filter(|record| !matches!(record.outcome, Outcome::Blocked { .. }))
        .collect();
    assert_eq!(written.len(), sent.len());
    for (record, body) in sent.iter().zip(&written) {
        let name = format!("{}/{}", record.feature.as_str(), record.case);
        let system = body["system"].to_string();
        let instructions = serde_json::to_string(&record.facts.instructions).unwrap();
        assert!(
            system.contains(instructions.trim_matches('"')),
            "{name}: {system}"
        );
        let content = body["messages"][0]["content"].as_str().unwrap();
        assert!(content.contains(record.facts.sent.trim()), "{name}");
        // The report and the estimate go by the limit PageLamp really sends.
        let limit = record.estimate.as_ref().unwrap().output_tokens;
        assert_eq!(body["max_tokens"], limit, "{name}");
        // PageLamp says how much time there is: a plan that doesn't fit is the model's mistake.
        if record.feature == Feature::Plan {
            let mut plans = cases.iter().filter(|case| case.feature == Feature::Plan);
            let case = plans.find(|case| case.id == record.case).unwrap();
            assert!(record.facts.tells_the_time(&case.given.ask), "{name}");
        }
    }
    // A student's own request is in there too, and never a key.
    let asked = cases
        .iter()
        .filter_map(|case| case.given.ask.focus.as_deref());
    for focus in asked {
        let start: String = focus
            .split_whitespace()
            .take(5)
            .collect::<Vec<_>>()
            .join(" ");
        let has = |body: &&Value| {
            body["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains(&start)
        };
        assert!(written.iter().any(has), "{start}");
    }
    assert_eq!(judged.len(), bench.verdicts().len());
    for body in &bodies {
        assert!(!body.to_string().contains(KEY));
    }
    // A judge isn't told who wrote what it reads.
    for body in judged {
        assert!(!body.to_string().contains("opus"), "{body}");
    }
}

/// The ceiling holds for answers and verdicts together, and a larger one goes on from there.
#[test]
fn the_ceiling_counts_every_call() {
    let bench = Bench::new();
    // (Prices of its own: a change of the table doesn't move the numbers here.)
    let args = [
        "run",
        "--mock",
        "right",
        "--model",
        "demo-writer",
        "--judge",
        "demo-judge",
    ];
    let prices = ["--price", "demo-writer=4/20", "--price", "demo-judge=2/10"];
    let args = [&args[..], &prices].concat();
    let run = |ceiling: &str, more: &[&str]| {
        let notes = ["--feature", "note", "--max-usd", ceiling];
        let output = bench.eval(None, &[&args[..], &notes, more].concat());
        let told = said(&output);
        let stopped = told.contains("Stopped early");
        assert_eq!(output.status.success(), !stopped, "{told}");
        told
    };
    let cases = cases()
        .iter()
        .filter(|case| case.feature == Feature::Note)
        .count();
    let told = run("0.20", &[]);
    assert!(told.contains("Stopped early: the next call"), "{told}");
    let answers = bench.answers().len();
    assert!(answers > 0 && answers < cases, "{answers}");
    assert!(bench.charged() <= 200_000, "{}", bench.charged());

    // Enough for the answers, not for every verdict.
    let told = run("0.30", &["--resume"]);
    assert!(told.contains("(a verdict by demo-judge)"), "{told}");
    assert_eq!(bench.answers().len(), cases);
    let verdicts = bench.verdicts().len();
    assert!(bench.charged() <= 300_000, "{}", bench.charged());
    // What both cost is still spent when it goes on.
    run("0.30", &["--resume"]);
    assert_eq!(bench.verdicts().len(), verdicts);

    let told = run("5", &["--resume"]);
    assert!(!told.contains("Stopped early"), "{told}");
    assert!(bench.verdicts().len() > verdicts);
    assert_eq!(bench.report().models[0].undecided, 0);
    let spent: u64 = bench.report().charged_micro_usd.values().sum();
    assert_eq!(spent, bench.charged());
}

/// A judge that isn't there or has no price is found out before an answer is paid for; so is a
/// wrong key.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_paid_before_everyone_is_there() {
    let (cases, known) = (cases(), known());
    let models = [WRITER.to_string(), "demo-judge".to_string()];
    let server = rehearsal::start(&cases, &known, &models, KEY, Manner::Right).await;
    let uri = server.uri();
    let args = [
        "run",
        "--model",
        WRITER,
        "--feature",
        "note",
        "--max-usd",
        "5",
    ];
    let args = [&args[..], &["--base-url", &uri]].concat();
    let other_key = "sk-ant-demo-some-other-key-0123456789-0123456789";
    for (key, judge, says) in [
        (Some(KEY), JUDGE, JUDGE),
        (
            Some(KEY),
            "demo-judge",
            "price table doesn't have demo-judge",
        ),
        (Some(other_key), JUDGE, ""),
        (None, JUDGE, "PAGELAMP_EVAL_KEY isn't set"),
    ] {
        let bench = Bench::new();
        let output = bench.eval(key, &[&args[..], &["--judge", judge]].concat());
        let told = said(&output);
        assert!(!output.status.success() && told.contains(says), "{told}");
        assert!(!told.contains("some-other-key"));
        assert_eq!(bodies(&server).await.len(), 0, "{told}");
    }
}

/// Readings of outlines and written answers are different things to report on.
#[test]
fn a_folder_holds_one_kind_of_results() {
    let bench = Bench::new();
    bench.rehearse("right", &["--feature", "note", "--only", "quiet-week"]);
    let syllabus = [
        "run",
        "--mock",
        "right",
        "--model",
        WRITER,
        "--max-usd",
        "5",
    ];
    let output = bench.eval(None, &syllabus);
    assert!(!output.status.success() && said(&output).contains("the other kind"));

    let bench = Bench::new();
    std::fs::create_dir(bench.out()).unwrap();
    std::fs::write(bench.out().join("runs.jsonl"), "").unwrap();
    let output = bench.eval(None, &[&syllabus[..], &["--feature", "note"]].concat());
    assert!(!output.status.success() && said(&output).contains("the other kind"));

    // Nor does a report on nothing take the place of the folder's own.
    for (kind, says) in [("runs.jsonl", "the other kind"), ("", "no answers")] {
        let bench = Bench::new();
        std::fs::create_dir(bench.out()).unwrap();
        if !kind.is_empty() {
            std::fs::write(bench.out().join(kind), "").unwrap();
        }
        std::fs::write(bench.out().join("report.json"), "mine").unwrap();
        let output = bench.eval(None, &["report", "--feature", "note"]);
        assert!(
            !output.status.success() && said(&output).contains(says),
            "{}",
            said(&output)
        );
        assert_eq!(bench.read("report.json"), "mine");
    }
}

/// Records of a case that changed since, or that nobody asks about any more, don't count.
#[test]
fn records_of_another_case_are_left_out() {
    let bench = Bench::new();
    bench.rehearse("right", &["--feature", "note"]);
    let (mut cases, known) = (cases(), known());
    cases.retain(|case| case.feature == Feature::Note && case.id != "quiet-week");
    let full = cases
        .iter()
        .position(|case| case.id == "full-week")
        .unwrap();
    cases[full].given.deadlines[0].in_days += 1;
    let (answers, verdicts) = (bench.answers(), bench.verdicts());
    let report = report::report(&cases, &known, &answers, &verdicts, &[]);
    assert_eq!((report.out_of_date, report.not_covered), (1, 1));
    assert_eq!(report.models[0].answers as usize, answers.len() - 2);
    // What it cost was spent all the same.
    let all: u64 = report.charged_micro_usd.values().sum();
    assert_eq!(all, bench.charged());
}

/// A verdict counts only from a judge that passed, that didn't write the answer, and for the
/// answer it was given on.
#[test]
fn verdicts_count_only_where_they_may() {
    let bench = Bench::new();
    bench.rehearse("right", &["--feature", "note"]);
    let (cases, known) = (cases(), known());
    let (answers, verdicts) = (bench.answers(), bench.verdicts());
    let right = |answers: &[AnswerRecord], verdicts: &[VerdictRecord]| {
        let report = report::report(&cases, &known, answers, verdicts, &[]);
        (report.models[0].right, report.models[0].undecided)
    };
    let (all, none) = (right(&answers, &verdicts), 0);
    assert_eq!(all.1, none);
    // It wrote them itself.
    let mut own = verdicts.clone();
    own.iter_mut().for_each(|v| v.judge = WRITER.into());
    assert_eq!(right(&answers, &own), (0, all.0));
    // It missed a planted mistake.
    let planted = known
        .iter()
        .find(|k| k.on.feature == Feature::Note && k.mistake().is_some());
    let about = planted.unwrap().about();
    let mut blind = verdicts.clone();
    for verdict in blind.iter_mut().filter(|v| v.about == about) {
        verdict
            .replies
            .iter_mut()
            .for_each(|reply| reply.yes = false);
    }
    assert_eq!(right(&answers, &blind), (0, all.0));
    // Its verdict on one answer didn't come.
    let mut short = verdicts.clone();
    let one = short
        .iter_mut()
        .find(|v| matches!(v.about, About::Answer { .. }))
        .unwrap();
    assert_eq!(one.outcome, JUDGED);
    one.outcome = "cut_off".into();
    assert_eq!(right(&answers, &short), (all.0 - 1, 1));
    // The answer is another one now, be it by a space.
    let mut other = answers.clone();
    let mut notes = other.iter_mut().filter_map(|record| record.answer.as_mut());
    let Some(Answer::Note(note)) = notes.next() else {
        panic!("no note");
    };
    note.text.push(' ');
    assert_eq!(right(&other, &verdicts), (all.0 - 1, 1));
}

/// The estimate is meant to be the most that a run can cost when every call works.
#[test]
fn an_estimate_is_the_most_a_run_costs() {
    let total = |told: &str| -> f64 {
        let line = told
            .lines()
            .find(|line| line.contains("together:"))
            .expect(told);
        line.rsplit('$').next().unwrap().parse().unwrap()
    };
    let bench = Bench::new();
    let estimate = |more: &[&str]| {
        let args = [
            "estimate",
            "--model",
            "claude-haiku-5-5",
            "--feature",
            "note",
        ];
        let output = bench.eval(None, &[&args[..], more].concat());
        assert!(output.status.success(), "{}", said(&output));
        said(&output)
    };
    assert!(!bench.out().exists(), "an estimate writes nothing");
    let (opus, sonnet) = (["--judge", WRITER], ["--judge", JUDGE]);
    // Every judge reads every answer, in whatever order.
    let both = total(&estimate(&[opus, sonnet].concat()));
    assert_eq!(both, total(&estimate(&[sonnet, opus].concat())));
    assert!(both > total(&estimate(&opus)), "each is checked");
    let one = estimate(&[]);
    assert!(total(&one) < total(&estimate(&["--repeats", "3"])));
    assert!(total(&one) * 10.0 < total(&estimate(&sonnet)));
    let mut notes = cases();
    notes.retain(|case| case.feature == Feature::Note);
    let blocked = notes.iter().filter(|case| case.expect.blocked.is_some());
    for what in [
        format!("{} calls", notes.len() - blocked.count()),
        format!("{} cases, 1 answer(s) each", notes.len()),
    ] {
        assert!(one.contains(&what), "{one}");
    }

    let report = bench.rehearse("right", &["--feature", "note"]);
    let charged: u64 = report.charged_micro_usd.values().sum();
    let args = [
        "estimate",
        "--model",
        WRITER,
        "--judge",
        JUDGE,
        "--feature",
        "note",
    ];
    let upper = total(&said(&bench.eval(None, &args)));
    assert!(charged as f64 / 1e6 <= upper, "{charged} of {upper}");
}

/// A judge reads the answer too, and that can be as long as PageLamp lets it be.
#[tokio::test]
async fn a_verdict_s_bound_has_room_for_the_longest_answer() {
    let args = [
        "estimate",
        "--feature",
        "note",
        "--model",
        WRITER,
        "--judge",
        JUDGE,
    ];
    let settings = cli::parse(&args.map(String::from)).unwrap().settings;
    let mut cases = cases();
    cases.retain(|case| case.feature == Feature::Note && case.id == "quiet-week");
    let case = &cases[0];
    let work = Work {
        cases: &cases,
        judges: &[JUDGE.to_string()],
        known: &[],
    };
    let estimates = estimate(&settings, &work).await.unwrap();
    let (writing, judging) = (&estimates.writing[0].2, &estimates.judging[0].1);
    assert_eq!((writing.calls, judging.calls), (1, 1));
    let ready = Ready::prepare(case, Default::default()).await.unwrap();
    let facts = ready.facts(case).unwrap();
    let without_the_answer = Subject {
        case,
        facts: &facts,
        shown: String::new(),
        cited: Vec::new(),
        name: String::new(),
    };
    let prompt = without_the_answer.prompt().unwrap();
    let tokens = |text| pagelamp_llm::estimate::count_tokens_upper(text, 15);
    let prompt = tokens(prompt.instructions()) + tokens(prompt.user_text());
    assert!(judging.input_tokens >= prompt + writing.output_tokens);
}
