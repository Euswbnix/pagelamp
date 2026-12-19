//! The deadlines in PageLamp's real prompts are read back: the scoring compares a date in an answer
//! with the one the model was given, so a line it can't read would make right dates look wrong.

use std::collections::BTreeSet;

use pagelamp_eval::generation::Feature;
use pagelamp_eval::generation::case::{self, Case};
use pagelamp_eval::generation::record::deadline_line;
use pagelamp_eval::generation::setup::Ready;

/// The lines under "Deadlines from … to …:" of each course.
fn listed(sent: &str) -> Vec<&str> {
    let mut lists = sent.split("\nDeadlines from ");
    lists.next();
    lists
        .flat_map(|list| {
            list.lines()
                .skip(1)
                .take_while(|line| line.starts_with("- "))
        })
        .filter(|line| *line != "- none")
        .collect()
}

#[tokio::test]
async fn every_deadline_line_of_a_prompt_is_understood() {
    let features = [Feature::Plan, Feature::Note];
    let cases = case::load(&case::default_cases(), &features, &BTreeSet::new()).unwrap();
    let mut read = BTreeSet::new();
    for case in &cases {
        let ready = Ready::prepare(case, Default::default()).await.unwrap();
        let facts = ready.facts(case).unwrap();
        for line in listed(&facts.sent) {
            let Some((date, title)) = deadline_line(line) else {
                panic!("{}: not understood: {line}", case.name());
            };
            assert!(date >= facts.today, "{}: {line}", case.name());
            let mut known = facts.deadlines.iter();
            assert!(
                known.any(|due| due.title == title && due.date == date),
                "{}: {line}",
                case.name()
            );
            read.insert(case.feature);
        }
        for due in &facts.deadlines {
            let told = facts.sent_as(due);
            let listed = listed(&facts.sent)
                .iter()
                .any(|line| line.contains(&due.title));
            assert_eq!(told.is_some(), listed, "{}: {}", case.name(), due.title);
        }
    }
    assert_eq!(read, BTreeSet::from(features), "both features list some");
}

/// Also the line of an exam on the morning after a 7-day plan, which says so; the one a day later
/// isn't sent.
#[tokio::test]
async fn an_exam_on_the_day_after_the_plan_is_understood() {
    let features = [Feature::Plan];
    let cases = case::load(&case::default_cases(), &features, &BTreeSet::new()).unwrap();
    let mut case: Case = cases
        .into_iter()
        .find(|case| !case.given.deadlines.is_empty())
        .unwrap();
    case.given.ask.days = Some(7);
    let deadline = case.given.deadlines[0].clone();
    case.given.deadlines = [("Morning exam", 7), ("Next exam", 8)]
        .map(|(title, in_days)| case::Deadline {
            title: title.into(),
            in_days,
            at: "09:00:00".parse().unwrap(),
            ..deadline.clone()
        })
        .into();
    let ready = Ready::prepare(&case, Default::default()).await.unwrap();
    let facts = ready.facts(&case).unwrap();
    let lines = listed(&facts.sent);
    let [line] = lines[..] else {
        panic!("{lines:?}");
    };
    assert!(line.ends_with(", after the plan's last day"), "{line}");
    let day = facts.today + chrono::TimeDelta::days(7);
    assert_eq!(deadline_line(line), Some((day, "Morning exam")));
    assert_eq!(facts.sent_as(&facts.deadlines[0]), Some(day));
    assert_eq!(facts.sent_as(&facts.deadlines[1]), None);
}

/// A title with a line break is sent as one line, and found again as that.
#[tokio::test]
async fn a_title_with_a_line_break_is_found_again() {
    for feature in [Feature::Plan, Feature::Note] {
        let cases = case::load(&case::default_cases(), &[feature], &BTreeSet::new()).unwrap();
        let mut case: Case = cases
            .into_iter()
            .find(|case| !case.given.deadlines.is_empty())
            .unwrap();
        case.given.deadlines[0].title = "Quiz 2\nRoom 12".into();
        case.given.deadlines[0].in_days = 2;
        let ready = Ready::prepare(&case, Default::default()).await.unwrap();
        let facts = ready.facts(&case).unwrap();
        let due = facts
            .deadlines
            .iter()
            .find(|due| due.title.contains("Room 12"));
        let due = due.expect("the quiz");
        assert!(facts.sent.contains(": Quiz 2 Room 12 ("), "{}", facts.sent);
        assert_eq!(facts.sent_as(due), Some(due.date));
    }
}
