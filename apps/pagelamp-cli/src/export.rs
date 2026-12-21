//! `pagelamp export ics`: a calendar file of the deadlines, exams and study plan tasks ahead.

use std::path::PathBuf;

use clap::ValueEnum;
use pagelamp_app::{App, CalendarExport, CalendarExportOptions};

use crate::print_json;

/// The language of a calendar file's fixed words ("Final exam", "check the dates").
#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum LangArg {
    En,
    #[value(name = "zh-CN")]
    ZhCn,
}

impl LangArg {
    fn locale(self) -> &'static str {
        match self {
            LangArg::En => "en",
            LangArg::ZhCn => "zh-CN",
        }
    }
}

/// What `export ics` was asked.
pub(crate) struct IcsArgs {
    pub out: Option<PathBuf>,
    pub no_deadlines: bool,
    pub no_exams: bool,
    pub no_plan: bool,
    pub done: bool,
    pub feeds: bool,
    pub lang: LangArg,
}

/// The file on stdout, or written to `--out`; what is in it on stderr (or, with --json, the
/// export as JSON).
pub(crate) fn export_ics(app: &App, args: IcsArgs, json: bool) -> anyhow::Result<()> {
    let options = CalendarExportOptions {
        deadlines: !args.no_deadlines,
        exams: !args.no_exams,
        plan_tasks: !args.no_plan,
        include_done: args.done,
        include_feed_entries: args.feeds,
        locale: args.lang.locale().into(),
    };
    let export = match &args.out {
        Some(path) => app.save_calendar_ics(path, &options)?,
        None => app.calendar_ics(&options)?,
    };
    match (&args.out, json) {
        (Some(path), true) => print_json(&serde_json::json!({
            "written": path,
            "deadlines": export.deadlines,
            "exams": export.exams,
            "plan_tasks": export.plan_tasks,
            "feed_deadlines_left_out": export.feed_deadlines_left_out,
        })),
        (None, true) => print_json(&export),
        (Some(path), false) => {
            eprintln!("{}", counts(&export));
            eprintln!(
                "Wrote {}. Import it into your calendar app; it is a copy that PageLamp doesn't update or delete.",
                path.display()
            );
            Ok(())
        }
        (None, false) => {
            print!("{}", export.ics);
            eprintln!("{}", counts(&export));
            Ok(())
        }
    }
}

/// "3 deadlines, 1 exam, 5 plan tasks", and the feed's deadlines left out.
fn counts(export: &CalendarExport) -> String {
    let of = |n: u32, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut line = format!(
        "{}, {}, {}.",
        of(export.deadlines, "deadline", "deadlines"),
        of(export.exams, "exam", "exams"),
        of(export.plan_tasks, "plan task", "plan tasks"),
    );
    if export.feed_deadlines_left_out > 0 {
        line.push_str(&format!(
            " Left out: {} from a calendar feed, which your calendar app has already (--feeds adds them).",
            of(export.feed_deadlines_left_out, "deadline", "deadlines")
        ));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counts_in_words() {
        let export = |deadlines, exams, plan_tasks, feed_deadlines_left_out| CalendarExport {
            ics: String::new(),
            deadlines,
            exams,
            plan_tasks,
            feed_deadlines_left_out,
        };
        assert_eq!(
            counts(&export(3, 1, 0, 0)),
            "3 deadlines, 1 exam, 0 plan tasks."
        );
        assert_eq!(
            counts(&export(1, 2, 1, 2)),
            "1 deadline, 2 exams, 1 plan task. Left out: 2 deadlines from a calendar feed, which your calendar app has already (--feeds adds them)."
        );
    }
}
