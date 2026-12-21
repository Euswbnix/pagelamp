//! Export to a calendar app: an iCalendar file (RFC 5545) of the deadlines ahead, the exams ahead
//! (`views::exams_ahead`) and the newest study plan's tasks, from the start of the student's day
//! on. Titles, dates, course codes and names, and links only: never material text, nor a plan
//! task's description (a model's text may quote a material). No alarms (the calendar app
//! decides), and every event is transparent (none makes the student busy). No METHOD: a file to
//! import, not a calendar message (iTIP).
//!
//! UIDs are stable across exports, so importing a newer file updates the same events where the
//! calendar app supports it: `<kind>-<first 16 hex digits of SHA-256(key)>@pagelamp`, the key's
//! fields joined by NUL (an event's id; "final-exam" or "exam-period" and the course id; a plan
//! task's course, title and day, and its place among equal ones). Hashing keeps source ids and
//! folder names out of the file.

use std::collections::HashMap;

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Result;
use crate::dates;
use crate::model::{Course, SourceKind, StoredStudyPlan, Timestamp};
use crate::store::Store;
use crate::views::{self, AsOf, Deadline, ExamAhead, ExamAheadKind};

/// What goes into an export.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct CalendarExportOptions {
    /// Deadlines (work due, quizzes, exams and to-dos in the deadline list).
    pub deadlines: bool,
    /// The courses' final exam days and exam periods (`views::exams_ahead`).
    pub exams: bool,
    /// The newest study plan's tasks.
    pub plan_tasks: bool,
    /// Deadlines and plan tasks that are done, too.
    pub include_done: bool,
    /// A calendar feed's deadlines too: they are in the student's calendar already.
    pub include_feed_entries: bool,
    /// The language of the fixed words ("Final exam", "check the dates", the AI label): "en" or
    /// "zh-CN" (anything else: "en").
    pub locale: String,
}

impl Default for CalendarExportOptions {
    fn default() -> Self {
        CalendarExportOptions {
            deadlines: true,
            exams: true,
            plan_tasks: true,
            include_done: false,
            include_feed_entries: false,
            locale: "en".into(),
        }
    }
}

/// The file, and what is in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CalendarExport {
    /// The iCalendar text (CRLF line ends).
    pub ics: String,
    pub deadlines: u32,
    pub exams: u32,
    pub plan_tasks: u32,
    /// Deadlines left out because they come from a calendar feed (`include_feed_entries` off);
    /// 0 when they are in. The apps say "N already in your calendar".
    pub feed_deadlines_left_out: u32,
}

/// The fixed words of an export, in the student's language.
struct Words {
    final_exam: &'static str,
    exam_period: &'static str,
    exams_end: &'static str,
    check_the_dates: &'static str,
    ai_generated: &'static str,
    from_ai_app: &'static str,
    minutes: &'static str,
}

fn words(locale: &str) -> Words {
    if locale.eq_ignore_ascii_case("zh-CN") {
        Words {
            final_exam: "期末考试",
            exam_period: "考试周",
            exams_end: "考试结束",
            check_the_dates: "请核对日期",
            ai_generated: "AI 生成",
            from_ai_app: "由你的 AI 应用生成的学习计划",
            minutes: "分钟",
        }
    } else {
        Words {
            final_exam: "Final exam",
            exam_period: "Exam period",
            exams_end: "End of exams",
            check_the_dates: "check the dates",
            ai_generated: "AI-generated",
            from_ai_app: "Study plan made by your AI app",
            minutes: "min",
        }
    }
}

/// The export for `at` (the student's day starts it), stamped `now`.
pub fn calendar_export(
    store: &Store,
    at: AsOf,
    options: &CalendarExportOptions,
    now: Timestamp,
) -> Result<CalendarExport> {
    let words = words(&options.locale);
    let mut file = IcsFile::new(now);
    let mut export = CalendarExport {
        ics: String::new(),
        deadlines: 0,
        exams: 0,
        plan_tasks: 0,
        feed_deadlines_left_out: 0,
    };
    let courses: HashMap<String, Course> = store
        .list_courses(false)?
        .into_iter()
        .map(|course| (course.id.clone(), course))
        .collect();
    if options.deadlines {
        let feeds: Vec<String> = store
            .list_sources()?
            .into_iter()
            .filter(|source| source.kind == SourceKind::Ical)
            .map(|source| source.id)
            .collect();
        // (The store takes the end as the latest instant it keeps.)
        let all = views::deadlines_between(store, start_of_day(at), DateTime::<Utc>::MAX_UTC)?;
        for deadline in all {
            if !deadline.event.kind.is_deadline() || !(options.include_done || deadline.is_open()) {
                continue;
            }
            if feeds.contains(&deadline.event.source_id) && !options.include_feed_entries {
                export.feed_deadlines_left_out += 1;
                continue;
            }
            if file.deadline(&deadline) {
                export.deadlines += 1;
            }
        }
    }
    if options.exams {
        for exam in views::exams_ahead(store, at, u32::MAX)? {
            file.exam(&exam, &words);
            export.exams += 1;
        }
    }
    if options.plan_tasks
        && let Some(plan) = store.latest_visible_study_plan()?
    {
        let item_courses = store.plan_item_visible_course(&plan.plan.items)?;
        export.plan_tasks = file.plan(&plan, item_courses, &courses, at, options, &words);
    }
    export.ics = file.finish();
    Ok(export)
}

/// The instant the student's day `at.today` starts (in the machine's zone, as the deadline
/// lists take it).
fn start_of_day(at: AsOf) -> Timestamp {
    match at.tz {
        Some(tz) => dates::start_of_day(at.today, &tz),
        None => dates::start_of_day(at.today, &Local),
    }
}

/// The student's day of `time` (in the machine's zone when `at` has none).
fn day_of(at: AsOf, time: Timestamp) -> NaiveDate {
    match at.tz {
        Some(tz) => time.with_timezone(&tz).date_naive(),
        None => time.with_timezone(&Local).date_naive(),
    }
}

/// "CODE: what", the course's name without a code; `what` alone without a course. (A code or a
/// name that is blank is none.)
fn summary(code: Option<&str>, name: Option<&str>, what: &str) -> String {
    match given(code).or_else(|| given(name)) {
        Some(course) => format!("{course}: {what}"),
        None => what.to_string(),
    }
}

/// The words, unless they are blank.
fn given(words: Option<&str>) -> Option<&str> {
    words.map(str::trim).filter(|words| !words.is_empty())
}

/// An iCalendar file being written.
struct IcsFile {
    lines: Vec<String>,
    stamp: String,
    sequence: i64,
}

impl IcsFile {
    fn new(now: Timestamp) -> IcsFile {
        let epoch = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        IcsFile {
            lines: vec![
                "BEGIN:VCALENDAR".into(),
                "VERSION:2.0".into(),
                format!(
                    "PRODID:-//{name}//{name} {version}//EN",
                    name = crate::brand::PRODUCT_NAME,
                    version = env!("CARGO_PKG_VERSION")
                ),
                "CALSCALE:GREGORIAN".into(),
                format!("X-WR-CALNAME:{}", text(crate::brand::PRODUCT_NAME)),
            ],
            stamp: utc_text(now),
            sequence: (now - epoch).num_minutes().max(0),
        }
    }

    /// The deadline's event; none (false) for one with no time to put it at.
    fn deadline(&mut self, deadline: &Deadline) -> bool {
        let event = &deadline.event;
        if event.due_at.is_none() && event.starts_at.is_none() {
            return false;
        }
        let mut lines = vec![
            format!("UID:{}", uid("deadline", &[&event.id])),
            format!(
                "SUMMARY:{}",
                text(&summary(
                    deadline.course_code.as_deref(),
                    deadline.course_name.as_deref(),
                    &event.title
                ))
            ),
        ];
        if let Some(due) = event.due_at {
            lines.push(format!("DTSTART:{}", utc_text(due)));
        } else if let Some(start) = event.starts_at {
            lines.push(format!("DTSTART:{}", utc_text(start)));
            if let Some(end) = event.ends_at.filter(|end| *end > start) {
                lines.push(format!("DTEND:{}", utc_text(end)));
            }
        }
        if let Some(name) = given(deadline.course_name.as_deref()) {
            lines.push(format!("DESCRIPTION:{}", text(name)));
        }
        if let Some(url) = event.url.as_deref().and_then(link) {
            lines.push(format!("URL:{url}"));
        }
        self.event(lines);
        true
    }

    fn exam(&mut self, exam: &ExamAhead, words: &Words) {
        let (what, key) = match exam.kind {
            ExamAheadKind::FinalExam => (words.final_exam, "final-exam"),
            ExamAheadKind::ExamPeriod => (words.exam_period, "exam-period"),
            ExamAheadKind::ExamsEnd => (words.exams_end, "exams-end"),
        };
        let mut lines = vec![
            format!("UID:{}", uid(key, &[key, &exam.course_id])),
            format!(
                "SUMMARY:{}",
                text(&summary(
                    exam.course_code.as_deref(),
                    Some(&exam.course_name),
                    what
                ))
            ),
            format!("DTSTART;VALUE=DATE:{}", date_text(exam.starts_on)),
            format!("DTEND;VALUE=DATE:{}", date_text(day_after(exam.ends_on))),
        ];
        if exam.in_doubt {
            lines.push(format!("DESCRIPTION:{}", text(words.check_the_dates)));
        }
        self.event(lines);
    }

    /// The plan's tasks from the student's day on (open ones unless `include_done`): their
    /// number.
    fn plan(
        &mut self,
        stored: &StoredStudyPlan,
        item_courses: Vec<Option<String>>,
        courses: &HashMap<String, Course>,
        at: AsOf,
        options: &CalendarExportOptions,
        words: &Words,
    ) -> u32 {
        let label = match &stored.ai_label {
            Some(label) => format!(
                "{} · {} · {} · {}",
                words.ai_generated,
                label.backend_label,
                label.model,
                day_of(at, label.created_at)
            ),
            None => words.from_ai_app.to_string(),
        };
        let mut seen: HashMap<(String, String, NaiveDate), u32> = HashMap::new();
        let mut count = 0;
        for (item, course_id) in stored.plan.items.iter().zip(item_courses) {
            if item.date < at.today {
                continue;
            }
            let course = course_id.as_deref().and_then(|id| courses.get(id));
            // An item for no course PageLamp knows keeps the words it names one with.
            let reference = item
                .course_id
                .as_deref()
                .map(str::trim)
                .filter(|r| !r.is_empty());
            let course_key = course.map_or(reference.unwrap_or_default(), |c| c.id.as_str());
            // Its place among the equal ones counts those done too: ticking one off, or showing
            // them, leaves the others their UIDs.
            let place = seen
                .entry((course_key.to_string(), item.title.clone(), item.date))
                .or_default();
            *place += 1;
            let place_text = place.to_string();
            if item.done && !options.include_done {
                continue;
            }
            let what = match item.minutes {
                Some(minutes) if minutes > 0 => {
                    format!("{} ({minutes} {})", item.title, words.minutes)
                }
                _ => item.title.clone(),
            };
            let day = item.date.to_string();
            self.event(vec![
                format!(
                    "UID:{}",
                    uid("plan-task", &[course_key, &item.title, &day, &place_text])
                ),
                format!(
                    "SUMMARY:{}",
                    text(&summary(
                        course.map_or(reference, |c| c.code.as_deref()),
                        course.map(|c| c.name.as_str()),
                        &what
                    ))
                ),
                format!("DTSTART;VALUE=DATE:{}", date_text(item.date)),
                format!("DTEND;VALUE=DATE:{}", date_text(day_after(item.date))),
                format!("DESCRIPTION:{}", text(&label)),
            ]);
            count += 1;
        }
        count
    }

    fn event(&mut self, properties: Vec<String>) {
        self.lines.push("BEGIN:VEVENT".into());
        self.lines.push(format!("DTSTAMP:{}", self.stamp));
        self.lines.push(format!("SEQUENCE:{}", self.sequence));
        self.lines.push("TRANSP:TRANSPARENT".into());
        self.lines.extend(properties);
        self.lines.push("END:VEVENT".into());
    }

    fn finish(mut self) -> String {
        self.lines.push("END:VCALENDAR".into());
        let mut out = String::new();
        for line in &self.lines {
            fold_into(&mut out, line);
        }
        out
    }
}

/// `<kind>-<16 hex digits>@pagelamp`.
fn uid(kind: &str, key: &[&str]) -> String {
    let digest = Sha256::digest(key.join("\0").as_bytes());
    format!("{kind}-{}@pagelamp", &hex::encode(digest)[..16])
}

fn utc_text(time: Timestamp) -> String {
    time.format("%Y%m%dT%H%M%SZ").to_string()
}

fn date_text(date: NaiveDate) -> String {
    format!("{:04}{:02}{:02}", date.year(), date.month(), date.day())
}

fn day_after(date: NaiveDate) -> NaiveDate {
    date.succ_opt().unwrap_or(date)
}

/// A TEXT value: line ends as `\n`, a tab as a space, other control characters dropped, `\`, `;`
/// and `,` escaped.
fn text(value: &str) -> String {
    let value = value.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// A URI value: the link without access parameters (as the AI app gets it), only http(s), and
/// none with a control character or a space in it.
fn link(url: &str) -> Option<String> {
    let url = pagelamp_extract::scrub::scrub_text(url).into_owned();
    let lower = url.to_ascii_lowercase();
    let web = lower.starts_with("https://") || lower.starts_with("http://");
    (web && !url.chars().any(|c| c.is_control() || c.is_whitespace())).then_some(url)
}

/// One content line, folded at 75 octets (a continuation line: a space and at most 74), never
/// inside a character, with CRLF.
fn fold_into(out: &mut String, line: &str) {
    let mut room = 75;
    let mut used = 0;
    for c in line.chars() {
        let len = c.len_utf8();
        if used + len > room {
            out.push_str("\r\n ");
            room = 74;
            used = 0;
        }
        out.push(c);
        used += len;
    }
    out.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_values_are_escaped_and_cleaned() {
        assert_eq!(text("a, b; c\\d"), "a\\, b\\; c\\\\d");
        assert_eq!(text("one\r\ntwo\rthree\nfour"), "one\\ntwo\\nthree\\nfour");
        assert_eq!(text("bell\u{7}tab\there"), "belltab here");
    }

    #[test]
    fn a_blank_course_code_or_name_is_none() {
        let summary = |code, name| summary(code, name, "Essay");
        assert_eq!(
            summary(Some(" "), Some("Demo Studies")),
            "Demo Studies: Essay"
        );
        assert_eq!(summary(Some(""), Some("  ")), "Essay");
        assert_eq!(summary(None, Some("\t")), "Essay");
        assert_eq!(summary(Some(" DEMO101 "), None), "DEMO101: Essay");
    }

    #[test]
    fn a_deadline_with_no_time_is_left_out() {
        let now = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
        let mut file = IcsFile::new(now);
        let event = crate::model::Event {
            id: "canvas:demo/x".into(),
            source_id: "canvas:demo".into(),
            course_id: None,
            kind: crate::model::EventKind::AssignmentDue,
            title: "Demo".into(),
            starts_at: None,
            ends_at: Some(now),
            due_at: None,
            url: None,
            updated_at: now,
            course_hint: None,
        };
        let deadline = Deadline {
            event,
            course_code: None,
            course_name: None,
            done: None,
        };
        assert!(!file.deadline(&deadline));
        assert!(!file.finish().contains("BEGIN:VEVENT"));
    }

    #[test]
    fn links_are_web_links_without_access_parameters() {
        assert_eq!(
            link("https://lms.example.edu/courses/1/assignments/9").as_deref(),
            Some("https://lms.example.edu/courses/1/assignments/9")
        );
        let scrubbed = link("https://lms.example.edu/files/3?verifier=SECRET1&wrap=1").unwrap();
        assert!(!scrubbed.contains("SECRET1"), "{scrubbed}");
        assert_eq!(link("javascript:alert(1)"), None);
        assert_eq!(link("file:///Users/demo/notes.pdf"), None);
        assert_eq!(link("https://lms.example.edu/a\nb"), None);
    }

    #[test]
    fn long_lines_fold_at_75_octets_between_characters() {
        let mut out = String::new();
        let line = format!("SUMMARY:{}", "期末考试".repeat(20));
        fold_into(&mut out, &line);
        let parts: Vec<&str> = out.trim_end_matches("\r\n").split("\r\n").collect();
        assert!(parts.len() > 1);
        assert!(parts[0].len() <= 75);
        for part in &parts[1..] {
            assert!(part.starts_with(' ') && part.len() <= 75, "{part:?}");
        }
        let unfolded: String = parts
            .iter()
            .enumerate()
            .map(|(i, part)| if i == 0 { *part } else { &part[1..] })
            .collect();
        assert_eq!(unfolded, line);
    }

    #[test]
    fn uids_are_stable_and_hide_their_keys() {
        let one = uid("deadline", &["canvas:lms.example.edu/assignment/9"]);
        assert_eq!(
            one,
            uid("deadline", &["canvas:lms.example.edu/assignment/9"])
        );
        assert!(one.starts_with("deadline-") && one.ends_with("@pagelamp"));
        assert!(!one.contains("lms.example.edu"));
        assert_ne!(
            uid("plan-task", &["a", "bc"]),
            uid("plan-task", &["ab", "c"])
        );
    }
}
