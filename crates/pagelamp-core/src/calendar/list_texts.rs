//! Outlines with a list of something else beside the schedule: which of them dates the classes is
//! decided by the shape of the lists. Many of these lists are about words that no program knows.

use super::close_texts::{EXAMS, ONCE, TWICE, in_cells, in_words, read, result, rows};
use super::extraction::ClaimKind;
use super::reading::tests::{FALL, claim, inputs};
use super::scan;
use crate::dates::add_days;

pub(super) type Line = dyn Fn(i64, &str, &str) -> String;

fn bulleted(week: i64, on: &str, topic: &str) -> String {
    format!("- Week {week} ({on}): {topic}")
}

fn day_first(week: i64, on: &str, topic: &str) -> String {
    format!("{on} (week {week}): {topic}")
}

fn bulleted_day_first(week: i64, on: &str, topic: &str) -> String {
    format!("- {on} (week {week}): {topic}")
}

fn item_first(week: i64, on: &str, topic: &str) -> String {
    format!("{topic} | {week} | {on}")
}

/// Every form of a row with the heading of its table.
pub(super) const FORMS: [(&str, &Line); 6] = [
    ("", &in_words),
    ("Week | Date | Topic\n", &in_cells),
    ("", &bulleted),
    ("", &day_first),
    ("", &bulleted_day_first),
    ("Sorvex | Week | Date\n", &item_first),
];

const TOPICS: [&str; 13] = [
    "Maps and globes",
    "Old roads",
    "Rivers of trade",
    "Market towns",
    "Mills",
    "Wells and water",
    "City walls",
    "Gates",
    "Public squares",
    "Ports",
    "Parks",
    "Soils",
    "Harbours",
];

/// Thirteen weeks from `first` on, each with its own topic.
pub(super) fn schedule(first: &str, (heading, line): (&str, &Line)) -> String {
    let rows = (0..13).map(|week| {
        let on = add_days(first.parse().unwrap(), 7 * week).format("%b %-d");
        let topic = TOPICS[usize::try_from(week).unwrap()];
        line(week + 1, &on.to_string(), topic) + "\n"
    });
    heading.to_string() + &rows.collect::<String>()
}

/// The `weeks` of a list whose days are those of `first` in week 1: "Grelbin 3 due".
pub(super) fn list(
    first: &str,
    weeks: &[i64],
    what: &str,
    (heading, line): (&str, &Line),
) -> String {
    let rows = weeks.iter().zip(1..).map(|(week, number)| {
        let on = add_days(first.parse().unwrap(), 7 * (week - 1)).format("%b %-d");
        let what = what.replace("{n}", &number.to_string());
        line(*week, &on.to_string(), &what) + "\n"
    });
    heading.to_string() + &rows.collect::<String>()
}

pub(super) const WEDNESDAYS: &str = "09-09..12-02 exams 12-09..12-22";
pub(super) const BOTH_OPEN: &str = "09-09..? exams 12-09..12-22 FirstClass LastClass";

/// Things to hand in, in words that are known, usual and invented, on a Friday after the last
/// class or a Monday before the first one: they never date a class.
#[test]
fn a_short_list_beside_the_schedule_dates_no_class() {
    for what in [
        "Essay {n} due",
        "Essay {n} due on Moodle",
        "Case study {n} due",
        "Poster",
        "Lab {n}",
        "Grelbin {n} due",
        "Grelbin {n} due on Sorvex",
        "Grelbin {n}",
    ] {
        for (at, form) in FORMS.into_iter().enumerate() {
            let schedule = schedule("2026-09-09", form);
            // (In another form than the schedule's.)
            for side in [FORMS[(at + 2) % 4], FORMS[(at + 3) % 4], FORMS[4]] {
                for first in ["2026-09-11", "2026-09-07"] {
                    let list = list(first, &[1, 5, 9, 13], what, side);
                    let above = format!("{EXAMS}\n{list}\n{schedule}");
                    let below = format!("{EXAMS}\n{schedule}\nGrelbins\n{list}");
                    for text in [above, below] {
                        let found = read(&text);
                        let is_open = found.contains("Class") || found == "nothing";
                        assert!(found == WEDNESDAYS || is_open, "{text}{found}");
                    }
                }
            }
        }
    }
    // With a schedule in a table or in plain lines, such points leave nothing open.
    for form in [FORMS[0], FORMS[1]] {
        for what in [
            "Case study {n} due",
            "Grelbin {n} due on Sorvex",
            "Grelbin {n}",
        ] {
            for side in [FORMS[2], FORMS[4]] {
                let schedule = schedule("2026-09-09", form);
                for first in ["2026-09-11", "2026-09-07"] {
                    let list = list(first, &[1, 5, 9, 13], what, side);
                    assert_eq!(read(&format!("{EXAMS}{schedule}\n{list}")), WEDNESDAYS);
                    assert_eq!(read(&format!("{EXAMS}{list}\n{schedule}")), WEDNESDAYS);
                }
            }
        }
    }
}

/// Labs, quizzes or readings every week: the list whose rows say the same each time, or the
/// points beside a table, is not the schedule.
#[test]
fn a_list_of_every_week_is_not_the_schedule() {
    let weeks: Vec<i64> = (1..14).collect();
    for what in [
        "Lab {n}",
        "Quiz {n} (online)",
        "Smith, ch. {n}",
        "Grelbin {n}",
    ] {
        for form in [FORMS[0], FORMS[1], FORMS[2], FORMS[3]] {
            for side in FORMS {
                for first in ["2026-09-11", "2026-09-08"] {
                    let (schedule, list) = (
                        schedule("2026-09-09", form),
                        list(first, &weeks, what, side),
                    );
                    for text in [
                        format!("{EXAMS}{schedule}\nGrelbins\n{list}"),
                        format!("{EXAMS}Grelbins\n{list}\n{schedule}"),
                    ] {
                        let found = read(&text);
                        let is_open = found.contains("Class");
                        assert!(found == WEDNESDAYS || is_open, "{text}{found}");
                    }
                }
            }
        }
    }
    let table = schedule("2026-09-09", FORMS[1]);
    for side in [FORMS[0], FORMS[1], FORMS[2], FORMS[4]] {
        let list = list("2026-09-11", &weeks, "Grelbin {n}", side);
        assert_eq!(read(&format!("{EXAMS}{table}\n{list}")), WEDNESDAYS);
    }
    // Where each point begins with another word, they may be classes: the ends are asked about.
    for side in [FORMS[2], FORMS[3], FORMS[4]] {
        let points = schedule("2026-09-11", side);
        assert_eq!(read(&format!("{EXAMS}{table}\n{points}")), BOTH_OPEN);
    }
}

/// Two lists of the same weeks that look the same: the text's words about the classes decide, or
/// the ends are open.
#[test]
fn two_lists_of_the_same_weeks_are_not_both_the_schedule() {
    let table = schedule("2026-09-09", FORMS[1]);
    let other = schedule("2026-09-11", FORMS[1]).replace("and", "or");
    for text in [format!("{table}\n{other}"), format!("{other}\n{table}")] {
        let found = read(&format!("{EXAMS}{text}"));
        assert!(
            found.contains("FirstClass") && found.contains("LastClass"),
            "{text}{found}"
        );
        let said = "Lectures: Wednesdays, 10:00-12:00\n";
        assert_eq!(read(&format!("{said}{EXAMS}{text}")), WEDNESDAYS);
        // Two days later, the other list still has something that may be a class.
        let said = "First class: September 9, 2026\nLast class: December 2, 2026\n";
        let found = read(&format!("{said}{EXAMS}{text}"));
        assert_eq!(found, format!("{WEDNESDAYS} LastClass?"));
        // A model that calls the later of the two last rows the last class settles nothing.
        let outline = format!("DEMO101 Demo, Fall 2026\n{EXAMS}{text}");
        let inputs = inputs(&[("outline", &outline)], FALL);
        let mut answer = scan::scan(&inputs.sources);
        let (first, last) = ("1 | Sep 9 | Maps and globes", "13 | Dec 4 | Harbours");
        answer.claims.extend([
            claim(ClaimKind::FirstClass, "2026-09-09", None, first),
            claim(ClaimKind::LastClass, "2026-12-04", None, last),
        ]);
        let found = result(inputs.propose(&answer, &inputs.sources, None).ok());
        assert!(found.contains("LastClass"), "{text}{found}");
        // One table for each day of class.
        let both = read(&format!(
            "Lectures: Wednesdays and Fridays, 10:00-12:00\n{EXAMS}{text}"
        ));
        assert_eq!(both, "09-09..12-04 exams 12-09..12-22");
    }
}

/// A schedule may say the same word in some of its weeks.
#[test]
fn a_schedule_may_name_a_topic_for_several_weeks() {
    let weeks: Vec<i64> = (1..14).collect();
    let mut table = schedule("2026-09-09", FORMS[1]);
    for topic in &TOPICS[3..7] {
        table = table.replace(topic, "Rivers, continued");
    }
    assert_eq!(table.matches("Rivers").count(), 5);
    let list = list("2026-09-11", &weeks, "Grelbin {n}", FORMS[1]);
    for text in [format!("{table}\n{list}"), format!("{list}\n{table}")] {
        assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
    }
}

/// A schedule with a few weeks less than the points beside it still looks more like one.
#[test]
fn a_schedule_may_be_a_little_shorter_than_the_points_beside_it() {
    let weeks: Vec<i64> = (1..14).collect();
    let full = schedule("2026-09-09", FORMS[1]);
    let is_left_out = |row: &&str| {
        ["4 |", "8 |", "11 |"]
            .iter()
            .any(|week| row.starts_with(week))
    };
    let table: String = full
        .lines()
        .filter(|row| !is_left_out(row))
        .map(|row| format!("{row}\n"))
        .collect();
    assert_eq!(table.lines().count(), 11);
    let points = list("2026-09-11", &weeks, "Grelbin {n}", FORMS[2]);
    for text in [format!("{table}\n{points}"), format!("{points}\n{table}")] {
        assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
    }
}

/// A table of work in other words each week, beside a schedule of points.
#[test]
fn a_table_of_all_kinds_of_work_is_not_the_schedule() {
    let work = [
        "Essay",
        "Report",
        "Quiz",
        "Portfolio",
        "Homework",
        "Project",
        "Assignment",
        "Term paper",
        "Lab report",
        "Problem set",
        "Bibliography",
        "Midterm paper",
        "Final paper",
    ];
    let rows = work.iter().zip(1..).map(|(what, week)| {
        let what = format!("{what} due");
        list("2026-09-11", &[week], &what, ("", &in_cells))
    });
    let table = format!("Week | Date | Topic\n{}", rows.collect::<String>());
    let points = schedule("2026-09-09", FORMS[2]);
    for text in [format!("{points}\n{table}"), format!("{table}\n{points}")] {
        assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
    }
}

/// Days in a column under the name of some work are its deadlines and no week's.
#[test]
fn days_under_the_name_of_some_work_are_no_weeks() {
    let weeks: Vec<i64> = (1..14).collect();
    let rows = |line: &Line| list("2026-09-11", &weeks, "Rivers {n}", ("", line));
    let dated = rows(&|week, on, topic| format!("{week} | {topic} | {on}"));
    for (heading, expected) in [
        ("Rapport", "nothing"),
        ("Date", "09-11..12-04 exams 12-09..12-22"),
    ] {
        let text = format!("{EXAMS}Week | Topic | {heading}\n{dated}");
        assert_eq!(read(&text), expected, "{heading}");
    }
}

/// A list of points with classes stays the schedule beside a table in which something is due every
/// week.
#[test]
fn a_table_of_work_is_not_the_schedule_of_points() {
    let weeks: Vec<i64> = (1..14).collect();
    for form in [FORMS[2], FORMS[3]] {
        let points = schedule("2026-09-09", form);
        let work = list("2026-09-11", &weeks, "Essay {n} due", FORMS[1]);
        for text in [format!("{points}\n{work}"), format!("{work}\n{points}")] {
            assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
        }
    }
}

/// One line that goes on with the numbers of a table is a row of it; another table's row isn't.
#[test]
fn a_line_that_goes_on_with_the_numbers_is_part_of_the_schedule() {
    let full = schedule("2026-09-09", FORMS[1]);
    let (head, last) = full.rsplit_once("13 | ").unwrap();
    assert!(last.starts_with("Dec 2"));
    let text = format!("{EXAMS}{head}\nWeek 13 (Dec 2): Harbours\n");
    assert_eq!(read(&text), WEDNESDAYS);
    let tail = full.replace("1 | Sep 9 | Maps and globes\n", "");
    assert_eq!(tail.lines().count(), 13);
    let text = format!("{EXAMS}Week 1 (Sep 9): Maps\n\n{tail}");
    assert_eq!(read(&text), WEDNESDAYS);
    let text = format!("{EXAMS}{full}\nWeek | Date | Event\n14 | Dec 8 | Open evening\n");
    assert_eq!(read(&text), "09-09..? exams 12-09..12-22 LastClass");
}

/// A second row of the last week that stands apart is the schedule's where the text names its day.
#[test]
fn a_row_that_stands_apart_counts_on_a_stated_weekday() {
    let schedule = schedule("2026-09-09", FORMS[0]);
    let text = format!("{EXAMS}{schedule}\nAnd then\n\nWeek 13 (Dec 4): Coasts\n");
    let found = read(&format!("Lectures: Wednesdays and Fridays, 10-12\n{text}"));
    assert_eq!(found, "09-09..12-04 exams 12-09..12-22");
    let found = read(&text);
    assert!(
        found == WEDNESDAYS || found.contains("LastClass"),
        "{found}"
    );
}

/// A page that shows the latest week first has the same schedule.
#[test]
fn a_schedule_may_stand_the_other_way_round() {
    let full = schedule("2026-09-09", FORMS[1]);
    let (heading, rows) = full.split_once('\n').unwrap();
    let rows: Vec<&str> = rows.lines().rev().collect();
    let table = format!("{heading}\n{}\n", rows.join("\n"));
    let points = list("2026-09-11", &[1, 5, 9, 13], "Grelbin {n}", FORMS[0]);
    for text in [format!("{table}\n{points}"), format!("{points}\n{table}")] {
        assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
    }
}

/// What the text says of a half or of two sections doesn't settle which table is the schedule.
#[test]
fn only_the_courses_own_first_class_settles_the_schedule() {
    let table = schedule("2026-09-09", FORMS[1]);
    let other = schedule("2026-09-11", FORMS[1]).replace("and", "or");
    for said in [
        "First class: September 9, 2026. First class: September 11, 2026.\n",
        "First class of Module 1: September 9, 2026.\n",
        "The first unit's first class is on September 9, 2026.\n",
        "The course begins on September 9, 2026.\n",
        "The course runs from September 9 to December 8, 2026.\n",
    ] {
        let found = read(&format!("{said}{EXAMS}{table}\n{other}"));
        assert!(found.contains("LastClass"), "{said}{found}");
    }
}

/// A point without a date, in a list beside the schedule, doesn't say that the classes go on.
#[test]
fn points_beside_the_schedule_are_no_later_weeks() {
    let said = "The course runs from September 9 to December 9, 2026.\n";
    let exams = "Final exam period: December 14 to 22, 2026.\n";
    let table = schedule("2026-09-09", FORMS[1]);
    let points = list("2026-09-11", &[1, 5, 9, 13], "Grelbin {n}", FORMS[2]);
    let text = format!("{said}{exams}{table}\n{points}- Week 14: Grelbin 5\n");
    let found = read(&text);
    assert!(found.contains("LastClass"), "{found}");
    // A row of the schedule does.
    let found = read(&format!("{said}{exams}{table}14 | | Coasts\n\n{points}"));
    assert_eq!(found, "09-09..12-09 exams 12-14..12-22");
}

/// Eight rows with topics of their own, above a schedule of thirteen, are something shorter. They
/// may still be classes, unless the text names the weekday of the class.
#[test]
fn the_longest_list_is_the_schedule() {
    let short = schedule("2026-09-11", FORMS[0]);
    let short: Vec<&str> = short.lines().take(8).collect();
    let short = short.join("\n").replace("and", "or");
    let table = schedule("2026-09-09", FORMS[1]);
    for text in [format!("{short}\n\n{table}"), format!("{table}\n{short}\n")] {
        assert_eq!(read(&format!("{EXAMS}{text}")), BOTH_OPEN, "{text}");
        let found = read(&format!("Lectures: Wednesdays, 10-12\n{EXAMS}{text}"));
        assert_eq!(found, WEDNESDAYS, "{text}");
    }
}

/// Of two lists that may both be the schedule, only the end on which they differ is open.
#[test]
fn only_the_end_on_which_two_lists_differ_is_open() {
    let table = schedule("2026-09-09", FORMS[1]);
    let lines = schedule("2026-09-09", FORMS[0]);
    for (day, other, expected) in [
        ("Dec 2", "Dec 4", "LastClass"),
        ("Sep 9", "Sep 11", "FirstClass"),
    ] {
        let text = format!("{EXAMS}{table}\n{}", lines.replace(day, other));
        let found = read(&text);
        let open = found.split_once("12-22").unwrap().1.trim();
        assert_eq!(open, expected, "{text}{found}");
    }
}

/// Tutorials with numbers of their own leave the schedule's reading week. (The numbers that don't
/// fit are listed.)
#[test]
fn other_numbers_beside_the_schedule_leave_its_break() {
    let table = schedule("2026-09-09", FORMS[1]);
    let table = table.replace("Gates", "Reading week, no classes");
    let points = list("2026-09-18", &[1, 5, 9, 12], "Grelbin {n}", FORMS[2]);
    for text in [table.clone(), format!("{table}\n{points}")] {
        let outline = format!("DEMO101 Demo, Fall 2026\n{EXAMS}{text}");
        let found = inputs(&[("outline", &outline)], FALL).scan(None).unwrap();
        assert_eq!(found.calendar.breaks.len(), 1, "{text}");
    }
}

/// A number that the schedule skips isn't filled by a point beside it.
#[test]
fn points_beside_the_schedule_fill_no_week() {
    for skipped in ["7 | Oct 21 | City walls\n", "12 | Nov 25 | Soils\n"] {
        let table = schedule("2026-09-09", FORMS[1]).replace(skipped, "");
        assert_eq!(table.lines().count(), 13);
        let points = list("2026-09-11", &[3, 7, 12], "Grelbin {n}", FORMS[2]);
        let alone = read(&format!("{EXAMS}{table}"));
        assert_eq!(read(&format!("{EXAMS}{table}\n{points}")), alone, "{table}");
    }
    let table = schedule("2026-09-09", FORMS[1]);
    let points = list("2026-09-11", &[2, 4, 14, 15], "Grelbin {n}", FORMS[2]);
    let outline = format!("DEMO101 Demo, Fall 2026\n{EXAMS}{table}\n{points}");
    let found = inputs(&[("outline", &outline)], FALL).scan(None).unwrap();
    let last = found.calendar.weeks.last().unwrap();
    assert_eq!(
        (last.number, last.starts_on.to_string().as_str()),
        (13, "2026-12-02")
    );
}

/// Something else after the last class may be one too, also on a day on which the class doesn't meet
/// by the text; but not in the time of the exams.
#[test]
fn an_event_after_the_last_class_is_asked_about() {
    let table = schedule("2026-09-09", FORMS[1]);
    let event = "Week | Date | Event\n13 | Dec 4 | Open evening\n";
    let read = |said: &str| read(&format!("{said}{EXAMS}{table}\n{event}"));
    let open = "09-09..? exams 12-09..12-22 LastClass";
    assert_eq!(read(""), open);
    let wednesdays = "Lectures: Wednesdays, 10-12\n";
    assert_eq!(read(wednesdays), open);
    assert_eq!(read("Lectures: Wednesdays and Fridays, 10-12\n"), open);
    let event = event.replace("13 | Dec 4", "14 | Dec 11");
    let found = super::close_texts::read(&format!("{wednesdays}{EXAMS}{table}\n{event}"));
    assert_eq!(found, WEDNESDAYS);
}

/// Four dated rows beside a longer list without dates, all in the same words: which is the schedule
/// isn't clear.
#[test]
fn a_longer_list_without_dates_may_be_the_schedule() {
    let dated = list("2026-09-11", &[1, 5, 9, 13], "Grelbin {n}", FORMS[0]);
    let undated = (1..)
        .zip(TOPICS)
        .map(|(week, topic)| format!("Week {week}: {topic}\n"));
    let undated: String = undated.collect();
    for text in [format!("{dated}\n{undated}"), format!("{undated}\n{dated}")] {
        let found = read(&format!("{EXAMS}{text}"));
        let is_open = found.contains("FirstClass") && found.contains("LastClass");
        assert!(is_open || found == "nothing", "{text}{found}");
    }
}

/// A table of five guests beside a schedule of points: too short to be the schedule, whatever it
/// looks like. Without the weekday of the class, its days are asked about.
#[test]
fn a_short_table_beside_points_is_not_the_schedule() {
    let guests = ["Okafor", "Lindqvist", "Marsh", "Tanaka", "Duval"];
    let rows = guests.iter().zip([2, 4, 6, 8, 10]);
    let rows = rows.map(|(guest, week)| list("2026-09-11", &[week], guest, ("", &in_cells)));
    let table = format!("Week | Date | Guest\n{}", rows.collect::<String>());
    for form in [FORMS[1], FORMS[2], FORMS[3]] {
        let points = schedule("2026-09-09", form);
        for text in [format!("{points}\n{table}"), format!("{table}\n{points}")] {
            assert_eq!(read(&format!("{EXAMS}{text}")), BOTH_OPEN, "{text}");
            let found = read(&format!("Lectures: Wednesdays, 10-12\n{EXAMS}{text}"));
            assert_eq!(found, WEDNESDAYS, "{text}");
        }
    }
}

/// Deadlines in the winter break join no halves: the year's one table still has two.
#[test]
fn deadlines_in_the_break_leave_a_year_its_halves() {
    let row = |start: &str, from: i64, at: i64| {
        let on = add_days(start.parse().unwrap(), 7 * at).format("%b %-d");
        let topic = TOPICS[usize::try_from(at).unwrap()];
        in_cells(from + at, &on.to_string(), topic) + "\n"
    };
    let fall: String = (0..12).map(|at| row("2026-09-09", 1, at)).collect();
    let winter: String = (0..12).map(|at| row("2027-01-13", 13, at)).collect();
    let table = format!("Week | Date | Topic\n{fall}{winter}");
    let due = "- Week 3 (Sep 25): Essay 1 due\n- Week 5 (Oct 9): Essay 2 due\n\
               - Week 9 (Nov 6): Essay 3 due\n- Week 14 (Dec 20): Essay 4 due\n";
    let halves = |text: &str| {
        let text = format!("DEMO101 Demo, Fall 2026 and Winter 2027\n{text}");
        let mut inputs = inputs(&[("outline", &text)], FALL);
        inputs.full_year = true;
        let found = inputs.scan(None).unwrap();
        let halves = found.calendar.segments.iter();
        let halves = halves.map(|half| half.first_class.to_string());
        halves.collect::<Vec<_>>()
    };
    let expected = ["2026-09-09", "2027-01-13"];
    assert_eq!(halves(&table), expected);
    assert_eq!(halves(&format!("{table}\n{due}")), expected);
}

/// Points with numbers of the second half, whose weeks are counted from 1 again, fit it as the
/// schedule's rows do.
#[test]
fn points_in_the_second_half_are_counted_with_it() {
    let half = |first: &str| {
        let rows = schedule(first, FORMS[1]);
        rows.split_once('\n').unwrap().1.to_string()
    };
    let table = [
        "Week | Date | Topic\n",
        &half("2026-09-09"),
        &half("2027-01-13"),
    ]
    .concat();
    let points = "- Week 3 (Sep 25): Grelbin 1\n- Week 9 (Nov 6): Grelbin 2\n\
                  - Week 3 (Jan 29): Grelbin 3\n- Week 9 (Mar 12): Grelbin 4\n";
    let found = |text: &str| {
        let text = format!("DEMO101 Demo, Fall 2026 and Winter 2027\n{text}");
        let mut inputs = inputs(&[("outline", &text)], FALL);
        inputs.full_year = true;
        let found = inputs.scan(None).unwrap();
        let listed = found.not_shown.iter().map(|what| (what.code, what.week));
        (found.calendar.segments.clone(), listed.collect::<Vec<_>>())
    };
    let alone = found(&table);
    assert_eq!(alone.0.len(), 2);
    assert_eq!(found(&format!("{table}\n{points}")), alone);
    assert_eq!(found(&format!("{points}\n{table}")), alone);
}

/// Points above the schedule, the last ones without a day, make no second half of it.
#[test]
fn points_above_the_schedule_make_no_half_of_it() {
    let table = schedule("2026-09-09", FORMS[1]);
    let points = "- Week 1 (Sep 8): Grelbin 1\n- Week 6: Grelbin 2\n- Week 14: Grelbin 3\n";
    for text in [format!("{points}\n{table}"), format!("{table}\n{points}")] {
        assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
    }
}

/// Weekly exercises are the schedule only where no list about as long has classes.
#[test]
fn exercises_beside_a_schedule_of_topics_are_not_the_schedule() {
    let weeks: Vec<i64> = (1..14).collect();
    for what in ["Exercise {n}", "Problem set {n}"] {
        for (form, side) in [(0, 1), (0, 2), (1, 0), (1, 2), (2, 1), (2, 4)] {
            let topics = schedule("2026-09-09", FORMS[form]);
            let exercises = list("2026-09-11", &weeks, what, FORMS[side]);
            for text in [
                format!("{topics}\n{exercises}"),
                format!("{exercises}\n{topics}"),
            ] {
                assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
            }
        }
    }
}

/// What the schedule's rows are by all of them together isn't changed by the points beside it.
#[test]
fn points_beside_the_schedule_change_nothing_in_it() {
    let weeks: Vec<i64> = (1..14).collect();
    let points = list("2026-09-11", &[1, 5, 9, 13], "Grelbin {n}", FORMS[2]);
    let tuesdays = schedule("2026-09-08", FORMS[0]);
    let thursdays = schedule("2026-09-10", FORMS[0]).replace("and", "or");
    for (said, schedule) in [
        // Mondays that stand for their weeks.
        (
            "Lectures: Wednesdays, 10-12\n",
            schedule("2026-09-07", FORMS[1]),
        ),
        // What the class does every week, and with a reading week among it.
        ("", list("2026-09-09", &weeks, "Exercise {n}", FORMS[1])),
        ("", list("2026-09-09", &weeks, "Problem set {n}", FORMS[0])),
        (
            "",
            list("2026-09-09", &weeks, "Exercise {n}", FORMS[1])
                .replace("Exercise 8", "Reading week, no classes"),
        ),
        // A list for each of two days of class.
        (
            "Lectures: Tuesdays and Thursdays, 10-12\n",
            format!("{tuesdays}\n{thursdays}"),
        ),
    ] {
        let alone = read(&format!("{said}{EXAMS}{schedule}"));
        if said.is_empty() {
            assert!(alone.starts_with(WEDNESDAYS), "{schedule}{alone}");
        }
        for text in [
            format!("{schedule}\n{points}"),
            format!("{points}\n{schedule}"),
        ] {
            assert_eq!(read(&format!("{said}{EXAMS}{text}")), alone, "{text}");
        }
    }
}

/// A class that is moved to another weekday once leaves its list the one on the stated weekday.
#[test]
fn a_moved_class_leaves_its_list_the_schedule() {
    let moved = schedule("2026-09-09", FORMS[1]).replace("Oct 14", "Oct 16");
    let other = schedule("2026-09-11", FORMS[1]).replace("and", "or");
    for text in [format!("{moved}\n{other}"), format!("{other}\n{moved}")] {
        let text = format!("Lectures: Wednesdays, 10:00-12:00\n{EXAMS}{text}");
        assert_eq!(read(&text), WEDNESDAYS, "{text}");
    }
}

/// Where no list has rows for four weeks, none is taken for the schedule, so no row is left out.
#[test]
fn without_a_list_of_some_length_every_row_counts() {
    let points = list("2026-09-11", &[3, 6, 9], "Grelbin {n}", FORMS[1]);
    let topics = "Week | Date | Topic\n3 | Sep 25 | Rivers of trade\n6 | Oct 16 | Wells\n\
                  9 | Nov 6 | Public squares\n";
    let ends = "Week 1 (Sep 9): Maps\nWeek 13 (Dec 2): Harbours\n";
    for few in [&points, topics] {
        for text in [format!("{ends}\n{few}"), format!("{few}\n{ends}")] {
            assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
        }
    }
}

/// A deadline on a Sunday may be in the week before it or after it: it numbers none.
#[test]
fn a_deadline_on_a_weekend_numbers_no_week() {
    let schedule = schedule("2026-09-09", FORMS[0]);
    for first in ["2026-09-12", "2026-09-13", "2026-09-06"] {
        for side in [FORMS[1], FORMS[2], FORMS[4]] {
            let list = list(first, &[1, 5, 9, 13], "Essay {n} due", side);
            let text = format!("{EXAMS}{schedule}\n{list}");
            assert_eq!(read(&text), WEDNESDAYS, "{text}");
        }
    }
}

/// Something to hand in every week is no schedule, also beside one that has dates for only half of
/// the weeks.
#[test]
fn a_longer_list_of_work_is_not_the_schedule() {
    let weeks: Vec<i64> = (1..14).collect();
    for form in [FORMS[0], FORMS[1]] {
        let full = schedule("2026-09-09", form);
        let rows = full.lines().enumerate();
        // (The table has a heading.)
        let from = usize::from(form.0.is_empty());
        let half = rows.filter(|(at, _)| *at == 0 || (at + from) % 2 == 1);
        let half: String = half.map(|(_, row)| format!("{row}\n")).collect();
        assert!(half.contains("Dec 2") && !half.contains("Nov 25"));
        for side in [FORMS[0], FORMS[1], FORMS[2]] {
            let work = list("2026-09-11", &weeks, "Essay {n} due", side);
            for text in [format!("{half}\nEssays\n{work}"), format!("{work}\n{half}")] {
                let found = read(&format!("{EXAMS}{text}"));
                assert!(
                    found == WEDNESDAYS || found.contains("LastClass"),
                    "{text}{found}"
                );
            }
        }
    }
}

/// A list that goes on where the other one stops is the rest of the schedule, in any form.
#[test]
fn a_list_that_goes_on_is_part_of_the_schedule() {
    let rows = |from: i64, to: i64, (heading, line): (&str, &Line)| {
        let rows = (from..=to).map(|week| {
            let on = add_days("2026-09-09".parse().unwrap(), 7 * (week - 1)).format("%b %-d");
            let topic = TOPICS[usize::try_from(week - 1).unwrap()];
            line(week, &on.to_string(), topic) + "\n"
        });
        heading.to_string() + &rows.collect::<String>()
    };
    for first in [FORMS[0], FORMS[1], FORMS[2], FORMS[3]] {
        for second in [FORMS[0], FORMS[1], FORMS[2], FORMS[3]] {
            let text = format!("{}\nUnit 2\n{}", rows(1, 6, first), rows(7, 13, second));
            assert_eq!(
                read(&format!("{EXAMS}Unit 1\n{text}")),
                WEDNESDAYS,
                "{text}"
            );
        }
    }
}

/// In the schedule itself, a row on which something is due: on a day of the class it counts, and on
/// another one it's asked about. It is never left out in silence.
#[test]
fn something_due_in_the_schedule_is_a_class_on_a_day_of_class() {
    let schedule = schedule("2026-09-09", FORMS[0]);
    let without_last = schedule.rsplit_once("Week 13").unwrap().0;
    for what in [
        "Conclusion and final paper due",
        "Final presentations and papers due",
        "Lab report due",
        "Essay 3 due on Moodle",
        "Wrap-up; Essay 3 due",
        "Guest lecture; case study due",
        "Grelbin 3 due on Sorvex",
    ] {
        let last = |on: &str| read(&format!("{EXAMS}{without_last}Week 13 ({on}): {what}\n"));
        assert_eq!(last("Dec 2"), WEDNESDAYS, "{what}");
        let moved = last("Dec 4");
        assert!(
            moved.contains("LastClass") || moved.starts_with("09-09..12-04 exams"),
            "{what} {moved}"
        );
        let more = read(&format!("{EXAMS}{schedule}Week 13 (Dec 4): {what}\n"));
        let is_lecture = what.starts_with("Guest lecture") && more.starts_with("09-09..12-04");
        assert!(more.contains("LastClass") || is_lecture, "{what} {more}");
    }
    for what in [
        "Make-up class; final paper due",
        "Extra class: review, essay due",
    ] {
        let more = read(&format!("{EXAMS}{schedule}Week 13 (Dec 4): {what}\n"));
        assert_eq!(more, "09-09..12-04 exams 12-09..12-22", "{what}");
    }
    // Where every row says what is due, the days are the class's.
    let due = |week: i64, on: &str, topic: &str| in_words(week, on, &format!("{topic} HW due"));
    let all = rows(&ONCE, 13, ("Rocks", "Harbours"), &due);
    let found = read(&format!("{EXAMS}{all}"));
    assert_eq!(found, "09-08..12-01 exams 12-09..12-22");
}

/// A second row in the last week, on a day of the week that no other row is on, may be anything.
#[test]
fn an_odd_row_at_an_end_is_asked_about() {
    let once = schedule("2026-09-09", FORMS[0]);
    let twice = rows(&TWICE, 13, ("Maps", "Harbours"), &in_words);
    for (schedule, what, expected) in [
        (&once, "Quiz 1", "09-09..? exams 12-09..12-22 LastClass"),
        (&twice, "Quiz 1", "09-08..? exams 12-09..12-22 LastClass"),
        (
            &once,
            "Lab report 5",
            "09-09..? exams 12-09..12-22 LastClass",
        ),
        (&once, "Make-up class", "09-09..12-04 exams 12-09..12-22"),
        (
            &once,
            "Final presentations",
            "09-09..12-04 exams 12-09..12-22",
        ),
    ] {
        let text = format!("{EXAMS}{schedule}Week 13 (Dec 4): {what}\n");
        assert_eq!(read(&text), expected, "{what}");
        // Below the schedule it's a list of its own, and asked about in any words.
        let text = format!("{EXAMS}{schedule}\nGrelbins\nWeek 13 (Dec 4): {what}\n");
        assert!(read(&text).contains("LastClass"), "{what}");
    }
    let found = read(&format!("{EXAMS}Week 1 (Sep 7): Quiz 1\n{once}"));
    assert!(found.contains("FirstClass"), "{found}");
}

/// One point with a date and a number, outside every list, says nothing about the classes.
#[test]
fn a_single_point_dates_no_class() {
    let tables = [
        schedule("2026-09-09", FORMS[1]),
        schedule("2026-09-09", FORMS[2]),
    ];
    for schedule in tables {
        for point in [
            "- Dec 9 (week 14): Lab report 5 due\n",
            "- Dec 4 (week 13): Lab report 5 due\n",
            "- Dec 4 (week 13): Abgabe auf Moodle\n",
            "- Dec 4 (week 13): Remise du rapport de laboratoire\n",
            "- Dec 4 (week 13): 提交实验报告\n",
            "- Sep 8 (week 1): Syllabus quiz due\n",
        ] {
            let exams = "Final exam period: December 11 to 22, 2026.\n";
            for text in [
                format!("{schedule}\n{point}"),
                format!("{point}\n{schedule}"),
            ] {
                let found = read(&format!("{exams}{text}"));
                assert_eq!(found, "09-09..12-02 exams 12-11..12-22", "{text}");
            }
        }
    }
}

/// A model gives the rows in its own order, without the marks before them: the text says where
/// they stand.
#[test]
fn a_models_order_of_the_rows_changes_nothing() {
    let weeks: Vec<i64> = (1..14).collect();
    for (list, side) in [
        (
            list(
                "2026-09-11",
                &[1, 5, 13],
                "Grelbin {n} due on Sorvex",
                FORMS[2],
            ),
            3,
        ),
        (list("2026-09-11", &weeks, "Grelbin {n}", FORMS[4]), 13),
    ] {
        let table = schedule("2026-09-09", FORMS[1]);
        let text = format!("DEMO101 Demo, Fall 2026\n{EXAMS}{list}\n{table}");
        let inputs = inputs(&[("outline", &text)], FALL);
        let answer = scan::scan(&inputs.sources);
        assert_eq!(answer.weeks.len(), 13 + side);
        for order in 0..3 {
            let mut answer = answer.clone();
            match order {
                0 => answer.weeks.reverse(),
                1 => answer.weeks.sort_by_key(|row| row.week),
                _ => answer.weeks.rotate_left(5),
            }
            for row in &mut answer.weeks {
                row.quote = row.quote.trim_start_matches("- ").to_string();
            }
            let found = inputs.propose(&answer, &inputs.sources, None).ok();
            assert_eq!(result(found), WEDNESDAYS, "{order} {text}");
        }
    }
}

/// A model may give a point without a day too: its number isn't a later week of the course.
#[test]
fn a_models_point_without_a_day_is_no_later_week() {
    let table = schedule("2026-09-09", FORMS[1]);
    let points = list("2026-09-11", &[1, 5, 9, 13], "Grelbin {n}", FORMS[2]);
    let last = "- Week 14: Grelbin 5";
    let text = format!("DEMO101 Demo, Fall 2026\n{EXAMS}{table}\n{points}{last}\n");
    let inputs = inputs(&[("outline", &text)], FALL);
    let mut answer = scan::scan(&inputs.sources);
    let mut row = answer.weeks.last().unwrap().clone();
    (row.week, row.starts_on, row.quote) = (14, None, last.to_string());
    answer.weeks.retain(|row| row.week != 14);
    answer.weeks.push(row);
    let found = result(inputs.propose(&answer, &inputs.sources, None).ok());
    assert_eq!(found, WEDNESDAYS);
}

/// Two readers that give the same rows: an odd one that stands apart isn't the schedule's for
/// that, though one of them has it.
#[test]
fn a_row_given_twice_counts_once() {
    let lines = schedule("2026-09-09", FORMS[0]);
    let odd = "And then\n\nWeek 13 (Dec 4): Coasts\n";
    let text = format!("DEMO101 Demo, Fall 2026\n{EXAMS}{lines}\n{odd}");
    let inputs = inputs(&[("outline", &text)], FALL);
    let mut answer = scan::scan(&inputs.sources);
    assert_eq!(answer.weeks.len(), 14);
    let once = result(inputs.propose(&answer, &inputs.sources, None).ok());
    assert_eq!(once, "09-09..? exams 12-09..12-22 LastClass");
    let rows = answer.weeks.clone();
    for given in [12, 13] {
        answer.weeks = [&rows[..], &rows[..given]].concat();
        let twice = result(inputs.propose(&answer, &inputs.sources, None).ok());
        assert_eq!(twice, once, "{given}");
    }
}

/// A table whose first or last column names work lists work, as the only table too.
#[test]
fn a_table_under_the_name_of_some_work_is_no_schedule() {
    let table = |heading: &str, line: &Line| {
        let rows = list("2026-09-11", &[1, 5, 9, 13], "{n}", ("", line));
        read(&format!("{EXAMS}{heading}\n{rows}"))
    };
    for work in [
        "Essay",
        "Essays",
        "Devoir",
        "Hausarbeit",
        "Rapport",
        "Exercice",
        "Série",
        "Laboratoire",
        "Compte rendu",
        "Bericht",
        "Laborbericht",
        "Portfolio",
        "论文",
        "实验报告",
        "项目",
    ] {
        assert_eq!(
            table(&format!("{work} | Week | Date"), &item_first),
            "nothing",
            "{work}"
        );
    }
    // Under a heading that isn't known it may be one: both ends are listed.
    for what in [
        "Component",
        "Item",
        "Poster",
        "Case study",
        "Projekt",
        "Grelbin",
    ] {
        let found = table(&format!("{what} | Week | Date"), &item_first);
        let is_open = found.contains("FirstClass") && found.contains("LastClass");
        assert!(is_open || found == "nothing", "{what} {found}");
    }
    let weeks: Vec<i64> = (1..14).collect();
    for what in [
        "Class", "Session", "Lecture", "Unit", "Module", "Topic", "Theme", "#", "Month", "Day",
    ] {
        let rows = list("2026-09-09", &weeks, "Rivers {n}", ("", &item_first));
        let found = read(&format!("{EXAMS}{what} | Week | Date\n{rows}"));
        assert_eq!(found, WEDNESDAYS, "{what}");
    }
    // Beside a dated schedule, its heading may say anything.
    let schedule = schedule("2026-09-09", FORMS[0]);
    for what in [
        "Component",
        "Item",
        "Quiz",
        "Requirement",
        "Name",
        "What",
        "Activity",
        "Sorvex",
    ] {
        let line = |week: i64, on: &str, what: &str| format!("{what} | 10% | {week} | {on}");
        let rows = list("2026-09-11", &[3, 6, 9, 13], "Grelbin {n}", ("", &line));
        let table = format!("{what} | Weight | Week | Date\n{rows}");
        for text in [
            format!("{schedule}\n{table}"),
            format!("{table}\n{schedule}"),
        ] {
            assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
        }
    }
}

/// The text gives the days of the week with a time, without saying of what: work on one of them may
/// be the last class. On another day it is none.
#[test]
fn work_on_a_weekday_with_a_time_leaves_the_end_open() {
    let once = rows(&ONCE, 13, ("Maps", "Harbours"), &in_words);
    for what in ["Final paper due", "Final projects"] {
        for (days, expected) in [
            (
                "Tues & Thurs 2:30-3:45 pm, Room 204",
                "? exams 12-09..12-22 LastClass",
            ),
            ("Tuesdays 2:30-5:30", "12-01 exams 12-09..12-22"),
            (
                "Office hours:\nThursdays 2-3 pm",
                "12-01 exams 12-09..12-22",
            ),
        ] {
            let text = format!("{EXAMS}{days}\n\n{once}Week 13 (Dec 3): {what}\n");
            assert_eq!(read(&text), format!("09-08..{expected}"), "{days} {what}");
        }
    }
}

/// The class also meets on a later day of the last week, which the schedule gives in no week or in
/// one: its last row may not be the last class.
#[test]
fn a_schedule_with_one_of_two_weekdays_leaves_the_end_open() {
    let once = rows(&ONCE, 13, ("Maps", "Harbours"), &in_words);
    let extra = once.replacen("Week 13", "Week 12 (Nov 26): Dams\nWeek 13", 1);
    let twice = rows(&TWICE, 13, ("Maps", "Harbours"), &in_words);
    let earlier = twice.replace("Week 13 (Dec 3): Harbours\n", "");
    assert!(extra.contains("Nov 26") && !earlier.contains("Dec 3"));
    for (days, schedule, expected) in [
        (
            "Lectures: Tuesdays and Thursdays, 10-12",
            &once,
            "? LastClass",
        ),
        ("Tues & Thurs 2:30-3:45 pm, Room 204", &once, "? LastClass"),
        (
            "Lectures: Tuesdays and Thursdays, 10-12",
            &extra,
            "? LastClass",
        ),
        ("Lectures: Mondays and Tuesdays, 10-12", &once, "12-01"),
        ("Lectures: Tuesdays and Thursdays, 10-12", &twice, "12-03"),
        // The schedule gives the Thursdays, so the last one would be there too.
        ("Lectures: Tuesdays and Thursdays, 10-12", &earlier, "12-01"),
    ] {
        let found = read(&format!("{EXAMS}{days}\n\n{schedule}"));
        let (last, code) = expected.split_once(' ').unwrap_or((expected, ""));
        let expected = format!("09-08..{last} exams 12-09..12-22 {code}");
        assert_eq!(found, expected.trim(), "{days}\n{schedule}");
    }
    // A quiz on a stated day of class is at the class.
    let quiz = format!("{once}Week 13 (Dec 3): Quiz 1\n");
    let text = format!("{EXAMS}Lectures: Tuesdays and Thursdays, 10-12\n\n{quiz}");
    assert_eq!(read(&text), "09-08..12-03 exams 12-09..12-22");
    // The Thursday after the last row is an exam day already.
    let text = format!(
        "Final exam period: December 3 to 16, 2026.\nLectures: Tuesdays and Thursdays, 10-12\n\n{once}"
    );
    assert_eq!(read(&text), "09-08..12-01 exams 12-03..12-16");
}

/// A row that calls off only the seminar or the tutorial gives the course no day off.
#[test]
fn a_part_called_off_is_no_day_off() {
    let once = rows(&ONCE, 13, ("Maps", "Harbours"), &in_words);
    let tutorials = rows(&ONCE, 13, ("Maps", "Harbours"), &|week, on, topic| {
        let tutorial = if week == 6 { "No meeting" } else { "-" };
        format!("{week}\t{on}\t{topic}\t{tutorial}")
    });
    let with = |topic: &str| once.replace("Rivers 5", topic);
    let table = |heading: &str| format!("Week\tDate\tTopic\t{heading}\n{tutorials}");
    for (text, expected) in [
        (with("Lecture as usual, no seminar"), 0),
        (with("No class"), 1),
        (table("Tutorial"), 0),
        (table("Notes"), 1),
    ] {
        let outline = format!("DEMO101 Demo, Fall 2026\n{EXAMS}\n{text}");
        let found = inputs(&[("outline", &outline)], FALL).scan(None).unwrap();
        assert_eq!(found.calendar.breaks.len(), expected, "{text}");
    }
}

/// A web table has one cell a line: work on another day of the last week leaves the end open where
/// the classes are on one day and the text doesn't name it.
#[test]
fn work_beside_the_last_class_of_a_web_table_is_asked_about() {
    let cells = |week: i64, on: &str, topic: &str| format!("{week}\n{on}\n{topic}");
    let heading = "Week\nDate\nTopic\n";
    let once = rows(&ONCE, 13, ("Maps", "Harbours"), &cells);
    let twice = rows(&TWICE, 13, ("Maps", "Harbours"), &cells);
    for what in ["Final paper due", "Final projects"] {
        let text = format!("TTh 10:00-11:15\n{EXAMS}{heading}{once}13\nDec 3\n{what}\n");
        assert_eq!(
            read(&text),
            "09-08..? exams 12-09..12-22 LastClass",
            "{what}"
        );
        let text = format!("{EXAMS}{heading}{once}13\nDec 3\n{what}\n");
        let open = "09-08..? exams 12-09..12-22 LastClass";
        assert_eq!(read(&text), open, "{what}");
        let text = format!("{EXAMS}{heading}{twice}13\nDec 4\n{what}\n");
        assert_eq!(read(&text), "09-08..12-03 exams 12-09..12-22", "{what}");
        let text = format!("Lectures: Tuesdays, 10-1\n{EXAMS}{heading}{once}13\nDec 4\n{what}\n");
        assert_eq!(read(&text), "09-08..12-01 exams 12-09..12-22", "{what}");
    }
}

/// A long line may end in the middle of the exam's day.
#[test]
fn a_day_that_the_lines_end_cuts_is_one() {
    let table = schedule("2026-09-09", FORMS[1]);
    let exam = "The final exam for this course takes place in the large hall of the main building";
    let whole = read(&format!("{table}\n{exam} on December 14, 2026.\n"));
    assert!(whole.contains("exam 12-14"), "{whole}");
    for cut in ["on December\n14, 2026", "on\nDecember 14, 2026"] {
        assert_eq!(read(&format!("{table}\n{exam} {cut}.\n")), whole, "{cut}");
    }
}
