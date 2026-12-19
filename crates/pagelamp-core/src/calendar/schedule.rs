//! Whether a material that has changed still gives a week its day (docs/design/
//! v0.3-course-calendar.md §7.8). A teacher who fills in the topics of a schedule during the term
//! changes the words of its rows, and not the weeks.

use chrono::{Datelike, NaiveDate};

use super::text::TextPart;
use super::validate::{DateEvidence, MAX_QUOTE_CHARS, heads_week_column};
use super::wording::{cell_number, headings_at, is_date_cell, row_number, week_dates};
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

struct Line {
    /// The number of the week whose row this is.
    week: Option<u32>,
    /// The days it gives as that week's, and not in its topic.
    days: Vec<DateMention>,
    has_dates: bool,
    /// It starts with a week's number ("Week 2: Cells") or has nothing else ("2"): also without
    /// headings above it.
    number: Option<u32>,
    /// It has only a date.
    is_day: bool,
}

impl Schedule {
    pub fn of(parts: &[TextPart]) -> Schedule {
        let texts: Vec<String> = parts.iter().map(|part| normalise(&part.text)).collect();
        let order = numeric_order(&texts.join("\n"));
        let texts: Vec<&str> = texts.iter().flat_map(|text| text.lines()).collect();
        let (mut headings, mut week_column) = (None, None);
        let mut lines = Vec::new();
        for (at, line) in texts.iter().enumerate() {
            headings = headings_at(&texts, at).or(headings);
            week_column = Some(*line)
                .filter(|line| heads_week_column(line))
                .or(week_column);
            // (No row that was quoted is longer.)
            let line: String = line.trim().chars().take(MAX_QUOTE_CHARS).collect();
            if line.is_empty() {
                continue;
            }
            let (dates, columns) = (find_dates(&line, order), headings.as_deref());
            let mut days = week_dates(&line, columns, order).dates;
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
                leading_week_number(&line, week_column)
                    .filter(|_| opening.is_none() || week_number(&line).is_some())
            };
            lines.push(Line {
                week: row_number(&line, columns).or_else(leading),
                days,
                has_dates: !dates.is_empty(),
                number: row_number(&line, None).or_else(|| cell_number(&line)),
                is_day: is_date_cell(&line, order),
            });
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
            words.derived && !line.has_dates && self.has_undated(week, at)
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
        match self.lines[at].number {
            Some(number) => number == week && after.find(is_cell).is_none_or(|next| !next.is_day),
            None => self.lines[at].week == Some(week),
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
    ];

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
