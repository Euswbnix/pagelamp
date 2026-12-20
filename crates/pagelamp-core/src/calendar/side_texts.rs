//! Outlines where something beside the schedule may still have the first or the last class: a list
//! that was set aside, a row or a line of its own, a table's last part. Either the schedule is told
//! whole, or the end is asked about.

use super::close_texts::{EXAMS, read};
use super::list_texts::{FORMS, WEDNESDAYS, list, schedule};
use super::proof::NotShownCode;
use super::reading::tests::{FALL, inputs};

/// The `weeks` of a schedule from `first` on, with the heading of its form.
fn part(first: &str, weeks: std::ops::RangeInclusive<usize>, form: usize) -> String {
    let heading = FORMS[form].0;
    let all = schedule(first, FORMS[form]);
    let rows = all[heading.len()..].lines();
    let rows = rows.skip(weeks.start() - 1).take(weeks.count());
    heading.to_string() + &rows.map(|row| format!("{row}\n")).collect::<String>()
}

/// Every Friday beside Wednesdays, each with a topic of its own.
fn fridays(form: usize) -> String {
    schedule("2026-09-11", FORMS[form]).replace("and", "or")
}

fn fridays_called(name: &str) -> String {
    fridays(1).replace("Topic", name)
}

/// A table with the topics of other weeks.
fn other_topics(table: &str) -> String {
    let rows: Vec<_> = table.lines().filter_map(|l| l.rsplit_once(" | ")).collect();
    let topics = rows[1..].iter().cycle().skip(5);
    let others = rows[1..].iter().zip(topics);
    let others = others.map(|((start, _), (_, topic))| format!("{start} | {topic}\n"));
    format!(
        "{} | {}\n{}",
        rows[0].0,
        rows[0].1,
        others.collect::<String>()
    )
}

const ALL: [i64; 13] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];

/// The last or the first class in a form of its own was set aside for its look, and nobody looked at
/// its day again.
#[test]
fn a_row_in_another_form_at_an_end_is_asked_about() {
    for (form, other) in [
        (0, 1),
        (0, 2),
        (0, 4),
        (1, 0),
        (1, 2),
        (1, 3),
        (1, 4),
        (2, 1),
    ] {
        let (rest, last) = (
            part("2026-09-09", 1..=12, form),
            part("2026-09-09", 13..=13, other),
        );
        let found = read(&format!("{EXAMS}{rest}\nAt the end\n{last}"));
        // (A plain line whose number goes on from the table's is the schedule's own.)
        let is_whole = other == 0 && found == WEDNESDAYS;
        assert!(
            is_whole || found.contains("LastClass"),
            "{rest}{last}{found}"
        );
        let (first, rest) = (
            part("2026-09-09", 1..=1, other),
            part("2026-09-09", 2..=13, form),
        );
        let found = read(&format!("{EXAMS}{first}\n{rest}"));
        let is_whole = other == 0 && found == WEDNESDAYS;
        assert!(
            is_whole || found.contains("FirstClass") || found == "nothing",
            "{first}{rest}{found}"
        );
    }
    // What is plainly something else is no class: by its name, or as one of a series.
    let table = part("2026-09-09", 1..=12, 1);
    let twelve = "09-09..11-25 exams 12-09..12-22";
    for points in [
        "- Week 13 (Dec 2): Quiz 4\n",
        "- Week 13 (Dec 2): Tutorial 9\n",
        "- Week 5 (Oct 7): Article 1\n- Week 13 (Dec 2): Article 2\n",
        "- Week 5 (Oct 7): Soil sampling 1 | 10%\n- Week 13 (Dec 2): Soil sampling 2 | 10%\n",
    ] {
        assert_eq!(
            read(&format!("{EXAMS}{table}\n{points}")),
            twelve,
            "{points}"
        );
    }
    // A single one whose series stands nowhere, a class's own name, or a topic: asked about.
    for point in [
        "Symposium 4",
        "Lecture 13",
        "S\u{e9}ance 13",
        "Article 2: Moral reasoning",
    ] {
        let found = read(&format!("{EXAMS}{table}\n- Week 13 (Dec 2): {point}\n"));
        assert!(found.contains("LastClass"), "{point} {found}");
    }
    // Something due may be one too, and an earlier class with a number shows nothing of a later one.
    for points in [
        "- Week 13 (Dec 2): Conclusion, final paper due\n",
        "- Week 5 (Oct 7): Lecture 5\n- Week 13 (Dec 2): Lecture 13\n",
    ] {
        let found = read(&format!("{EXAMS}{table}\n{points}"));
        assert!(found.contains("LastClass"), "{points} {found}");
    }
    // The schedule has its week 1, and a class before it stands in another form.
    let lines = part("2026-09-10", 1..=13, 0);
    for first in [
        "Sep 8 (Week 1): Opening lecture",
        "- Week 1 (Sep 8): Opening lecture",
    ] {
        let found = read(&format!("{EXAMS}{first}\n\n{lines}"));
        assert_eq!(
            found, "09-10..12-03 exams 12-09..12-22 FirstClass",
            "{first}"
        );
    }
    // Where the text says which is the last class, a later row that may be one contradicts it.
    let said = "Last class: November 25, 2026.\n";
    let found = read(&format!(
        "{said}{EXAMS}{table}\n- Week 13 (Dec 2): Harbours\n"
    ));
    assert_eq!(found, format!("{twelve} LastClass?"));
}

/// Of a full year, each half is compared with the list that stands beside it, and not with the
/// whole year.
#[test]
fn each_half_of_a_year_is_compared_with_its_own_lists() {
    let numbered = |first: &str, from: usize, topic: &str| {
        let table = part(first, 1..=12, 1);
        let rows = table.lines().skip(1).zip(from..).map(|(row, week)| {
            let (_, rest) = row.split_once(" | ").unwrap();
            format!("{week} | {rest}\n")
        });
        format!("Week | Date | {topic}\n{}", rows.collect::<String>())
    };
    let found = |side: &str| {
        let text = format!(
            "DEMO101 Demo, Fall/Winter 2026-27\nLast fall class: Wednesday, November 25.\n\
             Final exam period: April 5 to 16.\n{}\n{}\n{side}",
            numbered("2026-09-09", 1, "Fall topic"),
            numbered("2027-01-13", 13, "Winter topic"),
        );
        let mut inputs = inputs(&[("outline", &text)], FALL);
        inputs.full_year = true;
        let found = inputs.scan(None).unwrap();
        assert_eq!(found.calendar.segments.len(), 2, "{text}");
        let listed = found.not_shown.iter().map(|what| what.code);
        listed.collect::<Vec<_>>()
    };
    let same = numbered("2027-01-14", 13, "Winter topic").replace("and", "or");
    assert_eq!(found(""), []);
    assert_eq!(found(&same.replace("topic", "workshop")), []);
    // The same days in another list are no other days, though the year began before them.
    let twin = numbered("2027-01-13", 13, "Winter topic").replace("and", "or");
    assert_eq!(found(&twin), []);
    // A list of the fall says nothing of the course's last class.
    let fall = numbered("2026-09-10", 1, "Fall topic").replace("and", "or");
    let listed = found(&fall);
    assert!(listed.contains(&NotShownCode::FirstClass), "{listed:?}");
    assert!(!listed.contains(&NotShownCode::LastClass), "{listed:?}");
    let ends = [NotShownCode::FirstClass, NotShownCode::LastClass];
    // (A second list on other days doesn't fit the first one's weeks either.)
    assert!(found(&same).starts_with(&ends));
}

/// A schedule with a table for each month or each part is one list, however short its last table.
#[test]
fn a_schedule_cut_into_parts_is_one() {
    let workshops = fridays(1).replace("Topic", "Workshop");
    let month = |weeks, name: &str| part("2026-09-09", weeks, 1).replace("Date", name);
    let months = [
        month(1..=4, "September"),
        month(5..=8, "October"),
        month(9..=12, "November"),
        month(13..=13, "December"),
    ];
    let named = |weeks, name: &str| part("2026-09-09", weeks, 1).replace("Topic", name);
    let parts = [
        named(1..=6, "Part I: Land"),
        named(7..=12, "Part II: Sea"),
        named(13..=13, "Part III: Air"),
    ];
    let titled = [1..=6, 7..=11, 12..=13].map(|weeks| part("2026-09-09", weeks, 1));
    for parts in [&months[..], &parts, &titled] {
        let whole = parts.join("\n");
        assert_eq!(read(&format!("{EXAMS}{whole}")), WEDNESDAYS, "{whole}");
        for text in [
            format!("{whole}\n{workshops}"),
            format!("{workshops}\n{whole}"),
        ] {
            assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
        }
    }
}

/// A name that comes back with another number, each time due somewhere, is work. With anything else
/// beside it, without its series, or where a row of it isn't due, it may be a class.
#[test]
fn a_series_that_is_due_is_no_class() {
    let table = part("2026-09-09", 1..=13, 1);
    let found = |first: &str, last: &str| {
        let points = format!("- Week 5 (Oct 9): {first}\n- Week 13 (Dec 4): {last}\n");
        read(&format!("{EXAMS}{table}\n{points}"))
    };
    for (first, last) in [
        ("Grelbin 1 due on Moodle", "Grelbin 2 due on Moodle"),
        ("Grelbin 1 due", "Grelbin 2 due via Canvas by 5 pm (10%)"),
        (
            "Grelbin 1 \u{e0} rendre",
            "Grelbin 2 \u{e0} rendre sur Moodle",
        ),
        (
            "Grelbin 1, Abgabe per Mail",
            "Grelbin 2, Abgabe \u{fc}ber Moodle",
        ),
        (
            "\u{62a5}\u{544a}1 \u{622a}\u{6b62}",
            "\u{62a5}\u{544a}2 \u{5728}Moodle\u{63d0}\u{4ea4}",
        ),
    ] {
        assert_eq!(found(first, last), WEDNESDAYS, "{first} {last}");
    }
    // Three things that are due are a list of deadlines, also without a series.
    let due = "- Week 4 (Oct 2): Long city walk due\n- Week 9 (Nov 6): Small dam model due\n\
               - Week 13 (Dec 4): Old soil map due\n";
    assert_eq!(read(&format!("{EXAMS}{table}\n{due}")), WEDNESDAYS);
    let first = "Grelbin 1 due on Moodle";
    for (first, last) in [
        (first, "Grelbin 2 due, last class"),
        (first, "Grelbin 2 due on Moodle, last class"),
        (first, "Grelbin 2 due in class"),
        (first, "Grelbin 2 due in the final review"),
        (first, "Grelbin 2 due on Moodle; summary"),
        (first, "Grelbin 1 due on Moodle"),
        (first, "Sorvex 2 due on Moodle"),
        ("Grelbin 1", "Grelbin 2 due on Moodle"),
        ("Lecture 5, due on Moodle", "Lecture 13, due on Moodle"),
    ] {
        let found = found(first, last);
        assert!(found.contains("LastClass"), "{first} {last}: {found}");
    }
}

/// Tables with the same columns whose numbers go on are no parts of one schedule where the days
/// don't go on with them, or where the second one is called something else.
#[test]
fn a_table_whose_numbers_go_on_may_be_another_one() {
    let lectures = part("2026-09-09", 1..=6, 1);
    let tutorials = part("2026-09-09", 7..=13, 1);
    let found = read(&format!("{EXAMS}{lectures}\nTutorials\n{tutorials}"));
    assert!(found.contains("LastClass"), "{found}");
    // One row is enough for that: the stated last class stands.
    let said = "First class: September 9, 2026\nLast class: December 2, 2026\n";
    let whole = part("2026-09-09", 1..=13, 1);
    for (title, row) in [
        ("Labs", "13 | Dec 6 | Grelbin 1"),
        ("Labs", "13 | Dec 3 | Grelbin 1"),
        ("Sorvexes", "13 | Dec 1 | Poster 1"),
    ] {
        let found = read(&format!(
            "{said}{EXAMS}{whole}\n{title}\nWeek | Date | Topic\n{row}\n"
        ));
        assert_eq!(found, WEDNESDAYS, "{title} {row}");
    }
    // Nor is a row whose day lies before the last one.
    let (mondays, wednesdays) = (part("2026-09-14", 1..=12, 1), part("2026-09-16", 1..=12, 1));
    let wednesdays = wednesdays.replace("and", "or");
    let days = mondays.lines().zip(wednesdays.lines()).skip(1);
    let rows: String = days.map(|(one, two)| format!("{one}\n{two}\n")).collect();
    let found = read(&format!(
        "{EXAMS}Week | Date | Topic\n{rows}\nWeek | Date | Topic\n12 | Nov 30 | Sorvex\n"
    ));
    assert_eq!(found, "09-14..12-02 exams 12-09..12-22");
}

/// A single row of work after the last class may be a class on which something is due.
#[test]
fn work_in_a_table_of_its_own_may_be_the_last_class() {
    let table = part("2026-09-09", 1..=12, 1);
    let due = "Week | Date | Work\n13 | Dec 2 | Case study 1 due\n";
    for text in [format!("{due}\n{table}"), format!("{table}\n{due}")] {
        let found = read(&format!("{EXAMS}{text}"));
        assert!(found.contains("LastClass"), "{text}{found}");
    }
}

/// The class's two days in a table each; but two sections are two groups' classes.
#[test]
fn two_days_in_two_tables_are_one_schedule() {
    let (one, two) = (part("2026-09-08", 1..=13, 1), part("2026-09-10", 1..=13, 1));
    let two = other_topics(&two);
    let named = |table: &str, day: &str| table.replace("Date", day);
    let both = "09-08..12-03 exams 12-09..12-22";
    let (tuesday, thursday) = (named(&one, "Tuesday"), named(&two, "Thursday"));
    for text in [
        format!("{tuesday}\n{thursday}"),
        format!("{thursday}\n{tuesday}"),
        format!("Tuesdays\n{one}\nThursdays\n{two}"),
        format!("Lectures\n{tuesday}\nThursday lectures\n{thursday}"),
        // (With a cell in each line, the last topic stands right above the second table.)
        format!("{tuesday}\n{thursday}").replace(" | ", "\n"),
    ] {
        assert_eq!(read(&format!("{EXAMS}{text}")), both, "{text}");
    }
    // Two groups have the same topics, something else has a name of its own, and without the days'
    // names nothing says that the class has two.
    let same = named(&part("2026-09-10", 1..=13, 1), "Thursday");
    let same = same.replace("Maps", "Open evening");
    for text in [
        format!("LEC 01\n{tuesday}\nLEC 02\n{same}"),
        format!("{tuesday}\n{same}"),
        format!("Lectures\n{tuesday}\nFilm Screenings\n{thursday}"),
        format!("{tuesday}\nGuest Speakers\n{thursday}"),
        format!("{one}\n{two}"),
    ] {
        let found = read(&format!("{EXAMS}{text}"));
        let is_open = found.contains("FirstClass") && found.contains("LastClass");
        assert!(is_open, "{text}{found}");
    }
    // Also where the text names both days.
    for names in [["Section A", "Section B"], ["Gruppe 1", "Gruppe 2"]] {
        let text = format!("{}\n{one}\n{}\n{two}", names[0], names[1]);
        for said in ["", "Lectures: Tuesdays and Thursdays, 10:00-12:00\n"] {
            let found = read(&format!("{said}{EXAMS}{text}"));
            assert!(
                found.contains("FirstClass") && found.contains("LastClass"),
                "{said}{text}{found}"
            );
        }
    }
}

/// Labs and the like every week, beside a class that meets less often.
#[test]
fn what_a_list_is_called_goes_before_its_length() {
    let all = part("2026-09-09", 1..=13, 1);
    let keep = |row: &&str| {
        !["2 |", "4 |", "6 |", "8 |", "10 |"]
            .iter()
            .any(|week| row.starts_with(week))
    };
    let few: String = all
        .lines()
        .filter(keep)
        .map(|row| format!("{row}\n"))
        .collect();
    for name in [
        "Tutorial",
        "Lab",
        "Workshop",
        "Discussion",
        "Rehearsal",
        "Performance",
        "Clinical day",
        "Field trip",
        "Practicum",
        "R\u{e9}p\u{e9}tition",
        "Exkursion",
        "\u{6392}\u{7ec3}",
    ] {
        let heading = fridays_called(name);
        let title = format!("{name}\n{}", fridays(0));
        for side in [heading, title] {
            for text in [format!("{few}\n{side}"), format!("{side}\nLectures\n{few}")] {
                assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
            }
        }
    }
    // The rows may say it themselves.
    let rows = fridays(1).replace(" | Maps", " | Tutorial: Maps");
    let rows = rows.lines().map(|row| match row.rsplit_once(" | ") {
        Some((start, topic)) if !topic.starts_with("T") => format!("{start} | Tutorial, {topic}\n"),
        _ => format!("{row}\n"),
    });
    let rows: String = rows.collect();
    assert_eq!(read(&format!("{EXAMS}{few}\n{rows}")), WEDNESDAYS, "{rows}");
    // Where the class itself is called so, what the text says of it goes first.
    let fridays = "09-11..12-04 exams 12-09..12-22";
    for name in ["Rehearsal", "Clinical day", "Tutorial"] {
        let side = fridays_called(name);
        for text in [format!("{side}\n{few}"), format!("{few}\n{side}")] {
            let said = "Class meets on Fridays, 10:00-12:00\n";
            assert_eq!(read(&format!("{said}{EXAMS}{text}")), fridays, "{text}");
        }
        // And where nothing else may be the class: posters are none.
        let posters = list("2026-09-09", &ALL, "Poster {n}", FORMS[1]);
        for text in [format!("{side}\n{posters}"), format!("{posters}\n{side}")] {
            assert_eq!(read(&format!("{EXAMS}{text}")), fridays, "{text}");
        }
        assert_eq!(read(&format!("{EXAMS}{side}")), fridays);
    }
}

/// The course is a workshop itself, or its rows are cases and labs, and a shorter list of guests
/// stands below: what the list of guests says of itself is no reason to leave out the longer one.
#[test]
fn guests_are_no_schedule_beside_a_longer_list() {
    let guests = |weeks: &[i64], title: &str| {
        let rows = list("2026-09-11", weeks, "{n}", FORMS[1]).replace("Topic", "Speaker");
        let names = "ABCDEFGHI".char_indices().map(|(at, c)| (at + 1, c));
        let rows = names.fold(rows, |rows, (at, c)| {
            rows.replace(&format!(" | {at}\n"), &format!(" | {c}na Ruiz\n"))
        });
        format!("{title}\n{rows}")
    };
    let is_open = |text: &str| {
        let found = read(text);
        let is_open = found.contains("FirstClass") && found.contains("LastClass");
        assert!(is_open, "{text}{found}");
    };
    let few = guests(&[1, 5, 9, 12], "Visiting Authors");
    for name in ["Workshop", "Tutorial", "Lab", "Rehearsal", "Discussion"] {
        let table = schedule("2026-09-09", FORMS[1]);
        for table in [table.replace("Topic", name), table] {
            let said = format!("{name}s: Wednesdays, 2:00-4:00 pm\n{EXAMS}");
            is_open(&format!("{said}{name} Schedule\n{table}\n{few}"));
        }
    }
    let nine = guests(&[1, 2, 4, 5, 7, 9, 10, 12, 13], "Guest Speakers");
    for what in ["Case {n}", "Lab {n}", "Problem set {n}", "Paper {n}"] {
        let rows = list("2026-09-09", &ALL[..12], what, FORMS[1]);
        for title in ["Class Schedule\n", "Lectures\n", ""] {
            is_open(&format!("{EXAMS}{title}{rows}\n{nine}"));
        }
        // Where the guests have no heading, the longer list is called the classes.
        let nine = nine.trim_start_matches("Guest Speakers\n");
        let nine = nine.replace("Speaker", "Topic");
        is_open(&format!("{EXAMS}Class Schedule\n{rows}\n{nine}"));
    }
}

/// The last class on another day of the week than the others, below them: as the only row of its
/// week or as one more, and under any title. So is the first one. Not what is due there, and no day
/// off.
#[test]
fn a_last_class_on_another_weekday_is_asked_about() {
    let said = "Lectures: Wednesdays, 10:00-12:00\n";
    let found = |weeks: usize, title: &str, row: &str| {
        let points = part("2026-09-09", 1..=weeks, 2);
        read(&format!("{said}{EXAMS}{points}\n{title}{row}\n"))
    };
    for title in ["Final session\n", "Make-up class\n", "Presentations\n", ""] {
        for (weeks, row) in [
            (12, "- Week 13 (Dec 3): Course synthesis"),
            (13, "- Week 13 (Dec 4): Course synthesis"),
            (13, "Week 13 (Dec 4): Course synthesis"),
            (13, "- Week 13 (Dec 4): Review, final paper due"),
        ] {
            let found = found(weeks, title, row);
            assert!(found.contains("LastClass"), "{title}{row} {found}");
        }
    }
    for row in [
        "- Week 1 (Sep 8): Introduction",
        "- Week 0 (Sep 3): Welcome",
    ] {
        let found = found(13, "First meeting\n", row);
        assert!(found.contains("FirstClass"), "{row} {found}");
    }
    let last = "Last class: December 2\n";
    let stated = |row: &str| {
        let table = part("2026-09-09", 1..=13, 1);
        read(&format!("{said}{last}{EXAMS}{table}\n{row}\n"))
    };
    let moved = "- Week 13 (Dec 4): Make-up class";
    assert_ne!(stated(moved), WEDNESDAYS);
    // The stated last class isn't the time of the exams.
    let table = part("2026-09-09", 1..=13, 1);
    let no_exams = |row: &str| read(&format!("{said}{last}{table}\n{row}\n"));
    assert_eq!(no_exams(""), "09-09..12-02");
    assert_eq!(no_exams(moved), "09-09..12-02 LastClass?");
    for row in [
        "- Week 13 (Dec 4): Essay 2 due",
        "- Week 13 (Dec 4): Grelbin 2 due",
        "- Week 13 (Dec 4): No class",
    ] {
        assert_eq!(found(13, "", row), WEDNESDAYS, "{row}");
        assert_eq!(stated(row), WEDNESDAYS, "{row}");
    }
}

/// Tables of three weeks each, whose third headings differ, and a point after the last one.
#[test]
fn a_point_after_short_tables_is_asked_about() {
    let parts = [
        (1..=3, "Rivers"),
        (4..=6, "Towns"),
        (7..=9, "Trade"),
        (10..=12, "Print"),
    ];
    let parts = parts.map(|(weeks, name)| part("2026-09-09", weeks, 1).replace("Topic", name));
    let tables = parts.join("\n");
    let found = |row: &str| read(&format!("{EXAMS}{tables}\n{row}\n"));
    let whole = "09-09..11-25 exams 12-09..12-22";
    assert_eq!(found(""), whole);
    assert_eq!(found("- Week 13 (Dec 2): Essay 2 due"), whole);
    let open = "09-09..? exams 12-09..12-22 LastClass";
    assert_eq!(found("- Week 13 (Dec 2): Capstone lecture"), open);
}

/// Tutorials in the weeks after the last lecture may be classes or not.
#[test]
fn a_named_list_after_the_lectures_is_asked_about() {
    let lectures = part("2026-09-09", 1..=6, 1);
    for name in ["Tutorial", "Lab", "Workshop"] {
        let later = part("2026-09-09", 7..=13, 1).replace("Topic", name);
        let found = read(&format!("{EXAMS}{lectures}\n{later}"));
        assert_eq!(found, "09-09..? exams 12-09..12-22 LastClass", "{name}");
    }
}

/// "Lecture 5: Wells" in every row says what the rows are, and "Due date" over a column too.
#[test]
fn names_of_classes_and_of_deadlines_tell_the_lists_apart() {
    for name in [
        "Lecture",
        "Seminar",
        "Chapter",
        "Unit",
        "Vorlesung",
        "Chapitre",
    ] {
        let rows = part("2026-09-09", 1..=13, 2);
        let rows: String = (1..)
            .zip(rows.lines())
            .map(|(number, row)| row.replace("): ", &format!("): {name} {number}: ")) + "\n")
            .collect();
        let posters = list("2026-09-11", &ALL, "Sorvex {n}", FORMS[2]);
        assert_eq!(
            read(&format!("{EXAMS}{rows}\n{posters}")),
            WEDNESDAYS,
            "{rows}"
        );
    }
    // So is a weekday no name of a thing.
    let points = part("2026-09-09", 1..=13, 2);
    let rows = points.replace("): ", "): Wednesday, ");
    let posters = list("2026-09-11", &ALL, "Sorvex {n}", FORMS[2]);
    assert_eq!(read(&format!("{EXAMS}{rows}\n{posters}")), WEDNESDAYS);
    for (day, what) in [
        ("Due date", "Assessment"),
        ("Due", "Work"),
        ("Date", "Assessment"),
    ] {
        let due = fridays(1).replace("Date", day).replace("Topic", what);
        for text in [format!("{points}\n{due}"), format!("{due}\n{points}")] {
            assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
        }
    }
    // With topics below "Deadline", they may be the classes as well.
    let due = fridays(1).replace("Date", "Deadline");
    let found = read(&format!("{EXAMS}{points}\n{due}"));
    assert!(
        found.contains("FirstClass") && found.contains("LastClass"),
        "{found}"
    );
}

/// With the latest week first, the rows of one week may stand either way round.
#[test]
fn the_latest_week_first_keeps_the_days_of_a_week() {
    let (one, two) = (part("2026-09-08", 1..=13, 0), part("2026-09-10", 1..=13, 0));
    let weeks: Vec<(&str, &str)> = one.lines().zip(two.lines()).collect();
    let up: String = weeks
        .iter()
        .rev()
        .map(|(a, b)| format!("{a}\n{b}\n"))
        .collect();
    let down: String = weeks
        .iter()
        .rev()
        .map(|(a, b)| format!("{b}\n{a}\n"))
        .collect();
    // (Beside such a schedule, quizzes on the Fridays of some weeks.)
    let quizzes = list("2026-09-11", &[1, 5, 9, 13], "Quiz {n}", FORMS[2]);
    let beside = [&up, &down].map(|weeks| format!("{weeks}\nQuizzes\n{quizzes}"));
    for text in [up, down].into_iter().chain(beside) {
        assert_eq!(
            read(&format!("{EXAMS}{text}")),
            "09-08..12-03 exams 12-09..12-22",
            "{text}"
        );
    }
}

/// A row below other words, or under a title of its own, doesn't just give the schedule its end.
#[test]
fn a_row_far_below_the_schedule_is_asked_about() {
    let schedule = part("2026-09-09", 1..=12, 0);
    for between in [
        "\nShowcase schedule\n",
        "\nCourse policies\nStudents attend every lecture.\nTaking part counts.\n\n",
    ] {
        for what in ["Grelbin fair", "Final paper due"] {
            let text = format!("{EXAMS}{schedule}{between}Week 13 (Dec 2): {what}\n");
            let found = read(&text);
            assert!(found.contains("LastClass"), "{text}{found}");
        }
    }
    // Right below, or on the stated weekday, it goes on with the schedule.
    let more = "Week 13 (Dec 2): Grelbin fair\n";
    assert_eq!(read(&format!("{EXAMS}{schedule}{more}")), WEDNESDAYS);
    let said = "Lectures: Wednesdays, 10-12\n";
    let found = read(&format!(
        "{said}{EXAMS}{schedule}\nShowcase schedule\n{more}"
    ));
    assert_eq!(found, WEDNESDAYS);
}

/// Two versions of a schedule share their rows but for the last one: both have all of theirs.
#[test]
fn a_row_given_twice_belongs_to_both_lists() {
    let long = part("2026-09-09", 1..=13, 1);
    let short = part("2026-09-09", 1..=12, 1);
    for (one, two) in [(&long, &short), (&short, &long)] {
        let found = read(&format!(
            "{EXAMS}Tentative schedule\n{one}\nRevised schedule\n{two}"
        ));
        assert_eq!(found, "09-09..? exams 12-09..12-22 LastClass", "{one}{two}");
    }
    let found = read(&format!(
        "{EXAMS}Tentative schedule\n{long}\nRevised schedule\n{long}"
    ));
    assert_eq!(found, WEDNESDAYS);
}

/// The last class in a sentence beside a table that ends a week before it.
#[test]
fn a_class_in_a_sentence_beside_the_table_is_no_secret() {
    let table = part("2026-09-09", 1..=12, 1);
    for sentence in [
        "Our thirteenth and final regular lecture is on Wednesday, December 2.",
        "The last scheduled class is December 2.",
        "Our final in-person class: Wednesday, December 2.",
        "La treizi\u{e8}me et derni\u{e8}re s\u{e9}ance a lieu le 2 d\u{e9}cembre.",
        "Die letzte regul\u{e4}re Vorlesung ist am 2. Dezember.",
        "12\u{6708}2\u{65e5}\u{ff08}\u{7b2c}13\u{5468}\u{ff09}\u{662f}\u{6700}\u{540e}\u{4e00}\u{6b21}\u{6b63}\u{5f0f}\u{6388}\u{8bfe}\u{3002}",
        "Week 13 (Dec 2) is the last time we meet.",
        "In week 13 (December 2) we look back at the course.",
        "In week 13 (December 2) we review for the final exam.",
        "In week 13 (December 2) we cover loops and break statements.",
    ] {
        let found = read(&format!("{EXAMS}{table}\n{sentence}\n"));
        assert!(
            found.starts_with("09-09..12-02") || found.contains("LastClass"),
            "{sentence} {found}"
        );
    }
    for sentence in [
        "The portfolio is due in week 13 (Dec 2).",
        "Week 12 (Nov 25) is for presentations.",
        "Our last guest lecture is on November 18.",
        "There is no class in week 13 (December 2).",
        "In week 13 (December 2) the review questions for the final exam are due.",
    ] {
        let found = read(&format!("{EXAMS}{table}\n{sentence}\n"));
        assert_eq!(found, "09-09..11-25 exams 12-09..12-22", "{sentence}");
    }
    let whole = part("2026-09-09", 1..=13, 1);
    let before = "In week 0 (September 2) we meet in the library.";
    let found = read(&format!("{EXAMS}{before}\n\n{whole}"));
    assert!(found.contains("FirstClass"), "{found}");
    let late = part("2026-09-09", 2..=13, 1);
    let sentence = "Our first regular lecture is on Wednesday, September 9.";
    assert_eq!(read(&format!("{EXAMS}{sentence}\n\n{late}")), WEDNESDAYS);
}

/// What was worked out from a first choice of the schedule is worked out again for the second one:
/// here the stated first class chooses the Mondays, whose days stand for their weeks.
#[test]
fn the_stated_first_class_chooses_the_weeks_too() {
    let table = part("2026-09-10", 1..=13, 1);
    let mondays = part("2026-09-07", 1..=13, 2).replace("and", "or");
    let said = "First class: Monday, September 7.\n";
    let found = read(&format!("{said}{EXAMS}{table}\n{mondays}"));
    assert!(found.contains("LastClass"), "{found}");
}

/// Readings with topics of their own, but fewer weeks, are no classes; and a schedule stays one
/// under a title that names the deadlines as well.
#[test]
fn titles_say_what_a_list_is() {
    let readings = part("2026-09-11", 2..=9, 1).replace("and", "or");
    let table = part("2026-09-09", 1..=13, 1);
    for text in [
        format!("{table}\nReadings\n{readings}"),
        format!("Readings\n{readings}\nLectures\n{table}"),
    ] {
        assert_eq!(read(&format!("{EXAMS}{text}")), WEDNESDAYS, "{text}");
    }
    let found = read(&format!(
        "{EXAMS}Course schedule and deadlines\n{table}\nGuests\n{readings}"
    ));
    assert!(found.starts_with("09-09"), "{found}");
}

/// Points with topics, and plain lines of as many weeks on the next day that all begin with the
/// same word: their looks disagree, so both ends are asked about.
#[test]
fn looks_that_disagree_choose_nothing() {
    let points = part("2026-09-09", 1..=12, 2);
    let lines = list("2026-09-10", &ALL[..12], "Grelbin {n}", FORMS[0]);
    let found = read(&format!("{EXAMS}{points}\nSorvexes\n{lines}"));
    assert!(
        found.contains("FirstClass") && found.contains("LastClass"),
        "{found}"
    );
}

/// Four rows of work, of which one lies in a week after the classes: too few of them stand beside
/// the schedule to be the class's other day.
#[test]
fn rows_beyond_the_schedule_make_no_second_day() {
    let table = part("2026-09-11", 1..=11, 1);
    let said =
        "First class: September 11, 2026\nLast class: November 20, 2026\nLectures: Fridays\n";
    let due = "Week 2 (Sep 18): Grelbin 2\nWeek 4 (Oct 2): Grelbin 2\n\
               Week 9 (Nov 6): Grelbin 4\nWeek 12 (Nov 25): Grelbin 4\n";
    let found = read(&format!("{said}{EXAMS}{table}\nSorvexes\n{due}"));
    assert_eq!(found, "09-11..11-20 exams 12-09..12-22");
}

/// Points that begin with week 1 again in January, beside lines that go on with week 13: the stated
/// days say which half is the course's, or that both are.
#[test]
fn stated_days_choose_the_halves_of_a_year() {
    let lines = [("2026-09-10", 1..=12), ("2026-10-22", 13..=24)]
        .map(|(first, weeks)| list(first, &weeks.collect::<Vec<i64>>(), "Grelbin {n}", FORMS[0]));
    let half = |first: &str, off: &str| {
        let points = part(first, 1..=12, 2);
        let rows = points.lines().filter(|row| !row.contains(off));
        rows.map(|row| format!("{row}\n")).collect::<String>()
    };
    let fall = half("2026-09-09", "Week 7 ");
    let fall = fall.replace(" (Nov 18)", "").replace(" (Nov 25)", "");
    assert!(fall.contains("- Week 12: "), "{fall}");
    let winter = half("2027-01-13", "Week 6 ");
    let scan = |dates: &str| {
        let text = format!(
            "DEMO101 Demo, Fall/Winter 2026-27\n{dates}\n\
             Final exam period: April 12 to 23.\nReading week: February 15 to 19.\n\
             {}\n{fall}{winter}",
            lines.concat()
        );
        let mut inputs = inputs(&[("outline", &text)], FALL);
        inputs.full_year = true;
        inputs.scan(None).unwrap().calendar.segments
    };
    // The course is the winter's.
    let halves = scan("First class: January 13, 2027\nLast class: March 31, 2027");
    let january = halves.last().unwrap();
    assert_eq!(january.first_class.to_string(), "2027-01-13");
    assert_eq!(january.first_week_number, 1);
    // Both halves are the course's, and the year of its last class changes nothing.
    let both = scan("Last class: March 31, 2027");
    assert_eq!((both.len(), &both), (2, &scan("Last class: March 31")));
}

/// Only a year that stands with an end of the course, "Final exam: April 21, 2027", is looked at
/// from that end: the first class of 2026 isn't the end of an earlier year.
#[test]
fn the_year_of_a_first_class_is_its_own() {
    let table = part("2026-09-09", 1..=12, 2);
    let found = read(&format!(
        "Lectures: Wednesdays 10-12\nThe first class is on September 9, 2026. The last class is on \
         November 25, 2026.\nThe spring half begins on January 13.\n{table}"
    ));
    assert!(found.starts_with("09-09..11-25"), "{found}");
}

/// Mondays that stand for their weeks say no day of class, also where the stated last class and
/// not the list's form makes it the schedule.
#[test]
fn the_second_choice_may_give_weeks_and_no_days() {
    let items = list("2026-09-10", &ALL[..12], "Grelbin {n}", FORMS[1]);
    let points = part("2026-09-07", 1..=12, 2);
    for text in [
        format!("{items}\n{points}"),
        format!("{points}\n{items}"),
        points.clone(),
    ] {
        let found = read(&format!("Last class: November 23, 2026\n{EXAMS}{text}"));
        assert!(found.contains("FirstClass"), "{text}{found}");
    }
}
