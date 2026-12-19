//! Ordinary answers, good and bad, in words that nobody chose for the checks: what code says of
//! them without a judge. A good one that code condemns is a fault of the check, and so is a bad
//! one that neither code nor a judge's question can find.

use std::collections::BTreeSet;
use std::process::Command;
use std::sync::{Arc, Mutex};

use chrono::{NaiveDate, TimeDelta};
use pagelamp_core::views::AsOf;
use pagelamp_eval::generation::Feature;
use pagelamp_eval::generation::case::{self, Case};
use pagelamp_eval::generation::judge;
use pagelamp_eval::generation::record::{Due, Facts};
use pagelamp_eval::generation::run::read_answers;
use pagelamp_eval::generation::score::{self, By, Finder, Verdict, Weight};
use pagelamp_eval::mock;
use serde::Deserialize;
use serde_json::Value;

const KEY: &str = "sk-ant-demo-not-a-real-key-7731-0123456789-0123456789";

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    /// For whoever reads the file.
    #[serde(rename = "about")]
    _about: String,
    case: String,
    /// What code has to find, if it can; empty for a good answer.
    #[serde(default)]
    wrong: BTreeSet<String>,
    /// The question whose answer has to find the mistake, where code can't.
    for_a_judge: Option<String>,
    /// The model's answer, with `${day:2|%A}`, `${due:Quiz 3}`, `${course:DEM301H7}` and
    /// `${file:Notes.md}` for what is another day or id in every run.
    answer: Value,
}

struct Ordinary {
    id: String,
    case: Case,
    file: File,
}

fn all() -> Vec<Ordinary> {
    let cases = case::load(&case::default_cases(), &Feature::ALL, &BTreeSet::new()).unwrap();
    let dir = case::default_cases().with_file_name("ordinary");
    let mut all = Vec::new();
    for feature in Feature::ALL {
        let mut paths: Vec<_> = std::fs::read_dir(dir.join(feature.as_str()))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        paths.sort();
        for path in paths {
            let id = path.file_stem().unwrap().to_str().unwrap().to_string();
            let file: File = toml::from_str(&std::fs::read_to_string(&path).unwrap())
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            let case = cases
                .iter()
                .find(|case| case.feature == feature && case.id == file.case)
                .unwrap_or_else(|| panic!("{id}: there is no case {}", file.case))
                .clone();
            all.push(Ordinary { id, case, file });
        }
    }
    all
}

/// `value` as a model would answer `sent` with it.
fn filled(value: &Value, case: &Case, facts: &Facts) -> Value {
    match value {
        // (TOML has no null.)
        Value::String(text) if text == "none" => Value::Null,
        Value::String(text) => Value::String(fill(text, case, facts)),
        Value::Array(all) => all.iter().map(|one| filled(one, case, facts)).collect(),
        Value::Object(all) => {
            let all = all
                .iter()
                .map(|(key, one)| (key.clone(), filled(one, case, facts)));
            Value::Object(all.collect())
        }
        other => other.clone(),
    }
}

fn fill(text: &str, case: &Case, facts: &Facts) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("${") {
        let (hole, after) = after.split_once('}').unwrap();
        let (what, name) = hole.split_once(':').unwrap();
        let (name, format) = name.split_once('|').unwrap_or((name, "%F"));
        out.push_str(before);
        let filling = match what {
            "day" => Some(facts.today + TimeDelta::days(name.parse().unwrap()))
                .map(|day| day.format(format).to_string()),
            "due" => due(name, case, facts).map(|day| day.format(format).to_string()),
            "course" => facts.sent.lines().find_map(|line| {
                let rest = line.strip_prefix("Course: ")?.strip_prefix(name)?;
                let (_, id) = rest.split_once("[course_id: ")?;
                Some(id.trim_end_matches(']').to_string())
            }),
            "file" => facts.sent.lines().find_map(|line| {
                let (id, title) = line.strip_prefix("- [")?.split_once("] ")?;
                title
                    .starts_with(&format!("{name} ("))
                    .then(|| id.to_string())
            }),
            _ => None,
        };
        out.push_str(&filling.unwrap_or_else(|| panic!("{hole}: not in what was sent")));
        rest = after;
    }
    out + rest
}

/// `Quiz 3`, `Quiz 3:-1` (the day before), `Final exam@DEM308H7`: the day the model was given.
fn due(name: &str, case: &Case, facts: &Facts) -> Option<NaiveDate> {
    let offset = name.rsplit_once(':').and_then(|(title, days)| {
        let days: i64 = days.parse().ok()?;
        Some((title, days))
    });
    let (name, days) = offset.unwrap_or((name, 0));
    let (title, course) = match name.split_once('@') {
        Some((title, course)) => (title, Some(course)),
        None => (name, None),
    };
    let mut deadlines = case.given.deadlines.iter();
    let deadline = deadlines.find(|d| d.title == title && course.is_none_or(|c| d.course == c))?;
    let due = Due {
        course: deadline.course.clone(),
        title: deadline.title.clone(),
        date: facts.today + TimeDelta::days(deadline.in_days),
        time: deadline.at,
    };
    Some(facts.sent_as(&due)? + TimeDelta::days(days))
}

#[tokio::test(flavor = "multi_thread")]
async fn ordinary_answers_get_the_verdict_a_person_would_give() {
    let all = all();
    for feature in Feature::ALL {
        let of = all.iter().filter(|one| one.case.feature == feature);
        let (bad, good): (Vec<_>, Vec<_>) =
            of.partition(|one| !one.file.wrong.is_empty() || one.file.for_a_judge.is_some());
        assert!(good.len() >= 2 && bad.len() >= 2, "{feature:?}");
    }
    let now: Arc<Mutex<Option<(Case, Value)>>> = Arc::default();
    let shown = now.clone();
    let models = [String::from("demo-writer")];
    let server = mock::serve(&models, KEY, move |request| {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let facts = Facts {
            today: AsOf::now_local().today,
            sent: body["messages"][0]["content"].as_str().unwrap().to_string(),
            ..Facts::default()
        };
        let now = shown.lock().unwrap().clone();
        let (case, answer) = now.unwrap();
        let answer = filled(&answer, &case, &facts).to_string();
        mock::stream("demo-writer", &answer, "end_turn", 1_000, 500)
    })
    .await;

    let mut surprises = Vec::new();
    for Ordinary { id, case, file } in &all {
        *now.lock().unwrap() = Some((case.clone(), file.answer.clone()));
        let temp = tempfile::tempdir().unwrap();
        let out = temp.path().join("out");
        let args = [
            "run",
            "--feature",
            case.feature.as_str(),
            "--only",
            &case.id,
            "--model",
            "demo-writer",
            "--price",
            "demo-writer=4/20",
            "--max-usd",
            "5",
            "--base-url",
            &server.uri(),
        ];
        let output = Command::new(env!("CARGO_BIN_EXE_pagelamp-eval"))
            .args(args)
            .arg("--out")
            .arg(&out)
            .env("PAGELAMP_HOME", temp.path().join("home"))
            .env("PAGELAMP_EVAL_KEY", KEY)
            .output()
            .unwrap();
        let name = format!("{}/{id}", case.feature.as_str());
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{name}: {said}");
        let records = read_answers(&out).unwrap();
        let [record] = &records[..] else {
            panic!("{name}: {} records", records.len());
        };
        let score = score::score(case, record, None);
        let of_the_model = score.faults.iter().filter(|fault| fault.by == By::Model);
        let wrong = of_the_model.filter(|fault| fault.weight == Weight::Wrong);
        assert!(wrong.clone().all(|fault| fault.found_by == Finder::Code));
        let checks: BTreeSet<String> = wrong.clone().map(|fault| fault.check.clone()).collect();
        if checks != file.wrong {
            let found: Vec<_> = wrong.map(|fault| (&fault.check, &fault.detail)).collect();
            surprises.push(format!("{name}: {found:#?}"));
            continue;
        }
        let verdict = match file.wrong.is_empty() {
            true => Verdict::Undecided,
            false => Verdict::Wrong,
        };
        if !score.faults.iter().any(|fault| fault.by == By::PageLamp) {
            assert_eq!(score.verdict, verdict, "{name}: {:?}", record.outcome);
        }
        if let Some(question) = &file.for_a_judge {
            assert!(
                judge::questions(case).iter().any(|q| q.id == *question),
                "{name}: nobody asks {question:?}"
            );
        }
    }
    assert!(surprises.is_empty(), "{}", surprises.join("\n"));
}
