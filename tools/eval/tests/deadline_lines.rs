//! The deadlines in PageLamp's real prompts are read back: the scoring compares a date in an answer
//! with the one the model was given, so a line it can't read would make right dates look wrong.

use std::collections::BTreeSet;

use pagelamp_eval::generation::Feature;
use pagelamp_eval::generation::case;
use pagelamp_eval::generation::record::deadline_line;
use pagelamp_eval::generation::setup::Ready;

/// The lines under "Deadlines in the next 14 days:" of each course.
fn listed(sent: &str) -> Vec<&str> {
    let mut lists = sent.split("Deadlines in the next ");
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
