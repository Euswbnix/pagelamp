//! Outlines in close words: one line decides whether a date is the course's. Each says what the
//! scan makes of it: the dates it passes with, or what it lists.

use super::assemble::Assembled;
use super::proof::NotShownCode;
use super::reading::tests::{FALL, inputs};
use super::scan;
use crate::dates::add_days;
use crate::dates::parse::normalise;

/// "09-08..12-03", and with what is listed "09-08..12-03 LastClass"; "nothing" without one.
fn result(found: Option<Assembled>) -> String {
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

fn read(text: &str) -> String {
    let text = format!("DEMO101 Demo, Fall 2026\n{text}");
    result(inputs(&[("outline", &text)], FALL).scan(None))
}

const EXAMS: &str = "Final exam period: December 9 to 22, 2026.\n";

/// The days of class from `first` on, as "Week 3 (Sep 22)" and their topics, the first and the
/// last one's given.
fn rows(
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

fn in_words(week: i64, on: &str, topic: &str) -> String {
    format!("Week {week} ({on}): {topic}")
}

fn in_cells(week: i64, on: &str, topic: &str) -> String {
    format!("{week} | {on} | {topic}")
}

const TWICE: [&str; 2] = ["2026-09-08", "2026-09-10"];
const ONCE: [&str; 1] = ["2026-09-08"];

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
