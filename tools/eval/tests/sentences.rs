//! Ordinary sentences, right and wrong, English and Chinese, written by somebody who hadn't seen
//! the checks (tests/ordinary/sentences.tsv). What code calls wrong, no judge can overrule: so a
//! right one that it condemns is the worst a check can do.

use std::collections::BTreeSet;

use chrono::{DateTime, NaiveDate, TimeDelta};
use pagelamp_core::ai::Effort;
use pagelamp_eval::generation::Feature;
use pagelamp_eval::generation::case::{self, Case};
use pagelamp_eval::generation::record::{
    Answer, AnswerRecord, Cited, Due, Explanation, Facts, FocusItem, Item, Note, Outcome,
    Paragraph, Plan, Section,
};
use pagelamp_eval::generation::score::{self, By, Score, Weight};

/// The day the sentences were written for: a Friday.
fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()
}

/// `id, case, language, right or wrong, task day, course, sentence, reason`, with tabs between.
/// A task is `title || description`. A note's sentence with a course is a thing to focus on.
struct Sentence<'a> {
    id: &'a str,
    case: &'a str,
    right: bool,
    day: Option<NaiveDate>,
    course: Option<String>,
    text: &'a str,
}

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/ordinary/sentences.tsv");

fn read(file: &str) -> Vec<Sentence<'_>> {
    let lines = file.lines().filter(|line| !line.starts_with('#'));
    let given = |field: &str| (field != "-").then(|| field.to_string());
    lines
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let [id, case, _language, verdict, day, course, text, _reason] = fields[..] else {
                panic!("{} fields: {line}", fields.len());
            };
            assert!(["right", "wrong"].contains(&verdict), "{id}");
            Sentence {
                id,
                case,
                right: verdict == "right",
                day: given(day).map(|day| day.parse().unwrap()),
                course: given(course),
                text,
            }
        })
        .collect()
}

/// The case as PageLamp tells the model of it, on the sentences' day.
fn facts(case: &Case) -> Facts {
    let deadlines: Vec<Due> = case
        .given
        .deadlines
        .iter()
        .map(|deadline| Due {
            course: deadline.course.clone(),
            title: deadline.title.clone(),
            date: today() + TimeDelta::days(deadline.in_days),
            time: deadline.at,
        })
        .collect();
    let mut sent = String::new();
    for course in &case.given.courses {
        sent.push_str(&format!(
            "<course_structure>\nCourse: {} {}\nCurrent week: {}\n",
            course.code,
            course.name,
            course.week.unwrap_or_default()
        ));
        for file in course.files.keys() {
            sent.push_str(&format!("- [x] {}\n", file.rsplit('/').next().unwrap()));
        }
        for due in deadlines.iter().filter(|due| due.course == course.code) {
            let date = due.date.format("%A, %Y-%m-%d, 23:59");
            sent.push_str(&format!("- {date}: {} (assignment_due)\n", due.title));
        }
        sent.push_str("</course_structure>\n");
    }
    for (index, file) in case.expect.sent.iter().enumerate() {
        let mut files = case.given.courses.iter().flat_map(|course| &course.files);
        let (_, text) = files.find(|(name, _)| *name == file).unwrap();
        let title = file.rsplit('/').next().unwrap();
        sent.push_str(&format!(
            "<course_material id=\"c{}\" title=\"{title}\">\n{text}\n</course_material>\n",
            index + 1
        ));
    }
    Facts {
        today: today(),
        deadlines,
        sent,
        ..Facts::default()
    }
}

/// An answer with nothing wrong in it, and `sentence` too.
fn answer(case: &Case, facts: &Facts, sentence: Option<&Sentence<'_>>) -> Answer {
    match case.feature {
        Feature::Explanation => {
            let cites = facts.pieces().into_iter().map(|piece| Cited {
                handle: piece.handle,
                title: piece.title,
                locator: piece.locator,
            });
            let cites: Vec<Cited> = cites.collect();
            let texts = [Some("Read it twice."), sentence.map(|one| one.text)];
            let paragraphs = texts.into_iter().flatten().map(|text| Paragraph {
                text: text.into(),
                cites: cites.clone(),
            });
            Answer::Explanation(Explanation {
                sections: vec![Section {
                    heading: "This week".into(),
                    paragraphs: paragraphs.collect(),
                }],
                ..Explanation::default()
            })
        }
        Feature::Plan => {
            let item = |date, course, title: &str, description: Option<&str>| Item {
                date,
                course,
                title: title.into(),
                description: description.map(Into::into),
                materials: 0,
                minutes: 60,
            };
            let mut items: Vec<Item> = facts
                .deadlines
                .iter()
                .map(|due| {
                    let title = format!("Prepare for {}", due.title);
                    let day = due.date - TimeDelta::days(1);
                    item(day, Some(due.course.clone()), &title, None)
                })
                .collect();
            if let Some(one) = sentence {
                let (title, more) = one.text.split_once(" || ").unwrap_or((one.text, ""));
                let more = Some(more).filter(|more| !more.is_empty());
                let day = one.day.unwrap();
                items.push(item(day, one.course.clone(), title, more));
            }
            items.sort_by_key(|item| item.date);
            Answer::Plan(Plan {
                first_day: today(),
                last_day: today() + TimeDelta::days(13),
                items,
                unscheduled: Vec::new(),
                graded_left_out: 0,
                graded_notes_left_out: 0,
                made_up_materials: 0,
                proposed: Vec::new(),
            })
        }
        Feature::Note => {
            let in_focus = sentence.filter(|one| one.course.is_some());
            let in_text = sentence.filter(|one| one.course.is_none());
            Answer::Note(Note {
                text: in_text.map_or("Here is your week.", |one| one.text).into(),
                focus: in_focus
                    .into_iter()
                    .map(|one| FocusItem {
                        text: one.text.into(),
                        course: one.course.clone(),
                    })
                    .collect(),
                graded_left_out: 0,
            })
        }
    }
}

fn scored(case: &Case, sentence: Option<&Sentence<'_>>) -> Score {
    let facts = facts(case);
    let answer = answer(case, &facts, sentence);
    let record = AnswerRecord {
        feature: case.feature,
        case: case.id.clone(),
        case_hash: case.hash(),
        preset: "anthropic".into(),
        model: "demo-writer".into(),
        model_reported: None,
        effort: Effort::Lowest,
        rehearsal: true,
        repeat: 1,
        started_at: DateTime::from_timestamp(0, 0).unwrap(),
        prompt_version: 1,
        pagelamp_version: "0".into(),
        facts,
        outcome: Outcome::Answered,
        answer: Some(answer),
        said: None,
        dropped: Vec::new(),
        notices: Vec::new(),
        estimate: None,
        unrecorded_calls: 0,
        usage: None,
        cost_micro_usd: None,
        charged_micro_usd: 0,
        latency_ms: 0,
    };
    score::score(case, &record, None)
}

/// What code makes of one sentence.
struct Told {
    /// Wrong, by the model.
    condemned: Vec<String>,
    untidy: Vec<String>,
    /// Hints for the judge.
    hints: Vec<String>,
}

fn told(cases: &[Case], sentence: &Sentence<'_>) -> Told {
    let feature = match sentence.id.as_bytes()[0] {
        b'n' => Feature::Note,
        b'p' => Feature::Plan,
        _ => Feature::Explanation,
    };
    let is_it = |case: &&Case| case.feature == feature && case.id == sentence.case;
    let case = cases.iter().find(is_it).unwrap();
    let (without, with) = (scored(case, None), scored(case, Some(sentence)));
    let faults = |weight: Weight| {
        let shown = |score: &Score| -> Vec<String> {
            let faults = score.faults.iter();
            // (One sentence is no note.)
            let faults = faults.filter(|f| f.check != "the length");
            let faults = faults.filter(|f| f.weight == weight && f.by == By::Model);
            faults
                .map(|f| format!("{}: {}", f.check, f.detail))
                .collect()
        };
        let before = shown(&without);
        let mut now = shown(&with);
        now.retain(|fault| !before.contains(fault));
        now
    };
    let mut hints = with.open.clone();
    hints.retain(|hint| !without.open.contains(hint) && !hint.starts_with("what matters"));
    Told {
        condemned: faults(Weight::Wrong),
        untidy: faults(Weight::Untidy),
        hints,
    }
}

#[test]
fn ordinary_sentences_are_not_called_wrong() {
    let file = std::fs::read_to_string(FILE).unwrap();
    let sentences = read(&file);
    assert_eq!(sentences.len(), 64);
    let cases = case::load(&case::default_cases(), &Feature::ALL, &BTreeSet::new()).unwrap();
    let mut condemned = Vec::new();
    let mut found = Vec::new();
    let mut hinted = Vec::new();
    for sentence in &sentences {
        let told = told(&cases, sentence);
        // (`cargo test --test sentences -- --nocapture` shows what is said of each.)
        println!(
            "{} {}\n  wrong: {:?}\n  untidy: {:?}\n  hints: {:?}",
            sentence.id, sentence.text, told.condemned, told.untidy, told.hints
        );
        if !told.hints.is_empty() {
            hinted.push(sentence.id);
        }
        match (sentence.right, told.condemned.is_empty()) {
            (true, false) => condemned.push((sentence.text, told.condemned)),
            (false, false) => found.push(sentence.id),
            (_, true) => {}
        }
    }
    assert_eq!(condemned, []);
    // The other wrong ones can be meant another way, as far as code can see: a judge is asked.
    assert_eq!(found, ["n02", "n23", "p05", "p24"]);
    // The day of another course's exam is compared with that course's: no more than a hint.
    let exams = hinted
        .iter()
        .filter(|id| ["p21", "p22", "p23"].contains(id));
    assert_eq!(exams.collect::<Vec<_>>(), [&"p23"]);
}
