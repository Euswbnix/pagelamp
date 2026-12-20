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

/// The class's two days in a table each; but two sections are two groups' classes.
#[test]
fn two_days_in_two_tables_are_one_schedule() {
    let (one, two) = (part("2026-09-08", 1..=13, 1), part("2026-09-10", 1..=13, 1));
    let two = two.replace("and", "or");
    let named = |table: &str, day: &str| table.replace("Date", day);
    let both = "09-08..12-03 exams 12-09..12-22";
    for text in [
        format!("{}\n{}", named(&one, "Tuesday"), named(&two, "Thursday")),
        format!("{}\n{}", named(&two, "Thursday"), named(&one, "Tuesday")),
        format!("Tuesdays\n{one}\nThursdays\n{two}"),
    ] {
        assert_eq!(read(&format!("{EXAMS}{text}")), both, "{text}");
    }
    for names in [["Section A", "Section B"], ["Gruppe 1", "Gruppe 2"]] {
        let text = format!("{}\n{one}\n{}\n{two}", names[0], names[1]);
        let found = read(&format!("{EXAMS}{text}"));
        assert!(
            found.contains("FirstClass") && found.contains("LastClass"),
            "{text}{found}"
        );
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
    let points = part("2026-09-09", 1..=13, 2);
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
    for text in [up, down] {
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
    ] {
        let found = read(&format!("{EXAMS}{table}\n{sentence}\n"));
        assert_eq!(found, "09-09..11-25 exams 12-09..12-22", "{sentence}");
    }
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
