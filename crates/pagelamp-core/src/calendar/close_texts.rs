//! Outlines in close words: one line decides whether a date is the course's. Each says what the
//! scan makes of it: the dates it passes with, or what it lists.

use super::assemble::Assembled;
use super::extraction::ClaimKind;
use super::proof::NotShownCode;
use super::reading::tests::{FALL, claim, inputs};
use super::scan;
use crate::dates::add_days;
use crate::dates::parse::normalise;
use crate::term::DateSpan;

/// "09-08..12-03", and with what is listed "09-08..12-03 LastClass"; "nothing" without one.
pub(super) fn result(found: Option<Assembled>) -> String {
    let Some(found) = found else {
        return "nothing".into();
    };
    let calendar = &found.calendar;
    let half = &calendar.segments[0];
    let last = half.last_class.map(|last| last.format("%m-%d").to_string());
    let mut out = format!(
        "{}..{}",
        half.first_class.format("%m-%d"),
        last.unwrap_or_else(|| "?".into())
    );
    if let Some(exam) = calendar.final_exam_on {
        out += &format!(" exam {}", exam.format("%m-%d"));
    }
    if let Some(exams) = calendar.exam_period {
        out += &format!(
            " exams {}..{}",
            exams.start.format("%m-%d"),
            exams.end.format("%m-%d")
        );
    }
    let mut codes: Vec<NotShownCode> = found.not_shown.iter().map(|what| what.code).collect();
    codes.dedup();
    for code in codes {
        out += &format!(" {code:?}");
    }
    for conflict in &found.conflicts {
        out += &format!(" {:?}?", conflict.kind);
    }
    assert!(found.passing == found.not_shown.is_empty() || !found.conflicts.is_empty());
    out
}

pub(super) fn read(text: &str) -> String {
    let text = format!("DEMO101 Demo, Fall 2026\n{text}");
    result(inputs(&[("outline", &text)], FALL).scan(None))
}

pub(super) const EXAMS: &str = "Final exam period: December 9 to 22, 2026.\n";

/// The days of class from `first` on, as "Week 3 (Sep 22)" and their topics, the first and the
/// last one's given.
pub(super) fn rows(
    days: &[&str],
    weeks: i64,
    ends: (&str, &str),
    line: &dyn Fn(i64, &str, &str) -> String,
) -> String {
    let count = days.len() * usize::try_from(weeks).unwrap();
    let on = |at: usize| {
        let week = i64::try_from(at / days.len()).unwrap();
        let first: chrono::NaiveDate = days[at % days.len()].parse().unwrap();
        (
            week + 1,
            add_days(first, 7 * week).format("%b %-d").to_string(),
        )
    };
    let topic = |at: usize| match at {
        0 => ends.0.to_string(),
        _ if at + 1 == count => ends.1.to_string(),
        _ => format!("Rivers {at}"),
    };
    (0..count)
        .map(|at| line(on(at).0, &on(at).1, &topic(at)) + "\n")
        .collect()
}

pub(super) fn in_words(week: i64, on: &str, topic: &str) -> String {
    format!("Week {week} ({on}): {topic}")
}

pub(super) fn in_cells(week: i64, on: &str, topic: &str) -> String {
    format!("{week} | {on} | {topic}")
}

pub(super) const TWICE: [&str; 2] = ["2026-09-08", "2026-09-10"];
pub(super) const ONCE: [&str; 1] = ["2026-09-08"];

/// The last topics of a course on Tuesdays and Thursdays to December 3.
#[test]
fn a_row_is_only_work_when_nothing_else_is_left_in_it() {
    let last = |topic: &str, line: &dyn Fn(i64, &str, &str) -> String| {
        let heading = "Week | Date | Topic\n";
        read(&format!(
            "{EXAMS}{heading}{}",
            rows(&TWICE, 13, ("Maps", topic), line)
        ))
    };
    let exams = "exams 12-09..12-22";
    for topic in [
        "Harbours",
        "Final presentations and papers due",
        "Wrap-up and final paper due",
        "Conclusion and final paper due",
        "Conclusion / Final paper due",
        "Project 4 due and critique",
        "Review and feedback",
        "Presentations & portfolio submission",
        "Review and take-home exam handed out",
        "Feedback control",
        "Open questions and outlook",
        "Withdrawal and relapse",
        "Due diligence",
        "Register allocation",
        "What is available light?",
        "Conclusion et remise des travaux",
        "Präsentationen und Abgabe der Projektberichte",
        "课堂展示与论文提交",
        "Review, final paper due",
        "Wrap-up (final paper due)",
        "Quiz 4",
        "Peer review",
        "Worksheet 12",
    ] {
        for line in [&in_words as &dyn Fn(i64, &str, &str) -> String, &in_cells] {
            assert_eq!(
                last(topic, line),
                format!("09-08..12-03 {exams}"),
                "{topic}"
            );
        }
    }
    // Work alone on a day of class may be handed in there.
    for topic in [
        "Final paper due",
        "Feedback on projects",
        "Final projects",
        "Group projects",
        "Final paper",
        "Essay 2 and reflection due",
        "Essay outline and bibliography due",
        "Annotated bibliography and essay due",
        "Survey due",
        "Last day to drop the course",
        "Grades posted",
        "Abgabe der Essays",
        "Abgabe der Projektberichte",
        "Remise du travail final",
        "提交期末论文",
    ] {
        for line in [&in_words as &dyn Fn(i64, &str, &str) -> String, &in_cells] {
            let expected = format!("09-08..? {exams} LastClass");
            assert_eq!(last(topic, line), expected, "{topic}");
        }
    }
}

/// The same for the first topics, and for a course that meets once a week.
#[test]
fn a_first_row_is_only_work_when_nothing_else_is_left_in_it() {
    let read_days =
        |days: &[&str], ends| read(&format!("{EXAMS}{}", rows(days, 13, ends, &in_words)));
    for topic in [
        "Registration and introductions",
        "Introduction and sign-up for presentations",
        "Introduction et remise du plan de cours",
        "Course outline and deadlines",
        "Syllabus and registration",
        "Welcome and sign-up",
        "课程介绍及成绩评定方式",
        "What is due process?",
    ] {
        let twice = read_days(&TWICE, (topic, "Harbours"));
        assert_eq!(twice, "09-08..12-03 exams 12-09..12-22", "{topic}");
        let once = read_days(&ONCE, (topic, "Harbours"));
        assert_eq!(once, "09-08..12-01 exams 12-09..12-22", "{topic}");
    }
    for topic in [
        "Survey due",
        "Assignment 0 posted",
        "Registration opens",
        "Project 1",
    ] {
        let twice = read_days(&TWICE, (topic, "Harbours"));
        assert_eq!(
            twice, "09-10..12-03 exams 12-09..12-22 FirstClass",
            "{topic}"
        );
        // The only row of its week opens the schedule.
        let once = read_days(&ONCE, (topic, "Harbours"));
        assert_eq!(once, "09-08..12-01 exams 12-09..12-22", "{topic}");
    }
    for topic in ["Wrap-up and feedback", "Harbours and final paper due"] {
        let once = read_days(&ONCE, ("Maps", topic));
        assert_eq!(once, "09-08..12-01 exams 12-09..12-22", "{topic}");
    }
    let once = read_days(&ONCE, ("Maps", "Final paper due"));
    assert_eq!(once, "09-08..? exams 12-09..12-22 LastClass");
    // Another weekday than the class's, and a week before its first one.
    let later = rows(&ONCE, 13, ("Maps", "Harbours"), &in_words);
    let later = later.split_once('\n').unwrap().1;
    for first in [
        "Week 1 (Sep 11): Survey due\n",
        "Week 1 (Sep 7): Registration opens\n",
    ] {
        let found = read(&format!("{EXAMS}{first}{later}"));
        assert!(found.contains("FirstClass"), "{first}{found}");
    }
    // A single point is a list of its own: it doesn't give the schedule its week 1.
    for first in [
        "- Sep 11 (week 1): Survey due\n",
        "- Sep 8 (week 1): Survey due\n",
    ] {
        assert_eq!(read(&format!("{EXAMS}{first}{later}")), "nothing");
    }
    let before = format!(
        "{EXAMS}Week 0 (Sep 1): Registration opens\n{}",
        rows(&ONCE, 13, ("Maps", "Harbours"), &in_words)
    );
    assert_eq!(
        read(&before),
        "09-08..12-01 exams 12-09..12-22 FirstClass FirstClass?"
    );
}

/// Deadlines beside the schedule: on a day without a class they change nothing.
#[test]
fn work_on_a_day_of_class_leaves_the_ends_open() {
    let schedule = rows(&TWICE, 13, ("Maps", "Harbours"), &in_words);
    for (list, passes) in [
        ("Week 13 (Dec 4): Final paper due\n", true),
        ("- Dec 4 (week 13): Final paper due\n", true),
        ("- Sep 11 (week 1): Survey due\n", true),
        ("Week 13 (Dec 3): Final paper due\n", true),
        ("Week 14 (Dec 8): Final paper due\n", false),
        ("- Dec 8 (week 14): Final paper due\n", true),
    ] {
        let found = read(&format!("{EXAMS}{schedule}\nDeadlines\n{list}"));
        let expected = match passes {
            true => "09-08..12-03 exams 12-09..12-22",
            false => "09-08..? exams 12-09..12-22 LastClass",
        };
        assert_eq!(found, expected, "{list}");
    }
    // The text's weekdays count too: here each row gives only the Tuesday.
    let tuesdays = rows(&ONCE, 13, ("Maps", "Harbours"), &in_words);
    let found = read(&format!(
        "Lectures: Tuesdays and Thursdays\n{EXAMS}{tuesdays}\nWeek 13 (Dec 3): Final paper due\n"
    ));
    assert!(found.ends_with("LastClass"), "{found}");
    // In the same table and week as the last class.
    let table = format!(
        "Week | Date | Topic\n{}",
        rows(&ONCE, 13, ("Maps", "Harbours"), &in_cells)
    );
    let found = read(&format!("{EXAMS}{table}13 | Dec 4 | Final paper due\n"));
    assert_eq!(found, "09-08..? exams 12-09..12-22 LastClass");
    // Below that table, it's a list of deadlines.
    let found = read(&format!(
        "{EXAMS}{table}\nDeadlines\nWeek 13 (Dec 4): Final paper due\n"
    ));
    assert_eq!(found, "09-08..12-01 exams 12-09..12-22");
    // "Classes run to" the day on which only a paper is due.
    let table = format!(
        "Week | Date | Topic\n{}",
        rows(&ONCE, 13, ("Maps", "Final paper due"), &in_cells)
    );
    let run = |to: &str| {
        read(&format!(
            "Classes run from September 8 to {to}, 2026.\n{table}"
        ))
    };
    assert_eq!(run("December 1"), "09-08..12-01");
    assert!(run("December 15").contains("LastClass"));
    // Two rows of work before the first topic: either may be the first class.
    let later = |week: i64, on: &str, topic: &str| in_words(week + 1, on, topic);
    let later = rows(&["2026-09-15"], 12, ("Roads", "Harbours"), &later);
    let first = |lines: &str| read(&format!("{EXAMS}{lines}{later}"));
    assert_eq!(
        first("Week 1 (Sep 8): Survey due\n"),
        "09-08..12-01 exams 12-09..12-22"
    );
    for lines in [
        "Week 0 (Sep 1): Registration opens\nWeek 1 (Sep 8): Survey due\n",
        "Week 0 (Sep 1): Registration opens\nWeek 1 (Sep 8): Maps\n",
        "Week 1 (Sep 11): Survey due\n",
        "Week 1 (Sep 7): Registration opens\n",
    ] {
        assert!(
            first(lines).contains(" FirstClass"),
            "{lines} {}",
            first(lines)
        );
    }
}

/// A schedule whose every row names an exercise is one all the same.
#[test]
fn a_schedule_of_exercises_is_no_list_of_deadlines() {
    let of = |topic: &dyn Fn(i64) -> String| {
        let line = |week: i64, on: &str, _: &str| in_words(week, on, &topic(week));
        read(&format!("{EXAMS}{}", rows(&ONCE, 13, ("", ""), &line)))
    };
    let exams = "exams 12-09..12-22";
    for what in ["Exercise", "Project", "Problem set", "Journal"] {
        let found = of(&|week| format!("{what} {week}"));
        assert_eq!(found, format!("09-08..12-01 {exams}"), "{what}");
    }
    assert_eq!(of(&|week| format!("Essay {week} due")), "nothing");
    assert_eq!(
        read(&format!(
            "{EXAMS}Week 1 (Sep 8): Essay 1\nWeek 6 (Oct 13): Essay 2\n"
        )),
        "nothing"
    );
    let essays = "Week 1 (Sep 8): Essay 1\nWeek 5 (Oct 6): Essay 2\nWeek 9 (Nov 3): Essay 3\nWeek 13 (Dec 1): Final paper\n";
    assert_eq!(read(&format!("{EXAMS}{essays}")), "nothing");
    // One paper in another material is no schedule.
    let schedule = format!(
        "DEMO101 Demo, Fall 2026\n{EXAMS}{}",
        rows(&ONCE, 13, ("Maps", "Harbours"), &in_words)
    );
    let paper = "DEMO101 Essays, Fall 2026\nWeek 13 (Dec 4): Final paper\n";
    let both = inputs(&[("outline", &schedule), ("essays", paper)], FALL);
    assert_eq!(result(both.scan(None)), format!("09-08..12-01 {exams}"));
}

/// "The course begins … and ends …" may be the term's dates: the schedule has a say.
#[test]
fn the_courses_beginning_and_end_may_be_the_terms() {
    let wednesdays = |line| rows(&["2026-09-09"], 13, ("Maps", "Harbours"), line);
    let (words, cells) = (wednesdays(&in_words), wednesdays(&in_cells));
    let cells = format!("Week | Date | Topic\n{cells}");
    let terms = [
        "The course begins on September 8, 2026, and ends on December 22, 2026.",
        "The course starts on September 8 and ends on December 18.",
        "The module begins on September 7 and finishes on December 18.",
        "The class starts on September 8 and ends on December 18.",
        "The seminar begins on September 8 and ends on December 18.",
        "Classes begin on September 8 and end on December 8, 2026.",
        "Classes start September 8 and end December 8.",
        "Der Kurs beginnt am 8. September 2026 und endet am 18. Dezember 2026.",
        "Das Seminar beginnt am 8. September 2026 und endet am 18. Dezember 2026.",
        "Le cours commence le 8 septembre 2026 et se termine le 18 décembre 2026.",
        "Le séminaire débute le 8 septembre 2026 et se termine le 18 décembre 2026.",
    ];
    for sentence in terms {
        for table in [&words, &cells] {
            let found = read(&format!("{sentence}\n{table}"));
            assert!(found.contains(" FirstClass"), "{sentence} {found}");
            assert!(found.contains(" LastClass"), "{sentence} {found}");
        }
    }
    let found = read(&format!("The course ends on December 22, 2026.\n{words}"));
    assert!(found.contains(" LastClass"), "{found}");
    let found = read(&format!(
        "We begin on September 8 and finish on December 18.\n{words}"
    ));
    assert!(found.contains(" FirstClass"), "{found}");
    // (A class on Wednesdays and Fridays whose rows show the first day of each week.)
    let found = read(&format!(
        "We begin on September 9 and finish on December 4.\n{words}"
    ));
    assert_eq!(found, "09-09..12-04");
    for sentence in [
        "The course begins on September 9 and ends on December 2.",
        "This module begins on September 9 and ends on December 2.",
        "Classes begin on September 9 and end on December 2.",
        "We begin on September 9 and finish on December 2.",
        "Das Seminar beginnt am 9. September 2026 und endet am 2. Dezember 2026.",
        "Le cours commence le 9 septembre 2026 et se termine le 2 décembre 2026.",
    ] {
        for table in [&words, &cells] {
            let found = read(&format!("{sentence}\n{table}"));
            assert_eq!(found, "09-09..12-02", "{sentence}");
        }
    }
    let twice = rows(&TWICE, 13, ("Maps", "Harbours"), &in_words);
    let found = read(&format!(
        "Tuesdays and Thursdays, 10:00. The course begins on September 8 and ends on December 3.\n{twice}"
    ));
    assert_eq!(found, "09-08..12-03");
}

/// Deadlines in a list above the schedule are no first half of the course.
#[test]
fn a_list_above_the_schedule_is_no_half_of_it() {
    let schedule = rows(&["2026-09-09"], 13, ("Maps", "Harbours"), &in_words);
    for list in [
        "- Week 4 (Oct 2): Essay 1 due\n- Week 11 (Nov 20): Essay 2 due\n- Week 13 (Dec 4): Final paper due\n",
        "* Week 5 (Oct 7): Essay due\n",
        "- Week 4 (Sep 30): Quiz 1\n- Week 8 (Oct 28): Quiz 2\n",
        "- Week 4, October 2: Essay 1 due\n",
    ] {
        for text in [format!("{list}\n{schedule}"), format!("{schedule}\n{list}")] {
            let found = read(&format!("{EXAMS}{text}"));
            assert_eq!(found, "09-09..12-02 exams 12-09..12-22", "{text}");
        }
    }
    // A second half begins after the first one, with dates and without.
    let winter = rows(&["2027-01-13"], 12, ("Seas", "Coasts"), &in_words);
    for winter in [
        winter,
        "Week 1: Seas\nWeek 2: Coasts\nWeek 3: Ports\n".into(),
    ] {
        let text = format!("DEMO101 Demo, Fall 2026 and Winter 2027\n{schedule}\n{winter}");
        let found = inputs(&[("outline", &text)], FALL).scan(None).unwrap();
        assert!(
            found.calendar.segments.len() == 2 || !found.passing,
            "{text}"
        );
    }
}

/// A deadline after the last class has the number of no week of classes.
#[test]
fn a_deadline_after_the_last_class_fills_no_week() {
    let first = "First class: September 9, 2026. Last class: December 2, 2026.\n";
    let weeks = |skipped: Option<i64>| -> String {
        (0..13)
            .filter(|week| Some(*week) != skipped)
            .enumerate()
            .map(|(at, week)| {
                let on = add_days("2026-09-09".parse().unwrap(), 7 * week).format("%b %-d");
                format!("{} | {on} | Rivers {at}\n", at + 1)
            })
            .collect()
    };
    let at_school = |list: &str, skipped| {
        let text = format!(
            "DEMO101 Demo, Fall 2026\n{first}Week | Date | Topic\n{}\nDeadlines\n{list}",
            weeks(skipped)
        );
        let mut inputs = inputs(&[("outline", &text)], FALL);
        let week = DateSpan {
            start: "2026-10-26".parse().unwrap(),
            end: "2026-10-30".parse().unwrap(),
        };
        inputs.checks.school_reading_weeks = vec![week];
        let found = inputs.scan(None).unwrap();
        (found.calendar.breaks.len(), result(Some(found)))
    };
    for list in [
        "Nov 4 (week 8): Essay 2 due\nDec 9 (week 13): Final paper due\n",
        "- Dec 9 (week 13): Final paper due\n",
        "- Week 13 (Dec 9): Final paper due\n",
        "Dec 9 (week 13): Take-home exam due\n",
        "Dec 2 (week 12): Final paper due\n",
    ] {
        assert_eq!(
            at_school(list, Some(7)),
            (1, "09-09..12-02".into()),
            "{list}"
        );
    }
    let (breaks, found) = at_school("- Dec 9 (week 13): Final exam\n", Some(7));
    assert_eq!((breaks, &*found), (1, "09-09..12-02 exam 12-09"));
    // The same in the schedule itself.
    for (last, exam) in [("Final paper due", ""), ("Final exam", " exam 12-09")] {
        let text = format!(
            "DEMO101 Demo, Fall 2026\n{first}Week | Date | Topic\n{}13 | Dec 9 | {last}\n",
            weeks(Some(7))
        );
        let mut inputs = inputs(&[("outline", &text)], FALL);
        inputs.checks.school_reading_weeks = vec![DateSpan {
            start: "2026-10-26".parse().unwrap(),
            end: "2026-10-30".parse().unwrap(),
        }];
        let found = inputs.scan(None).unwrap();
        assert_eq!(found.calendar.breaks.len(), 1, "{last}");
        assert_eq!(result(Some(found)), format!("09-09..12-02{exam}"), "{last}");
    }
    // Within the classes its number counts.
    let (breaks, _) = at_school("Dec 2 (week 13): Final paper due\n", None);
    assert_eq!(breaks, 0);
}

/// Work that is due in the winter is after no last class where the numbers go on through both
/// halves: the fall's list still has a class for every week.
#[test]
fn work_in_the_second_half_leaves_the_first_ones_weeks() {
    let stated = "First class: September 9, 2026. Last class of the fall: December 2, 2026.\n\
                  First class of the winter: January 13, 2027. Last class: April 7, 2027.\n";
    for what in ["Essay 2 due", "Maps"] {
        for of_essay in [14, 20, 26] {
            let line = |start: &str, from: i64| -> String {
                let week = |at: i64| {
                    let on = add_days(start.parse().unwrap(), 7 * at).format("%b %-d");
                    let number = from + at;
                    let what = if number == of_essay { what } else { "Rivers" };
                    match from > 1 || [1, 5, 13].contains(&number) {
                        true => format!("Week {number} ({on}): {what}\n"),
                        false => format!("Week {number}: {what}\n"),
                    }
                };
                (0..13).map(week).collect()
            };
            let (fall, winter) = (line("2026-09-09", 1), line("2027-01-13", 14));
            let text = format!(
                "DEMO101 Demo, Fall 2026 and Winter 2027\n{stated}Fall\n{fall}\nWinter\n{winter}"
            );
            let mut inputs = inputs(&[("outline", &text)], FALL);
            inputs.checks.school_reading_weeks = vec![DateSpan {
                start: "2026-10-26".parse().unwrap(),
                end: "2026-10-30".parse().unwrap(),
            }];
            let found = inputs.scan(None).unwrap();
            let numbers = found.not_shown.iter().map(|it| it.code);
            assert!(
                found.calendar.breaks.is_empty() && numbers.count() == 0,
                "{what} {of_essay} {:?}",
                found.not_shown
            );
        }
    }
}

/// The row of a reading week among exercises is no class: they are the schedule all the same.
#[test]
fn a_break_among_exercises_changes_nothing() {
    let text = |topic: &dyn Fn(i64) -> String| {
        let line = |week: i64, on: &str, _: &str| match week {
            8 => "Week 8 (Oct 26-30): Reading week, no classes\n".to_string(),
            _ => in_words(week, on, &topic(week)),
        };
        let said = "Reading week: October 26 to 30, 2026 (no classes).\n";
        read(&format!(
            "{EXAMS}{said}{}",
            rows(&ONCE, 13, ("", ""), &line)
        ))
    };
    let passes = "09-08..12-01 exams 12-09..12-22";
    for what in ["Exercise", "Project", "Problem set", "Rivers"] {
        assert_eq!(text(&|week| format!("{what} {week}")), passes, "{what}");
    }
    let due = text(&|week| format!("Essay {week} due"));
    assert!(due.ends_with(" FirstClass LastClass"), "{due}");
    let one = |row: &'static str| {
        move |week| match week {
            6 => row.to_string(),
            _ => format!("Exercise {week}"),
        }
    };
    for row in ["Introduction", "Midterm"] {
        let found = text(&one(row));
        assert!(found.ends_with(" LastClass"), "{row} {found}");
    }
}

pub(super) const GERMAN: &str = "Erste Vorlesung: 15.10.2026\nLetzte Vorlesung: 04.02.2027\nWeihnachtspause: 21.12.2026 bis 08.01.2027.\nWoche 10 (17.12.2026): Karten\nWoche 11 (14.01.2027): Karten\n\n";
pub(super) const FRENCH: &str = "Premier cours : 2 septembre 2026\nDernier cours : 9 décembre 2026\nSemaine de relâche : du 12 au 16 octobre 2026.\nSemaine 6 (7 octobre) : Cartes\nSemaine 7 (21 octobre) : Cartes\n\n";
pub(super) const CHINESE: &str = "第一次上課：2026年9月15日\n最後一次上課：2026年12月29日\n第1週（9月15日）：地圖\n第16週（12月29日）：地圖\n\n";
pub(super) const ENGLISH: &str = "First class: September 9, 2026.\nLast class: December 2, 2026.\nWeek 1 (Sep 9): Maps\nWeek 13 (Dec 2): Harbours\n\n";

/// What an outline with both ends stated says with one more line, without those ends.
pub(super) fn with_line(outline: &str, line: &str) -> String {
    let found = read(&format!("{outline}{line}"));
    found
        .split_once(' ')
        .map_or("", |(_, rest)| rest)
        .to_string()
}

/// The exam's own day, whatever stands beside it.
#[test]
fn the_exams_own_day_is_shown_and_passes() {
    for (outline, line, day) in [
        (
            GERMAN,
            "Abschlussklausur: 11.02.2027, 14–16 Uhr, HS 4",
            "02-11",
        ),
        (
            GERMAN,
            "Abschlussklausur (90 Minuten, 100 %): 11.02.2027",
            "02-11",
        ),
        (
            GERMAN,
            "Die Abschlussklausur schreiben wir am 11.02.2027 in HS 4.",
            "02-11",
        ),
        (
            GERMAN,
            "Die Abschlussklausur findet am 11.02.2027 von 14 bis 16 Uhr statt.",
            "02-11",
        ),
        (
            GERMAN,
            "Abschlussklausur am 11.02.2027 (Anmeldung im Campusportal bis 15.01.2027)",
            "02-11",
        ),
        (
            GERMAN,
            "Abschlussklausur (Anmeldeschluss 15.01.2027): 11.02.2027",
            "02-11",
        ),
        (
            GERMAN,
            "Abschlussklausur: 11.02.2027\nNachklausur: 31.03.2027",
            "02-11",
        ),
        (
            GERMAN,
            "Abschlussklausur: 11.02.2027\nNachholtermin der Abschlussklausur: 31.03.2027",
            "02-11",
        ),
        (
            GERMAN,
            "Abschlussklausur: 09.02.2027, Wiederholungsklausur: 30.03.2027",
            "02-09",
        ),
        (
            GERMAN,
            "Abschlussklausur: 09.02.2027 (Nachholtermin 30.03.2027)",
            "02-09",
        ),
        (
            GERMAN,
            "Abschlussklausur: 09.02.2027; Nachschreibtermin: 30.03.2027",
            "02-09",
        ),
        (
            GERMAN,
            "Termine der Abschlussklausur: 09.02.2027 und 30.03.2027 (Nachklausur)",
            "02-09",
        ),
        (
            FRENCH,
            "L'examen final aura lieu le 16 décembre 2026 à 9 h 30, au local B-2245.",
            "12-16",
        ),
        (
            FRENCH,
            "Examen final (matière des semaines 1 à 14) : 16 décembre 2026",
            "12-16",
        ),
        (
            FRENCH,
            "Aucun livre permis à l'examen final (16 décembre 2026).",
            "12-16",
        ),
        (
            FRENCH,
            "Examen final : 16 décembre 2026. Reprise : 12 janvier 2027.",
            "12-16",
        ),
        (
            FRENCH,
            "Examen final : 16 décembre 2026, 9 h 30 (inscription avant le 15 novembre 2026)",
            "12-16",
        ),
        (
            FRENCH,
            "Examen final : 16 décembre 2026\nReprise de l'examen final : 12 janvier 2027",
            "12-16",
        ),
        (CHINESE, "期末考試（40%）：2027年1月7日", "01-07"),
        (
            CHINESE,
            "期末考試：2027年1月7日；答疑：2026年12月31日",
            "01-07",
        ),
        (
            ENGLISH,
            "Two midterms and a final exam (December 14, 2026).",
            "12-14",
        ),
        (
            ENGLISH,
            "There is a lab and a final exam on December 14.",
            "12-14",
        ),
        (ENGLISH, "The oral final exam is on December 14.", "12-14"),
        (ENGLISH, "Practical final exam: December 14", "12-14"),
        (
            ENGLISH,
            "Lab final exam: December 1. Final exam: December 14.",
            "12-14",
        ),
        (
            ENGLISH,
            "The course ends on December 14 with the final exam.",
            "12-14",
        ),
        (ENGLISH, "On December 14 we write the final exam.", "12-14"),
        (
            GERMAN,
            "Hausaufgaben zählen 40 Prozent, Abschlussklausur am 11.02.2027",
            "02-11",
        ),
        (
            FRENCH,
            "Rattrapage de l'examen final : 25 janvier 2027\nExamen final : 16 décembre 2026",
            "12-16",
        ),
        (
            ENGLISH,
            "Final exam: December 14, 2026\nResit of the final exam: January 12, 2027",
            "12-14",
        ),
    ] {
        assert_eq!(with_line(outline, line), format!("exam {day}"), "{line}");
    }
    for (outline, line, period) in [
        (
            GERMAN,
            "Prüfungszeitraum: 08.02.2027 bis 19.02.2027",
            "02-08..02-19",
        ),
        (
            FRENCH,
            "Première session d'examens : du 10 au 22 décembre 2026",
            "12-10..12-22",
        ),
        (
            FRENCH,
            "L'examen final a lieu pendant la session d'examens, du 10 au 22 décembre 2026.",
            "12-10..12-22",
        ),
        (
            FRENCH,
            "Première session d'examens : du 10 au 22 décembre 2026\nSeconde session d'examens : du 14 au 25 juin 2027",
            "12-10..12-22",
        ),
        (CHINESE, "期末考試週：2027年1月4日至1月8日", "01-04..01-08"),
    ] {
        assert_eq!(
            with_line(outline, line),
            format!("exams {period}"),
            "{line}"
        );
    }
}

/// Another day beside the exam's name is listed where the words for it aren't known, and is none
/// of the calendar's where they are.
#[test]
fn another_day_about_the_exam_never_passes_as_the_exams() {
    for (outline, line) in [
        (
            GERMAN,
            "Anmeldeschluss für die Abschlussklausur: 15.01.2027",
        ),
        (
            GERMAN,
            "Für die Abschlussklausur müssen Sie sich bis 15.01.2027 anmelden.",
        ),
        (GERMAN, "Rücktritt von der Abschlussklausur: 15.01.2027"),
        (GERMAN, "Abschlussklausur (Wiederholung): 30.03.2027"),
        (GERMAN, "Abschlussklausur: 30.03.2027 (Nachholtermin)"),
        (GERMAN, "Fragestunde zur Abschlussklausur: 04.02.2027"),
        (GERMAN, "Noten der Abschlussklausur: 04.03.2027"),
        (
            GERMAN,
            "Der Termin der Abschlussklausur wird am 15.12.2026 bekannt gegeben.",
        ),
        (GERMAN, "2. Prüfungszeitraum: 22.03.2027 bis 03.04.2027"),
        (
            GERMAN,
            "Nachklausuren im 2. Prüfungszeitraum (22.03.2027 bis 03.04.2027)",
        ),
        (FRENCH, "Examen final (rattrapage) : 25 janvier 2027"),
        (FRENCH, "Examen final de rattrapage : 25 janvier 2027"),
        (
            FRENCH,
            "Les notes de l'examen final seront affichées le 22 décembre 2026.",
        ),
        (
            FRENCH,
            "L'examen final porte sur toute la matière vue jusqu'au 2 décembre 2026.",
        ),
        (
            FRENCH,
            "Période de révision avant la session d'examens : du 10 au 12 décembre 2026",
        ),
        (FRENCH, "Reprise (examen final) : 12 janvier 2027"),
        (CHINESE, "期末考試請假須於2026年12月28日前辦理"),
        (
            ENGLISH,
            "The Goethe-Institut holds its Abschlussprüfung on November 14, 2026.",
        ),
        (
            ENGLISH,
            "The course has a midterm and a final exam on December 14.",
        ),
        (
            ENGLISH,
            "You must register for the final exam on December 14 in person.",
        ),
        (
            ENGLISH,
            "To prepare for the final exam on December 14, read chapters 1 to 9.",
        ),
        (
            ENGLISH,
            "Questions about the final exam on December 14 go to the forum.",
        ),
        (
            ENGLISH,
            "Conflicts with the final exam on December 14 must be reported by November 20.",
        ),
    ] {
        let found = with_line(outline, line);
        assert!(found.ends_with(" FinalExam"), "{line} {found}");
    }
    for (outline, line) in [
        (GERMAN, "Nachklausur zur Abschlussklausur: 31.03.2027"),
        (GERMAN, "Nachschreibtermin Abschlussklausur: 30.03.2027"),
        (GERMAN, "Ersatztermin für die Abschlussklausur: 30.03.2027"),
        (
            GERMAN,
            "Wiederholungsklausur zur Abschlussklausur: 30.03.2027",
        ),
        (FRENCH, "Rattrapage de l'examen final : 25 janvier 2027"),
        (
            FRENCH,
            "La reprise de l'examen final aura lieu le 12 janvier 2027.",
        ),
        (CHINESE, "期末考試答疑：2026年12月31日"),
        (CHINESE, "期末考試重考：2027年2月20日"),
        (CHINESE, "期末考试重考：2027年2月20日"),
        (ENGLISH, "Make-up for the final exam: January 12, 2027"),
        (
            ENGLISH,
            "Deferred sitting of the final exam: January 12, 2027",
        ),
        (
            GERMAN,
            "Lernphase vor dem Prüfungszeitraum: 01.02.2027 bis 05.02.2027",
        ),
        (
            FRENCH,
            "Séance de questions avant l'examen final : 9 décembre 2026",
        ),
        (ENGLISH, "Register for the final exam by October 30."),
        (ENGLISH, "Office hours before the final exam: December 7"),
        (
            ENGLISH,
            "The final exam covers everything up to December 2, 2026.",
        ),
        (ENGLISH, "Final exam topics were discussed on December 1."),
        (ENGLISH, "The final exam is not on December 14."),
        (ENGLISH, "Review session for the final exam: December 7"),
        (ENGLISH, "Deferred final exam: January 12, 2027."),
        (ENGLISH, "Mock final exam: November 30"),
        (ENGLISH, "Unit exam: October 14"),
        (
            ENGLISH,
            "No midterm and no final exam are held; projects are shown on December 2.",
        ),
        (ENGLISH, "Deferred and make-up exams: January 11-15"),
        (
            ENGLISH,
            "Lab and practical exams: November 30 to December 2",
        ),
    ] {
        assert_eq!(with_line(outline, line), "", "{line}");
    }
}

const STEPS: [&str; 5] = ["Karten", "Meere", "Wälder", "Häfen", "Dünen"];

/// A German course on Thursdays from October 15, its table with one more column for each row's
/// work, which is due a week later.
fn german_table(heading: &str, row: &dyn Fn(i64, &str, &str) -> String) -> String {
    let on = |week: i64| {
        let on = add_days("2026-10-15".parse().unwrap(), 7 * week);
        on.format("%d.%m.%Y").to_string()
    };
    let rows: String = (0..10)
        .map(|week| row(week + 1, &on(week), &on(week + 1)) + "\n")
        .collect();
    read(&format!(
        "Vorlesung Kartographie\nPrüfungszeitraum: 08.02.2027 bis 19.02.2027\n\n{heading}\n{rows}"
    ))
}

/// A column of work has no days of class, and a list of work is no schedule.
#[test]
fn columns_and_lists_of_work_date_no_class() {
    let topic = |week: i64| STEPS[usize::try_from(week).unwrap() % 5];
    for work in [
        "Übungsaufgaben",
        "Zettel",
        "Übungszettel",
        "Serie",
        "Übungsserie",
        "Aufgabenserie",
        "Testat",
        "Protokoll",
        "Arbeitsauftrag",
        "Hausübung",
        "Lesen bis",
        "Fälligkeit",
        "Einzureichen bis",
    ] {
        let last = german_table(&format!("Woche | Thema | {work}"), &|week, _, due| {
            format!("{week} | {} | {due}", topic(week))
        });
        assert_eq!(last, "nothing", "{work}");
    }
    for work in [
        "Übungsblatt",
        "Blatt",
        "Aufgabenblatt",
        "Hausaufgabe",
        "Hausaufgaben",
        "Hausübung",
        "Serie",
        "Zettel",
        "Protokoll",
        "Studienleistung",
        "Praktikum",
        "习题",
        "练习",
        "报告",
        "测验",
        "实验",
    ] {
        let first = german_table(&format!("{work} | Woche | Datum"), &|week, _, due| {
            format!("{work} {week} | {week} | {due}")
        });
        assert_eq!(first, "nothing", "{work}");
    }
    for (heading, row) in [
        ("Woche | Datum | Übung", "{week} | {on} | {topic}"),
        (
            "Woche | Datum | Thema | Übungsaufgaben",
            "{week} | {on} | {topic} | {due}",
        ),
        (
            "Woche | Datum | Thema | Übungsblatt",
            "{week} | {on} | {topic} | {due}",
        ),
        ("Datum | Woche | Aufgaben", "{on} | {week} | {topic}"),
        (
            "Praktikum und Vorlesung | Woche | Datum",
            "{topic} | {week} | {on}",
        ),
    ] {
        let found = german_table(heading, &|week, on, due| {
            row.replace("{week}", &week.to_string())
                .replace("{on}", on)
                .replace("{due}", due)
                .replace("{topic}", topic(week))
        });
        assert!(found.starts_with("10-15.."), "{heading} {found}");
        assert!(!found.contains("FirstClass"), "{heading} {found}");
    }
}

/// "Letzter Termin" is a paper's where the words beside it say so.
#[test]
fn the_last_termin_is_a_papers_by_the_words_beside_it() {
    let found = |lines: &str| {
        read(&format!(
            "Seminar Kartographie\nErste Sitzung: 15.10.2026\n\n{lines}"
        ))
    };
    for line in [
        "Portfolio: letzter Termin 18.02.2027",
        "Seminararbeit, letzter Termin: 18.02.2027",
        "Praktikumsbericht: letzter Termin 18.02.2027",
        "Hausarbeit, letzter Termin: 18.02.2027",
        "Letzter Termin zur Abgabe: 18.02.2027",
        "Letzter Termin für das Portfolio: 18.02.2027",
        "Abgabe des Portfolios: letzter Termin 18.02.2027",
        "Abgabe des Portfolios (letzter Termin): 18.02.2027",
        "Letzter Termin: 16.02.2027 (Hausarbeit)",
        "Letzter Termin (Klausur): 09.02.2027",
        "Abgabe der Hausarbeit (letzter Termin): 16.02.2027",
    ] {
        assert!(
            found(line).starts_with("10-15..? LastClass"),
            "{line} {}",
            found(line)
        );
    }
    let weeks = "Woche 1 (15.10.2026): Karten\nWoche 17 (04.02.2027): Karten";
    for lines in [
        "Klausur\n1. Termin: 09.02.2027\n2. Termin: 30.03.2027",
        "Klausurtermine\n1. Termin: 11.02.2027",
        "Klausur, 1. Termin: 09.02.2027; 2. Termin: 30.03.2027",
    ] {
        let table = "Woche 1 (15.10.2026): Karten\nWoche 17 (04.02.2027): Karten";
        let found = read(&format!("Seminar Kartographie\n{lines}\n\n{table}"));
        assert!(found.starts_with("10-15..? LastClass"), "{lines} {found}");
    }
    // Beside a table of every class they leave its end alone.
    let table: String = (0..17)
        .filter(|week| ![10, 11].contains(week))
        .map(|week| {
            let on = add_days("2026-10-13".parse().unwrap(), 7 * week).format("%d.%m.%Y");
            let at = if week > 11 { week - 1 } else { week + 1 };
            format!("{at} | {on} | Karten {at}\n")
        })
        .collect();
    for line in [
        "Abgabe der Hausarbeit (letzter Termin): 16.02.2027",
        "Klausur, 1. Termin: 09.02.2027",
        "Portfolio: letzter Termin 18.02.2027",
    ] {
        let found = read(&format!(
            "Seminar Kartographie\nWeihnachtspause: 21.12.2026 bis 02.01.2027.\nPrüfungszeitraum: 08.02.2027 bis 20.02.2027\n{line}\n\nWoche | Datum | Thema\n{table}"
        ));
        assert_eq!(found, "10-13..02-02 exams 02-08..02-20", "{line}");
    }
    let termine = |lines: &str| read(&format!("Seminar Kartographie\n\n{lines}\n\n{weeks}"));
    for lines in [
        "Erster Termin: 15.10.2026\nLetzter Termin: 04.02.2027",
        "Erster Termin: 15.10.2026 (Anmeldung über DemoPortal)\nLetzter Termin: 04.02.2027",
        "Erster Termin: 15.10.2026, Vergabe der Referate und Themen\nLetzter Termin: 04.02.2027",
        "Erster Termin: 15.10.2026\nLetzter Termin: 04.02.2027 (Besprechung der Referate)",
        "Termine: donnerstags, erster Termin 15.10.2026, letzter Termin 04.02.2027",
    ] {
        assert_eq!(termine(lines), "10-15..02-04", "{lines}");
    }
}

/// Labels, places and times beside the two ends of the classes.
#[test]
fn a_label_a_place_or_a_time_changes_nothing() {
    let table = rows(&["2026-09-09"], 13, ("Maps", "Harbours"), &in_words);
    let with = |line: &str| read(&format!("{line}\n{table}"));
    for label in [
        "Time and place",
        "When and where",
        "Location",
        "Format",
        "Duration",
        "Logistics",
        "Meeting pattern",
        "Attendance",
        "Course information",
        "Welcome",
        "Room",
        "Delivery",
    ] {
        let line = format!("{label}: we meet every Wednesday from September 9 to December 2.");
        assert_eq!(with(&line), "09-09..12-02", "{label}");
    }
    for line in [
        "Classes start on September 9, 2026 in SS 2102 and end on December 2, 2026.",
        "Classes start on September 9, 2026 on Zoom and end on December 2, 2026.",
        "Classes start on September 9, 2026 in the Main Hall and end on December 2, 2026.",
        "The course starts Wednesday, September 9, 2026, 10:10-12:00, and finishes on December 2, 2026.",
        "Le cours commence le mercredi 9 septembre 2026 à 9 h 30 et se termine le 2 décembre 2026.",
        "Le cours débute le 9 septembre 2026 au local B-2245 et se termine le 2 décembre 2026.",
    ] {
        assert_eq!(with(line), "09-09..12-02", "{line}");
    }
    for line in [
        "Student presentations: we begin on September 30.",
        "Group projects: we start on October 14 and finish on November 18.",
        "Film club: we meet from September 16 to November 25.",
        "Classes begin on September 9, and the homework help in the hall ends on December 11.",
        "Classes begin on September 9, and the homework help starts then and ends on December 8.",
    ] {
        let found = with(line);
        assert!(found.starts_with("09-09..? LastClass"), "{line} {found}");
    }
}

/// A seminar whose outline only mentions a lecture keeps its days off.
#[test]
fn a_lecture_that_is_only_mentioned_is_none_of_the_courses() {
    let found = |line: &str, off: &str| {
        let found = read(&format!(
            "First class: September 9, 2026. Last class: December 2, 2026.\n\n{line}\n\n{off}\n"
        ));
        found.contains("DaysOff")
    };
    let german = "Am 11.11.2026 findet kein Seminar statt.";
    for line in [
        "Voraussetzung: Besuch der Vorlesung",
        "Das Seminar vertieft Themen der Vorlesung",
        "Literatur: Reader, Folien der Vorlesung",
        "Themen der Vorlesung (Prof. Muster)",
        "This seminar goes deeper into the plays from the first-year lecture\nand adds new ones.",
        "A seminar with a short lecture (20 minutes) each week.",
        "The lecture is short; most of the time is discussion.",
    ] {
        assert!(!found(line, german), "{line}");
    }
    for line in [
        "Lectures: Wednesdays 10-12\nSeminars: Fridays 1-2",
        "Vorlesung: Di 10–12 Uhr, HS 3",
        "Vorlesung (Di 10–12)",
        "Die Vorlesung findet montags statt.",
        "The lecture is on Wednesdays.",
        "Cours magistral : lundi, 13 h",
        "Week | Date | Lecture",
        "Week\tDate\tLecture",
    ] {
        assert!(found(line, german), "{line}");
        assert!(found(line, "No seminars on October 14."), "{line}");
    }
}

/// Holidays by their usual French names, and a holiday after its date.
#[test]
fn holidays_are_days_off_by_their_names() {
    for name in [
        "Vacances de Toussaint",
        "Vacances de février",
        "Vacances de carnaval",
        "Vacances d'octobre",
        "Vacances (Toussaint)",
        "Vacances d'automne",
    ] {
        let found = read(&format!(
            "Premier cours : 2 septembre 2026\nDernier cours : 9 décembre 2026.\n\nSemaine | Date | Contenu\n1 | 2 septembre 2026 | Cartes\n6 | 7 octobre 2026 | Cartes\n7 | 14 octobre 2026 | {name}\n8 | 21 octobre 2026 | Plans\n15 | 9 décembre 2026 | Plans\n"
        ));
        assert_eq!(found, "09-02..12-09", "{name}");
    }
    for name in [
        "Les vacances",
        "Unité 5 : Les vacances d'été",
        "Les Vacances de M. Hulot",
    ] {
        let found = read(&format!(
            "Premier cours : 2 septembre 2026\nDernier cours : 9 décembre 2026.\n\nSemaine | Date | Contenu\n1 | 2 septembre 2026 | Cartes\n6 | 7 octobre 2026 | Cartes\n7 | 14 octobre 2026 | {name}\n8 | 21 octobre 2026 | Plans\n15 | 9 décembre 2026 | Plans\n"
        ));
        assert!(found.contains("DaysOff"), "{name} {found}");
    }
}

/// What becomes of a model's claim of the classes' two days over the scan's rows.
fn claimed(
    text: &str,
    (first, first_quote): (&str, &str),
    (last, last_quote): (&str, &str),
) -> String {
    let text = format!("DEMO101 Demo, Fall 2026\n{text}");
    let inputs = inputs(&[("outline", &text)], FALL);
    let mut answer = scan::scan(&inputs.sources);
    let ends = [ClaimKind::FirstClass, ClaimKind::LastClass];
    answer.claims.retain(|claim| !ends.contains(&claim.kind));
    answer.claims.push(claim(ends[0], first, None, first_quote));
    answer.claims.push(claim(ends[1], last, None, last_quote));
    result(inputs.propose(&answer, &inputs.sources, None).ok())
}

/// A model may take one unit of several for the whole course.
#[test]
fn a_claim_of_one_unit_is_listed() {
    let seven = rows(&["2026-09-09"], 7, ("Maps", "Harbours"), &in_words);
    let unit = "This unit begins on September 9 and ends on October 21.";
    let found = claimed(
        &format!("{unit} The second unit follows.\n{seven}"),
        ("2026-09-09", unit),
        ("2026-10-21", unit),
    );
    assert!(found.contains("LastClass"), "{found}");
}

/// What becomes of a model's answer that quotes each line of `text` as it stands.
fn answered(text: &str) -> String {
    let text = format!("DEMO101 Demo, Fall 2026\n{text}");
    let inputs = inputs(&[("outline", &text)], FALL);
    let mut answer = scan::scan(&inputs.sources);
    let as_written = |quote: &mut String| {
        let line = text
            .lines()
            .find(|line| normalise(line).trim() == quote.trim());
        *quote = line.unwrap_or_else(|| panic!("{quote}")).to_string();
    };
    answer
        .claims
        .iter_mut()
        .for_each(|claim| as_written(&mut claim.quote));
    answer
        .weeks
        .iter_mut()
        .for_each(|row| as_written(&mut row.quote));
    result(inputs.propose(&answer, &inputs.sources, None).ok())
}

/// A model's quotes keep the spaces and digits of the material, which the dates' positions
/// don't count.
#[test]
fn quotes_with_wide_spaces_and_digits_are_read() {
    const TERM: &str = "第一次课：2026年9月8日\n最后一次课：2026年12月22日\n";
    let weeks = |line: &dyn Fn(i64, &str) -> String| -> String {
        let on = |week: i64| add_days("2026-09-08".parse().unwrap(), 7 * week - 7);
        let on = |week: i64| on(week).format("%-m月%-d日").to_string();
        (1..=16).map(|week| line(week, &on(week)) + "\n").collect()
    };
    let plain = weeks(&|week, on| format!("第{week}周 {on} 导论{week}"));
    let wide = weeks(&|week, on| format!("第{week}周\u{3000}{on}\u{3000}导论{week}"));
    let digits = |text: &str| -> String {
        let wide = |c: char| c.to_digit(10).and_then(|d| char::from_u32(0xff10 + d));
        text.chars().map(|c| wide(c).unwrap_or(c)).collect()
    };
    let exam = "期末考试：2026年12月29日\n";
    for (exam, rows) in [
        (exam, &plain),
        (&digits(exam), &plain),
        ("期末考试时间\u{3000}2026年12月29日\n", &plain),
        (exam, &wide),
        (exam, &digits(&plain)),
    ] {
        let found = answered(&format!("{TERM}{exam}\n{rows}"));
        assert_eq!(found, "09-08..12-22 exam 12-29", "{exam}{rows}");
    }
    for off in ["第6周停课：10月13日", "第６周停课：１０月１３日"] {
        let rows = plain.replace("第6周 10月13日 导论6", off);
        assert!(rows.contains(off));
        assert_eq!(
            answered(&format!("{TERM}\n{rows}")),
            "09-08..12-22",
            "{off}"
        );
    }
    let line = |week: i64, on: &str, topic: &str| format!("Week {week}: {on} {topic}");
    let rows = rows(&["2026-09-08"], 13, ("Maps", "Harbours"), &line);
    for rows in [rows.clone(), rows.replace(' ', "\u{a0}")] {
        assert_eq!(
            answered(&format!("{EXAMS}\n{rows}")),
            "09-08..12-01 exams 12-09..12-22"
        );
    }
}

/// Underscores around words and letters with separate accents say the same.
#[test]
fn quotes_with_emphasis_and_loose_accents_are_read() {
    let last = |topic: &str| {
        let rows = rows(&TWICE, 13, ("Maps", topic), &in_cells);
        answered(&format!("{EXAMS}Week | Date | Topic\n{rows}"))
    };
    for topic in ["_Final paper due_", "De\u{301}po\u{302}t du travail final"] {
        assert_eq!(last(topic), "09-08..? exams 12-09..12-22 LastClass");
    }
    let found = answered(&format!("{ENGLISH}_Final exam: December 14, 2026_"));
    assert_eq!(found, "09-09..12-02 exam 12-14");
}

/// A holiday's name says which day is off, also behind the date.
#[test]
fn a_holiday_after_its_date_is_that_day() {
    let line = |week: i64, topic: &str| {
        let off = i64::from(week > 7);
        let on = add_days("2026-09-08".parse().unwrap(), 7 * (week + off - 1));
        in_words(week, &on.format("%b %-d").to_string(), topic) + "\n"
    };
    let rows: String = [1, 2, 11, 12].map(|week| line(week, "Rivers")).concat();
    let found = |off: &str| {
        let text = format!(
            "DEMO101 Demo, Fall 2026\nLectures: Tuesdays and Thursdays, 10:00\nFirst class: September 8, 2026.\nLast class: December 3, 2026.\n{off}\n\n{rows}"
        );
        let mut inputs = inputs(&[("outline", &text)], FALL);
        let week = DateSpan {
            start: "2026-10-26".parse().unwrap(),
            end: "2026-10-30".parse().unwrap(),
        };
        inputs.checks.school_reading_weeks = vec![week];
        result(inputs.scan(None))
    };
    for off in [
        "Monday, October 12: Thanksgiving, no class",
        "Monday, October 12 (Thanksgiving): no class",
        "October 12: Thanksgiving, no class",
        "No class on Monday, October 12 (Thanksgiving).",
    ] {
        assert_eq!(found(off), "09-08..12-03", "{off}");
    }
    for off in ["October 12: no class", "Tue Oct 13: No class"] {
        assert!(found(off).contains("WeekAfterBreak"), "{off}");
    }
}

/// A date with an underscore right after it is none, and stops no reading.
#[test]
fn a_date_before_an_underscore_stops_no_reading() {
    let line = |week: i64, on: &str, topic: &str| format!("{on}_Week {week}_{topic}");
    let table = rows(&["2026-09-08"], 13, ("Maps", "Harbours"), &line);
    for line in [
        "Nov 9-13_Course: no class",
        "Reading week: Nov 9-13_Course: the first class is on Sept 8_",
        "Last class: December 1_Final exam: December 14_",
        "No class on October 13_14",
    ] {
        read(&format!("{line}\n{table}"));
        read(&format!(
            "{line}\n{}",
            rows(&["2026-09-08"], 13, ("Maps", "Ends"), &in_words)
        ));
    }
}

/// The only date with a year may be at the end of a course, seven months after its first class.
#[test]
fn an_end_with_a_year_comes_after_the_first_class() {
    let term = |first: &str, weeks: i64, before: i64| {
        rows(&[first], weeks, ("Maps", "Harbours"), &|week, on, topic| {
            format!("Week {} ({on}): {topic}", before + week)
        })
    };
    let found = |text: &str, today: &str| {
        let text = format!("DEMO101 Demo\n{text}");
        let found = inputs(&[("outline", &text)], today).scan(None);
        let found = found.unwrap_or_else(|| panic!("no proposal: {text}"));
        let halves = found.calendar.segments.iter();
        let ends = halves.map(|half| {
            format!(
                "{}..{}",
                half.first_class,
                half.last_class.unwrap_or_default()
            )
        });
        ends.collect::<Vec<_>>()
    };
    let (fall, winter) = (term("2026-09-09", 13, 0), term("2027-01-13", 13, 13));
    let year = format!("{fall}\nWinter term\n{winter}");
    let halves = ["2026-09-09..2026-12-02", "2027-01-13..2027-04-07"];
    for end in [
        "Final exam period: April 19 to April 30, 2027.",
        "Final exam: April 21, 2027. Last class: April 7.",
        "The last class is on April 7, 2027.",
    ] {
        assert_eq!(found(&format!("{end}\n\n{year}"), FALL), halves, "{end}");
    }
    // A course of one term ends three months after its first class.
    let exams = "Final exam period: April 16 to April 30, 2027.";
    let winter = term("2027-01-13", 13, 0);
    assert_eq!(
        found(&format!("{exams}\n\n{winter}"), "2027-01-25"),
        halves[1..]
    );
    let exams = "Final exam period: January 25 to February 5, 2027.";
    let october = term("2026-10-14", 14, 0);
    let days = ["2026-10-14..2027-01-13"];
    assert_eq!(found(&format!("{exams}\n\n{october}"), "2026-10-26"), days);
    // The year of a first class is its own.
    let first = "The first class is on September 9, 2026. The spring half begins on January 13.";
    let both = found(&format!("{first}\n\n{fall}"), FALL);
    assert!(both[0].starts_with("2026-09-09"), "{both:?}");
}

/// "9 Sept. (Week 1): Maps": a full stop after the month, or a bar, ends no row.
#[test]
fn a_row_may_start_with_a_day_and_a_short_month() {
    let exams = "Final exam period: December 9 to 22, 2026.\n";
    let german = "Vorlesung: mittwochs, 10–12 Uhr\nPrüfungszeitraum: 09.12.2026 - 22.12.2026\n";
    type Line = dyn Fn(i64, chrono::NaiveDate) -> String;
    let cases: [(&str, &Line); 8] = [
        (exams, &|week, on| {
            format!("- {} (Week {week})", on.format("%-d %b."))
        }),
        (exams, &|week, on| {
            format!("{} | Week {week}", on.format("%-d %b."))
        }),
        (exams, &|week, on| {
            format!("**{}** (Week {week})", on.format("%-d %b."))
        }),
        (exams, &|week, on| {
            format!("{}, Week {week}", on.format("%a. %-d %b."))
        }),
        (german, &|week, on| {
            format!("{} (Woche {week})", on.format("%-d.%-m."))
        }),
        (german, &|week, on| {
            format!("- {} (Woche {week})", on.format("%d.%m."))
        }),
        (german, &|week, on| {
            format!("**{}** | Woche {week}", on.format("%-d.%-m."))
        }),
        (german, &|week, on| {
            format!("{}, Woche {week}", on.format("%d.%m."))
        }),
    ];
    let first: chrono::NaiveDate = "2026-09-09".parse().unwrap();
    for (head, line) in cases {
        let rows = (1..=13).map(|week| {
            let on = add_days(first, 7 * (week - 1));
            format!("{}: Rivers {week}\n", line(week, on))
        });
        let text = format!("{head}\n{}", rows.collect::<String>());
        assert_eq!(read(&text), super::list_texts::WEDNESDAYS, "{text}");
    }
}
