//! `pagelamp deadlines`: the deadlines ahead, numbered, and ticking one done or not done.

use pagelamp_app::App;
use pagelamp_core::model::DoneBy;
use pagelamp_core::views::{AsOf, Deadline};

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
