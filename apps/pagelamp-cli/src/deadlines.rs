//! `pagelamp deadlines`: the exams and deadlines ahead, the deadlines numbered, and ticking one
//! done or not done.

use chrono::NaiveDate;
use pagelamp_app::App;
use pagelamp_core::model::DoneBy;
use pagelamp_core::views::{AsOf, Deadline, ExamAhead, ExamAheadKind, ExamAheadState};

use crate::print_json;

/// What `deadlines` was asked.
pub(crate) struct DeadlineArgs {
    pub days: u32,
    pub course: Option<String>,
    pub all: bool,
    pub done: Option<String>,
    pub reopen: Option<String>,
}

/// List the deadlines, or tick one (`--done`, `--reopen`: a number from the listing with the same
/// filters, `--reopen` from the `--all` one, or an event id from `--json`).
pub(crate) fn deadlines(app: &App, args: DeadlineArgs, json: bool) -> anyhow::Result<()> {
    let change = match (&args.done, &args.reopen) {
        (Some(which), None) => Some((which.as_str(), true)),
        (None, Some(which)) => Some((which.as_str(), false)),
        _ => None,
    };
    // Done ones are listed with --all only, so a number for --reopen counts in that listing.
    let all = args.all || args.reopen.is_some();
    let rows = listing(app, &args, all)?;
    let Some((which, done)) = change else {
        if json {
            return print_json(&rows);
        }
        print_exams(&exams(app, &args)?);
        print_rows(&rows, all);
        return Ok(());
    };
    let event_id = match which.parse::<usize>() {
        Ok(n) => match n.checked_sub(1).and_then(|i| rows.get(i)) {
            Some(row) => row.event.id.clone(),
            None => anyhow::bail!(
                "there is no deadline {n} in this listing (it has {}): run `{} deadlines{}` to see the numbers",
                rows.len(),
                pagelamp_core::brand::CLI_NAME,
                if all { " --all" } else { "" }
            ),
        },
        Err(_) => which.to_string(),
    };
    let row = app.set_deadline_done(&event_id, done)?;
    if json {
        return print_json(&row);
    }
    let title = &row.event.title;
    match row.done {
        Some(mark) if mark.by == DoneBy::Student => println!("Done: {title}"),
        Some(mark) => println!("Done: {title} ({})", said_by(mark.by)),
        None => println!("Open: {title}"),
    }
    Ok(())
}

/// The deadlines of the next `days` days (of one course or all), done ones with `all`.
fn listing(app: &App, args: &DeadlineArgs, all: bool) -> anyhow::Result<Vec<Deadline>> {
    let mut rows = app.list_deadlines(args.course.as_deref(), args.days, 0)?;
    rows.retain(|row| row.event.kind.is_deadline() && (all || row.is_open()));
    Ok(rows)
}

/// The exams ahead in the same window (of the one course with `--course`).
fn exams(app: &App, args: &DeadlineArgs) -> anyhow::Result<Vec<ExamAhead>> {
    let mut rows = app.exams_ahead(args.days)?;
    if let Some(course) = &args.course
        && !rows.is_empty()
    {
        let id = app.course_overview(course)?.course.id;
        rows.retain(|row| row.course_id == id);
    }
    Ok(rows)
}

/// "Exams ahead: DEMO101 final exam Wed Dec 16, in 5 days", a line for each, then a blank one.
fn print_exams(rows: &[ExamAhead]) {
    for (n, row) in rows.iter().enumerate() {
        let lead = if n == 0 { "Exams ahead:" } else { "" };
        println!("{lead:<12} {}", exam_line(row));
    }
    if !rows.is_empty() {
        println!();
    }
}

fn exam_line(row: &ExamAhead) -> String {
    let course = row.course_code.as_deref().unwrap_or(&row.course_name);
    let day = |date: NaiveDate| date.format("%a %b %-d").to_string();
    let when = match row.days_left {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        n => format!("in {n} days"),
    };
    let (start, end) = (day(row.starts_on), day(row.ends_on));
    let what = match (row.kind, row.state) {
        (ExamAheadKind::FinalExam, _) => format!("final exam {start}, {when}"),
        (ExamAheadKind::ExamsEnd, _) => format!("exams end {start}, {when}"),
        (ExamAheadKind::ExamPeriod, ExamAheadState::Running) => {
            format!("exam period until {end}")
        }
        (ExamAheadKind::ExamPeriod, _) => format!("exam period {start} to {end}, starts {when}"),
    };
    let doubt = if row.in_doubt {
        " (check the dates)"
    } else {
        ""
    };
    format!("{course} {what}{doubt}")
}

fn print_rows(rows: &[Deadline], all: bool) {
    if rows.is_empty() {
        println!(
            "{}",
            if all {
                "No deadlines."
            } else {
                "Nothing open is due."
            }
        );
        return;
    }
    let at = AsOf::now_local();
    for (n, row) in rows.iter().enumerate() {
        let when = row
            .event
            .when()
            .map(|t| at.local(t).format("%a %m-%d %H:%M").to_string())
            .unwrap_or_default();
        let course = row
            .course_code
            .as_deref()
            .or(row.course_name.as_deref())
            .unwrap_or("-");
        let done = match row.done {
            Some(mark) => format!("  ✓ {}", said_by(mark.by)),
            None => String::new(),
        };
        println!(
            "{:>3}. {when}  {course:<12} {}{done}",
            n + 1,
            row.event.title
        );
    }
}

/// Who says a deadline is done, in words.
fn said_by(by: DoneBy) -> &'static str {
    match by {
        DoneBy::Student => "done",
        DoneBy::Submitted => "submitted on Canvas",
        DoneBy::Excused => "excused on Canvas",
        DoneBy::MarkedComplete => "marked done on Canvas",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exam(kind: ExamAheadKind, state: ExamAheadState, days_left: u32) -> ExamAhead {
        ExamAhead {
            course_id: "folder:demo/course/DEMO101".into(),
            course_code: Some("DEMO101".into()),
            course_name: "Demo course".into(),
            kind,
            starts_on: NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
            ends_on: NaiveDate::from_ymd_opt(2026, 12, 22).unwrap(),
            days_left,
            state,
            in_doubt: false,
        }
    }

    #[test]
    fn an_exam_ahead_in_words() {
        use ExamAheadKind::*;
        use ExamAheadState::*;
        assert_eq!(
            exam_line(&exam(FinalExam, Upcoming, 5)),
            "DEMO101 final exam Mon Dec 14, in 5 days"
        );
        assert_eq!(
            exam_line(&exam(ExamsEnd, Upcoming, 1)),
            "DEMO101 exams end Mon Dec 14, tomorrow"
        );
        assert_eq!(
            exam_line(&exam(ExamPeriod, Today, 0)),
            "DEMO101 exam period Mon Dec 14 to Tue Dec 22, starts today"
        );
        let mut running = exam(ExamPeriod, Running, 0);
        running.in_doubt = true;
        running.course_code = None;
        assert_eq!(
            exam_line(&running),
            "Demo course exam period until Tue Dec 22 (check the dates)"
        );
    }
}
