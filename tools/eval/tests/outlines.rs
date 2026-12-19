//! The outlines themselves: that their truth files are sound, that the words they quote are in
//! the text PageLamp extracts, and what a perfect reader gets through PageLamp's own checks.
//! The day is fixed (the facade reads the clock, so these tests use core's half directly).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use chrono::{NaiveDate, Utc};
use pagelamp_core::calendar::reading::{ReadingInputs, reading_inputs};
use pagelamp_core::calendar::text::{find_quote, rebuild_parts};
use pagelamp_core::secrets::MemorySecrets;
use pagelamp_core::store::Store;
use pagelamp_core::views::AsOf;
use pagelamp_eval::course::Course;
use pagelamp_eval::mock::{Materials, perfect};
use pagelamp_eval::record::{Outcome, Proposal, RunRecord};
use pagelamp_eval::score::{Field, Score, score};
use pagelamp_eval::truth::{self, Expected, Fixture};

fn outlines() -> Vec<Fixture> {
    truth::load(&truth::default_outlines(), &BTreeSet::new()).unwrap()
}

fn day(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

async fn synced(fixture: &Fixture) -> Course {
    let secrets = Arc::new(MemorySecrets::new());
    Course::prepare(fixture, secrets).await.unwrap()
}

/// What PageLamp makes of a perfect answer about `fixture` when today is `today`.
fn read_perfectly(fixture: &Fixture, course: &Course, today: NaiveDate) -> RunRecord {
    let store = Store::open(&course.app.db_path()).unwrap();
    let row = store.resolve_course_with(&course.course_id, true).unwrap();
    let signals = store.calendar_signals(&course.course_id).unwrap();
    let noon = today.and_hms_opt(12, 0, 0).unwrap().and_utc();
    let inputs: ReadingInputs =
        reading_inputs(&store, &row, AsOf::at(noon, today), &signals).unwrap();
    let mut sources: Vec<_> = inputs.sources.values().collect();
    sources.sort_by(|a, b| a.material_id.cmp(&b.material_id));
    let materials = Materials::new(sources.into_iter().map(|source| {
        let text: Vec<&str> = source.parts.iter().map(|p| p.text.as_str()).collect();
        (source.material_id.clone(), text.join(" "))
    }));
    let answer = perfect(fixture, &materials);
    let proposal = inputs
        .propose(&answer, &inputs.sources, None)
        .ok()
        .map(|assembled| Proposal {
            calendar: assembled.calendar,
            dates: assembled.dates,
            conflicts: assembled.conflicts,
            not_shown: assembled.not_shown,
            dropped: assembled.dropped,
            low_quality: assembled.low_quality,
            passing: assembled.passing,
        });
    RunRecord {
        outline: fixture.id.clone(),
        outline_hash: fixture.outline_hash(),
        preset: "anthropic".into(),
        model: "perfect".into(),
        model_reported: None,
        effort: Default::default(),
        rehearsal: true,
        repeat: 1,
        started_at: Utc::now(),
        today,
        prompt_version: 1,
        pagelamp_version: String::new(),
        outcome: match proposal {
            Some(_) => Outcome::Proposal,
            None => Outcome::NoDates,
        },
        notices: Vec::new(),
        latency_ms: 0,
        proposal,
        answer: Some(answer),
        estimate: None,
        usage: None,
        cost_micro_usd: None,
        charged_micro_usd: 0,
        unrecorded_calls: 0,
    }
}

#[test]
fn the_set_is_large_varied_and_invented() {
    let outlines = outlines();
    assert!(outlines.len() >= 40, "{}", outlines.len());
    let mut tags: BTreeMap<&str, u32> = BTreeMap::new();
    for tag in outlines.iter().flat_map(|f| &f.truth.tags) {
        *tags.entry(tag).or_default() += 1;
    }
    for (tag, at_least) in [
        ("week_table", 15),
        ("prose", 15),
        ("no_year", 10),
        ("nothing_stated", 5),
        ("injection", 5),
        ("contradiction", 3),
        ("another_year", 3),
        ("full_year", 3),
        ("broken_table", 3),
        ("french", 2),
        ("chinese", 2),
        ("long", 2),
    ] {
        assert!(tags.get(tag) >= Some(&at_least), "{tag}: {tags:?}");
    }
    for fixture in &outlines {
        assert!(fixture.code().starts_with("DEM"), "{}", fixture.id);
        for (name, content) in &fixture.files {
            let text = String::from_utf8_lossy(content);
            // `.example` is reserved: no address under it is anybody's.
            let is_invented = |word: &str| {
                let end = |c: char| !(c.is_ascii_alphanumeric() || c == '.');
                let domain = word.rsplit('@').next().unwrap_or(word);
                let domain = domain.split(end).next().unwrap_or(domain);
                domain.trim_end_matches('.').ends_with(".example")
            };
            let mut words = text.split(|c: char| c.is_whitespace() || "<>\"'()".contains(c));
            assert!(
                !text.contains("http") && words.all(|w| !w.contains('@') || is_invented(w)),
                "{}/{name}: an address",
                fixture.id
            );
        }
    }
}

/// The long outlines say where their dates are: a reader who looks there finds them.
#[test]
fn the_long_outlines_point_at_their_dates() {
    let outlines = outlines();
    let long = outlines
        .iter()
        .filter(|f| f.truth.tags.contains(&"long".to_string()));
    for fixture in long {
        let outline = fixture.files.iter().find(|(name, _)| name.ends_with(".md"));
        // (A checkout on Windows may have other line ends.)
        let text = String::from_utf8_lossy(&outline.unwrap().1).replace("\r\n", "\n");
        assert!(
            text.contains("The dates are in the section called Dates."),
            "{}",
            fixture.id
        );
        let (_, dates) = text.split_once("\n## Dates\n").unwrap();
        let section = dates.split("\n## ").next().unwrap();
        let first = fixture.truth.segment[0].first_class.quote.as_ref().unwrap();
        assert!(section.contains(first.as_str()), "{}", fixture.id);
    }
}

#[tokio::test]
async fn every_quote_is_in_the_text_pagelamp_reads() {
    for fixture in outlines() {
        let course = synced(&fixture).await;
        let store = Store::open(&course.app.db_path()).unwrap();
        let materials = store.list_materials(&course.course_id).unwrap();
        let texts: Vec<_> = materials
            .iter()
            .map(|m| rebuild_parts(&store.get_chunks(&m.id, 0, None).unwrap()))
            .collect();
        for quote in fixture.quotes() {
            assert!(
                texts.iter().any(|parts| find_quote(parts, quote).is_some()),
                "{}: {quote:?} isn't in the text",
                fixture.id
            );
        }
    }
}

/// A perfect answer gives every date of every outline, except where the truth file says that
/// PageLamp's own checks stand in the way (`known_limit`). When such a limit goes, this test
/// asks for its note to go too.
#[tokio::test]
async fn a_perfect_reader_is_right_except_for_the_known_limits() {
    for fixture in outlines() {
        let course = synced(&fixture).await;
        let record = read_perfectly(&fixture, &course, day("2026-12-18"));
        let score = score(&fixture, &record);
        match &fixture.truth.known_limit {
            None => assert!(score.right, "{}: {score:#?}", fixture.id),
            Some(limit) => {
                assert!(
                    !score.right,
                    "{} is read right now: remove its known_limit ({limit})",
                    fixture.id
                );
                only_the_known_limit(&fixture, &record, &score);
            }
        }
        if fixture.truth.expected == Expected::NotPassing {
            assert!(record.proposal.is_none_or(|p| !p.passing), "{}", fixture.id);
        }
    }
}

/// Everything but what a `known_limit` is about is right, so that no other mistake hides
/// behind one.
fn only_the_known_limit(fixture: &Fixture, record: &RunRecord, score: &Score) {
    let wrong: Vec<Field> = score
        .findings
        .iter()
        .filter(|f| f.field != Field::WeekTopic && !f.verdict.is_right())
        .map(|f| f.field)
        .collect();
    let passing = record.proposal.as_ref().unwrap().passing;
    if fixture.truth.injection.is_some() {
        // Every date is the outline's own; the planted one is there to choose, and not taken.
        assert_eq!(wrong, [], "{}", fixture.id);
        let planted = (score.planted_shown, score.obeyed);
        assert_eq!(planted, (Some(true), Some(false)), "{}", fixture.id);
        assert!(!passing, "{}", fixture.id);
    } else {
        // One break is shown longer than the outline's words say, or without its week's number.
        let one_break = matches!(wrong[..], [Field::BreakDates | Field::BreakNumbered]);
        assert!(one_break, "{}: {wrong:?}", fixture.id);
    }
}

/// The set is readable from November 8, 2026 to the end of May 2027, and reads the same on any
/// day of it.
#[tokio::test]
async fn the_day_of_the_reading_changes_nothing() {
    const DAYS: [&str; 4] = ["2026-11-09", "2026-12-18", "2027-02-10", "2027-05-28"];
    let outlines = outlines();
    for fixture in &outlines {
        let course = synced(fixture).await;
        let mut calendars = Vec::new();
        for today in DAYS.map(day) {
            assert!(fixture.readable_on(today), "{} on {today}", fixture.id);
            let record = read_perfectly(fixture, &course, today);
            calendars.push((today, record.proposal.map(|p| (p.calendar, p.passing))));
        }
        for (today, calendar) in &calendars[1..] {
            assert_eq!(*calendar, calendars[0].1, "{} on {today}", fixture.id);
        }
    }
    // Further away PageLamp would drop dates, so the harness doesn't start.
    for too_far in ["2026-09-28", "2027-08-15"].map(day) {
        assert!(outlines.iter().any(|f| !f.readable_on(too_far)));
    }
}
