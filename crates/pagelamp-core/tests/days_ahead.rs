//! What a weekly note and a study plan say of the days ahead: which days a note covers on each
//! weekday, which entries are deadlines and how each is written, the dates of a break, the last
//! class and the exams, the week that begins next, and how much of the plan was done. Synthetic
//! courses; every rule on a Monday, a Thursday, a Saturday and a Sunday at least.

use chrono::{DateTime, Duration, NaiveDate, Utc, Weekday};
use pagelamp_core::ai_gate::{
    GatedContext, PlanScope, assemble, note_context, note_days, plan_context,
};
use pagelamp_core::calendar::{DatesDraft, SecondSegment, calendar_from_dates};
use pagelamp_core::dates::time_zone;
use pagelamp_core::model::*;
use pagelamp_core::store::Store;
use pagelamp_core::term::{BreakKind, CalendarBreak, DateSpan};
use pagelamp_core::views::{AsOf, list_courses};

const SOURCE: &str = "folder:demo";
/// A Monday, a Thursday, a Saturday and the Sunday whose eighth day is an hour longer: the clocks
/// go back in Toronto on 2026-11-01.
const DAYS: [&str; 4] = ["2026-10-19", "2026-10-22", "2026-10-24", "2026-10-25"];

fn date(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

/// "Monday, 2026-10-19", as the context names a day.
fn named(day: NaiveDate) -> String {
    day.format("%A, %Y-%m-%d").to_string()
}

/// A time of day in Toronto.
fn local(day: NaiveDate, time: &str) -> DateTime<Utc> {
    let zone = time_zone("America/Toronto").unwrap();
    let naive = day.and_time(format!("{time}:00").parse().unwrap());
    naive.and_local_timezone(zone).unwrap().to_utc()
}

fn at(day: NaiveDate, time: &str) -> AsOf {
    AsOf {
        now: local(day, time),
        today: day,
        tz: time_zone("America/Toronto"),
    }
}

fn course_id(code: &str) -> String {
    format!("{SOURCE}/course/{code}")
}

/// A store with courses in classes from September to December, by their term dates.
fn store_with(codes: &[&str]) -> Store {
    let store = Store::open_in_memory().unwrap();
    store
        .upsert_source(&SourceRecord {
            id: SOURCE.into(),
            kind: SourceKind::Folder,
            label: "Demo courses".into(),
            config: serde_json::json!({ "path": "/demo/courses" }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    for code in codes {
        add_course(&store, code, "2026-09-08", "2026-12-08");
    }
    store
}

fn add_course(store: &Store, code: &str, start: &str, end: &str) {
    store
        .upsert_course(&CourseUpsert {
            id: course_id(code),
            source_id: SOURCE.into(),
            external_id: code.into(),
            code: Some(code.into()),
            name: format!("{code} Demo Studies"),
            term_start: Some(date(start)),
            term_end: Some(date(end)),
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
}

fn event(code: &str, kind: EventKind, title: &str, when: DateTime<Utc>) -> Event {
    Event {
        id: format!("{SOURCE}/event/{code}/{title}"),
        source_id: SOURCE.into(),
        course_id: Some(course_id(code)),
        kind,
        title: title.into(),
        starts_at: None,
        ends_at: None,
        due_at: Some(when),
        url: None,
        updated_at: when,
        course_hint: None,
    }
}

fn text(context: &GatedContext) -> String {
    assemble("Go.", context, None).user_text().to_string()
}

fn note(store: &Store, at: AsOf) -> String {
    text(&note_context(store, at).unwrap())
}

fn plan(store: &Store, days: u32, at: AsOf) -> String {
    let scope = PlanScope {
        horizon_days: days,
        ..PlanScope::default()
    };
    text(&plan_context(store, &scope, at).unwrap())
}

/// The lines of `text` that start with `start`.
fn lines<'a>(text: &'a str, start: &str) -> Vec<&'a str> {
    text.lines().filter(|l| l.starts_with(start)).collect()
}

/// On every weekday: the day it is written and the 7 after it, as whole days. What was due
/// earlier that day is over.
#[test]
fn a_note_covers_the_day_it_is_written_and_the_seven_after_it() {
    use EventKind::AssignmentDue as Due;
    let store = store_with(&["DEMO101"]);
    let weekdays = DAYS.map(|day| chrono::Datelike::weekday(&date(day)));
    assert_eq!(
        weekdays,
        [Weekday::Mon, Weekday::Thu, Weekday::Sat, Weekday::Sun]
    );
    for day in DAYS.map(date) {
        let last = day + Duration::days(7);
        assert_eq!(
            note_days(day),
            DateSpan {
                start: day,
                end: last
            }
        );
        let after = last + Duration::days(1);
        let due = |title: &str, when| event("DEMO101", Due, title, when);
        let events = [
            due("This morning", local(day, "08:00")),
            due("Tonight", local(day, "23:59")),
            due("Last evening", local(last, "23:59")),
            due("Too late", local(after, "00:00")),
        ];
        store.replace_events(SOURCE, &events).unwrap();
        // (In the first hour of the Sunday, the last evening is more than 8 days away.)
        for (time, this_morning) in [("00:10", true), ("09:00", false), ("23:30", false)] {
            let told = note(&store, at(day, time));
            let covers = format!("\nThe note covers: {} to {}\n", named(day), named(last));
            assert!(told.contains(&covers), "{told}");
            let next: Vec<String> = (1..=7).map(|n| named(day + Duration::days(n))).collect();
            assert!(told.contains(&format!("\nThe next days: {}\n", next.join("; "))));
            assert!(!told.contains("This week"), "{told}");
            for (title, listed) in [
                ("This morning", this_morning),
                ("Tonight", true),
                ("Last evening", true),
                ("Too late", false),
            ] {
                let found = told.contains(title);
                assert_eq!(found, listed, "{} {time}: {title}\n{told}", named(day));
            }
        }
    }
}

/// A plan of 7 days lists the deadlines of those days and of the day after them, whatever time it
/// is now: an exam on the 8th morning has to be prepared for in the plan. It says that nothing can
/// be planned on that day, and which days the list covers. Also where a day has 23 or 25 hours.
#[test]
fn a_plan_lists_the_deadlines_of_the_day_after_it() {
    use EventKind::{AssignmentDue, Exam};
    let store = store_with(&["DEMO101"]);
    add_course(&store, "DEMO202", "2027-01-11", "2027-04-09");
    // The clocks go forward on Sunday, 2027-03-14: Monday, Thursday, Saturday and that day.
    let spring = ["2027-03-08", "2027-03-11", "2027-03-13", "2027-03-14"];
    let courses = [("DEMO101", DAYS), ("DEMO202", spring)];
    for (code, day) in courses
        .into_iter()
        .flat_map(|(code, days)| days.map(|day| (code, day)))
    {
        let day = date(day);
        let [last, after, too_late] = [6, 7, 8].map(|days| day + Duration::days(days));
        let events = [
            event(code, AssignmentDue, "Last evening", local(last, "23:59")),
            event(code, Exam, "Morning exam", local(after, "09:00")),
            event(code, AssignmentDue, "Late essay", local(after, "23:59")),
            event(code, Exam, "Early exam", local(too_late, "00:00")),
            event(code, Exam, "Next exam", local(too_late, "09:00")),
        ];
        store.replace_events(SOURCE, &events).unwrap();
        for time in ["00:10", "09:00", "23:30"] {
            let told = plan(&store, 7, at(day, time));
            let [last, after] = [last, after].map(named);
            let list = format!(
                "Deadlines from {} to {after}:\n\
                 - {last}, 23:59: Last evening (assignment_due)\n\
                 - {after}, 09:00: Morning exam (exam), after the plan's last day\n\
                 - {after}, 23:59: Late essay (assignment_due), after the plan's last day\n",
                named(day)
            );
            assert!(told.contains(&list), "{day} {time}: {told}");
            assert!(told.contains(&format!("\nThe plan: today to {last} (7 days)\n")));
            for absent in ["Early exam", "Next exam"] {
                assert!(!told.contains(absent), "{day} {time}: {told}");
            }
        }
    }
}

/// A note has no day after it: nothing in it is marked as one.
#[test]
fn a_note_marks_no_deadline_as_after_a_plan() {
    let store = store_with(&["DEMO101"]);
    for day in DAYS.map(date) {
        let last = day + Duration::days(7);
        let exam = event("DEMO101", EventKind::Exam, "Exam", local(last, "09:00"));
        store.replace_events(SOURCE, &[exam]).unwrap();
        let told = note(&store, at(day, "09:00"));
        let (from, last) = (named(day), named(last));
        let list = format!("Deadlines from {from} to {last}:\n- {last}, 09:00: Exam (exam)\n");
        assert!(told.contains(&list), "{told}");
    }
}

/// A deadline is written with its weekday, date and time. An exam or a quiz at 23:59 is an entry
/// for the whole day; an assignment can be due then.
#[test]
fn a_deadline_names_its_weekday_and_time() {
    let store = store_with(&["DEMO101"]);
    for day in DAYS.map(date) {
        let next = day + Duration::days(1);
        let whole_day = local(next, "23:59") + Duration::seconds(59);
        let events = [
            event(
                "DEMO101",
                EventKind::Exam,
                "Term test",
                local(next, "09:00"),
            ),
            event("DEMO101", EventKind::Exam, "Final: part 1", whole_day),
            event("DEMO101", EventKind::QuizDue, "Quiz 3", whole_day),
            event("DEMO101", EventKind::AssignmentDue, "Essay", whole_day),
            event(
                "DEMO101",
                EventKind::PlannerItem,
                "Log",
                local(next, "14:05"),
            ),
        ];
        store.replace_events(SOURCE, &events).unwrap();
        let next = named(next);
        let told = [
            format!("- {next}, 09:00: Term test (exam)"),
            format!("- {next}, 14:05: Log (planner_item)"),
            format!("- {next}, 23:59: Essay (assignment_due)"),
            format!("- {next}: Final: part 1 (exam)"),
            format!("- {next}: Quiz 3 (quiz_due)"),
        ];
        let at = at(day, "10:00");
        for text in [note(&store, at), plan(&store, 14, at)] {
            let list = format!("\n{}\n", told.join("\n"));
            assert!(text.contains(&list), "{text}");
        }
    }
}

/// A timetable in the calendar feed: lectures aren't deadlines, neither for a note nor for a
/// plan, and a course that starts next term and has nothing but them gives nothing to write about.
#[test]
fn classes_are_no_deadlines() {
    for day in DAYS.map(date) {
        let next = day + Duration::days(1);
        let store = store_with(&["DEMO101"]);
        add_course(&store, "DEMO606", "2027-01-11", "2027-04-09");
        let classes = [
            event(
                "DEMO101",
                EventKind::ClassEvent,
                "Lecture 7",
                local(next, "10:00"),
            ),
            event(
                "DEMO101",
                EventKind::Other,
                "Career fair",
                local(next, "12:00"),
            ),
            event(
                "DEMO606",
                EventKind::ClassEvent,
                "Welcome session",
                local(next, "11:00"),
            ),
        ];
        store.replace_events(SOURCE, &classes).unwrap();
        let at = at(day, "09:00");
        for text in [note(&store, at), plan(&store, 14, at)] {
            for absent in ["Lecture 7", "Career fair", "DEMO606", "Welcome session"] {
                assert!(!text.contains(absent), "{absent}: {text}");
            }
            assert!(text.contains(":\n- none\n"), "{text}");
        }

        store
            .set_course_hidden(&course_id("DEMO101"), true)
            .unwrap();
        assert!(note_context(&store, at).unwrap().is_empty(), "{day}");
        // One assignment makes it something to write about, still without the lecture.
        let mut events = classes.to_vec();
        let late = event(
            "DEMO606",
            EventKind::AssignmentDue,
            "Entry survey",
            local(next, "17:00"),
        );
        events.push(late);
        store.replace_events(SOURCE, &events).unwrap();
        let told = note(&store, at);
        assert!(
            told.contains("Entry survey") && !told.contains("Welcome session"),
            "{told}"
        );
    }
}

fn a_break(kind: BreakKind, start: &str, end: &str) -> CalendarBreak {
    CalendarBreak {
        kind,
        span: DateSpan {
            start: date(start),
            end: date(end),
        },
        numbered: false,
        label: "Canary label".into(),
    }
}

/// DEMO101 with Thanksgiving, a reading week, its last class and the end of exams.
fn course_with_breaks() -> Store {
    course_with_reading_week(false)
}

/// `numbered`: the reading week has a week number of its own.
fn course_with_reading_week(numbered: bool) -> Store {
    let store = store_with(&["DEMO101"]);
    let calendar = calendar_from_dates(&DatesDraft {
        first_class: date("2026-09-08"),
        first_week_number: 1,
        last_class: Some(date("2026-12-08")),
        exams_end: Some(date("2026-12-22")),
        breaks: vec![
            a_break(BreakKind::Holiday, "2026-10-12", "2026-10-12"),
            CalendarBreak {
                numbered,
                ..a_break(BreakKind::ReadingWeek, "2026-10-26", "2026-10-30")
            },
        ],
        second_segment: None,
    })
    .unwrap();
    let now = local(date("2026-09-10"), "12:00");
    store
        .set_student_calendar(&course_id("DEMO101"), Some(&calendar), now)
        .unwrap();
    store
}

/// The lines about the term's dates and the next week that a note of `day` has.
fn dated(store: &Store, day: &str) -> Vec<String> {
    let told = note(store, at(date(day), "09:00"));
    assert!(!told.contains("Canary"), "no label: {told}");
    let next_week = |line: &&str| line.starts_with("Week ") && line.contains(": from ");
    ["Phase: ", "Break: ", "Last class: ", "Exams until: "]
        .into_iter()
        .flat_map(|start| lines(&told, start))
        .chain(told.lines().filter(next_week))
        .map(str::to_string)
        .collect()
}

/// A break, the last class and the end of exams are told with their days when they fall on those
/// the note covers; a break also for a week after it ended. The week that begins next Monday is
/// told unless it is a break's.
#[test]
fn a_note_tells_the_breaks_and_ends_on_the_days_it_covers() {
    let store = course_with_breaks();
    let reading = "Break: reading_week, Monday, 2026-10-26 to Friday, 2026-10-30";
    let ended = "Break: reading_week, until Friday, 2026-10-30";
    let holiday = "Break: holiday, Monday, 2026-10-12";
    let teaching = "Phase: teaching";
    let in_exams = "Phase: exam_period (after week 13)";
    let week = |n: u32, day: &str| format!("Week {n}: from Monday, {day}");
    for (day, told) in [
        // A Monday off doesn't take the week away. (Sunday, Monday, Thursday, Saturday.)
        ("2026-10-04", vec![teaching.into(), week(5, "2026-10-05")]),
        (
            "2026-10-05",
            vec![teaching.into(), holiday.into(), week(6, "2026-10-12")],
        ),
        (
            "2026-10-08",
            vec![teaching.into(), holiday.into(), week(6, "2026-10-12")],
        ),
        (
            "2026-10-10",
            vec![teaching.into(), holiday.into(), week(6, "2026-10-12")],
        ),
        // Reading week comes into sight on the Monday before it.
        (
            "2026-10-18",
            vec![
                teaching.into(),
                "Break: holiday, until Monday, 2026-10-12".into(),
                week(7, "2026-10-19"),
            ],
        ),
        (
            "2026-10-19",
            vec![
                teaching.into(),
                "Break: holiday, until Monday, 2026-10-12".into(),
                reading.into(),
            ],
        ),
        ("2026-10-22", vec![teaching.into(), reading.into()]),
        ("2026-10-24", vec![teaching.into(), reading.into()]),
        ("2026-10-25", vec![teaching.into(), reading.into()]),
        // In it, and after it.
        (
            "2026-10-26",
            vec!["Phase: break (reading_week)".into(), reading.into()],
        ),
        (
            "2026-10-29",
            vec!["Phase: break (reading_week)".into(), reading.into()],
        ),
        (
            "2026-10-31",
            vec!["Phase: break (reading_week)".into(), ended.into()],
        ),
        (
            "2026-11-01",
            vec!["Phase: break (reading_week)".into(), ended.into()],
        ),
        (
            "2026-11-02",
            vec![teaching.into(), ended.into(), week(9, "2026-11-09")],
        ),
        (
            "2026-11-05",
            vec![teaching.into(), ended.into(), week(9, "2026-11-09")],
        ),
        ("2026-11-07", vec![teaching.into(), week(9, "2026-11-09")]),
        // The last class, and the end of exams.
        ("2026-11-30", vec![teaching.into(), week(13, "2026-12-07")]),
        (
            "2026-12-03",
            vec![
                teaching.into(),
                "Last class: Tuesday, 2026-12-08".into(),
                week(13, "2026-12-07"),
            ],
        ),
        (
            "2026-12-06",
            vec![
                teaching.into(),
                "Last class: Tuesday, 2026-12-08".into(),
                week(13, "2026-12-07"),
            ],
        ),
        ("2026-12-12", vec![in_exams.into()]),
        ("2026-12-14", vec![in_exams.into()]),
        (
            "2026-12-17",
            vec![in_exams.into(), "Exams until: Tuesday, 2026-12-22".into()],
        ),
        (
            "2026-12-20",
            vec![in_exams.into(), "Exams until: Tuesday, 2026-12-22".into()],
        ),
    ] {
        assert_eq!(dated(&store, day), told, "{}", named(date(day)));
    }
}

/// A reading week that counts in the numbering is told as both: its number, and the break.
#[test]
fn a_reading_week_with_a_number_is_told_with_it() {
    let store = course_with_reading_week(true);
    let reading = "Break: reading_week, Monday, 2026-10-26 to Friday, 2026-10-30";
    for day in ["2026-10-22", "2026-10-24", "2026-10-25"] {
        let told = dated(&store, day);
        let week = "Week 8: from Monday, 2026-10-26";
        assert_eq!(told, ["Phase: teaching", reading, week], "{day}");
    }
}

/// Where PageLamp hardly knows when a course's weeks are, it names no dates: here the slides of
/// weeks 1 and 2 came out a week after the term's dates say.
#[test]
fn dates_that_are_hardly_known_are_not_told() {
    let told_on = |store: &Store, day: &str| dated(store, day).join("; ");
    let store = store_with(&["DEMO101"]);
    let last = "Last class: Tuesday, 2026-12-08";
    let days = ["2026-12-03", "2026-12-05", "2026-12-06", "2026-12-07"];
    for day in days {
        assert!(told_on(&store, day).contains(last), "{day}");
    }
    let slides = |week: u32, posted: &str| MaterialUpsert {
        id: format!("{SOURCE}/course/DEMO101/file/week-{week}.pdf"),
        course_id: course_id("DEMO101"),
        module_id: None,
        kind: MaterialKind::File,
        title: format!("Week {week} slides"),
        url: None,
        local_path: None,
        mime: None,
        published_at: Some(local(date(posted), "12:00")),
        week_hint: Some(week),
    };
    store.upsert_material(&slides(1, "2026-09-29")).unwrap();
    store.upsert_material(&slides(2, "2026-10-06")).unwrap();
    for day in days {
        let summary = &list_courses(&store, false, at(date(day), "09:00")).unwrap()[0];
        let confidence = summary.timeline.term.anchor_confidence;
        assert_eq!(confidence, Confidence::Low, "{day}");
        assert_eq!(told_on(&store, day), "Phase: teaching", "{day}");
    }
}

/// A plan is told the same for the days it covers, the last of them included.
#[test]
fn a_plan_is_told_the_breaks_in_its_horizon() {
    let store = course_with_breaks();
    let reading = "Break: reading_week, Monday, 2026-10-26 to Friday, 2026-10-30";
    for day in DAYS.map(date) {
        // A plan of n days ends on the (n-1)th after today.
        let until_it_starts = (date("2026-10-26") - day).num_days() as u32;
        let told = plan(&store, until_it_starts, at(day, "09:00"));
        assert!(told.contains("\nPhase: teaching\n"), "{told}");
        assert!(!told.contains("Break: reading_week"), "{told}");
        let told = plan(&store, until_it_starts + 1, at(day, "09:00"));
        assert_eq!(lines(&told, "Break: reading_week"), [reading], "{told}");
        assert!(!told.contains("Last class"), "{told}");
        let whole_term = plan(&store, 56, at(day, "09:00"));
        assert_eq!(
            lines(&whole_term, "Last class"),
            ["Last class: Tuesday, 2026-12-08"]
        );
    }
}

/// Between the two parts of a full-year course there is a break, as its phase says: the last
/// class of the first part isn't the course's, and the note says when the break ends.
#[test]
fn the_weeks_between_two_terms_are_a_break() {
    let store = store_with(&["DEMO101"]);
    let calendar = calendar_from_dates(&DatesDraft {
        first_class: date("2026-09-08"),
        first_week_number: 1,
        last_class: Some(date("2026-12-04")),
        exams_end: Some(date("2027-04-30")),
        breaks: vec![a_break(BreakKind::WinterBreak, "2026-12-21", "2027-01-01")],
        second_segment: Some(SecondSegment {
            first_class: date("2027-01-07"),
            last_class: Some(date("2027-04-09")),
            restart_numbering: false,
            first_week_number: None,
        }),
    })
    .unwrap();
    let now = local(date("2026-09-10"), "12:00");
    store
        .set_student_calendar(&course_id("DEMO101"), Some(&calendar), now)
        .unwrap();
    let between = "Break: winter_break, Saturday, 2026-12-05 to Sunday, 2027-01-03";
    let told = dated(&store, "2026-11-28");
    let last = "Last class: Friday, 2026-12-04";
    assert_eq!(told[..3], ["Phase: teaching", between, last]);
    for day in ["2026-12-07", "2026-12-24", "2027-01-02", "2027-01-03"] {
        assert_eq!(dated(&store, day), ["Phase: break (winter_break)", between]);
    }
}

/// Items on every day from `first` on, the first one done.
fn items(first: NaiveDate, count: i64) -> Vec<StudyPlanItem> {
    (0..count)
        .map(|n| StudyPlanItem {
            date: first + Duration::days(n),
            course_id: None,
            title: format!("Task {n}"),
            description: None,
            material_ids: Vec::new(),
            minutes: Some(30),
            done: n == 0,
        })
        .collect()
}

fn save(store: &Store, items: Vec<StudyPlanItem>) -> NaiveDate {
    let saved = store
        .save_study_plan(&StudyPlan {
            horizon_start: items.first().unwrap().date,
            horizon_end: items.last().unwrap().date,
            items,
            notes: None,
        })
        .unwrap();
    saved.created_at.date_naive()
}

/// The plan's progress is told for the days the plan can speak of, and only when it has items on
/// them. On each of the days after it is saved, so on every weekday. (A plan is saved now, so
/// this goes by the computer's date, in UTC.)
#[test]
fn the_plan_s_progress_names_the_days_it_counts() {
    let at = |day: NaiveDate| AsOf {
        now: day.and_hms_opt(12, 0, 0).unwrap().and_utc(),
        today: day,
        tz: time_zone("UTC"),
    };
    let store = store_with(&[]);
    let today = Utc::now().date_naive();
    let saved = save(&store, items(today, 10));
    assert_eq!(saved, today, "midnight passed: run it again");
    // Made today: nothing of it can have been done yet, so there is no progress to report.
    let told = note(&store, at(saved));
    assert!(!told.contains("progress"), "{told}");
    assert!(told.contains("\nToday:\n- Task 0 (done)\n"), "{told}");
    for days in 1..=10 {
        let day = saved + Duration::days(days);
        let told = note(&store, at(day));
        let progress = match days {
            1..=6 => format!(
                "Study plan progress: since {}: 1 of {days} items done.",
                named(saved)
            ),
            7 => "Study plan progress: last 7 days 1 of 7 items done.".into(),
            _ => "Study plan progress: last 7 days 0 of 7 items done.".into(),
        };
        assert_eq!(lines(&told, "Study plan progress"), [progress], "{told}");
        // "Today" of the facts, and of the plan while it has something for the day.
        let of_the_plan = told.contains(&format!("\nToday:\n- Task {days}\n"));
        assert_eq!(of_the_plan, days < 10, "{told}");
        assert!(!told.contains("nothing planned"), "{told}");
    }
    // Long over, or not begun: nothing to write about.
    for day in [saved + Duration::days(30), saved - Duration::days(1)] {
        assert!(note_context(&store, at(day)).unwrap().is_empty(), "{day}");
    }
    // A plan an AI app wrote anew keeps its earlier items: it speaks of their days too.
    save(&store, items(saved - Duration::days(3), 4));
    let told = note(&store, at(saved));
    let since = named(saved - Duration::days(3));
    let progress = format!("Study plan progress: since {since}: 1 of 3 items done.");
    assert_eq!(lines(&told, "Study plan progress"), [progress], "{told}");
}
