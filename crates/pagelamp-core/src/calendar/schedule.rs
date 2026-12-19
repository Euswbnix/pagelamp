//! Whether a material that has changed still gives a week its day (docs/design/
//! v0.3-course-calendar.md §7.8). A teacher who fills in the topics of a schedule during the term
//! changes the words of its rows, and not the weeks.

use chrono::{Datelike, NaiveDate};

use super::scan::cell_table;
use super::text::TextPart;
use super::validate::{DateEvidence, MAX_QUOTE_CHARS, heads_week_column};
use super::wording::{cell_number, headings_at, row_number, week_dates};
use crate::dates::parse::{
    DateMention, NumericOrder, find_dates, leading_week_number, normalise, numeric_order,
    week_number,
};

/// Between the number and the day of a row whose cells are one a line are at most so many lines.
const MAX_ROW_LINES: usize = 8;

/// The lines of a material, in which the rows of its schedule are looked for. Each is read once,
/// under the headings above it: a long material has thousands of them.
pub struct Schedule {
    lines: Vec<Line>,
    order: Option<NumericOrder>,
}

/// A line, or a whole row of a table with one cell a line.
struct Line {
    /// The number of the week whose row this is.
    week: Option<u32>,
    /// The days it gives as that week's, and not in its topic.
    days: Vec<DateMention>,
    /// All its dates.
    dates: Vec<DateMention>,
    /// It starts with a week's number ("Week 2: Cells") or has nothing else ("2"): also without
    /// headings above it.
    number: Option<u32>,
    /// It has only that number.
    is_number: bool,
    /// A cell with the day, for the number in another line.
    is_day: bool,
}

impl Schedule {
    pub fn of(parts: &[TextPart]) -> Schedule {
        let texts: Vec<String> = parts.iter().map(|part| normalise(&part.text)).collect();
        let order = numeric_order(&texts.join("\n"));
        let texts: Vec<&str> = texts.iter().flat_map(|text| text.lines()).collect();
        let (mut headings, mut week_column) = (None, None);
        let mut lines = Vec::new();
        let mut at = 0;
        while at < texts.len() {
            headings = headings_at(&texts, at).or(headings);
            week_column = Some(texts[at])
                .filter(|line| heads_week_column(line))
                .or(week_column);
            if let Some((heading, rows)) = cell_table(&texts, at, order) {
                let columns: Vec<String> = heading.iter().map(|cell| cell.to_string()).collect();
                at += heading.len();
                for row in rows {
                    at += row.len();
                    lines.push(Line::of_cells(&row, &columns, order));
                }
                continue;
            }
            // (No row that was quoted is longer.)
            let line: String = texts[at].trim().chars().take(MAX_QUOTE_CHARS).collect();
            if !line.is_empty() {
                lines.push(Line::of(&line, headings.as_deref(), week_column, order));
            }
            at += 1;
        }
        Schedule { lines, order }
    }

    /// Whether a row has this number and this day, whatever else it says now. The row's `words`
    /// as they were tell which of the two comes first, and whether the day follows from the other
    /// rows: then one without a day of its own will do.
    pub fn has_week(&self, week: u32, day: NaiveDate, words: &DateEvidence) -> bool {
        let is_it = |date: &DateMention| {
            (date.start.month, date.start.day) == (day.month(), day.day())
                && date.start.year.is_none_or(|year| year == day.year())
        };
        let quote = normalise(words.quote.as_deref().unwrap_or_default());
        let date = find_dates(&quote, self.order).into_iter().find(is_it);
        let day_first = date.is_some_and(|date| !has_number(&quote[..date.range.start], week));
        self.lines.iter().enumerate().any(|(at, line)| {
            if line.days.iter().any(is_it) {
                return line.week == Some(week)
                    || line.is_day && self.week_beside(at, day_first) == Some(week);
            }
            // "Week 5: Midterm test (October 6)": the test is on the day of the week.
            let is_tests = line.number == Some(week) && line.dates.iter().any(is_it);
            line.days.is_empty() && (is_tests || words.derived && self.has_undated(week, at))
        })
    }

    /// The number of the row whose day is the line `at`, in a table with one cell a line.
    fn week_beside(&self, at: usize, day_first: bool) -> Option<u32> {
        let is_cell = |line: &&Line| line.number.is_some() || line.is_day;
        let (before, after) = (self.lines[..at].iter().rev(), self.lines[at + 1..].iter());
        let cell = match day_first {
            true => after.take(MAX_ROW_LINES).find(is_cell),
            false => before.take(MAX_ROW_LINES).find(is_cell),
        };
        cell?.number
    }

    /// Whether the line `at` starts a row with this number that has no day, also not in one of the
    /// lines before the next number.
    fn has_undated(&self, week: u32, at: usize) -> bool {
        let is_cell = |line: &&Line| line.number.is_some() || line.is_day;
        let mut after = self.lines[at + 1..].iter().take(MAX_ROW_LINES);
        let line = &self.lines[at];
        match line.number {
            Some(number) if line.is_number => {
                number == week && after.find(is_cell).is_none_or(|next| !next.is_day)
            }
            _ => line.week == Some(week),
        }
    }
}

impl Line {
    fn of(
        line: &str,
        columns: Option<&[String]>,
        week_column: Option<&str>,
        order: Option<NumericOrder>,
    ) -> Line {
        let dates = find_dates(line, order);
        let mut days = week_dates(line, columns, order).dates;
        let opening = dates
            .first()
            .filter(|first| !line[..first.range.start].contains(char::is_alphanumeric));
        // "September 15: Week 2, quiz on November 30": no word about a quiz makes it a deadline.
        let before_number = opening.filter(|day| {
            let rest = line[day.range.end..].trim_start_matches(|c: char| !c.is_alphanumeric());
            row_number(rest, None).is_some() && !days.contains(day)
        });
        days.extend(before_number.cloned());
        // "28 oct. | Semaine de lecture": 28 is a day.
        let leading = || {
            leading_week_number(line, week_column)
                .filter(|_| opening.is_none() || week_number(line).is_some())
        };
        let week = row_number(line, columns).or_else(leading);
        // "Sept 22", "Sept 22, Sept 24", "Sept 22, 10:00-12:00"
        let is_day = opening.is_some() && week.is_none();
        if is_day {
            // (Under headings with the date last, a row's last date is the only one.)
            days = week_dates(line, None, order).dates;
        }
        Line {
            week,
            days,
            dates,
            number: row_number(line, None).or_else(|| cell_number(line)),
            is_number: cell_number(line).is_some(),
            is_day,
        }
    }

    /// A row of a table with one cell a line, read as the scan reads it.
    fn of_cells(cells: &[&str], columns: &[String], order: Option<NumericOrder>) -> Line {
        let row = cells.join("\n");
        let number = cells.first().and_then(|cell| cell_number(cell));
        Line {
            week: number,
            days: week_dates(&row, Some(columns), order).dates,
            dates: find_dates(&row, order),
            number,
            is_number: false,
            is_day: false,
        }
    }
}

fn has_number(text: &str, number: u32) -> bool {
    let mut numbers = text.split(|c: char| !c.is_ascii_digit());
    numbers.any(|digits| digits.parse() == Ok(number))
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn schedule(text: &str) -> Schedule {
        Schedule::of(&[TextPart {
            locator: None,
            text: text.into(),
        }])
    }

    /// A row's words as a reader quoted them: its cells in one line.
    fn words(row: &str, derived: bool) -> DateEvidence {
        DateEvidence {
            material_id: "m".into(),
            title: "Outline".into(),
            locator: None,
            quote: Some(row.trim().replace('\n', " ")),
            url: None,
            derived,
        }
    }

    /// How a schedule can look: its heading, and a row with a number, a day and a topic.
    type Layout = (&'static str, fn(u32, NaiveDate, &str) -> String);
    const LAYOUTS: &[Layout] = &[
        ("Schedule\n\n", |week, on, topic| {
            format!("Week {week} ({}): {topic}\n", on.format("%B %-d, %Y"))
        }),
        (
            "| Week | Topic | Date |\n| --- | --- | --- |\n",
            |week, on, topic| format!("| {week} | {topic} | {} |\n", on.format("%b %-d")),
        ),
        (
            "| Week | Date | Topic |\n| --- | --- | --- |\n",
            |week, on, topic| format!("| Week {week} | {} | {topic} |\n", on.format("%b %-d")),
        ),
        ("Week  Date  Topic\n", |week, on, topic| {
            format!("{week}  {}  {topic}\n", on.format("%b %-d"))
        }),
        ("Schedule\n\n", |week, on, topic| {
            format!("{}: Week {week}, {topic}\n", on.format("%B %-d, %Y"))
        }),
        // The number is in the second column.
        (
            "| Date | Week | Topic |\n| --- | --- | --- |\n",
            |week, on, topic| format!("| {} | {week} | {topic} |\n", on.format("%b %-d")),
        ),
        // One cell a line.
        ("Week\nDate\nTopic\n", |week, on, topic| {
            format!("{week}\n{}\n{topic}\n", on.format("%b %-d"))
        }),
        ("Week\nTopic\nDate\n", |week, on, topic| {
            format!("{week}\n{topic}\n{}\n", on.format("%b %-d, %Y"))
        }),
        ("Date\nWeek\nTopic\n", |week, on, topic| {
            format!("{}\nWeek {week}\n{topic}\n", on.format("%A, %B %-d"))
        }),
        ("周次\n日期\n主题\n", |week, on, topic| {
            format!("第{week}周\n{}\n{topic}\n", on.format("%-m月%-d日"))
        }),
        // The cell has more than the day.
        ("Week\nDates\nTopic\n", |week, on, topic| {
            cells(&[&week.to_string(), &two_days(on), topic])
        }),
        ("Week\nTopic\nDates\n", |week, on, topic| {
            cells(&[&week.to_string(), topic, &two_days(on)])
        }),
        ("Week\nDate\nTopic\n", |week, on, topic| {
            let day = on.format("Week of %b %-d").to_string();
            cells(&[&week.to_string(), &day, topic])
        }),
        ("Week\nDate\nTopic\n", |week, on, topic| {
            let day = on.format("%b %-d, 10:00-12:00").to_string();
            cells(&[&week.to_string(), &day, topic])
        }),
        ("Week\nDate\nTopic\n", |week, on, topic| {
            let day = on.format("Lecture: %b %-d (online)").to_string();
            cells(&[&week.to_string(), &day, topic])
        }),
        // A number between the week's and the day.
        ("Week\nPage\nDate\nTopic\n", |week, on, topic| {
            let (page, day) = (week + 30, on.format("%b %-d").to_string());
            cells(&[&week.to_string(), &page.to_string(), &day, topic])
        }),
    ];

    /// Cells with a line each; an empty one leaves no line.
    fn cells(cells: &[&str]) -> String {
        let cells = cells.iter().filter(|cell| !cell.is_empty());
        cells.map(|cell| format!("{cell}\n")).collect()
    }

    /// "Sep 22, Sep 24"
    fn two_days(on: NaiveDate) -> String {
        let second = on + TimeDelta::days(2);
        format!("{}, {}", on.format("%b %-d"), second.format("%b %-d"))
    }

    /// A week's number, its day and its topic.
    type Row = (u32, NaiveDate, String);

    /// Twenty-four rows from September 8: a year's course.
    fn rows() -> Vec<Row> {
        let on = |week: u32| day("2026-09-08") + TimeDelta::weeks(i64::from(week) - 1);
        (1..=24)
            .map(|week| (week, on(week), format!("Topic {week}")))
            .collect()
    }

    #[test]
    fn a_week_is_there_while_a_row_gives_it_the_same_day() {
        for (heading, row) in LAYOUTS {
            let text = |rows: &[Row]| {
                let rows = rows.iter().map(|(week, on, topic)| row(*week, *on, topic));
                format!("{heading}{}", rows.collect::<String>())
            };
            let all = rows();
            for at in [1, 2, 9, 11, 16, 22] {
                let (week, on, topic) = all[at].clone();
                let before = words(&row(week, on, &topic), false);
                let has = |change: &dyn Fn(&mut Vec<Row>)| {
                    let mut rows = all.clone();
                    change(&mut rows);
                    schedule(&text(&rows)).has_week(week, on, &before)
                };
                let what = format!("{heading:?}, week {week}");
                assert!(has(&|_| {}), "{what}");
                // Another topic, none, and one with a date and numbers of its own.
                for topic in ["Cells and genes", "", "Quiz on November 30, chapter 3"] {
                    assert!(has(&|rows| rows[at].2 = topic.into()), "{what}: {topic:?}");
                    let has_others = |rows: &mut Vec<Row>| {
                        for row in rows {
                            row.2 = topic.into();
                        }
                    };
                    assert!(has(&has_others), "{what}: all {topic:?}");
                }
                // A second row with its number, before or after it.
                let second = (week, on + TimeDelta::days(2), "Lab".to_string());
                assert!(has(&|rows| rows.insert(at + 1, second.clone())), "{what}");
                assert!(has(&|rows| rows.insert(at, second.clone())), "{what}");

                // The row a week later, alone or with all that follow.
                let later = |row: &mut Row| row.1 += TimeDelta::weeks(1);
                assert!(!has(&|rows| later(&mut rows[at])), "{what}");
                assert!(
                    !has(&|rows| rows[at..].iter_mut().for_each(later)),
                    "{what}"
                );
                // Another number for the day, alone or with all that follow.
                let next = |row: &mut Row| row.0 += 1;
                assert!(!has(&|rows| next(&mut rows[at])), "{what}");
                assert!(!has(&|rows| rows[at..].iter_mut().for_each(next)), "{what}");
                // The row is gone.
                assert!(!has(&|rows| drop(rows.remove(at))), "{what}");
            }
        }
    }
    /// The day is in the material, and not as the day of the week it was quoted for.
    #[test]
    fn a_day_that_isnt_the_weeks_own_any_more_is_gone() {
        let rows = [
            // The row moved, and its topic names the old day.
            "Week 3 (September 29, 2026): quiz on September 22, 2026",
            "| 3 | Quiz on September 22, 2026 | September 29, 2026 |",
            "3\nSeptember 29, 2026\nQuiz on September 22, 2026",
            "3\nQuiz on September 22, 2026\nSeptember 29, 2026",
            "3\nTutorials start on September 22, 2026\nSeptember 29, 2026",
            // The week has another day, and the old one has no number.
            "3\nSeptember 15, 2026\nKiln\nSeptember 22, 2026\nGlaze",
            // Another year.
            "Week 3 (September 22, 2027): Kiln",
            "3\nSeptember 22, 2027\nKiln",
            // The row has no day any more.
            "Week 3: Kiln",
            "3\nKiln",
            "September 22, 2026: Kiln",
            "September 22, 2026\nKiln",
            "September 22, 2026: quiz about Week 3",
        ];
        for before in [
            "Week 3 (September 22, 2026): Kiln",
            "3\nKiln\nSeptember 22, 2026",
        ] {
            let has = |row: &str| {
                let text = format!("2\nClay\n{row}\n4\nFiring\n");
                schedule(&text).has_week(3, day("2026-09-22"), &words(before, false))
            };
            assert!(has("Week 3 (September 22, 2026): Glaze"));
            assert!(has("3\nGlaze\nSeptember 22, 2026"));
            for row in rows {
                assert!(!has(row), "{before:?}: {row:?}");
            }
        }
    }

    /// "10 Nov" starts with a day, also under "Week".
    #[test]
    fn a_day_at_the_start_of_a_line_is_no_number() {
        let has = |row: &str| {
            let text = format!("Week Topic\n9 Clay\n{row}\n11 Firing\n");
            let before = words("10 Nov 10 Kiln", false);
            schedule(&text).has_week(10, day("2026-11-10"), &before)
        };
        assert!(has("10 Nov 10 Glaze"));
        assert!(!has("10 Nov Glaze"));
        assert!(!has("10 Nov: Glaze"));
    }

    /// Under their headings, the cells of a row are told apart.
    #[test]
    fn a_cell_gives_the_day_of_the_week_only_in_its_column() {
        let has = |text: &str| {
            let before = words("3\nSept 22\nKiln", false);
            schedule(text).has_week(3, day("2026-09-22"), &before)
        };
        let dated = |row: &str| {
            has(&format!(
                "Week\nDate\nTopic\n2\nSept 15\nClay\n{row}\n4\nSept 29\nFiring\n"
            ))
        };
        assert!(dated("3\nSept 22\nQuiz on September 24"));
        assert!(!dated("3\nSept 24\nQuiz on September 22"));
        assert!(!dated("3\nSept 24\nTutorials start on September 22"));
        // The test of a week without another day.
        let undated = |row: &str| has(&format!("Week\nTopic\n2\nClay\n{row}\n4\nFiring\n"));
        assert!(undated("3\nMidterm test on September 22"));
        assert!(!undated("3\nMidterm test on September 24"));
    }

    /// The scan reads such a table only up to a row with a line too many. The rows below are read
    /// line by line.
    #[test]
    fn the_rows_below_a_topic_of_two_lines_are_read_too() {
        let day_second: fn(&str, &str) -> String = |topic, days| {
            format!(
                "Week\nDates\nTopic\n1\nSept 8, Sept 10\nClay\nReading: chapter 2\n\
                 2\nSept 15, Sept 17\nKiln\n3\n{days}\n{topic}\n4\nSept 29, Oct 1\nFiring\n"
            )
        };
        let day_last: fn(&str, &str) -> String = |topic, days| {
            format!(
                "Week\nTopic\nDates\n1\nClay\nReading: chapter 2\nSept 8, Sept 10\n\
                 2\nKiln\nSept 15, Sept 17\n3\n{topic}\n{days}\n4\nFiring\nSept 29, Oct 1\n"
            )
        };
        let has = |week: u32, on: &str, text: &str| {
            let before = words(&format!("{week}\n{}\nGlass", two_days(day(on))), false);
            schedule(text).has_week(week, day(on), &before)
        };
        for text in [day_second, day_last] {
            for days in [
                "Sept 22, Sept 24",
                "Sept 22, 10:00-12:00",
                "Sept 22 (online)",
            ] {
                let text = text("Glaze", days);
                assert!(has(3, "2026-09-22", &text), "{text}");
                assert!(has(4, "2026-09-29", &text), "{text}");
                assert!(!has(4, "2026-09-22", &text), "{text}");
                assert!(!has(3, "2026-09-29", &text), "{text}");
            }
            // The second of two days too, and no day that the topic names.
            assert!(has(3, "2026-09-24", &text("Glaze", "Sept 22, Sept 24")));
            let moved = text("Quiz on September 22", "Sept 24, Sept 25");
            assert!(!has(3, "2026-09-22", &moved), "{moved}");
            let moved = text("Glaze", "Sept 24: quiz on September 22");
            assert!(!has(3, "2026-09-22", &moved), "{moved}");
        }
    }

    /// "Week 5: Midterm test (October 6)" is still week 5 on October 6. The day of a test or of work
    /// that is due says nothing about a week with another day.
    #[test]
    fn a_test_on_the_weeks_own_day_leaves_the_week_there() {
        let before = words("Week 5: Firing (October 6)", false);
        let has = |row: &str| {
            let text =
                format!("Week 4: Glazes (September 29)\n{row}\nWeek 6: Review (October 13)\n");
            schedule(&text).has_week(5, day("2026-10-06"), &before)
        };
        assert!(has("Week 5: Midterm test (October 6)"));
        assert!(has("Week 5: Quiz 1, glass (October 6)"));
        assert!(!has("Week 5: Midterm test (October 8)"));
        assert!(!has("Week 6: Midterm test (October 6)"));
        assert!(!has("Midterm test (October 6)"));
        // It moved, and its test is on the old day.
        assert!(!has("Week 5 (October 8): Midterm test on October 6"));
    }

    /// The day of a week follows from the other rows, and its topic has the day of a test or of
    /// work that is due; so does a table of those below the last row.
    #[test]
    fn the_day_of_a_test_is_no_other_day_for_the_week() {
        let has = |row: &str, below: &str| {
            let text = format!("Week 1 (Sept 8): Clay\nWeek 2: Kiln\n{row}\n{below}");
            let before = words("Week 3: Glass", true);
            schedule(&text).has_week(3, day("2026-09-22"), &before)
        };
        assert!(has("Week 3: Glaze", ""));
        assert!(has("Week 3: Midterm test (September 24)", ""));
        assert!(has("Week 3: Glaze. Assignment 1 due October 2", ""));
        assert!(has("Week 3: Glaze", "Quiz 1\nOctober 2\n"));
        assert!(!has("Week 3: Glaze (September 29)", ""));
        assert!(!has("Week 3 (September 29): Glaze", ""));
    }

    /// Only the first row has a date, and the others count from it.
    #[test]
    fn a_week_whose_day_follows_from_the_other_rows_needs_its_number_only() {
        let on = day("2026-09-22");
        let layouts = [
            (
                "",
                "Week 3: Kiln",
                ["Week 3: Glaze", "Week 3", "Week 4: Kiln"],
            ),
            ("Week\nTopic\n", "3\nKiln", ["3\nGlaze", "3", "4\nKiln"]),
            (
                "Week  Topic\n",
                "3  Kiln work",
                ["3  Glaze work", "3  Glazes", "4  Kiln work"],
            ),
            // Cells that can't be told apart.
            (
                "Week Topic\n",
                "3 Kiln work",
                ["3 Glaze work", "3 Glazes", "4 Kiln work"],
            ),
        ];
        for (heading, row, [other, short, renumbered]) in layouts {
            let before = words(row, true);
            let has = |row: &str| {
                let text = format!("{heading}1\nSept 8\nClay\n{row}\n5\nFiring\n");
                schedule(&text).has_week(3, on, &before)
            };
            for row in [row, other, short] {
                assert!(has(row), "{heading:?} {row:?}");
            }
            assert!(!has(renumbered) && !has(""), "{heading:?}");
            // It has a day of its own now: that one, or another.
            let dated = |day: &str| match heading {
                "Week\nTopic\n" => format!("3\nKiln\n{day}"),
                _ => format!("{row} {day}"),
            };
            assert!(has(&dated("(Sept 22)")), "{heading:?}");
            assert!(!has(&dated("(Sept 29)")), "{heading:?}");
        }
    }
}
