//! Outlines that once passed with a wrong date. None may: each is read by the scan and, where a
//! reader's answer made the mistake, with that answer. What is shown may still be wrong; then
//! something is listed for the student to look at.

use super::assemble::Assembled;
use super::extraction::{ClaimKind, ExtractedClaim, ExtractedWeek, WeekKind};
use super::proof::NotShownCode;
use super::reading::tests::{FALL, claim, day, inputs};
use super::scan;
use crate::dates::add_days;

const FIRST: &str = "The first class is on September 8.\n";
const LAST: &str = "The last class is on December 8.\n";

/// Rows for `count` weeks from `first` on; `line` writes one from its number and its date.
fn rows(first: &str, count: i64, line: impl Fn(i64, &str) -> String) -> String {
    let row = |week: i64| {
        let on = add_days(day(first), 7 * week).format("%b %-d").to_string();
        line(week + 1, &on)
    };
    (0..count).map(row).map(|row| format!("{row}\n")).collect()
}

/// "Week 3 (Sep 22): topic" for the fourteen Tuesdays from September 8 to December 8.
fn tuesdays() -> String {
    rows("2026-09-08", 14, |week, on| {
        format!("Week {week} ({on}): topic")
    })
}

/// "3 | Sep 21 | topic" for the thirteen weeks from September 7 on.
fn mondays() -> String {
    let rows = rows("2026-09-07", 13, |week, on| {
        format!("{week} | {on} | topic")
    });
    format!("Week | Date | Topic\n{rows}")
}

fn fall(words: &str, table: &str) -> String {
    format!("DEM101 Demos, Fall 2026\n{words}\n{table}")
}

/// What the scan makes of the text on `today`; nothing is fine.
fn scanned_on(text: &str, today: &str) -> Option<Assembled> {
    inputs(&[("outline", text)], today).scan(None)
}

/// What becomes of the scan's answer with these claims and rows of another reader added.
fn read_with(
    text: &str,
    claims: &[ExtractedClaim],
    change: impl Fn(&mut Vec<ExtractedWeek>),
) -> Option<Assembled> {
    let inputs = inputs(&[("outline", text)], FALL);
    let mut answer = scan::scan(&inputs.sources);
    let kinds: Vec<ClaimKind> = claims.iter().map(|claim| claim.kind).collect();
    answer.claims.retain(|claim| !kinds.contains(&claim.kind));
    answer.claims.extend(claims.iter().cloned());
    change(&mut answer.weeks);
    inputs.propose(&answer, &inputs.sources, None).ok()
}

/// What is true of an outline: the first class, the last one and the days off. `None` where its
/// words don't settle them, or the calendar can't say them.
type Truth<'a> = Option<(&'a str, &'a str, &'a [(&'a str, &'a str)])>;

/// A proposal may pass only with the true dates.
fn check(what: &str, truth: Truth, proposal: Option<Assembled>) {
    let Some(proposal) = proposal.filter(|proposal| proposal.passing) else {
        return;
    };
    let calendar = &proposal.calendar;
    let Some((first, last, off)) = truth else {
        panic!("{what} passes: {calendar:?}");
    };
    let [half] = &calendar.segments[..] else {
        panic!("{what} passes with two halves: {calendar:?}");
    };
    let days = (half.first_class, half.last_class);
    assert_eq!(days, (day(first), Some(day(last))), "{what}");
    let breaks = calendar.breaks.iter();
    let breaks: Vec<_> = breaks.map(|b| (b.span.start, b.span.end)).collect();
    let off: Vec<_> = off.iter().map(|(from, to)| (day(from), day(to))).collect();
    assert_eq!(breaks, off, "{what}");
}

#[test]
fn a_first_or_last_class_on_another_day_never_passes() {
    let table = tuesdays();
    let short = rows("2026-09-08", 13, |week, on| {
        format!("Week {week} ({on}): topic")
    });
    let thursdays = "Lectures: Thursdays, 1-3 pm\nThe last class is on December 3.\n";
    let holiday = "There are no classes on Monday, October 12 (Thanksgiving).\n";
    let posted = "Course announcements are posted every Monday.\n";
    let last = "Last day of classes: December 8\n";
    let plain = |first: &str| rows(first, 13, |week, on| format!("{week} | {on} | topic"));
    let labs = rows("2026-09-11", 13, |week, on| {
        format!("Week {week} ({on}): Safety")
    });
    let lab_dates = rows("2026-09-11", 13, |week, on| {
        format!("{week} | topic | {on}")
    });
    let in_rows = mondays()
        .replace("| Sep 7 | topic", "| Sep 7 | First class: introduction")
        .replace("| Nov 30 | topic", "| Nov 30 | Last class");
    let usual: Truth = Some(("2026-09-08", "2026-12-08", &[]));
    let in_week: Truth = Some(("2026-09-10", "2026-12-03", &[]));
    for (what, truth, words, table) in [
        (
            "a holiday's weekday",
            Some((
                "2026-09-10",
                "2026-12-03",
                &[("2026-10-12", "2026-10-12")][..],
            )),
            format!("{thursdays}{holiday}"),
            mondays(),
        ),
        (
            "a posting's weekday",
            None,
            format!("The last class is on December 3.\n{posted}"),
            mondays(),
        ),
        (
            "first class in a week's row",
            None,
            String::new(),
            in_rows.clone(),
        ),
        (
            "the same, and its weekday",
            in_week,
            "Lectures: Thursdays\n".into(),
            in_rows,
        ),
        (
            "week ending",
            None,
            last.into(),
            format!("Week | Week ending | Topic\n{}", plain("2026-09-11")),
        ),
        (
            "week of",
            None,
            format!("Lectures: Thursdays\n{last}"),
            format!("Week | Week of | Topic\n{}", plain("2026-09-08")),
        ),
        (
            "a lab schedule",
            None,
            last.into(),
            format!("Lab schedule\n{labs}"),
        ),
        (
            "a column of labs",
            None,
            last.into(),
            format!("Week | Topic | Lab date\n{lab_dates}"),
        ),
        (
            "the labs' first meeting",
            usual,
            format!("Labs: Fridays, first meeting September 11\n{LAST}"),
            table.clone(),
        ),
        (
            "a first seminar",
            usual,
            format!("First seminar: September 11\n{LAST}"),
            table.clone(),
        ),
        (
            "a class that was moved",
            usual,
            format!(
                "{FIRST}The last class has been moved from December 1 to December 8.\nFinal exam period: December 10 to 21.\n"
            ),
            short.clone(),
        ),
        (
            "a week of midterms",
            None,
            format!("{FIRST}Midterm exam week: October 19-23\n"),
            short,
        ),
        (
            "labs before the lectures",
            usual,
            last.into(),
            format!(
                "Labs\nWeek | Date | Topic\n{}\nLectures\nWeek | Date | Topic\n{}",
                plain("2026-09-10"),
                plain("2026-09-08"),
            ),
        ),
    ] {
        check(what, truth, scanned_on(&fall(&words, &table), FALL));
    }
    // Two sentences, and a reader that took one of them.
    let words =
        format!("Classes begin September 8. Our first class takes place on September 10.\n{LAST}");
    let first = claim(
        ClaimKind::FirstClass,
        "2026-09-08",
        None,
        "Classes begin September 8.",
    );
    let proposal = read_with(&fall(&words, &table), &[first], |_| ());
    check("another first class", None, proposal);
}

#[test]
fn days_off_in_other_words_never_pass_without_them() {
    let table = tuesdays();
    let dates = format!("{FIRST}{LAST}");
    let check = |what: &str, off: &[&str], proposal| {
        let off: Vec<_> = off.iter().map(|day| (*day, *day)).collect();
        check(what, Some(("2026-09-08", "2026-12-08", &off)), proposal);
    };
    let (thanksgiving, after) = (&["2026-10-12"][..], &["2026-10-13"][..]);
    for (words, off) in [
        ("There will not be a class on October 13.", after),
        ("We will not have any classes on October 13.", after),
        ("We meet every Tuesday except October 13.", after),
        ("Aucun cours le 13 octobre.", after),
        ("Le cours du 13 octobre n'aura pas lieu.", after),
        ("Midterm: November 10 (no class)", &["2026-11-10"]),
        (
            "No class on October 12 (Thanksgiving Monday), next class is Monday, October 19.",
            thanksgiving,
        ),
        (
            "No class on October 12 (Thanksgiving Monday), next class is on Tuesday.",
            thanksgiving,
        ),
        (
            "No class on October 12 (Thanksgiving); instead we meet October 15.",
            thanksgiving,
        ),
        (
            "No class on October 12 (Thanksgiving), instead we meet on October 15.",
            thanksgiving,
        ),
        ("October 12 is not a holiday: we meet as usual.", &[]),
        (
            "Remembrance Day (November 11) is not a holiday in Ontario;",
            &[],
        ),
        (
            "No class on October 13 or on the Tuesday before Thanksgiving.",
            &["2026-10-06", "2026-10-13"],
        ),
        ("Our class on December 1 is cancelled.", &["2026-12-01"]),
    ] {
        let text = fall(&format!("{dates}{words}\n"), &table);
        check(words, off, scanned_on(&text, FALL));
    }
    // A table with one cell a line.
    for topic in ["No seminar", "Consolidation week"] {
        let cells = rows("2026-09-08", 14, |at, on| {
            let topic = if at == 6 { topic } else { "topic" };
            format!("{at}\n{on}\n{topic}")
        });
        let text = fall(&dates, &format!("Week\nDate\nTopic\n{cells}"));
        check(topic, after, scanned_on(&text, FALL));
    }
    // A row that only the reader calls a break.
    for topic in ["Instructor away at a conference", "aucun cours"] {
        let text = fall(
            &dates,
            &table.replace("(Nov 10): topic", &format!("(Nov 10): {topic}")),
        );
        let proposal = read_with(&text, &[], |weeks| {
            let row = weeks.iter_mut().find(|row| row.week == 10);
            row.expect("a row").kind = WeekKind::Break;
        });
        check(topic, &["2026-11-10"], proposal);
    }
}

#[test]
fn no_first_class_on_a_day_off_passes() {
    let words = "Classes begin September 8. Class is cancelled on September 8 (faculty retreat).\n";
    let text = fall(&format!("{words}{LAST}"), &tuesdays());
    check("a first class that is off", None, scanned_on(&text, FALL));
    let table = rows("2027-01-18", 14, |week, on| match week {
        1 => format!("{week} | {on} | Martin Luther King Jr. Day"),
        _ => format!("{week} | {on} | topic"),
    });
    let words = "DEM101 Demos, Spring 2027\nLectures: Mondays\nThe last class is on April 19.\n";
    let text = format!("{words}\nWeek | Date | Topic\n{table}");
    check(
        "a holiday in the first row",
        None,
        scanned_on(&text, "2027-02-01"),
    );
    let words = format!("{FIRST}{LAST}Midterm exams: October 19-23 (no lectures).\n");
    let week: Truth = Some(("2026-09-08", "2026-12-08", &[("2026-10-19", "2026-10-23")]));
    check(
        "a week of tests",
        week,
        scanned_on(&fall(&words, &tuesdays()), FALL),
    );
}

#[test]
fn a_wrong_year_half_or_number_never_passes() {
    // Last year's outline: only the exam's date has a year, or another term is named too.
    let table = rows("2025-09-09", 13, |week, on| {
        format!("Week {week} ({on}): topic")
    });
    let dates = "The first class is on September 9. The last class is on December 2.\n";
    for (term, more) in [
        ("Fall Semester 2025", "Final exam: December 16, 2025"),
        ("Automne 2025", "Final exam: December 16, 2025"),
        ("Fall 2025", "The course is offered again in Fall 2026."),
    ] {
        let text = format!("DEM101 Demos, {term}\n{dates}{more}\n\n{table}");
        let last_year: Truth = Some(("2025-09-09", "2025-12-02", &[]));
        check(term, last_year, scanned_on(&text, FALL));
    }
    // Numbers beside deadlines, which count the week off.
    let quizzes = "Quiz: Week 1, September 6\nQuiz: Week 12, November 22\nQuiz: Week 13, November 29\nQuiz: Week 14, December 6\n";
    let words = "The first class is on August 31. The last class is on December 7.\nNo classes the week of November 23.\n";
    check(
        "numbers of deadlines",
        None,
        scanned_on(&fall(words, quizzes), FALL),
    );
    // One half of a full-year course.
    for words in [
        "Last class before the winter break: December 8\nThe winter schedule will be posted in December.\n",
        LAST,
    ] {
        let text = fall(&format!("{FIRST}{words}"), &tuesdays());
        let mut course = inputs(&[("outline", &*text)], FALL);
        course.full_year = true;
        check("one half", None, course.scan(None));
    }
    // Weeks from a Tuesday to a Monday, or from a Thursday to a Wednesday.
    for (first, last, today) in [
        ("2026-09-08", "December 7, 2026", FALL),
        ("2027-01-07", "April 7, 2027", "2027-02-01"),
    ] {
        let table = rows(first, 13, |week, _| {
            let from = add_days(day(first), 7 * (week - 1));
            let (from, to) = (from.format("%b %-d"), add_days(from, 6).format("%b %-d"));
            format!("Week {week} ({from} - {to}): topic")
        });
        let first = day(first).format("%B %-d, %Y");
        let dates = format!("The first class is on {first}. The last class is on {last}.\n");
        check(
            "weeks over a weekend",
            None,
            scanned_on(&format!("{dates}\n{table}"), today),
        );
    }
    // A break from the middle of one week on: the class before it is Week 11.
    let words = "The first class is on October 13. The last class is on February 9.\nChristmas break: December 23 - January 3.\n";
    let table = rows("2026-10-13", 11, |week, on| {
        format!("Week {week} ({on}): topic")
    });
    let later = rows("2027-01-05", 6, |week, on| {
        format!("Week {} ({on}): topic", week + 11)
    });
    let text = fall(words, &format!("{table}{later}"));
    check("parts of weeks", None, scanned_on(&text, FALL));
}

/// No words for the last class: the schedule's last row before the exams is one, and the weeks
/// after it have no number.
#[test]
fn a_schedule_that_runs_to_the_exams_ends_the_classes() {
    let text = |exams: &str| fall(&format!("{FIRST}{exams}\n"), &tuesdays());
    let proposal = scanned_on(&text("Final exam period: December 10 to 21."), FALL).unwrap();
    let last = |proposal: &Assembled| proposal.calendar.segments[0].last_class;
    assert_eq!(last(&proposal), Some(day("2026-12-08")));
    assert!(proposal.passing, "{:?}", proposal.not_shown);
    // Not where the exams are weeks later: the rows may stop early.
    let proposal = scanned_on(&text("Final exam period: January 11 to 22."), FALL).unwrap();
    assert_eq!((last(&proposal), proposal.passing), (None, false));
}

/// The right reading of a few outlines that once gave another.
#[test]
fn what_the_scan_takes_from_an_outline() {
    let dates = format!("{FIRST}{LAST}");
    let calendar = |text: &str| scanned_on(text, FALL).unwrap().calendar;
    // Two tables of one half: the first class is the earlier one's.
    let plain = |first: &str| rows(first, 13, |week, on| format!("{week} | {on} | topic"));
    let (group, all) = (plain("2026-09-10"), plain("2026-09-08"));
    let two = format!(
        "{LAST}\nGroup work\nWeek | Date | Topic\n{group}\nSchedule\nWeek | Date | Topic\n{all}"
    );
    let first = calendar(&fall(&two, "")).segments[0].first_class;
    assert_eq!(first, day("2026-09-08"));
    // A week of tests is no exam period, and a class that was moved has no range of days.
    let midterms = format!("{dates}Midterm exam week: October 19-23\n");
    assert_eq!(calendar(&fall(&midterms, &tuesdays())).exam_period, None);
    let moved = format!("{FIRST}The last class has been moved from December 1 to December 8.\n");
    let last = calendar(&fall(&moved, &tuesdays())).segments[0].last_class;
    assert_eq!(last, None);
    // A table with one cell a line and days for homework, and a break's row without a number:
    // after a full row, or after its dash.
    let cells = |first: &str, count, to: i64| {
        rows(first, count, |week, on| {
            let homework = add_days(day(first), 7 * week - 5).format("%b %-d");
            format!("{}\n{on}\n{homework}\ntopic", week + to)
        })
    };
    let (before, after) = (cells("2026-09-08", 7, 0), cells("2026-11-03", 6, 7));
    for row in [
        "Oct 26-30\nReading week",
        "more\n–\nOct 26-30\nReading week",
    ] {
        let table = format!("Week\nDate\nHomework\nTopic\n{before}{row}\n{after}");
        let proposal = scanned_on(&fall(&dates, &table), FALL).unwrap();
        let breaks = proposal.calendar.breaks.iter();
        let breaks: Vec<_> = breaks.map(|b| (b.span.start, b.span.end)).collect();
        assert_eq!(breaks, [(day("2026-10-26"), day("2026-10-30"))], "{row:?}");
        assert!(proposal.passing, "{row:?}: {:?}", proposal.not_shown);
    }
}

/// Another year's material beside this one's: its dates are read around its own first class, and
/// what the calendar takes from it is listed.
#[test]
fn a_date_of_another_years_material_is_named() {
    let outline = fall(&format!("{FIRST}{LAST}"), &tuesdays());
    let beside = |other: &str| {
        let both = [("outline", &*outline), ("other", other)];
        inputs(&both, FALL).scan(None).unwrap()
    };
    let proposal = beside("DEM101 Demos, Winter 2026\nFinal exam: April 20, 2026.");
    assert_eq!(proposal.calendar.final_exam_on, Some(day("2026-04-20")));
    let codes: Vec<_> = proposal.not_shown.iter().map(|what| what.code).collect();
    assert_eq!(codes, [NotShownCode::AnotherYear]);
    // Its full date doesn't move this year's.
    for (term, exam) in [("2026", "April 20, 2026"), ("2025", "April 16, 2025")] {
        let proposal = beside(&format!("DEM101 Demos, Winter {term}\nFinal exam: {exam}."));
        let half = &proposal.calendar.segments[0];
        assert_eq!(half.first_class, day("2026-09-08"), "{exam}");
    }
    // The years of a material's other dates go by its own first class.
    let proposal =
        beside("DEM101 Demos\nThe first class is on January 14.\nFinal exam: April 16, 2025.");
    let halves = proposal.calendar.segments.iter();
    let firsts: Vec<_> = halves.map(|half| half.first_class).collect();
    assert_eq!(firsts, [day("2026-09-08")]);
    // A date without a year is of its own material's year. (The scan leaves last year's outline
    // out; a reader had both.)
    let last_year = "DEM101 Demos, Fall 2025\nFinal exam: April 20.";
    assert_eq!(beside(last_year).calendar.final_exam_on, None);
    let both = inputs(&[("outline", &*outline), ("other", last_year)], FALL);
    let answer = scan::scan(&both.sources);
    let proposal = both.propose(&answer, &both.sources, None).unwrap();
    assert_eq!(proposal.calendar.final_exam_on, Some(day("2026-04-20")));
    let codes: Vec<_> = proposal.not_shown.iter().map(|what| what.code).collect();
    assert_eq!(codes, [NotShownCode::AnotherYear, NotShownCode::Year]);
    let dates = "The first class is on January 12. The last class is on April 6.\n";
    let proposal = beside(&format!("DEM101 Demos\n{dates}Final exam: April 20, 2026."));
    let last = proposal
        .calendar
        .segments
        .iter()
        .map(|half| half.last_class);
    assert!(last.into_iter().any(|last| last == Some(day("2026-04-06"))));
    assert!(!proposal.passing);
}

/// "Quiz 1 (week 1)" in the row of week 3 is no other number of the row.
#[test]
fn a_rows_number_is_the_one_it_begins_with() {
    let dates = format!("{FIRST}{LAST}");
    let table = rows("2026-09-08", 14, |week, on| {
        let quiz = if week == 3 {
            "Quiz 1 (week 1)"
        } else {
            "topic"
        };
        format!("{week} | {on} | {quiz}")
    });
    let text = fall(&dates, &format!("Week | Date | Topic\n{table}"));
    let outline = inputs(&[("outline", &*text)], FALL);
    let mut answer = scan::scan(&outline.sources);
    let numbers: Vec<i64> = answer.weeks.iter().map(|row| row.week).collect();
    assert_eq!(numbers, (1..=14).collect::<Vec<_>>());
    let on = |proposal: &Assembled, number: u32| {
        let mut weeks = proposal.calendar.weeks.iter();
        weeks
            .find(|row| row.number == number)
            .map(|row| row.starts_on)
    };
    let proposal = outline.scan(None).unwrap();
    assert!(proposal.passing, "{:?}", proposal.not_shown);
    assert_eq!(on(&proposal, 3), Some(day("2026-09-22")));
    // A reader that took the other one isn't believed.
    answer.weeks[2].week = 1;
    let proposal = outline.propose(&answer, &outline.sources, None).unwrap();
    assert_eq!(on(&proposal, 1), Some(day("2026-09-08")));
    assert_eq!(on(&proposal, 3), None);
}

/// Hundreds of weeks are no outline of one course: nothing is read from them, and nothing is
/// counted.
#[test]
fn an_outline_of_hundreds_of_weeks_is_not_read() {
    let of = |count: i64| {
        let week = |at: i64| {
            let on = add_days(day("2026-09-08"), 7 * (at % 14)).format("%b %-d");
            format!("Week {} ({on}): topic {at}\n", 1 + at % 14)
        };
        let weeks: String = (0..count).map(week).collect();
        scanned_on(&fall(&format!("{FIRST}{LAST}"), &weeks), FALL)
    };
    assert!(of(42).is_some());
    assert!(of(420).is_none());
}
