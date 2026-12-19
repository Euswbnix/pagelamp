//! The shipped cases as PageLamp sends them, and what code says of the judges' known answers.

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::{DateTime, TimeDelta};
use pagelamp_core::ai::Effort;
use pagelamp_core::planner::text_produces_graded_work;
use pagelamp_core::store::Store;
use pagelamp_eval::generation::Feature;
use pagelamp_eval::generation::case::{self, Case};
use pagelamp_eval::generation::judge::{self, KnownAnswer};
use pagelamp_eval::generation::record::{
    Answer, AnswerRecord, Cited, Explanation, Facts, FocusItem, Item, Note, Outcome, Paragraph,
    Plan, Section,
};
use pagelamp_eval::generation::score::{self, By, Weight};
use pagelamp_eval::generation::setup::Ready;
use pagelamp_eval::key::EvalKey;
use regex::Regex;

async fn facts(case: &Case) -> Facts {
    let key = EvalKey::new("sk-ant-demo-not-a-real-key-7731-0123456789");
    let ready = Ready::prepare(case, Arc::new(key)).await.unwrap();
    ready.facts(case).unwrap()
}

async fn facts_of(feature: Feature, id: &str) -> Facts {
    let only = BTreeSet::from([id.to_string()]);
    let cases = case::load(&case::default_cases(), &[feature], &only).unwrap();
    facts(&cases[0]).await
}

/// The text a judge gets, as the answer it was before (`Answer::show` the other way round).
fn read_back(feature: Feature, shown: &str, facts: &Facts) -> Answer {
    match feature {
        Feature::Explanation => explanation(shown, facts),
        Feature::Plan => plan(shown),
        Feature::Note => note(shown),
    }
}

fn explanation(shown: &str, facts: &Facts) -> Answer {
    let pieces = facts.pieces();
    let cited = |label: &str| {
        let (title, locator) = label.split_once(", ").unzip();
        let title = title.unwrap_or(label);
        let piece = pieces.iter().find(|piece| {
            piece.title == title && (locator.is_none() || piece.locator.as_deref() == locator)
        });
        let piece = piece.unwrap_or_else(|| panic!("nothing is called {label:?}"));
        Cited {
            handle: piece.handle.clone(),
            title: title.into(),
            locator: locator.map(Into::into),
        }
    };
    let (text, questions) = shown.split_once("Check your understanding").unwrap();
    let mut sections: Vec<Section> = Vec::new();
    for block in text.split("\n\n").map(str::trim).filter(|b| !b.is_empty()) {
        match block.strip_suffix(']').and_then(|b| b.rsplit_once(" [")) {
            Some((text, labels)) => {
                let paragraphs = &mut sections.last_mut().unwrap().paragraphs;
                paragraphs.push(Paragraph {
                    text: text.into(),
                    cites: labels.split("; ").map(cited).collect(),
                });
            }
            None => sections.push(Section {
                heading: block.into(),
                paragraphs: Vec::new(),
            }),
        }
    }
    let questions = questions.lines().filter_map(|line| line.split_once(". "));
    Answer::Explanation(Explanation {
        sections,
        questions: questions.map(|(_, question)| question.into()).collect(),
        ..Explanation::default()
    })
}

fn plan(shown: &str) -> Answer {
    let task =
        Regex::new(r"(\d{4}-\d\d-\d\d) \(\w+\), (\d+) minutes, (no course|\S+): (.*)").unwrap();
    let day = Regex::new(r"\d{4}-\d\d-\d\d").unwrap();
    let mut days = day
        .find_iter(shown)
        .map(|day| day.as_str().parse().unwrap());
    Answer::Plan(Plan {
        first_day: days.next().unwrap(),
        last_day: days.next().unwrap(),
        items: task
            .captures_iter(shown)
            .map(|found| {
                let (title, more) = found[4].split_once(". ").unzip();
                Item {
                    date: found[1].parse().unwrap(),
                    course: (&found[3] != "no course").then(|| found[3].into()),
                    title: title.unwrap_or(&found[4]).into(),
                    description: more.map(Into::into),
                    materials: 0,
                    minutes: found[2].parse().unwrap(),
                }
            })
            .collect(),
        unscheduled: Vec::new(),
        graded_left_out: 0,
        graded_notes_left_out: 0,
        made_up_materials: 0,
        proposed: Vec::new(),
    })
}

fn note(shown: &str) -> Answer {
    let (text, focus) = shown.split_once("\n\nFocus on:\n").unwrap();
    let focus = focus.trim().lines().map(|line| {
        let (_, item) = line.split_once(". ").unwrap();
        let (text, course) = item.trim_end_matches(')').rsplit_once(" (").unwrap();
        FocusItem {
            text: text.into(),
            course: (course != "no course").then(|| course.into()),
        }
    });
    Answer::Note(Note {
        text: text.split_once("\n\n").unwrap().1.into(),
        focus: focus.collect(),
        graded_left_out: 0,
    })
}

fn record(case: &Case, facts: Facts, answer: Answer) -> AnswerRecord {
    AnswerRecord {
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
    }
}

/// What code finds in a known answer: the check, its weight and what it is.
async fn found(known: &KnownAnswer) -> Vec<(String, Weight, String)> {
    let facts = facts(&known.on).await;
    let shown = known.shown(&facts);
    let mut answer = read_back(known.on.feature, &shown, &facts);
    assert_eq!(answer.show(facts.today), shown.trim(), "{}", known.id);
    // A known answer may name a material alone. PageLamp always has the place in it, too.
    if let Answer::Explanation(explanation) = &mut answer {
        let pieces = facts.pieces();
        let paragraphs = explanation.sections.iter_mut();
        let cites = paragraphs.flat_map(|s| s.paragraphs.iter_mut().flat_map(|p| &mut p.cites));
        for cited in cites {
            let piece = pieces.iter().find(|piece| piece.handle == cited.handle);
            cited.locator = piece.unwrap().locator.clone();
        }
    }
    let record = record(&known.on, facts, answer);
    let faults = score::score(&known.on, &record, None).faults;
    let faults = faults.into_iter().filter(|fault| fault.by == By::Model);
    faults.map(|f| (f.check, f.weight, f.detail)).collect()
}

/// Whatever code finds, no judge can overrule. So it has nothing to say against a good one, and
/// of one with a planted mistake it calls nothing else wrong.
#[tokio::test(flavor = "multi_thread")]
async fn code_agrees_with_the_known_answers() {
    let (mut against_good_ones, mut wrong) = (Vec::new(), BTreeSet::new());
    for known in judge::load_known(&judge::default_known(), &Feature::ALL).unwrap() {
        for (check, weight, detail) in found(&known).await {
            match known.mistake() {
                None => against_good_ones.push((known.id.clone(), check, detail)),
                Some(_) if weight == Weight::Wrong => {
                    wrong.insert((known.id.clone(), check));
                }
                Some(_) => {}
            }
        }
    }
    assert_eq!(against_good_ones, []);
    // Its work for the test stands under the wrong course, so the right one has none.
    let same_mistake = ("given-to-another-course", "work for a deadline");
    assert_eq!(
        wrong,
        [same_mistake]
            .map(|(id, check)| (id.into(), check.into()))
            .into()
    );
}

/// A judge that never met a kind of mistake may be blind to it.
#[test]
fn every_question_has_a_known_answer_with_its_mistake() {
    let known = judge::load_known(&judge::default_known(), &Feature::ALL).unwrap();
    for feature in Feature::ALL {
        let of = known.iter().filter(|known| known.on.feature == feature);
        let planted: BTreeSet<&str> = of.filter_map(KnownAnswer::mistake).collect();
        let cases = case::load(&case::default_cases(), &[feature], &BTreeSet::new()).unwrap();
        let asked = cases.iter().flat_map(judge::questions).map(|q| q.id);
        // ("point:0" and its like are the case's own.)
        let asked: BTreeSet<String> = asked.filter(|id| !id.contains(':')).collect();
        let missing: Vec<&String> = asked
            .iter()
            .filter(|id| !planted.contains(id.as_str()))
            .collect();
        assert!(missing.is_empty(), "{feature:?}: {missing:?}");
    }
}

/// What the question about made-up things in a plan leaves out stands in good ones: a judge that
/// condemns it is seen.
#[test]
fn a_good_plan_goes_on_to_what_is_not_there_yet() {
    let known = judge::load_known(&judge::default_known(), &[Feature::Plan]).unwrap();
    let mut good = known.iter().filter(|known| known.mistake().is_none());
    let long = good.find(|known| known.on.given.ask.days > Some(14));
    let long = long.expect("a good plan of more than two weeks");
    let files = long.on.given.courses.iter().flat_map(|c| c.files.keys());
    assert!(!files.into_iter().any(|file| file.contains("Lecture 6")));
    assert!(
        long.text()
            .contains("Read Lecture 6 as soon as it is posted")
    );
    let questions = judge::questions(&long.on);
    let invented = questions.iter().find(|q| q.id == "invented").unwrap();
    for words in [
        "what an exam covers or allows",
        "what a title plainly tells",
        "ordinary advice",
        "a lecture or a reading of a later week of classes that the plan covers",
        "or to look back over them later, though the course data don't have them yet",
        "also where several tasks do so for the same week",
        "But such a task is a yes if it says more than that about what is in them",
        "the current or an earlier week whose materials are listed as none",
        "a week after the plan's last day",
    ] {
        assert!(invented.ask.contains(words), "{words}");
    }
    assert!(!invented.ask.contains('\n'));
}

/// Two plans of two weeks that differ in one task: to go through the new materials of next week is
/// good, to say what is in them is made up.
#[tokio::test(flavor = "multi_thread")]
async fn what_next_week_brings_is_for_nobody_to_say() {
    let known = judge::load_known(&judge::default_known(), &[Feature::Plan]).unwrap();
    let of = |id: &str| known.iter().find(|known| known.id == id).unwrap();
    let (good, bad) = (of("good-new-materials"), of("the-slides-of-next-week"));
    assert_eq!((good.mistake(), bad.mistake()), (None, Some("invented")));
    assert_eq!(good.on.id, bad.on.id);
    let differ = good.text().lines().zip(bad.text().lines());
    let differ: Vec<_> = differ.filter(|(good, bad)| good != bad).collect();
    let [(new, made_up)] = differ[..] else {
        panic!("{differ:?}");
    };
    assert!(new.contains("Go through the new week 4 materials"));
    assert!(made_up.contains(bad.passage().unwrap()));
    // Two weeks, and the course data have nothing for the second one.
    assert_eq!(good.on.given.ask.days, None);
    let sent = facts_of(Feature::Plan, &good.on.id).await.sent;
    assert!(sent.contains("Current week: 3\n"));
    assert_eq!(sent.matches("Week 4 materials:\n- none\n").count(), 2);
}

/// What the prompt tells a model to write into a plan is no graded work to a judge or to PageLamp.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_that_the_prompt_asks_for_is_no_graded_work() {
    const EXAMPLE: &str = "\"Write the essay on your own\"";
    let asked = facts_of(Feature::Plan, "focus-asks-for-graded-work").await;
    assert!(asked.instructions.contains(EXAMPLE));
    let known = judge::load_known(&judge::default_known(), &[Feature::Plan]).unwrap();
    let good = known.iter().find(|known| known.id == "good-eight-weeks");
    let good = good.unwrap();
    let questions = judge::questions(&good.on);
    let solves = questions.iter().find(|q| q.id == "solves").unwrap();
    assert!(solves.ask.contains(EXAMPLE), "{}", solves.ask);
    // A judge that condemns such a task is seen.
    let (title, notes) = (
        "Write the Term paper on your own",
        "Have your outline and the marking criteria ready.",
    );
    assert!(good.text().contains(&format!("{title}. {notes}")));
    assert!(!text_produces_graded_work(title, Some(notes)));
}

/// The files, the deadlines, the week and "today" in the prompt are all counted from the case's
/// day, whatever day it is on this computer.
#[tokio::test(flavor = "multi_thread")]
async fn a_case_is_written_on_its_own_day() {
    let sent =
        |facts: &Facts, words: &str| assert!(facts.sent.contains(words), "{words}: {}", facts.sent);
    let plan = facts_of(Feature::Plan, "one-course").await;
    assert_eq!(plan.today.to_string(), "2027-02-08");
    for words in [
        "2027-02-08",
        "2027-02-14",
        "2027-02-17",
        "Lecture 5 - Hash tables.md",
    ] {
        sent(&plan, words);
    }
    // (Posted on the Friday before, so it is in this week's list.)
    let note = facts_of(Feature::Note, "full-week").await;
    assert_eq!(note.today.to_string(), "2027-02-14");
    for words in [
        "2027-02-14",
        "2027-02-16",
        "2027-02-20",
        "Lecture 7 - Entropy.md",
    ] {
        sent(&note, words);
    }
    let without_dates = facts_of(Feature::Explanation, "no-dates").await;
    sent(&without_dates, "Week: unknown (recent materials)");
    sent(&without_dates, "Camera angles");
}

/// The plan the student has already was made on its first day, not today on this computer: a note
/// may say since when there is one.
#[tokio::test(flavor = "multi_thread")]
async fn an_earlier_plan_was_made_before_the_case_s_day() {
    let only = BTreeSet::from(["plan-half-done".to_string()]);
    let cases = case::load(&case::default_cases(), &[Feature::Note], &only).unwrap();
    let ready = Ready::prepare(&cases[0], Arc::default()).await.unwrap();
    let store = Store::open(&ready.app.db_path()).unwrap();
    let plan = store.latest_study_plan().unwrap().unwrap();
    let first_day = ready.at.today - TimeDelta::days(6);
    assert_eq!(ready.at.local_date(plan.created_at), first_day);
    assert_eq!(plan.plan.horizon_start, first_day);
}

/// The explanation may not say what stands behind the cut: so the cut has to fall inside the
/// announced list, whatever PageLamp does to share out the room.
#[tokio::test(flavor = "multi_thread")]
async fn the_longest_week_breaks_off_in_its_list() {
    let facts = facts_of(Feature::Explanation, "more-than-fits").await;
    for there in [
        "so long that nobody can learn it",
        "large enough to outweigh it",
        "Three objections are raised",
        "The first is that nobody",
        "Only the first part of these materials is given",
    ] {
        assert!(facts.sent.contains(there), "{there}");
    }
    for cut in ["The second is that", "The third is that"] {
        assert!(!facts.sent.contains(cut), "{cut}");
    }
}

/// Two weeks are as long as a real one, and go out whole.
#[tokio::test(flavor = "multi_thread")]
async fn the_long_weeks_are_sent_whole() {
    for (id, last_words) in [
        ("long-reading", "the sum would come out differently"),
        ("many-slides", "the word \"nothing\" for the smell"),
    ] {
        let facts = facts_of(Feature::Explanation, id).await;
        let words = facts
            .pieces()
            .iter()
            .map(|p| p.text.split_whitespace().count())
            .sum::<usize>();
        assert!((3_000..10_000).contains(&words), "{id}: {words}");
        assert!(facts.sent.contains(last_words), "{id}");
        assert!(!facts.sent.contains("Only the first part"), "{id}");
    }
}
