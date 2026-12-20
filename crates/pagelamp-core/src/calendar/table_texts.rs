//! The tables of Word files, whose rows are a line each with a tab between two cells: the shapes of
//! a schedule, and the tables beside it, whose cells say nothing about the classes.

use super::close_texts::read;
use super::extraction::{CalendarExtraction, ClaimKind, ExtractedWeek, WeekKind};
use super::reading::tests::{FALL, inputs};
use super::scan;

const HEADING: &str = "Week\tDate\tTopic\tRoom\n";
const TOPICS: [&str; 12] = [
    "Clay",
    "Kilns",
    "Slips",
    "Throwing",
    "Glazes",
    "Firing",
    "Porcelain",
    "Stoneware",
    "Raku",
    "Glass",
    "Museums",
    "Review",
];

/// Writes a row of its week, its day and its topic.
type Row = fn(&str, &str, &str) -> String;

const TUESDAYS: [&str; 12] = [
    "Sept 8", "Sept 15", "Sept 22", "Sept 29", "Oct 6", "Oct 13", "Oct 20", "Nov 3", "Nov 10",
    "Nov 17", "Nov 24", "Dec 1",
];
const THURSDAYS: [&str; 12] = [
    "Sept 10", "Sept 17", "Sept 24", "Oct 1", "Oct 8", "Oct 15", "Oct 22", "Nov 5", "Nov 12",
    "Nov 19", "Nov 26", "Dec 3",
];
/// What such a schedule gives: no row says that its class is the last one.
const FOUND: &str = "09-08..? LastClass";

/// Twelve weeks, each as `row` writes its number, day and topic, and the week without classes.
fn schedule(row: impl Fn(usize, &str, &str) -> String) -> String {
    let weeks = TUESDAYS.iter().zip(TOPICS).enumerate();
    let rows = weeks.map(|(at, (day, topic))| {
        let off = match at {
            7 => "\tOct 27\tReading week \u{2013} no class\n",
            _ => "",
        };
        format!("{off}{}\n", row(at + 1, day, topic))
    });
    rows.collect()
}

fn plain(number: usize, day: &str, topic: &str) -> String {
    format!("{number}\t{day}\t{topic}\tDH 2060")
}

fn scanned(text: &str) -> CalendarExtraction {
    let text = format!("DEMO101 Demo, Fall 2026\n{text}");
    scan::scan(&inputs(&[("outline", &text)], FALL).sources)
}

/// The days off that the calendar has.
fn days_off(text: &str) -> String {
    let text = format!("DEMO101 Demo, Fall 2026\n{text}");
    let found = inputs(&[("outline", &text)], FALL).scan(None).unwrap();
    let spans = found.calendar.breaks.iter().map(|days| {
        let (from, to) = (days.span.start, days.span.end);
        format!("{}..{}", from.format("%m-%d"), to.format("%m-%d"))
    });
    spans.collect::<Vec<_>>().join(" ")
}

/// All twelve weeks, each with its own day, and the reading week.
fn assert_whole(text: &str) {
    assert_weeks(text);
    assert_eq!(read(text), FOUND, "{text}");
}

fn assert_weeks(text: &str) {
    let found = scanned(text);
    let weeks = found.weeks.iter();
    let weeks = weeks.filter(|week| week.kind == WeekKind::Teaching);
    let mut weeks: Vec<(i64, &str)> = weeks
        .filter(|week| !week.carried)
        .map(|week| (week.week, week.starts_on.as_deref().unwrap_or("-")))
        .collect();
    weeks.dedup();
    let days = [
        "09-08", "09-15", "09-22", "09-29", "10-06", "10-13", "10-20", "11-03", "11-10", "11-17",
        "11-24", "12-01",
    ];
    let expected: Vec<(i64, &str)> = (1..).zip(days).collect();
    assert_eq!(weeks, expected, "{text}");
    for week in &found.weeks {
        assert!(week.quote.chars().count() <= 300, "{}", week.quote);
        let goes_on = |rest: &str| rest.starts_with(char::is_alphanumeric);
        let after = text.split_once(&week.quote).map(|(_, rest)| rest);
        assert!(!after.is_some_and(goes_on), "{}", week.quote);
        // (A quote is a piece of the material.)
        assert!(text.contains(&week.quote), "{}", week.quote);
    }
}

#[test]
fn a_schedule_in_a_word_table_is_read_whole() {
    assert_whole(&format!("{HEADING}{}", schedule(plain)));
    // One cell for the whole week off.
    for week in [
        "Reading Week (October 26\u{2013}30): no classes",
        "\tReading week, October 26 to 30: no class.",
    ] {
        let rows = schedule(plain).replace("\tOct 27\tReading week \u{2013} no class", week);
        assert_whole(&format!("{HEADING}{rows}"));
    }
    // The week's second class has no number of its own.
    let two_days = |number: usize, day: &str, topic: &str| {
        let second = THURSDAYS[number - 1];
        format!("{number}\t{day}\t{topic}\n\t{second}\tStudio {number}")
    };
    assert_whole(&format!("Week\tDate\tTopic\n{}", schedule(two_days)));
    // A unit's name in a row of its own, also two such rows.
    for unit in ["Unit 1: Materials", "Unit 1: Materials\nFrom the pit"] {
        let units = |number: usize, day: &str, topic: &str| {
            let row = plain(number, day, topic);
            match number {
                1 | 5 | 9 => format!("{unit}\n{row}"),
                _ => row,
            }
        };
        assert_whole(&format!("{HEADING}{}", schedule(units)));
    }
    // The same between bars.
    let bars = |text: &str| {
        let rows = text.lines().map(|line| match line.contains('\t') {
            true => format!("| {} |\n", line.replace('\t', " | ")),
            false => format!("| {line} | | |\n"),
        });
        rows.collect::<String>()
    };
    assert_whole(&bars(&format!("Week\tDate\tTopic\n{}", schedule(two_days))));
}

/// What stands between the heading and the first week hides no table, wherever its columns are.
#[test]
fn rows_before_the_first_week_belong_to_the_table() {
    let orders: [(&str, Row); 3] = [
        ("Date\tWeek\tTopic", |week, day, topic| {
            format!("{day}\t{week}\t{topic}")
        }),
        ("Topic\tWeek\tDate", |week, day, topic| {
            format!("{topic}\t{week}\t{day}")
        }),
        ("Week\tDate\tTopic", |week, day, topic| {
            format!("{week}\t{day}\t{topic}")
        }),
    ];
    let bars = |text: &str| {
        let rows = text.lines();
        let rows = rows.map(|line| format!("| {} |\n", line.replace('\t', " | ")));
        rows.collect::<String>()
    };
    for (heading, row) in orders {
        let weeks = TUESDAYS.iter().zip(TOPICS).enumerate();
        let weeks = weeks.map(|(at, (day, topic))| {
            let off = match at {
                7 => row("", "Oct 27", "Reading week \u{2013} no class") + "\n",
                _ => String::new(),
            };
            format!("{off}{}\n", row(&(at + 1).to_string(), day, topic))
        });
        let weeks: String = weeks.collect();
        for before in [
            "Part I: Earth",
            "Part I: Earth\t\t",
            "Part I: Earth\nFrom the pit",
            &row("", "Sept 1", "Orientation"),
            &row("\u{2013}", "Sept 1", "Orientation"),
        ] {
            let table = format!("{heading}\n{before}\n{weeks}");
            for table in [bars(&table), table] {
                assert_weeks(&table);
                // (An orientation may be the first class.)
                let asked = match before.contains("Sept 1") {
                    true => " FirstClass?",
                    false => "",
                };
                assert_eq!(read(&table), format!("{FOUND}{asked}"), "{table}");
            }
        }
    }
    // Rows that say something else: no schedule of weeks.
    for table in [
        "Component\tWeek\tWeight\nParticipation\t\t10%\nQuiz 1\t4\t10%\nEssay\t8\t30%",
        "Work\tWeek\tDay\nLab kit\tany\tSept 4\nQuiz 1\t4\tSept 30\nEssay\t8\tOct 30",
    ] {
        assert!(scanned(table).weeks.is_empty(), "{table}");
    }
}

/// The border of a cell ends a statement, be it a tab or a bar: one day of a break without a number
/// stands for its week, wherever its name is.
#[test]
fn a_breaks_row_is_the_same_with_tabs_and_bars() {
    let orders: [(&str, Row); 3] = [
        ("Date\tWeek\tTopic", |week, day, topic| {
            format!("{day}\t{week}\t{topic}")
        }),
        ("Topic\tWeek\tDate", |week, day, topic| {
            format!("{topic}\t{week}\t{day}")
        }),
        ("Week\tDate\tTopic", |week, day, topic| {
            format!("{week}\t{day}\t{topic}")
        }),
    ];
    for (heading, row) in orders {
        let weeks = TUESDAYS.iter().zip(TOPICS).zip(1..);
        let weeks: Vec<String> = weeks
            .map(|((day, topic), week)| row(&week.to_string(), day, topic))
            .collect();
        for day in ["Oct 27", "10/27"] {
            for name in [
                "Reading week",
                "Mid-term break",
                "Fall break",
                "Herbstpause",
            ] {
                let mut rows = vec![
                    row("", day, name),
                    row("\u{2013}", day, name),
                    format!("{name}\t{day}"),
                    format!("{day}\t{name}"),
                ];
                if heading.starts_with("Week") {
                    rows.push(row(name, day, ""));
                }
                for off in rows {
                    let mut table = weeks.clone();
                    table.insert(7, off.clone());
                    let table = format!("{heading}\n{}", table.join("\n"));
                    for text in [table.replace('\t', " | "), table] {
                        assert_eq!(days_off(&text), "10-26..10-30", "{off:?} in {text}");
                        assert_eq!(read(&text), FOUND, "{off:?} in {text}");
                        let weeks = scanned(&text).weeks;
                        let off = weeks.iter().find(|week| week.kind == WeekKind::Break);
                        assert_eq!(off.unwrap().starts_on.as_deref(), Some("10-27"));
                    }
                }
            }
        }
    }
}

/// The first column is merged over the weeks of a part of the course: those rows begin with an
/// empty cell. And the part's name beside the reading week says nothing of the days off.
#[test]
fn a_column_merged_downwards_keeps_the_others_in_place() {
    let part = |heading: &str, number: usize| match number % 4 {
        1 => format!("{heading} {}", number / 4 + 1),
        _ => String::new(),
    };
    let exams = "Exam period: December 10 to 22, 2026.\n\n";
    for heading in ["Unit", "Month", "Theme"] {
        let off = |text: String, name: &str| {
            let old = "\tOct 27\tReading week \u{2013} no class";
            text.replace(old, &format!("{name}{old}"))
        };
        let first = schedule(|number, day, topic| {
            format!("{}\t{number}\t{day}\t{topic}", part(heading, number))
        });
        let before_day = schedule(|number, day, topic| {
            format!("{}\t{day}\t{number}\t{topic}", part(heading, number))
        });
        let before_day = before_day.replace("\tOct 27\tReading", "\tOct 27\t\tReading");
        for (columns, rows) in [
            ("Week\tDate\tTopic", off(first.clone(), "\t")),
            ("Week\tDate\tTopic", off(first, &format!("{heading} 9\t"))),
            ("Date\tWeek\tTopic", before_day),
        ] {
            let table = format!("{heading}\t{columns}\n{rows}");
            let bars = table.lines().map(|line| line.replace('\t', " | "));
            let bars: Vec<String> = bars.map(|line| format!("| {line} |")).collect();
            for text in [table, bars.join("\n")] {
                assert_whole(&text);
                // (The last row runs to the exams.)
                let found = read(&format!("{exams}{text}"));
                assert!(found.starts_with("09-08..12-01"), "{text} {found}");
                assert!(!found.contains("DaysOff"), "{text} {found}");
            }
        }
    }
}

/// A row that Word writes without its last cells ends with what is due: that is no class, and a
/// day off only where the row says so.
#[test]
fn a_deadline_in_the_column_of_dates_is_no_class() {
    let exams = "Exam period: December 10 to 22, 2026.\n\n";
    let schedule = schedule(|number, day, topic| format!("{number}\t{topic}\t{day}"));
    let schedule = schedule.replace(
        "\tOct 27\tReading week \u{2013} no class",
        "\tReading week \u{2013} no class\tOct 27",
    );
    let table = format!("{exams}Week\tTopic\tDate\n{schedule}");
    assert!(read(&table).starts_with("09-08..12-01"), "{}", read(&table));
    for last in [
        "13\tWrap-up\tFinal paper due Dec 8",
        "13\tNo lecture\tEssay 2 due Dec 8",
    ] {
        for text in [
            format!("{table}{last}"),
            format!("{table}{last}").replace('\t', " | "),
        ] {
            let weeks = scanned(&text).weeks;
            let on_the_day = |week: &&ExtractedWeek| week.starts_on.as_deref() == Some("12-08");
            assert_eq!(weeks.iter().find(on_the_day), None, "{last}");
            assert_eq!(days_off(&text), "10-26..10-30", "{last}");
            assert!(
                !read(&text).starts_with("09-08..12-08"),
                "{last} {}",
                read(&text)
            );
        }
    }
}

/// Another heading ends the one before it, without a blank line too. (A unit's row has one cell,
/// and ends nothing.)
#[test]
fn another_heading_ends_the_schedule() {
    let schedule = format!("{HEADING}{}", schedule(plain));
    let weeks = |text: &str| {
        let weeks = scanned(text).weeks.into_iter();
        weeks.filter(|week| week.kind == WeekKind::Teaching).count()
    };
    for labs in [
        "Lab\tHeld on\tTopic\n1\tSept 11\tTools\n13\tDec 8\tClean-up",
        "Group\tMeets on\tRoom\n13\tDec 8\tDH 2",
    ] {
        for border in ["\t", " | "] {
            let text = format!("{schedule}{labs}\n").replace('\t', border);
            assert_eq!(weeks(&text), 12, "{text}");
            assert_eq!(read(&text), FOUND, "{text}");
        }
    }
    // The rows that go on below another heading of weeks are the schedule's.
    let (first, second) = schedule.split_at(schedule.find("8\tNov 3").unwrap());
    assert_whole(&format!("{first}{HEADING}{second}"));
}

/// The last week's second class stands behind more words than a quote has.
#[test]
fn a_second_day_behind_long_readings_keeps_the_last_class_open() {
    let exams = "Exam period: December 10 to 22, 2026.\n\n";
    let readings = "A. Example, An invented introduction to studio practice, pages 10 to 24; ";
    for count in [1, 6] {
        let readings = readings.repeat(count);
        let readings = readings.trim_end();
        let row = |number: usize, day: &str, topic: &str| {
            let second = THURSDAYS[number - 1];
            format!("{number}\t{day}\t{topic}. {readings}\t{second}")
        };
        let rows = format!("Week\tTuesday\tReadings\tThursday\n{}", schedule(row));
        let found = read(&format!("{exams}{rows}"));
        assert!(found.starts_with("09-08..? "), "{count} {found}");
        assert!(found.contains("LastClass"), "{count} {found}");
        // With one day, the row is the last class.
        let one = |number: usize, day: &str, topic: &str| {
            format!("{number}\t{day}\t{topic}. {readings}\tDH 2060")
        };
        let rows = format!("Week\tTuesday\tReadings\tRoom\n{}", schedule(one));
        let found = read(&format!("{exams}{rows}"));
        assert!(found.starts_with("09-08..12-01"), "{count} {found}");
    }
}

/// A blank line ends a table, and its columns with it: rows below it that name their week are read
/// by themselves.
#[test]
fn rows_that_name_their_week_need_no_heading() {
    let named = schedule(|number, day, topic| format!("Week {number}\t{topic}\t{day}"));
    let named = named.replace(
        "\tOct 27\tReading week \u{2013} no class",
        "Oct 27\tReading week \u{2013} no class",
    );
    let grades = "Assessment\tDue\tWeek\nQuiz 1\tSept 24\t3\nEssay 1\tOct 23\t7\n";
    let weeks = "Week\tDue\tWeight\n3\tSept 24\t5%\n7\tOct 23\t20%\n";
    for above in [grades, weeks] {
        let text = format!("{above}\n{named}");
        let days = scanned(&text).weeks;
        let days = days.iter().filter(|week| week.quote.starts_with("Week "));
        let days: Vec<_> = days.map(|week| week.starts_on.is_some()).collect();
        assert_eq!(days, [true; 12], "{text}");
    }
}

/// What is due stands before the day of class, right after the week's number.
#[test]
fn a_column_of_work_dates_no_class_wherever_it_is() {
    let due = [
        "Sept 4", "Sept 11", "Sept 18", "Sept 25", "Oct 2", "Oct 9", "Oct 16", "Oct 30", "Nov 6",
        "Nov 13", "Nov 20", "Nov 27",
    ];
    let row = |number: usize, day: &str, topic: &str| {
        format!("{number}\t{}\t{day}\t{topic}", due[number - 1])
    };
    let rows = schedule(row).replace("\tOct 27\t", "\t\tOct 27\t");
    for heading in ["Due", "Essays due", "Assignment"] {
        let table = format!("Week\t{heading}\tDate\tTopic\n{rows}");
        assert_whole(&table);
        assert_whole(&table.replace('\t', " | "));
    }
    let undated = schedule(|number, _, topic| format!("{number}\t{}\t{topic}", due[number - 1]));
    let undated = scanned(&format!("Week\tDue\tTopic\n{undated}")).weeks;
    let teaching = |week: &&ExtractedWeek| week.kind == WeekKind::Teaching;
    let mut days = undated.iter().filter(teaching).map(|week| &week.starts_on);
    assert!(days.all(Option::is_none), "{undated:?}");
}

/// The days of a table of deadlines say when its weeks are: those above the schedule are the same
/// weeks, and no half of a year before it.
#[test]
fn deadlines_for_every_week_are_no_half_of_a_year() {
    let due = |day_at: usize| {
        let days = [
            "Sept 11", "Sept 18", "Sept 25", "Oct 2", "Oct 9", "Oct 16", "Oct 23",
        ];
        let days = days
            .into_iter()
            .chain(["Nov 6", "Nov 13", "Nov 20", "Nov 27", "Dec 4"]);
        let rows = days
            .zip(TOPICS)
            .zip(1..)
            .map(|((day, topic), week)| match day_at {
                1 => format!("{week}\t{day}\t{topic}\n"),
                _ => format!("{week}\t{topic}\t{day}\n"),
            });
        rows.collect::<String>()
    };
    let schedule = format!("{HEADING}{}", schedule(plain));
    for table in [
        format!("Week\tTopic\tDue\n{}", due(2)),
        format!("Week\tDue\tTopic\n{}", due(1)),
        format!("Week\tEssay\tDeadline\n{}", due(2)),
    ] {
        for text in [
            format!("{table}\n{schedule}"),
            format!("{schedule}\n{table}"),
        ] {
            assert_eq!(read(&text), FOUND, "{text}");
            assert_eq!(read(&text.replace('\t', " | ")), FOUND, "{text}");
        }
    }
}

/// What a table of work has after the last week is no class, unless it says so.
#[test]
fn work_after_the_last_week_is_no_class() {
    let exams = "Final exam period: December 10 to 21, 2026.\n";
    let schedule = format!("{exams}{HEADING}{}", schedule(plain));
    let with = |heading: &str, what: &str| {
        let rows = format!("Essay 1\t6\tOct 13\t20%\n{what}\t13\tDec 8\t20%");
        read(&format!(
            "{schedule}\n{heading}\tWeek\tDate\tWeight\n{rows}\n"
        ))
    };
    assert_eq!(read(&schedule), "09-08..12-01 exams 12-10..12-21");
    for heading in ["Component", "Assessment", "Task"] {
        for what in ["Portfolio", "Portfolio review", "Final project", "Poster"] {
            assert_eq!(with(heading, what), read(&schedule), "{heading} {what}");
        }
    }
    assert_eq!(
        with("Activity", "Final lecture"),
        "09-08..12-08 exams 12-10..12-21"
    );
    for what in ["Lecture 13", "Guest lecture"] {
        let found = with("Activity", what);
        assert_eq!(found, "09-08..? exams 12-10..12-21 LastClass", "{what}");
    }
}

/// The unit stands in the first row of its weeks, and the columns after it stay where they are.
#[test]
fn a_column_that_is_merged_downwards_moves_no_day() {
    let due = [
        "Sept 4", "Sept 11", "Sept 18", "Sept 25", "Oct 2", "Oct 9", "Oct 16", "Oct 30", "Nov 6",
        "Nov 13", "Nov 20", "Nov 27",
    ];
    let row = |number: usize, day: &str, topic: &str| {
        let unit = match number % 3 {
            1 => format!("Unit {}", number / 3 + 1),
            _ => String::new(),
        };
        format!("{unit}\t{number}\t{}\t{day}\t{topic}", due[number - 1])
    };
    let rows = schedule(row).replace("\tOct 27\t", "\t\t\tOct 27\t");
    let table = format!("Unit\tWeek\tDue\tDate\tTopic\n{rows}");
    assert_whole(&table);
    assert_whole(&table.replace('\t', " | "));
    // The day of the last class is the one in its column.
    let table = table.replace("Review", "Last class");
    for text in [table.replace('\t', " | "), table] {
        assert_eq!(read(&text), "09-08..12-01", "{text}");
    }
}

/// What is due is no class. But where nothing else gives a day, the deadlines number the weeks, and
/// the first and the last class are asked about.
#[test]
fn deadlines_date_the_weeks_where_nothing_else_does() {
    let due: Vec<String> = TUESDAYS
        .iter()
        .map(|day| {
            // The Friday of the week: "Sept 8" and "Sept 11".
            let (month, day) = day.split_once(' ').unwrap();
            let friday = day.parse::<u32>().unwrap() + 3;
            match (month, friday) {
                ("Sept", 31..) => format!("Oct {}", friday - 30),
                ("Oct", 32..) => format!("Nov {}", friday - 31),
                ("Nov", 31..) => format!("Dec {}", friday - 30),
                _ => format!("{month} {friday}"),
            }
        })
        .collect();
    let table = |heading: &str| {
        let rows = due.iter().zip(TOPICS).zip(1..);
        let rows = rows.map(|((day, topic), week)| format!("{week}\t{day}\t{topic}\n"));
        format!("Week\t{heading}\tTopic\n{}", rows.collect::<String>())
    };
    let undated = TOPICS.iter().zip(1..);
    let undated = undated.map(|(topic, week)| format!("{week}\t{topic}\tChapter {week}\n"));
    let undated = format!("Week\tTopic\tReadings\n{}", undated.collect::<String>());
    let dated = format!("{HEADING}{}", schedule(plain));
    let both = |text: &str| [text.to_string(), text.replace('\t', " | ")];
    for heading in ["Due", "Assignment", "Abgabe"] {
        let table = table(heading);
        let off = "Reading week: October 26 to 30, 2026 (no classes).\n\n";
        for said in [
            off.to_string(),
            format!("Lectures: Tuesdays, 2-4 pm.\n\n{off}"),
        ] {
            for text in [
                table.clone(),
                format!("{table}\n{undated}"),
                format!("{undated}\n{table}"),
            ] {
                for text in both(&format!("{said}{text}")) {
                    let found = read(&text);
                    assert_eq!(found, "09-11..? FirstClass LastClass", "{text}");
                }
            }
        }
        // The class has a day of its own.
        for text in [format!("{table}\n{dated}"), format!("{dated}\n{table}")] {
            for text in both(&text) {
                assert_eq!(read(&text), read(&dated), "{text}");
            }
        }
        // ... or the text says when it begins: no deadline stands beside that day.
        let stated = "First class: September 8, 2026. Last class: December 1, 2026.\n\n";
        for text in both(&format!("{stated}{table}")) {
            assert_eq!(read(&text), read(&format!("{stated}{undated}")), "{text}");
        }
    }
}

/// Lines below the schedule that begin with numbers: the schedule is over where another text
/// begins.
#[test]
fn numbered_lines_below_the_schedule_are_not_its_weeks() {
    let groups = "1\tSept 17\tAnna\n2\tSept 24\tBen\n3\tOct 1\tCem\n14\tOct 8\tDana";
    let points = "Grading\n10 points for the quiz on Oct 14\n11 points for the essay on Oct 21";
    let schedule = format!("{HEADING}{}", schedule(plain));
    for border in ["\t", " | ", "   "] {
        let schedule = schedule.replace('\t', border);
        let groups = groups.replace('\t', border);
        for below in [
            format!("\nPresentations\n{groups}"),
            format!("\nPresentations\n\n{groups}"),
            points.to_string(),
            format!("{points}\n\n{groups}"),
        ] {
            let text = format!("{schedule}{below}\n");
            let weeks = |text: &str| scanned(text).weeks.len();
            assert_eq!(weeks(&text), weeks(&schedule), "{text}");
        }
    }
}

/// A long list of readings in a row: the quote has its first words.
#[test]
fn a_long_row_of_a_schedule_is_read_and_quoted_in_part() {
    let readings = "A. Example, An invented introduction to studio practice, pages 10 to 24; "
        .repeat(6)
        .trim_end()
        .to_string();
    let long =
        |number: usize, day: &str, topic: &str| format!("{number}\t{day}\t{topic}\t{readings}");
    let text = format!("Week\tDate\tTopic\tReadings\n{}", schedule(long));
    assert_whole(&text);
    // What calls the class off can stand after the quote.
    let off = text.replace("\tRaku\t", "\tRaku\tNo class. ");
    assert_eq!(scanned(&off).weeks.len(), scanned(&text).weeks.len());
}

/// Word leaves out the empty cells at a row's end: what is due in a week is in its own column
/// all the same, and no day of class.
#[test]
fn a_row_without_its_last_cells_keeps_its_columns() {
    let heading = "Week\tTopic\tDue\tRoom\n";
    let rows = |full: bool| {
        let weeks = TOPICS.iter().enumerate().map(|(at, topic)| match at {
            2 => format!("3\t{topic}\tSept 27{}\n", if full { "\tDH 1" } else { "" }),
            9 => format!("10\t{topic}\tNov 22{}\n", if full { "\tDH 1" } else { "" }),
            _ => format!("{}\t{topic}\n", at + 1),
        });
        format!(
            "First class: September 8, 2026.\n\n{heading}{}",
            weeks.collect::<String>()
        )
    };
    assert_eq!(read(&rows(false)), read(&rows(true)));
    let dated = scanned(&rows(false)).weeks;
    assert!(dated.iter().all(|week| week.starts_on.is_none()));
    // The day of class stands behind the day that something is due.
    let due = |topic: &str| match topic {
        "Clay" => "Sept 14",
        "Raku" => "Nov 20",
        _ => "",
    };
    let rows = schedule(|number, day, topic| format!("{number}\t{topic}\t{}\t{day}", due(topic)));
    let rows = rows.replace(
        "\tOct 27\tReading week \u{2013} no class",
        "\tReading week \u{2013} no class\t\tOct 27",
    );
    assert_whole(&format!("Week\tTopic\tSubmit by\tDate\tRoom\n{rows}"));
    // Between wide gaps no one can say which cell is missing.
    let gaps = scanned("Week   Topic   Due   Date\n1   Clay   Sept 8\n2   Kilns   Sept 15");
    let days = gaps.weeks.iter().map(|week| week.starts_on.as_deref());
    assert_eq!(days.collect::<Vec<_>>(), [Some("09-08"), Some("09-15")]);
}

/// "22 Oct" begins with a day, not with the number of a week.
#[test]
fn a_day_before_its_month_is_no_weeks_number() {
    let day_first = |day: &str| {
        let (month, day) = day.split_once(' ').unwrap();
        format!("{day} {month}")
    };
    let rows = |row: &dyn Fn(&str, &str) -> String| {
        let rows = schedule(|_, day, topic| row(day, topic));
        rows.replace("\tOct 27\tReading week", &row("Oct 27", "Reading week"))
    };
    let table = |rows: String| format!("First class: September 8, 2026.\n\nDate\tTopic\n{rows}");
    let found = table(rows(&|day, topic| format!("{}\t{topic}", day_first(day))));
    let expected = table(rows(&|day, topic| format!("{day}\t{topic}")));
    assert_eq!(read(&found), read(&expected));
    let weeks = scanned(&found).weeks;
    let teaching = |week: &&ExtractedWeek| week.kind == WeekKind::Teaching;
    assert_eq!(weeks.iter().filter(teaching).count(), 0, "{weeks:?}");
}

/// Tables of work, grades and dates below (or above) the schedule.
#[test]
fn the_cells_of_another_table_date_no_class() {
    for (table, found) in [
        // "December" and "30%" are two cells.
        (
            "Assessment\tDate\tWeight\nEssay\tNovember\t25%\nFinal exam\tDecember\t30%",
            FOUND,
        ),
        (
            "Assessment\tWeight (%)\tDate\nEssay\t25\tNovember\nFinal exam\t30\tDecember",
            FOUND,
        ),
        (
            "Assessment\tWeight\tMonth\tRoom\nFinal exam\t35%\tDecember\t18 DH",
            FOUND,
        ),
        // Work that is named after a class, or dated by one.
        (
            "Assessment\tWeight\tWhen\tDate\nFinal paper\t35%\tone week after the last class\tDec 8",
            FOUND,
        ),
        (
            "Task\tWhen\tWeight\tDate\nSafety survey\tafter the first class\t2%\tSept 18",
            FOUND,
        ),
        // ... or after the reading week.
        (
            "Assessment\tWeight\tDate\nReading week reflection\t5%\tNov 6\nPortfolio\t20%\tDec 4",
            FOUND,
        ),
        (
            "Assessment\tWeight\tDate\nReading week journal\t5%\tNov 20\nPortfolio\t20%\tDec 4",
            FOUND,
        ),
        (
            "Assessment\tWeight\tDate\nDraft, before reading week\t5%\tOct 23\nFinal version, after reading week\t15%\tNov 6",
            FOUND,
        ),
        // (A "first lecture" with another day than the first row's is a question.)
        (
            "Assessment\tWeight\tDate\nFirst lecture quiz\t2%\tSept 22\nPortfolio\t20%\tDec 4",
            "09-08..? FirstClass LastClass",
        ),
        (
            "Assessment\tWeight\tDate\nLast class test\t2%\tNov 24\nPortfolio\t20%\tDec 4",
            FOUND,
        ),
        // "Every week" and "10%".
        (
            "Component\tWeight\tDate\nOne post every week\t10%\tfrom Sept 14\nEssay 1\t20%\tOct 13",
            FOUND,
        ),
        // The review sheet's day isn't the exam's.
        (
            "Assessment\tWeight\tDate\nReview sheet for the final exam\t5%\tNov 24\nFinal exam\t40%\tTo be announced",
            FOUND,
        ),
        (
            "Component\tWeight\tNotes\nFinal exam\t0%\tNo final exam in this course\nQuizzes\t40%\tin class, Oct 13 and Nov 10",
            FOUND,
        ),
        // A table of its own below the schedule isn't read with the schedule's columns.
        (
            "Lab\tHeld on\tTopic\n1\tSept 17\tCones\n2\tSept 24\tAsh\n3\tOct 1\tSalt\n4\tOct 8\tSmoke",
            FOUND,
        ),
        (
            "#\tDate\tLab\n1\tSept 17\tCones\n2\tSept 24\tAsh\n3\tOct 1\tSalt\n4\tOct 8\tSmoke",
            FOUND,
        ),
        (
            "Group\tPresentation\tDate\n1\tRaku\tNov 10\n2\tGlass\tNov 17\n3\tMuseums\tNov 24",
            FOUND,
        ),
        // What such a table does say about the classes is found.
        (
            "Assessment\tWeight\tDate\nEssay 1\t25%\tOct 13\nFinal exam\t40%\tDec 14",
            "09-08..? exam 12-14 LastClass",
        ),
        (
            "Event\tDate\nFirst class\tSept 8\nReading week\tOct 26\u{2013}30\nLast class\tDec 1\nExam period\tDec 9\u{2013}22",
            "09-08..12-01 exams 12-09..12-22",
        ),
        (
            "Component\tWeek\tDate\tWeight\nPortfolio review\t13\tDec 8\t20%\nFinal exams\t\u{2013}\tDec 10\u{2013}21\t35%",
            "09-08..12-01 exams 12-10..12-21",
        ),
    ] {
        let schedule = format!("{HEADING}{}", schedule(plain));
        assert_eq!(
            read(&format!("{schedule}\n{table}\n")),
            found,
            "below: {table}"
        );
        assert_eq!(
            read(&format!("{table}\n\n{schedule}")),
            found,
            "above: {table}"
        );
    }
}

/// "Before the first class" in a cell of its own dates the work in that row. In a sentence, the day
/// behind it is the class's.
#[test]
fn a_cell_that_names_a_class_gives_it_no_day() {
    let firsts = |text: &str| {
        let claims = scanned(text).claims;
        let firsts = claims.iter().filter(|c| c.kind == ClaimKind::FirstClass);
        firsts.count()
    };
    for text in [
        "Buy an apron before the first class, September 8, 2026.",
        "Buy an apron before the first class (September 8, 2026).",
    ] {
        assert_eq!(firsts(text), 1, "{text}");
    }
    for row in [
        "Apron\tbefore the first class (9 am)\tSept 8, 2026",
        "Apron\tbefore the first class\tSept 8, 2026",
        "| Apron | before the first class | Sept 8, 2026 |",
    ] {
        assert_eq!(firsts(row), 0, "{row}");
    }
}

/// "Reading week" and "Essay" are two cells: the week off is one of the days to choose from, as
/// between bars.
#[test]
fn work_beside_a_week_off_does_not_hide_it() {
    let row = |number: usize, day: &str, topic: &str| match number {
        10 => "\tNov 9 to 13\tReading week\tEssay\tOnline".to_string(),
        _ => format!("{number}\t{day}\t{topic}\tNone\tDH 2060"),
    };
    let rows = schedule(row).replace(
        "\tOct 27\tReading week \u{2013} no class",
        "\tOct 26 to 30\tFall break \u{2013} no class\tNone",
    );
    let text = format!("Week\tDate\tTopic\tAssignment\tRoom\n{rows}");
    let found = read(&text);
    assert!(found.contains("BreakSpan?"), "{found}");
    assert_eq!(read(&text.replace('\t', " | ")), found);
}

/// A few numbered rows without a day, above the schedule, are no first half of a year.
#[test]
fn work_above_the_schedule_starts_no_second_half() {
    let schedule = format!("{HEADING}{}", schedule(plain));
    for table in [
        "Week\tAssessment\tDue\n3\tQuiz 1\tSept 24\n7\tEssay 1\tOct 23\n12\tPortfolio\tDec 4",
        "Week\tAssessment\tWeight\n3\tQuiz 1\t5%\n7\tEssay 1\t20%\n9\tQuiz 2\t5%\n12\tPortfolio\t20%",
        "Week\tTopic\tDue\n5\tGlazes\tEssay 1\n12\tReview\tPortfolio",
    ] {
        assert_eq!(read(&format!("{table}\n\n{schedule}")), FOUND, "{table}");
    }
}

/// The cells beside the final exam's name say nothing of its day.
#[test]
fn the_final_exams_day_stands_in_another_cell() {
    let schedule = format!("{HEADING}{}", schedule(plain));
    for row in [
        "Final exam\tReview of all weeks\tDec 14",
        "Final exam\tRegistration in October\tDec 14",
        "Review\tFinal exam\tDec 14",
        "No\tFinal exam\tDec 14",
    ] {
        let found = read(&format!("{schedule}\nName\tAbout\tDate\n{row}\n"));
        assert!(found.contains(" exam 12-14"), "{row} {found}");
    }
    // The cell right beside the name says that the day is another one's.
    for row in [
        "Final exam\tDeferred sitting\tDec 18",
        "Final exam\tReview session\tDec 11",
        "Final exam\tRegistration deadline\tNov 20",
        "Review session\tFinal exam\tDec 11",
        "Examen final\tSession diff\u{e9}r\u{e9}e\tDec 18",
    ] {
        for row in [row.to_string(), row.replace('\t', " | ")] {
            let found = read(&format!("{schedule}\n{row}\n"));
            assert!(!found.contains(" exam "), "{row} {found}");
        }
    }
    for weight in ["40%", "40 marks", "3 hours", "in the gym"] {
        let found = read(&format!("{schedule}\nFinal exam\t{weight}\tDec 18\n"));
        assert!(found.contains(" exam 12-18"), "{weight} {found}");
    }
}

/// "Week | Tutorial | Date" is the schedule only where there is no other one, and then the ends
/// are asked about: it may be what stands beside the classes.
#[test]
fn a_table_of_tutorials_steps_back() {
    let days = ["Sept 11", "Sept 18", "Sept 25", "Oct 2", "Oct 9"];
    let rows = |heading: &str| {
        let rows = days.iter().zip(TOPICS).zip(1..);
        let rows = rows.map(|((day, what), week)| format!("{week}\t{what}\t{day}\n"));
        format!("{heading}\n{}", rows.collect::<String>())
    };
    // The schedule has its days in the topics, or none.
    let in_topics =
        |number: usize, day: &str, topic: &str| format!("Week {number}: {topic} ({day})");
    let in_topics = schedule(in_topics);
    let without = schedule(|number, _, topic| format!("{number}\t{topic}\tChapter {number}"));
    let without = format!(
        "Week\tTopic\tReadings\n{}",
        without.replace("\tOct 27\t", "\t")
    );
    let groups = "Group\tWeek\tRoom\nRed\t2\tDH 1\nBlue\t4\tDH 2\nGreen\t6\tDH 1\nGrey\t8\tDH 2\n\
        Black\t10\tDH 1\nWhite\t12\tDH 2\n";
    let stated = "First class: September 8, 2026. Last class: December 1, 2026.";
    let stated = format!("{stated}\n\n{without}");
    for work in ["Tutorial", "Lab", "Assessment", "Assignment", "Quiz"] {
        let table = rows(&format!("Week\t{work}\tDate"));
        for schedule in [&in_topics, &stated] {
            for text in [
                format!("{schedule}\n{table}"),
                format!("{table}\n{schedule}"),
            ] {
                assert_eq!(read(&text), read(schedule), "{text}");
            }
        }
        // It stays where nothing else gives a day.
        for text in [format!("{without}\n{table}"), format!("{table}\n{without}")] {
            let found = read(&text);
            assert!(
                found.starts_with("09-11..? FirstClass LastClass"),
                "{found}"
            );
        }
        // Beside another table that is no schedule, it stays.
        for table in [
            table.clone(),
            format!("{table}\n{}", rows("Week\tLab\tDate")),
            format!("{table}\n{groups}"),
        ] {
            let alone = read(&table);
            assert!(
                alone.starts_with("09-11..? FirstClass LastClass"),
                "{table} {alone}"
            );
        }
    }
    // A few numbered weeks are no other schedule, with or without days.
    let table = rows("Week\tTutorial\tDate");
    for schedule in [&without, &in_topics] {
        let few = schedule.lines().take(4).collect::<Vec<_>>().join("\n");
        assert_eq!(read(&format!("{table}\n{few}\n")), read(&table), "{few}");
        assert_eq!(read(&format!("{few}\n\n{table}")), read(&table), "{few}");
    }
    // What the rows are about says that they are classes.
    for heading in [
        "Week\tTopic\tDate",
        "Week\tSession\tDate",
        "Week\tKiln\tDate",
    ] {
        let alone = read(&rows(heading));
        assert!(alone.starts_with("09-11..? LastClass"), "{heading} {alone}");
        // ... and they don't step back.
        let both = read(&format!("{}\n{without}", rows(heading)));
        assert!(both.starts_with("09-11..?"), "{heading} {both}");
    }
}

/// The day for every course comes before the course's own first class, which is offered with a
/// question. A first class in words goes on being the course's.
#[test]
fn the_schedules_first_row_goes_before_the_first_day_for_every_course() {
    let schedule = format!("{HEADING}{}", schedule(plain));
    for school in [
        "University date\tDay\nFirst day of classes\tSept 3",
        "First day of classes: September 3, 2026.",
        "September 3, 2026: First day of classes.",
        "3 septembre 2026 : Rentr\u{e9}e des cours.",
    ] {
        for text in [
            format!("{school}\n\n{schedule}"),
            format!("{schedule}\n{school}\n"),
        ] {
            let found = read(&text);
            assert!(found.starts_with("09-08..? "), "{text}{found}");
            // The student is asked about the two days.
            assert!(found.contains("FirstClass?"), "{text}{found}");
        }
    }
    // The first class of the second half says nothing about the first one.
    let year = "First day of classes: September 3, 2026.\nThe winter term's first class is on \
        January 5, 2027, and the last class on April 6, 2027.\n";
    let text = format!("DEMO101 Demo, 2026-2027\n{year}\n{schedule}");
    let found = inputs(&[("outline", &text)], FALL).scan(None).unwrap();
    let halves = found.calendar.segments.iter();
    let firsts: Vec<String> = halves.map(|half| half.first_class.to_string()).collect();
    assert_eq!(firsts, ["2026-09-08", "2027-01-05"]);
    let own = read(&format!(
        "Our first class is on September 3, 2026.\n\n{schedule}"
    ));
    assert!(own.starts_with("09-03"), "{own}");
    // Without such a row, or with one much later, the stated day stands.
    assert!(read("First day of classes: September 3, 2026.").starts_with("09-03"));
    let late = schedule.lines().skip(4).collect::<Vec<_>>().join("\n");
    let late = read(&format!(
        "First day of classes: September 3, 2026.\n\n{late}"
    ));
    assert!(late.starts_with("09-03"), "{late}");
    for (later, first) in [(1, "09-15"), (2, "09-03"), (3, "09-03")] {
        let rows = TUESDAYS[later..].iter().zip(TOPICS).zip(1..);
        let rows = rows.map(|((day, topic), week)| plain(week, day, topic) + "\n");
        let rows: String = rows.collect();
        let found = read(&format!(
            "First day of classes: September 3, 2026.\n\n{HEADING}{rows}"
        ));
        assert!(found.starts_with(first), "{later} {found}");
    }
}
