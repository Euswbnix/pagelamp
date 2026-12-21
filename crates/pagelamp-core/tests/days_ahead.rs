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
use pagelamp_core::views::{AsOf, list_courses, weekly_digest};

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

fn course_row(code: &str, start: &str, end: &str) -> CourseUpsert {
    CourseUpsert {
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
    }
}

fn add_course(store: &Store, code: &str, start: &str, end: &str) {
    store.upsert_course(&course_row(code, start, end)).unwrap();
}

/// A file of the course: of this week, or of none.
fn add_file(store: &Store, course_id: &str, week: Option<u32>) {
    let material = MaterialUpsert {
        id: format!("{course_id}/file/{week:?}"),
        course_id: course_id.into(),
        module_id: None,
        kind: MaterialKind::File,
        title: week.map_or("Reading list".into(), |week| format!("Slides {week}")),
        url: None,
        local_path: None,
        mime: None,
        published_at: None,
        week_hint: week,
    };
    store.upsert_material(&material).unwrap();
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

const FEED: &str = "ical:demo";
const CANVAS: &str = "canvas:lms.example.edu";
/// A Canvas whose sessions and calendar PageLamp knows.
const SCHOOL: &str = "canvas:q.utoronto.ca";

/// `store_with` and more sources: a calendar feed and two Canvases.
fn store_with_calendars(codes: &[&str]) -> Store {
    let store = store_with(codes);
    let canvas = SourceKind::Canvas;
    for (id, kind) in [(FEED, SourceKind::Ical), (CANVAS, canvas), (SCHOOL, canvas)] {
        store
            .upsert_source(&SourceRecord {
                id: id.into(),
                kind,
                label: id.into(),
                config: serde_json::json!({}),
                last_synced_at: None,
                last_error: None,
                last_error_kind: None,
            })
            .unwrap();
    }
    store
}

/// An entry of the feed, as stored: at one moment, its kind not known.
fn entry(uid: &str, title: &str, when: DateTime<Utc>) -> Event {
    Event {
        id: format!("{FEED}/event/{uid}"),
        source_id: FEED.into(),
        ..event("DEMO101", EventKind::ClassEvent, title, when)
    }
}

/// An entry of a Canvas course's calendar, which comes without an end.
fn canvas_entry(id: &str, kind: EventKind, title: &str, when: DateTime<Utc>) -> Event {
    Event {
        id: format!("{CANVAS}/planner/calendar_event/{id}"),
        source_id: CANVAS.into(),
        ..event("DEMO101", kind, title, when)
    }
}

fn lasting(entry: Event) -> Event {
    Event {
        starts_at: entry.due_at,
        ends_at: entry.due_at.map(|when| when + Duration::hours(1)),
        due_at: None,
        ..entry
    }
}

/// A class event that may be work to hand in, or an exam, stays in the list: Canvas says so in the
/// UID, its title looks like graded work, or it is one moment in another calendar. Only of the
/// first is the kind known. An all-day entry, one with a length and a lecture are none.
#[test]
fn an_entry_that_may_be_due_is_listed_as_what_it_is() {
    let store = store_with_calendars(&["DEMO101"]);
    for day in DAYS.map(date) {
        let next = day + Duration::days(1);
        let after = day + Duration::days(7);
        let at_time = |time: &str| local(next, time);
        let whole_day = at_time("23:59") + Duration::seconds(59);
        let feed = [
            entry("event-assignment-1", "Essai 1", at_time("09:00")),
            entry("event-assignment-override-2", "Lab 3", whole_day),
            lasting(entry("3", "Devoir surveillé", at_time("10:30"))),
            entry("4", "期中考试", whole_day),
            entry("5", "Field log", at_time("11:00")),
            entry("6", "Field report", at_time("23:59")),
            entry("7", "Project plan", local(after, "09:00")),
            // None of these.
            entry("8", "Open house", whole_day),
            entry("11", "Midterm break - no classes", whole_day),
            entry("12", "Exam period begins", at_time("08:00")),
            lasting(entry("13", "Homework help session", at_time("12:00"))),
            lasting(entry("14", "Seminar 5: Turing test", at_time("12:00"))),
            lasting(entry("9", "Seminar 7", at_time("12:00"))),
            entry("event-calendar-event-10", "Guest talk", at_time("12:00")),
        ];
        store.replace_events(FEED, &feed).unwrap();
        let canvas = [
            canvas_entry("1", EventKind::ClassEvent, "Midterm 1", at_time("10:00")),
            canvas_entry("2", EventKind::ClassEvent, "Lecture 8", at_time("12:00")),
            canvas_entry(
                "3",
                EventKind::ClassEvent,
                "Midterm review",
                at_time("13:00"),
            ),
        ];
        store.replace_events(CANVAS, &canvas).unwrap();
        let at = at(day, "10:00");
        let (note, plan) = (note(&store, at), plan(&store, 7, at));
        let [next, after] = [next, after].map(named);
        let list = format!(
            "- {next}, 09:00: Essai 1 (assignment_due)\n\
             - {next}, 10:00: Midterm 1 (calendar_entry)\n\
             - {next}, 10:30: Devoir surveillé (calendar_entry)\n\
             - {next}, 11:00: Field log (calendar_entry)\n\
             - {next}, 23:59: Field report (calendar_entry)\n\
             - {next}: Lab 3 (assignment_due)\n\
             - {next}: 期中考试 (calendar_entry)\n\
             - {after}, 09:00: Project plan (calendar_entry)"
        );
        assert!(note.contains(&format!(":\n{list}\n")), "{note}");
        let marked = format!(":\n{list}, after the plan's last day\n");
        assert!(plan.contains(&marked), "{plan}");
    }
}

/// Only the day of an all-day entry is known: of a feed's, whatever the student's zone, and of one
/// of Canvas's calendar, stored at the end of its day or, by an earlier version, at midnight. A due
/// date at midnight is a time, and so is one of an assignment at the last second of a day.
#[test]
fn an_all_day_entry_is_told_without_a_time() {
    let store = store_with_calendars(&["DEMO101"]);
    for day in DAYS.map(date) {
        let next = day + Duration::days(1);
        let midnight = local(next, "00:00");
        let due = |title: &str, when| Event {
            kind: EventKind::AssignmentDue,
            ..entry(title, title, when)
        };
        // The last second of the day in a zone three hours west of Toronto: the zone of the
        // computer when the feed was read.
        let elsewhere = local(next, "20:59") + Duration::seconds(59);
        let feed = [
            due("Essay", elsewhere),
            due("Log", midnight),
            due("Notes due", local(next, "23:59")),
        ];
        store.replace_events(FEED, &feed).unwrap();
        let last_second = local(next, "23:59") + Duration::seconds(59);
        let due = EventKind::AssignmentDue;
        let assignment = Event {
            id: format!("{CANVAS}/assignment/5"),
            ..canvas_entry("5", due, "Lab 5", last_second)
        };
        let canvas = [
            canvas_entry("1", EventKind::Exam, "Midterm 1", midnight),
            canvas_entry("2", due, "Assignment 2 due", last_second),
            assignment,
        ];
        store.replace_events(CANVAS, &canvas).unwrap();
        let at = at(day, "10:00");
        let next = named(next);
        let list = format!(
            ":\n- {next}, 00:00: Log (assignment_due)\n\
             - {next}: Midterm 1 (exam)\n\
             - {next}: Essay (assignment_due)\n\
             - {next}, 23:59: Notes due (assignment_due)\n\
             - {next}: Assignment 2 due (assignment_due)\n\
             - {next}, 23:59: Lab 5 (assignment_due)\n"
        );
        for text in [note(&store, at), plan(&store, 14, at)] {
            assert!(text.contains(&list), "{text}");
        }
    }
}

/// Deadlines no course is linked to are told in a block of their own, on the same days: the
/// courses say "none". What may be the student's own stays out, and so does what belongs to a
/// course they hid or removed.
#[test]
fn deadlines_of_no_course_are_told_apart() {
    let store = store_with_calendars(&["DEMO101", "DEMO202", "DEMO303"]);
    let unlinked = |event: Event| Event {
        course_id: None,
        ..event
    };
    let heading = "No course is linked to these entries of the student's calendar:\n";
    for day in DAYS.map(date) {
        let next = day + Duration::days(1);
        let time = |time: &str| local(next, time);
        let of_kind = |kind, uid: &str, title: &str, when| Event {
            kind,
            ..unlinked(entry(uid, title, when))
        };
        let last = local(day + Duration::days(7), "09:00");
        let hidden = Event {
            course_id: Some(course_id("DEMO202")),
            ..entry("event-assignment-9", "Hidden lab", time("10:00"))
        };
        let feed = [
            of_kind(
                EventKind::AssignmentDue,
                "1",
                "Assignment 1 is due",
                time("09:00"),
            ),
            unlinked(entry("event-assignment-2", "Lab 3", time("10:00"))),
            unlinked(entry("3", "作业三", time("11:00"))),
            of_kind(EventKind::Exam, "4", "Midterm", last),
            // The student's own, or nothing to hand in.
            unlinked(entry("5", "Pick up the parcel", time("12:00"))),
            unlinked(lasting(entry("6", "Dentist", time("12:00")))),
            // Its description says "Payment due at the desk".
            of_kind(EventKind::AssignmentDue, "7", "Therapy", time("12:00")),
            // Canvas's feed names the course of each entry but the student's own.
            of_kind(
                EventKind::QuizDue,
                "event-calendar-event-8",
                "Blood test",
                time("12:00"),
            ),
            Event {
                course_hint: Some("DEMO404 F".into()),
                ..of_kind(
                    EventKind::QuizDue,
                    "event-calendar-event-11",
                    "Quiz 4",
                    time("12:00"),
                )
            },
            // Another calendar doesn't say whose an entry is.
            of_kind(EventKind::Exam, "12", "Chemistry exam", time("13:00")),
            Event {
                course_hint: Some("Quiz".into()),
                ..of_kind(EventKind::QuizDue, "13", "Week 5", time("14:00"))
            },
            hidden,
            Event {
                course_id: Some(course_id("DEMO303")),
                ..entry("event-assignment-10", "Essay 1", time("10:00"))
            },
        ];
        store.replace_events(FEED, &feed).unwrap();
        let own = Event {
            id: format!("{CANVAS}/planner/planner_note/1"),
            kind: EventKind::PlannerItem,
            ..unlinked(canvas_entry(
                "1",
                EventKind::PlannerItem,
                "Buy a lab coat",
                time("12:00"),
            ))
        };
        let appointment =
            |id: &str, kind, title: &str| unlinked(canvas_entry(id, kind, title, time("12:00")));
        let own = [
            own,
            appointment("2", EventKind::Exam, "Eye exam"),
            // As an earlier version stored it.
            appointment("3", EventKind::ClassEvent, "Driving test"),
        ];
        store.replace_events(CANVAS, &own).unwrap();
        store
            .set_course_hidden(&course_id("DEMO202"), true)
            .unwrap();
        let at = at(day, "10:00");
        let [from, next, last] = [day, next, day + Duration::days(7)].map(named);
        let list = format!(
            "{heading}Deadlines from {from} to {last}:\n\
             - {next}, 09:00: Assignment 1 is due (assignment_due)\n\
             - {next}, 10:00: Lab 3 (assignment_due)\n\
             - {next}, 11:00: 作业三 (calendar_entry)\n\
             - {next}, 12:00: Quiz 4 (quiz_due)\n\
             - {next}, 13:00: Chemistry exam (exam)\n\
             - {next}, 14:00: Week 5 (quiz_due)\n\
             - {last}, 09:00: Midterm (exam)"
        );
        let (in_note, in_plan) = (note(&store, at), plan(&store, 7, at));
        assert!(in_note.contains(&format!("{list}\n")), "{in_note}");
        let marked = format!("{list}, after the plan's last day\n");
        assert!(in_plan.contains(&marked), "{in_plan}");
        for text in [&in_note, &in_plan] {
            assert!(
                text.contains(&format!("to {last}:\n- none\n")),
                "DEMO101's: {text}"
            );
            // A course's own deadline is told with the course, not here as well.
            assert_eq!(text.matches("Essay 1").count(), 1, "{text}");
            for absent in [
                "parcel",
                "Dentist",
                "Therapy",
                "Blood test",
                "Eye exam",
                "Driving test",
                "Hidden lab",
                "lab coat",
            ] {
                assert!(!text.contains(absent), "{absent}: {text}");
            }
        }
        // With nothing else, they are something to write about, but nothing to plan for.
        for code in ["DEMO101", "DEMO303"] {
            store.set_course_hidden(&course_id(code), true).unwrap();
        }
        let alone = note_context(&store, at).unwrap();
        assert!(text(&alone).contains(heading));
        assert!(alone.summary().courses.is_empty());
        store.replace_events(FEED, &[]).unwrap();
        assert!(note_context(&store, at).unwrap().is_empty());
        for code in ["DEMO101", "DEMO303"] {
            store.set_course_hidden(&course_id(code), false).unwrap();
        }
        assert!(!note(&store, at).contains(heading));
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
        final_exam_on: None,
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
    for day in ["2026-10-19", "2026-10-22", "2026-10-24", "2026-10-25"] {
        let mut told = dated(&store, day);
        let week = "Week 8: from Monday, 2026-10-26";
        // On that Monday, also the holiday a week before.
        told.retain(|line| line != "Break: holiday, until Monday, 2026-10-12");
        assert_eq!(told, ["Phase: teaching", reading, week], "{day}");
    }
}

/// Where PageLamp hardly knows when a course's weeks are, it names no dates: here the slides of
/// weeks 1 and 2 came out a week after the term's dates say. Only a plan is told the Mondays of the
/// weeks to come, without their numbers: there are classes, whatever the week is called.
#[test]
fn dates_that_are_hardly_known_are_not_told() {
    let told_on = |store: &Store, day: &str| dated(store, day).join("; ");
    let store = store_with(&["DEMO101"]);
    let last = "Last class: Tuesday, 2026-12-08";
    let days = ["2026-12-03", "2026-12-05", "2026-12-06", "2026-12-07"];
    for day in days {
        assert!(told_on(&store, day).contains(last), "{day}");
    }
    let in_plan_of = |store: &Store, on: AsOf| new_weeks(&plan(store, 14, on)).concat();
    let in_plan = |store: &Store| in_plan_of(store, at(date(days[0]), "09:00"));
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
    store.upsert_material(&slides(1, "2026-09-07")).unwrap();
    assert!(in_plan(&store).ends_with("(from Monday, 2026-12-07)"));
    store.upsert_material(&slides(1, "2026-09-29")).unwrap();
    store.upsert_material(&slides(2, "2026-10-06")).unwrap();
    for day in days {
        let summary = &list_courses(&store, false, at(date(day), "09:00")).unwrap()[0];
        let confidence = summary.timeline.term.anchor_confidence;
        assert_eq!(confidence, Confidence::Low, "{day}");
        assert_eq!(told_on(&store, day), "Phase: teaching", "{day}");
    }
    assert!(in_plan(&store).ends_with("] none"));
    // Also where they put today in the week that the term's dates do: here only the slides of weeks
    // 2 and 3 were late.
    let store = store_with(&["DEMO101"]);
    let on = at(date("2026-10-08"), "09:00");
    let upsert = |week: u32, posted: &str| store.upsert_material(&slides(week, posted)).unwrap();
    upsert(1, "2026-09-07");
    assert!(in_plan_of(&store, on).ends_with(" week 7 (from Monday, 2026-10-19)"));
    upsert(2, "2026-09-21");
    upsert(3, "2026-09-28");
    let timeline = &list_courses(&store, false, on).unwrap()[0].timeline;
    assert_eq!(timeline.term.anchor_confidence, Confidence::Low);
    assert_eq!(timeline.current_week, Some(5));
    let coming =
        ["2026-10-12", "2026-10-19"].map(|day| format!("the week from {}", named(date(day))));
    assert!(in_plan_of(&store, on).ends_with(&format!("] {}", coming.join(", "))));
    // The next week by the course's count is listed.
    add_file(&store, &course_id("DEMO101"), Some(6));
    assert!(in_plan_of(&store, on).ends_with(&format!("] {}", coming[1])));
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

/// What a plan's facts say of the weeks of classes that have no materials listed, by course.
fn new_weeks(text: &str) -> Vec<&str> {
    let heading = "\nLater weeks of classes in the plan with no materials listed:\n";
    let (_, facts) = text.split_once(heading).unwrap();
    let (facts, _) = facts.split_once("\n</pagelamp_facts>").unwrap();
    facts.lines().collect()
}

/// A plan names the weeks of classes that begin on its days after today and have no materials listed
/// for the model. A break's week is none, whether it has a number or not, nor is one after the last
/// class.
#[test]
fn a_plan_names_the_weeks_without_materials() {
    let line = |weeks: &str| format!("- [course_id: {}] {weeks}", course_id("DEMO101"));
    for numbered in [false, true] {
        let store = course_with_reading_week(numbered);
        let add = |week: u32| add_file(&store, &course_id("DEMO101"), Some(week));
        let told = |day: &str, days| plan(&store, days, at(date(day), "09:00"));
        add(1);
        // Week 7 begins on 2026-10-19, and the reading week a week later.
        let seventh = "week 7 (from Monday, 2026-10-19)";
        let next = if numbered { 9 } else { 8 };
        let later = |n: u32, monday: &str| {
            let monday = named(date(monday));
            format!("week {} (from {monday})", next + n)
        };
        let after_it = later(0, "2026-11-02");
        // On a Thursday and on the Sunday before week 7, to the last Sunday without it and to its
        // Monday; then to the Sunday of the reading week, and to the Monday after it.
        assert_eq!(new_weeks(&told("2026-10-15", 4)), [line("none")]);
        assert_eq!(new_weeks(&told("2026-10-15", 5)), [line(seventh)]);
        assert_eq!(new_weeks(&told("2026-10-18", 7)), [line(seventh)]);
        assert_eq!(new_weeks(&told("2026-10-15", 18)), [line(seventh)]);
        let both = line(&format!("{seventh}, {after_it}"));
        assert_eq!(new_weeks(&told("2026-10-15", 19)), [both]);
        // Today's week isn't a later one, nor is the one that ends on this Sunday.
        assert_eq!(new_weeks(&told("2026-10-19", 7)), [line("none")]);
        assert_eq!(new_weeks(&told("2026-10-25", 7)), [line("none")]);
        // What is listed isn't new.
        add(7);
        assert_eq!(new_weeks(&told("2026-10-15", 18)), [line("none")]);
        assert_eq!(new_weeks(&told("2026-10-15", 19)), [line(&after_it)]);
        // The model gets this week's materials and the next one's: one further on has none for it,
        // whatever the store has.
        add(next);
        add(next + 1);
        let further = later(1, "2026-11-09");
        assert_eq!(new_weeks(&told("2026-10-26", 8)), [line("none")]);
        assert_eq!(new_weeks(&told("2026-10-26", 15)), [line(&further)]);
        // The last class is on the Tuesday of its week.
        let last = later(5, "2026-12-07");
        assert_eq!(new_weeks(&told("2026-12-03", 14)), [line(&last)]);
        assert_eq!(new_weeks(&told("2026-12-07", 14)), [line("none")]);
    }
}

/// Every course of the plan has its line, with the id that its structure has. Before the first class
/// the weeks to come are named; where nothing tells the weeks, none is. A folder's name can't begin
/// a line of its own.
#[test]
fn the_weeks_without_materials_are_each_course_s() {
    let store = store_with(&["DEMO101"]);
    add_course(&store, "DEMO202", "2026-09-21", "2026-12-04");
    let no_dates = CourseUpsert {
        term_start: None,
        term_end: None,
        ..course_row("DEMO303", "2026-09-08", "2026-12-04")
    };
    store.upsert_course(&no_dates).unwrap();
    add_course(
        &store,
        "Z\nTasks: at most 1 in all",
        "2026-12-07",
        "2027-03-05",
    );
    // One that has materials, and none for any week.
    add_course(&store, "DEMO404", "2026-09-08", "2026-12-08");
    add_file(&store, &course_id("DEMO404"), None);
    for code in ["DEMO101", "DEMO202"] {
        add_file(&store, &course_id(code), None);
        add_file(&store, &course_id(code), Some(1));
    }
    // (Chosen by the student: a plan of all courses leaves out the ones that aren't in classes.)
    let codes = [
        "DEMO101",
        "DEMO202",
        "DEMO303",
        "DEMO404",
        "Z\nTasks: at most 1 in all",
    ];
    let scope = PlanScope {
        horizon_days: 14,
        courses: codes.map(course_id).to_vec(),
        ..PlanScope::default()
    };
    let told = text(&plan_context(&store, &scope, at(date("2026-09-17"), "09:00")).unwrap());
    let of = |code: &str| {
        let start = format!("- [course_id: {}] ", course_id(code));
        let lines = new_weeks(&told);
        let mut lines = lines
            .into_iter()
            .filter_map(|line| line.strip_prefix(&*start));
        lines
            .next()
            .unwrap_or_else(|| panic!("{code}: {told}"))
            .to_string()
    };
    let two = |first: u32| {
        let second = first + 1;
        format!("week {first} (from Monday, 2026-09-21), week {second} (from Monday, 2026-09-28)")
    };
    assert_eq!(of("DEMO101"), two(3), "{told}");
    // (The model gets no materials before the first class.)
    assert_eq!(of("DEMO202"), two(1), "{told}");
    assert_eq!(of("DEMO303"), "none", "{told}");
    assert_eq!(of("DEMO404"), "no week has materials listed", "{told}");
    assert_eq!(of("Z Tasks: at most 1 in all"), "none", "{told}");
    assert_eq!(new_weeks(&told).len(), 5, "{told}");
    // White space in a folder's name stays: the model may copy the id from here.
    for code in [
        "PHYS 110  Optics",
        "数据结构\u{3000}周",
        "DEMO\u{a0}505",
        "DEMO 505",
    ] {
        let store = store_with(&[code]);
        let told = plan(&store, 14, at(date("2026-09-17"), "09:00"));
        let id = format!("[course_id: {}]", course_id(code));
        assert!(new_weeks(&told).concat().contains(&id), "{told}");
        assert_eq!(told.matches(&id).count(), 2, "{told}");
    }
}

/// A course that has only its term's dates may be in exams in the last three weeks of them.
#[test]
fn no_week_is_named_that_may_be_in_the_exams() {
    let weeks = |store: &Store| {
        let told = plan(store, 28, at(date("2026-11-19"), "09:00"));
        let weeks = new_weeks(&told).concat();
        let mondays = weeks.split("from Monday, ").skip(1);
        mondays.map(|day| day[..10].to_string()).collect::<Vec<_>>()
    };
    let of = |start: Option<&str>, end: Option<&str>| {
        let store = store_with_calendars(&[]);
        let course = canvas_course(
            &store,
            LmsCourseInfo {
                term_name: Some("Fall 2026".into()),
                term_start: Some(date("2026-09-08")),
                term_end: Some(date("2026-12-22")),
                course_start: start.map(date),
                course_end: end.map(date),
                ..LmsCourseInfo::default()
            },
        );
        add_file(&store, &course, Some(1));
        store
    };
    let only_the_term = of(None, None);
    assert_eq!(weeks(&only_the_term), ["2026-11-23", "2026-11-30"]);
    let its_own = of(Some("2026-09-08"), Some("2026-12-08"));
    assert_eq!(weeks(&its_own), ["2026-11-23", "2026-11-30", "2026-12-07"]);
}

/// The task for new materials is for all courses. It can be given the plan's course when there is
/// only one, weeks are named for it, and no deadline is without a course.
#[test]
fn new_materials_are_of_the_only_course() {
    let of = |store: &Store, days| {
        let scope = PlanScope {
            horizon_days: days,
            ..PlanScope::default()
        };
        let context = plan_context(store, &scope, at(date("2026-09-17"), "09:00")).unwrap();
        let of = context.new_materials_of();
        of.map(|(course, from)| (course.to_string(), from))
    };
    let store = store_with_calendars(&["DEMO101"]);
    // No week of it has materials.
    assert_eq!(of(&store, 14), None);
    add_file(&store, &course_id("DEMO101"), Some(1));
    let from = date("2026-09-21");
    assert_eq!(of(&store, 14), Some((course_id("DEMO101"), from)));
    // To the Sunday of today's week.
    assert_eq!(of(&store, 4), None);
    let mut quiz = event(
        "DEMO101",
        EventKind::QuizDue,
        "Quiz 2 of another course",
        local(date("2026-09-24"), "10:00"),
    );
    (quiz.source_id, quiz.course_id) = (FEED.into(), None);
    store.replace_events(FEED, &[quiz]).unwrap();
    assert_eq!(of(&store, 14), None);
    store.replace_events(FEED, &[]).unwrap();
    add_course(&store, "DEMO202", "2026-09-08", "2026-12-04");
    assert_eq!(of(&store, 14), None);
}

/// The deadlines a plan can have a task for: what is due up to its last day, and a test that has a
/// day of the plan before it. A calendar entry that may be a class is none.
#[test]
fn a_plan_s_deadlines_are_those_it_can_have_a_task_for() {
    let store = store_with_calendars(&["DEMO101"]);
    let of = |kind, title: &str, day: &str| Event {
        source_id: FEED.into(),
        ..event("DEMO101", kind, title, local(date(day), "10:00"))
    };
    let feed = [
        of(EventKind::AssignmentDue, "Essay due today", "2026-10-19"),
        of(EventKind::QuizDue, "Quiz today", "2026-10-19"),
        of(EventKind::QuizDue, "Quiz 2", "2026-10-20"),
        of(EventKind::AssignmentDue, "Essay\n2", "2026-10-25"),
        of(EventKind::AssignmentDue, "Essay 3", "2026-10-26"),
        of(EventKind::Exam, "Midterm", "2026-10-26"),
        of(EventKind::Exam, "Exam", "2026-10-27"),
        Event {
            course_id: None,
            ..of(EventKind::QuizDue, "Quiz 1 of another course", "2026-10-21")
        },
        // One that Canvas says is an assignment, stored as a class; one that may be due; a class.
        Event {
            course_id: Some(course_id("DEMO101")),
            ..entry(
                "event-assignment-7",
                "Reflection",
                local(date("2026-10-23"), "10:00"),
            )
        },
        Event {
            course_id: Some(course_id("DEMO101")),
            ..entry("8", "Field notes", local(date("2026-10-24"), "10:00"))
        },
        lasting(of(EventKind::ClassEvent, "Tutorial", "2026-10-22")),
    ];
    store.replace_events(FEED, &feed).unwrap();
    let scope = PlanScope {
        horizon_days: 7,
        ..PlanScope::default()
    };
    let context = plan_context(&store, &scope, at(date("2026-10-19"), "09:00")).unwrap();
    assert!(text(&context).contains(": Field notes (calendar_entry)"));
    let deadlines = context.deadlines().iter();
    let told = deadlines.map(|d| (d.course_id.is_some(), &*d.title, d.due.to_string()));
    let of_the_course = [
        (true, "Essay due today", "2026-10-19"),
        (true, "Quiz 2", "2026-10-20"),
        (true, "Reflection", "2026-10-23"),
        (true, "Essay 2", "2026-10-25"),
        (true, "Midterm", "2026-10-26"),
    ];
    let mut expected = of_the_course.to_vec();
    expected.push((false, "Quiz 1 of another course", "2026-10-21"));
    let expected = expected.into_iter().map(|(c, t, d)| (c, t, d.to_string()));
    assert_eq!(told.collect::<Vec<_>>(), expected.collect::<Vec<_>>());
}

/// Between the two parts of a full-year course there is a break, as its phase says: the last
/// class of the first part isn't the course's, and the note says when the break ends.
#[test]
fn the_weeks_between_two_terms_are_a_break() {
    for exams_end in [Some(date("2027-04-30")), None] {
        let store = store_with(&["DEMO101"]);
        let calendar = calendar_from_dates(&DatesDraft {
            first_class: date("2026-09-08"),
            first_week_number: 1,
            last_class: Some(date("2026-12-04")),
            exams_end,
            final_exam_on: None,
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
}

/// A Canvas course in `store_with_calendars`, with the dates of `lms`.
fn canvas_course(store: &Store, lms: LmsCourseInfo) -> String {
    canvas_course_in(store, CANVAS, "DEMO101", lms)
}

fn canvas_course_in(store: &Store, source: &str, code: &str, lms: LmsCourseInfo) -> String {
    let id = format!("{source}/course/101");
    store
        .upsert_course(&CourseUpsert {
            id: id.clone(),
            source_id: source.into(),
            external_id: "101".into(),
            code: Some(code.into()),
            name: format!("{code} Demo Studies"),
            term_start: lms.course_start.or(lms.term_start),
            term_end: lms.course_end.or(lms.term_end),
            url: None,
            syllabus_text: None,
            lms: LmsCourseInfo {
                time_zone: Some("America/Toronto".into()),
                ..lms
            },
        })
        .unwrap();
    id
}

/// The last day of classes is told when somebody stated it. A term ends with its exams: a course
/// that has only its dates isn't in classes to that day, also when the student set its start.
#[test]
fn the_end_of_a_term_is_not_the_last_class() {
    let term = || LmsCourseInfo {
        term_name: Some("Fall 2026".into()),
        term_start: Some(date("2026-09-08")),
        term_end: Some(date("2026-12-22")),
        ..LmsCourseInfo::default()
    };
    let last_class = |store: &Store, day: &str| {
        let told = dated(store, day);
        told.into_iter().find(|line| line.starts_with("Last class"))
    };
    let store = store_with_calendars(&[]);
    let id = canvas_course(&store, term());
    // A Monday, a Thursday, a Saturday and a Sunday in the last days of the term.
    let in_exams = ["2026-12-21", "2026-12-17", "2026-12-19", "2026-12-20"];
    let before = ["2026-12-07", "2026-12-03", "2026-12-05", "2026-12-06"];
    for start in [None, Some(date("2026-09-10"))] {
        store.set_course_term(&id, start, None).unwrap();
        for day in in_exams {
            assert_eq!(last_class(&store, day), None, "{day}, {start:?}");
        }
    }
    // The student's own last day, with their start or without one.
    let last = Some("Last class: Tuesday, 2026-12-08".to_string());
    for start in [None, Some(date("2026-09-10"))] {
        let end = Some(date("2026-12-08"));
        store.set_course_term(&id, start, end).unwrap();
        for day in before {
            assert_eq!(last_class(&store, day), last, "{day}, {start:?}");
        }
    }
    // An end far after the course's session: the session's stands for it, which nobody stated. (No
    // school calendar has this campus, whose last class would stand for it otherwise.)
    let store = store_with_calendars(&[]);
    let too_late = LmsCourseInfo {
        course_start: Some(date("2026-09-08")),
        course_end: Some(date("2027-02-26")),
        ..term()
    };
    canvas_course_in(&store, SCHOOL, "DEM101H7 F LEC0101 20269", too_late);
    for day in ["2026-12-28", "2026-12-24", "2026-12-26", "2026-12-27"] {
        let told = dated(&store, day);
        assert!(told.contains(&"Phase: teaching".to_string()), "{told:?}");
        assert_eq!(last_class(&store, day), None, "{day}");
    }
    // The school's, under the student's start.
    let code = "DEM101H5 F LEC0101 20269";
    let store = store_with_calendars(&[]);
    let id = canvas_course_in(&store, SCHOOL, code, LmsCourseInfo::default());
    let start = Some(date("2026-09-10"));
    store.set_course_term(&id, start, None).unwrap();
    for day in before {
        assert_eq!(last_class(&store, day), last, "{day}");
    }
    // The course's own.
    let store = store_with_calendars(&[]);
    let dates = LmsCourseInfo {
        course_start: Some(date("2026-09-08")),
        course_end: Some(date("2026-12-08")),
        ..term()
    };
    canvas_course(&store, dates);
    for day in before {
        assert_eq!(last_class(&store, day), last, "{day}");
    }
}

/// The student's own last day, with no start, over the school's calendar: theirs is told, and after
/// it classes are over, though the school's go on.
#[test]
fn the_student_s_last_day_stands_for_the_school_s() {
    let store = store_with_calendars(&[]);
    let code = "DEM101H5 F LEC0101 20269";
    let id = canvas_course_in(&store, SCHOOL, code, LmsCourseInfo::default());
    let of = |day: &str, start: &str| {
        let told = dated(&store, day);
        told.into_iter().find(|line| line.starts_with(start))
    };
    let before = ["2026-11-30", "2026-11-26", "2026-11-28", "2026-11-29"];
    let between = ["2026-12-07", "2026-12-03", "2026-12-05", "2026-12-06"];
    let school = Some("Last class: Tuesday, 2026-12-08".to_string());
    for day in between {
        assert_eq!(of(day, "Phase: "), Some("Phase: teaching".into()), "{day}");
        assert_eq!(of(day, "Last class: "), school, "{day}");
    }
    let end = Some(date("2026-11-30"));
    store.set_course_term(&id, None, end).unwrap();
    let own = Some("Last class: Monday, 2026-11-30".to_string());
    for day in before {
        assert_eq!(of(day, "Last class: "), own, "{day}");
    }
    for day in between {
        let phase = of(day, "Phase: ").unwrap();
        assert!(phase.starts_with("Phase: exam_period"), "{day}: {phase}");
        assert_eq!(of(day, "Last class: "), None, "{day}");
    }
}

/// The number of the week that begins next, as a note of `day` tells it.
fn next_week(store: &Store, day: NaiveDate) -> Option<String> {
    let told = dated(store, &day.to_string());
    told.into_iter().find(|line| line.starts_with("Week "))
}

/// A course that starts next Monday is in no week yet; the note covers its first days.
#[test]
fn the_first_week_is_told_before_it_begins() {
    let store = store_with(&[]);
    add_course(&store, "DEMO101", "2027-01-11", "2027-04-09");
    let first = Some("Week 1: from Monday, 2027-01-11".to_string());
    for day in ["2027-01-04", "2027-01-07", "2027-01-09", "2027-01-10"] {
        assert_eq!(next_week(&store, date(day)), first, "{day}");
        assert!(dated(&store, day).contains(&"Phase: not_started".to_string()));
    }
    // The Monday after this one is a week too early.
    assert_eq!(next_week(&store, date("2027-01-03")), None);
    let second = Some("Week 2: from Monday, 2027-01-18".to_string());
    assert_eq!(next_week(&store, date("2027-01-11")), second);
}

/// Where the course's modules count otherwise than its dates, the dates don't tell the next week:
/// here PageLamp doesn't know of the reading week, and week 8 opens a week late.
#[test]
fn a_next_week_never_contradicts_the_current_one() {
    let store = store_with_calendars(&[]);
    let id = canvas_course(
        &store,
        LmsCourseInfo {
            course_start: Some(date("2026-09-08")),
            course_end: Some(date("2026-12-08")),
            ..LmsCourseInfo::default()
        },
    );
    let mondays = (1..=7)
        .map(|week| (week, date("2026-08-31") + Duration::weeks(week)))
        .chain([(8, date("2026-11-02"))]);
    let modules: Vec<Module> = mondays
        .map(|(week, monday)| Module {
            id: format!("{id}/module/{week}"),
            course_id: id.clone(),
            name: format!("Week {week}"),
            position: Some(week),
            unlock_at: Some(local(monday, "08:00")),
            week_hint: u32::try_from(week).ok(),
        })
        .collect();
    store.replace_modules(&id, &modules).unwrap();
    let eighth = Some("Week 8: from Monday, 2026-10-26".to_string());
    for day in ["2026-10-19", "2026-10-22", "2026-10-24", "2026-10-25"] {
        assert_eq!(next_week(&store, date(day)), eighth, "{day}");
    }
    for day in ["2026-11-02", "2026-11-05", "2026-11-07", "2026-11-08"] {
        let told = note(&store, at(date(day), "09:00"));
        assert!(told.contains("\nCurrent week: 8\n"), "{told}");
        assert_eq!(next_week(&store, date(day)), None, "{day}");
    }
    // A plan names the Mondays alone, as it is told once the course has materials for a week.
    let line = |weeks: &str| [format!("- [course_id: {id}] {weeks}")];
    let in_plan = || plan(&store, 12, at(date("2026-11-05"), "09:00"));
    assert_eq!(new_weeks(&in_plan()), line("no week has materials listed"));
    add_file(&store, &id, Some(1));
    let both = "the week from Monday, 2026-11-09, the week from Monday, 2026-11-16";
    assert_eq!(new_weeks(&in_plan()), line(both));
    // Week 9 is the one after the modules' week, though the dates would count 10.
    add_file(&store, &id, Some(10));
    assert_eq!(new_weeks(&in_plan()), line(both));
    add_file(&store, &id, Some(9));
    assert_eq!(
        new_weeks(&in_plan()),
        line("the week from Monday, 2026-11-16")
    );
}

/// The module of the week that begins next Monday may open on the Friday, the Saturday or the Sunday
/// before: the dates and the modules still count alike. On a Thursday that can't be told from a
/// course that counts otherwise.
#[test]
fn a_module_that_opens_before_its_week_leaves_the_numbers() {
    let monday = date("2026-10-05");
    for (opens, numbered) in [(4, false), (3, true), (2, true), (1, true)] {
        let store = store_with_calendars(&[]);
        let id = canvas_course(
            &store,
            LmsCourseInfo {
                course_start: Some(date("2026-09-08")),
                course_end: Some(date("2026-12-08")),
                ..LmsCourseInfo::default()
            },
        );
        add_file(&store, &id, Some(1));
        let day = monday - Duration::days(opens);
        let fifth = Module {
            id: format!("{id}/module/5"),
            course_id: id.clone(),
            name: "Week 5".into(),
            position: Some(5),
            unlock_at: Some(local(day, "08:00")),
            week_hint: Some(5),
        };
        store.replace_modules(&id, &[fifth]).unwrap();
        let told = plan(&store, 14, at(day, "09:00"));
        assert!(told.contains("\nCurrent week: 5\n"), "{told}");
        let week = |number: u32, from: &str| match numbered {
            true => format!("week {number} (from {})", named(date(from))),
            false => format!("the week from {}", named(date(from))),
        };
        let both = [week(5, "2026-10-05"), week(6, "2026-10-12")].join(", ");
        let weeks = new_weeks(&told).concat();
        assert!(weeks.ends_with(&format!("] {both}")), "{day}: {weeks}");
    }
}

/// The week of the first class is told from that day, and not in a plan that ends before it.
#[test]
fn the_first_week_begins_with_the_first_class() {
    let store = store_with(&[]);
    add_course(&store, "DEMO101", "2027-01-14", "2027-04-09");
    add_file(&store, &course_id("DEMO101"), Some(1));
    let told = |days| plan(&store, days, at(date("2027-01-07"), "09:00"));
    let line = |weeks: &str| [format!("- [course_id: {}] {weeks}", course_id("DEMO101"))];
    assert_eq!(new_weeks(&told(7)), line("none"));
    let first = "week 1 (from Thursday, 2027-01-14)";
    assert_eq!(new_weeks(&told(8)), line(first));
    let second = "week 2 (from Monday, 2027-01-18)";
    assert_eq!(new_weeks(&told(12)), line(&format!("{first}, {second}")));
}

/// With a start alone a course's weeks are counted for a while (16, or 30 in a full-year course);
/// a week after that isn't announced.
#[test]
fn a_week_after_an_open_course_may_be_over_is_not_told() {
    let open = |name: &str| {
        let store = store_with_calendars(&[]);
        let lms = LmsCourseInfo {
            term_name: Some(name.into()),
            course_start: Some(date("2026-09-07")),
            ..LmsCourseInfo::default()
        };
        add_file(&store, &canvas_course(&store, lms), Some(1));
        store
    };
    // The Monday of week `n`, and the line that announces the one after it.
    let monday = |n: i64| date("2026-08-31") + Duration::weeks(n);
    let after = |n: i64| Some(format!("Week {}: from {}", n + 1, named(monday(n + 1))));
    let (one_term, full_year) = (open("Fall 2026"), open("Full Year 2026-27"));
    // One with a last class is over when that says so.
    let with_an_end = store_with(&[]);
    add_course(&with_an_end, "DEMO101", "2026-09-07", "2027-01-29");
    for weekday in [0, 3, 5, 6].map(Duration::days) {
        for week in [14, 15] {
            let day = monday(week) + weekday;
            assert_eq!(next_week(&one_term, day), after(week), "{day}");
        }
        assert_eq!(next_week(&one_term, monday(16) + weekday), None);
        assert_eq!(next_week(&with_an_end, monday(16) + weekday), after(16));
        for week in [15, 17, 29] {
            let day = monday(week) + weekday;
            assert_eq!(next_week(&full_year, day), after(week), "{day}");
        }
        assert_eq!(next_week(&full_year, monday(30) + weekday), None);
    }
    // A plan names weeks up to three before that: the last ones counted may be exams.
    let named_in = |store: &Store, week: i64| {
        let told = plan(store, 28, at(monday(week), "09:00"));
        new_weeks(&told).concat().matches(" (from ").count()
    };
    assert_eq!(
        [12, 13, 14, 15, 16].map(|week| named_in(&one_term, week)),
        [1, 0, 0, 0, 0]
    );
    assert_eq!(
        [14, 17, 18, 26, 28].map(|week| named_in(&full_year, week)),
        [0, 3, 3, 1, 0]
    );
}

/// The slides of a course's weeks from Monday, 2026-09-07 on, each posted `ahead` of its Monday at
/// 8:00. `off`: the Monday without classes, whose week has no number.
fn weekly_slides(id: &str, ahead: Duration, off: Option<&str>) -> Vec<MaterialUpsert> {
    let off = off.map(date);
    let mondays = (0..13).map(|n| date("2026-09-07") + Duration::weeks(n));
    let weeks = mondays.filter(|monday| Some(*monday) != off).zip(1..);
    let slides = weeks.map(|(monday, week)| MaterialUpsert {
        id: format!("{id}/file/week-{week}"),
        course_id: id.into(),
        module_id: None,
        kind: MaterialKind::File,
        title: format!("Week {week} slides"),
        url: None,
        local_path: None,
        mime: None,
        published_at: Some(local(monday, "08:00") - ahead),
        week_hint: Some(week),
    });
    slides.collect()
}

/// On every day of ten weeks, of a course whose slides are there once they are posted: how many plans
/// name no week, how many name one without its number, and the last day that any of them names. Each
/// named day is one on which the app shows classes, and the week it shows is the one that is named.
#[test]
fn every_day_of_a_term_names_weeks_of_classes() {
    let own_dates = |term: Option<(&str, &str)>, end: Option<&str>| LmsCourseInfo {
        course_start: Some(date("2026-09-08")),
        course_end: end.map(date),
        term_name: Some("Fall 2026".into()),
        term_start: term.map(|(start, _)| date(start)),
        term_end: term.map(|(_, end)| date(end)),
        ..LmsCourseInfo::default()
    };
    let canvas = |lms: LmsCourseInfo| {
        let store = store_with_calendars(&[]);
        let id = canvas_course(&store, lms);
        (store, id)
    };
    let school = |lms: LmsCourseInfo| {
        let store = store_with_calendars(&[]);
        let id = canvas_course_in(&store, SCHOOL, "DEM101H5 F LEC0101 20269", lms);
        (store, id)
    };
    let with_break = |numbered| (course_with_reading_week(numbered), course_id("DEMO101"));
    let early = Some(("2026-09-01", "2026-12-31"));
    let only_the_term = LmsCourseInfo {
        course_start: None,
        ..own_dates(early, None)
    };
    let to_the_last_class = |term| canvas(own_dates(term, Some("2026-12-08")));
    let without_an_end = own_dates(Some(("2026-09-08", "2026-12-22")), None);
    let (friday, sunday) = (Duration::hours(62), Duration::hours(14));
    let (no, off) = (Duration::zero(), Some("2026-10-26"));
    let (term, its_end) = (("2026-09-14", 14), ("2026-10-12", 28));
    // The course; how long before its Monday a week's slides are posted, and whether in a module
    // that opens then; the week without classes; the first of the days, and how many a plan has.
    // Then what is told.
    let rows = [
        (
            to_the_last_class(None),
            no,
            false,
            None,
            term,
            (0, 0, "2026-11-30"),
        ),
        (
            to_the_last_class(early),
            no,
            false,
            None,
            term,
            (7, 63, "2026-11-16"),
        ),
        (
            school(LmsCourseInfo::default()),
            no,
            false,
            off,
            term,
            (1, 0, "2026-11-30"),
        ),
        (
            school(only_the_term),
            no,
            false,
            off,
            term,
            (8, 62, "2026-11-30"),
        ),
        (
            to_the_last_class(None),
            friday,
            true,
            None,
            term,
            (0, 0, "2026-11-30"),
        ),
        (
            to_the_last_class(None),
            sunday,
            true,
            None,
            term,
            (0, 0, "2026-11-30"),
        ),
        (
            with_break(false),
            no,
            false,
            off,
            term,
            (1, 0, "2026-11-30"),
        ),
        (
            with_break(true),
            no,
            false,
            None,
            term,
            (1, 0, "2026-11-30"),
        ),
        (
            canvas(without_an_end),
            no,
            false,
            None,
            its_end,
            (21, 0, "2026-11-30"),
        ),
    ];
    for (row, ((store, id), ahead, in_modules, off, (first, days), expected)) in
        rows.into_iter().enumerate()
    {
        let slides = weekly_slides(&id, ahead, off);
        let module = |slide: &MaterialUpsert| Module {
            id: slide.id.replace("/file/", "/module/"),
            course_id: id.clone(),
            name: slide.title.replace(" slides", ""),
            position: slide.week_hint.map(Into::into),
            unlock_at: slide.published_at,
            week_hint: slide.week_hint,
        };
        if in_modules {
            let modules: Vec<Module> = slides.iter().map(module).collect();
            store.replace_modules(&id, &modules).unwrap();
        }
        let (mut none, mut without_number, mut named) = (0, 0, Vec::new());
        for day in (0..70).map(|n| date(first) + Duration::days(n)) {
            let now = at(day, "20:00");
            for slide in slides.iter().filter(|s| s.published_at <= Some(now.now)) {
                store.upsert_material(slide).unwrap();
            }
            let told = new_weeks(&plan(&store, days, now)).concat();
            none += u32::from(told.ends_with("] none"));
            without_number += u32::from(told.contains("the week from "));
            let mut mondays = told.split("from Monday, ");
            let mut before = mondays.next().unwrap();
            for rest in mondays {
                let number = before.trim_end_matches([' ', '(']).rsplit(' ').next();
                named.push((day, date(&rest[..10]), number.unwrap().parse().ok()));
                before = rest;
            }
        }
        let last = named.iter().map(|(_, monday, _)| *monday).max().unwrap();
        let told = (none, without_number, &*last.to_string());
        assert_eq!(told, expected, "row {row}");
        for (day, monday, number) in named {
            let shown = &list_courses(&store, false, at(monday, "20:00")).unwrap()[0].timeline;
            let week: Option<u32> = number.or(shown.current_week);
            let shown = (shown.phase, shown.current_week);
            assert_eq!(
                shown,
                (CoursePhase::Teaching, week),
                "row {row}, {day}: {monday}"
            );
        }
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
    let for_today = "<course_structure>\nStudy plan for today:\n- Task 0 (done)\n";
    assert!(told.contains(for_today), "{told}");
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
        let for_today = format!("\nStudy plan for today:\n- Task {days}\n");
        assert_eq!(told.contains(&for_today), days < 10, "{told}");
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

/// A plan as if it had been saved at `time` on `day`.
fn save_on(store: &Store, day: NaiveDate, time: &str, items: Vec<StudyPlanItem>) {
    let id = store
        .save_study_plan(&StudyPlan {
            horizon_start: items.iter().map(|item| item.date).min().unwrap_or(day),
            horizon_end: items.iter().map(|item| item.date).max().unwrap_or(day),
            items,
            notes: None,
        })
        .unwrap()
        .id;
    let saved = local(day, time).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let set = "UPDATE study_plans SET created_at = ?1 WHERE id = ?2";
    store.conn().execute(set, (saved, id)).unwrap();
}

/// "Read week 6 +" is done, "Read week 6" isn't.
fn planned(day: NaiveDate, course: Option<&str>, title: &str) -> StudyPlanItem {
    StudyPlanItem {
        date: day,
        course_id: course.map(str::to_string),
        title: title.trim_end_matches(" +").into(),
        description: None,
        material_ids: Vec::new(),
        minutes: Some(30),
        done: title.ends_with(" +"),
    }
}

/// The note's line on the plans' progress, and that the digest counts the same.
fn progress(store: &Store, at: AsOf) -> String {
    let told = note(store, at);
    let line = lines(&told, "Study plan progress").pop();
    let line = line.unwrap_or_default().to_string();
    let plan = weekly_digest(store, at).unwrap().plan.unwrap();
    let counted = format!("{} of {}", plan.last_week_done, plan.last_week_planned);
    match line.is_empty() {
        true => assert_eq!(counted, "0 of 0"),
        false => assert!(line.ends_with(&format!(" {counted} items done.")), "{line}"),
    }
    line
}

/// What was done of a plan counts after another one took its place: each day belongs to the newest
/// plan that can speak of it, and nothing is counted twice.
#[test]
fn a_new_plan_doesn_t_take_away_what_was_done_of_the_last_one() {
    // Monday, 2026-10-19.
    let day = |n: i64| date(DAYS[0]) + Duration::days(n);
    let of = |n: i64, title: &str| planned(day(n), Some("DEMO101"), title);
    let store = store_with(&["DEMO101", "DEMO404"]);
    store
        .set_course_hidden(&course_id("DEMO404"), true)
        .unwrap();
    let first = vec![
        of(0, "Read week 6 +"),
        of(0, "Problems 6 +"),
        of(1, "Go over week 5"),
        of(2, "Draw the cell +"),
        of(2, "Read week 7 (1/2)"),
        of(3, "Summarise week 6 +"),
        of(3, "Read week 7 (2/2)"),
        of(5, "Practice quiz"),
    ];
    save_on(&store, day(0), "08:00", first);
    let since_monday = "Study plan progress: since Monday, 2026-10-19:";
    let told = progress(&store, at(day(3), "12:00"));
    assert_eq!(told, format!("{since_monday} 3 of 5 items done."));

    // Thursday at noon. The new plan has the reading of week 7 again, in one piece, and a task
    // for the hidden course.
    let mut second = vec![
        of(3, "Learn the terms +"),
        of(4, "Read the week 7 notes"),
        of(5, "Read week 7 +"),
        of(6, "Practice quiz on week 6 +"),
        of(8, "Go over week 7"),
    ];
    second.push(planned(day(4), Some("DEMO404"), "Read week 1"));
    save_on(&store, day(3), "12:30", second);
    // That day nothing of the new plan is over, and what was done on Monday still was.
    let told = progress(&store, at(day(3), "20:00"));
    assert_eq!(told, format!("{since_monday} 3 of 5 items done."));
    // On Sunday: Monday to Wednesday without the part of the reading that came again, what was
    // done on Thursday morning, and the new plan's. Not the open ones that nobody could do any
    // more from Thursday on.
    let told = progress(&store, at(day(6), "18:00"));
    assert_eq!(told, format!("{since_monday} 6 of 8 items done."));
    // Monday is the first of the last 7 days: the whole week.
    let told = progress(&store, at(day(7), "09:00"));
    assert_eq!(told, "Study plan progress: last 7 days 7 of 9 items done.");
    // The first plan's days go, one after the other, and then it was replaced before the week.
    let told = progress(&store, at(day(9), "09:00"));
    assert_eq!(told, "Study plan progress: last 7 days 5 of 7 items done.");
    let told = progress(&store, at(day(11), "09:00"));
    assert_eq!(told, "Study plan progress: last 7 days 2 of 4 items done.");
    // Today's items are the newest plan's alone.
    let told = note(&store, at(day(5), "09:00"));
    let today = told.split("Study plan for today:\n").nth(1).unwrap();
    assert!(today.starts_with("- Read week 7 (done)\n\n</"), "{told}");

    // A new plan every Sunday: what stayed open in the old one isn't forgotten.
    let store = store_with(&["DEMO101"]);
    let week = (0..6).map(|n| of(n, &format!("Task {n}{}", if n < 2 { " +" } else { "" })));
    save_on(&store, day(-1), "20:00", week.collect());
    save_on(
        &store,
        day(6),
        "20:00",
        vec![of(7, "Task 7"), of(8, "Task 8")],
    );
    let told = progress(&store, at(day(7), "09:00"));
    assert_eq!(told, "Study plan progress: last 7 days 2 of 6 items done.");
}

/// A student who makes three plans on one day follows the last one. What they ticked off in any
/// of them counts, once.
#[test]
fn several_plans_of_one_day_count_once() {
    // Saturday, 2026-10-24.
    let day = |n: i64| date(DAYS[2]) + Duration::days(n);
    let store = store_with(&["DEMO101"]);
    let (code, id) = (Some("DEMO101"), course_id("DEMO101"));
    let try_one = [
        planned(day(0), code, "Read week 7 +"),
        planned(day(0), code, "Problems 7"),
        planned(day(1), None, "Tidy the notes"),
    ];
    let try_two = [
        planned(day(0), code, "Read week 7 +"),
        planned(day(0), code, "Draw the cell +"),
        planned(day(1), None, "Tidy the notes +"),
    ];
    // The last one names the course by its id, and has what was done before as open.
    let last = [
        planned(day(0), Some(&id), "Read week 7"),
        planned(day(0), Some(&id), "Learn the terms"),
        planned(day(1), None, "Tidy the notes"),
        planned(day(1), None, "Tidy the notes"),
    ];
    for (time, items) in [("09:00", try_one), ("09:20", try_two)] {
        save_on(&store, day(0), time, items.to_vec());
    }
    save_on(&store, day(0), "22:15", last.to_vec());
    assert_eq!(progress(&store, at(day(0), "23:00")), "");
    let since = "Study plan progress: since Saturday, 2026-10-24:";
    let told = progress(&store, at(day(1), "09:00"));
    assert_eq!(told, format!("{since} 2 of 3 items done."));
    // (The same item twice in one plan is two, as it always was.)
    let told = progress(&store, at(day(2), "09:00"));
    assert_eq!(told, format!("{since} 3 of 5 items done."));
}

/// A plan made in the evening for the days to come doesn't take the day it was made on: what was
/// open then was missed.
#[test]
fn a_plan_made_in_the_evening_begins_the_next_day() {
    // Monday, 2026-10-19.
    let day = |n: i64| date(DAYS[0]) + Duration::days(n);
    let of = |n: i64, title: &str| planned(day(n), Some("DEMO101"), title);
    let store_of = |plans: Vec<(i64, &str, Vec<StudyPlanItem>)>| {
        let store = store_with(&["DEMO101"]);
        for (saved, time, items) in plans {
            save_on(&store, day(saved), time, items);
        }
        store
    };
    let last_7_days =
        |counted: &str| format!("Study plan progress: last 7 days {counted} items done.");

    // Each evening a plan for the next day, half of which is done.
    let evenings = (-1..7).map(|n| {
        let items = [format!("Task {n} +"), format!("Problems {n}")];
        (n, "21:00", items.map(|title| of(n + 1, &title)).to_vec())
    });
    let store = store_of(evenings.collect());
    let told = progress(&store, at(day(7), "09:00"));
    assert_eq!(told, last_7_days("7 of 14"));

    // A plan on Sunday evening, with two tasks of Sunday open.
    let week = |sunday: &[&str]| {
        let days = ["Task 0 +", "Task 1 +", "Task 2 +", "Task 3 +", "Task 4"];
        let days = (0..).zip(days).map(|(n, title)| of(n, title));
        days.chain(sunday.iter().map(|title| of(6, title)))
            .collect()
    };
    let sunday: &[&str] = &["Task 5 +", "Task 6", "Task 7"];
    for (time, counted) in [
        ("17:59", "5 of 6"),
        ("18:00", "5 of 8"),
        ("23:50", "5 of 8"),
    ] {
        let next = vec![of(7, "Task 8")];
        let store = store_of(vec![(-1, "20:00", week(sunday)), (6, time, next)]);
        let told = progress(&store, at(day(7), "09:00"));
        assert_eq!(told, last_7_days(counted), "{time}");
    }
    // One that has something for that evening does take the day.
    let next = vec![of(6, "Look at week 8"), of(7, "Task 8")];
    let store = store_of(vec![(-1, "20:00", week(sunday)), (6, "20:00", next)]);
    let told = progress(&store, at(day(7), "09:00"));
    assert_eq!(told, last_7_days("5 of 7"));

    // What was missed today and comes again tomorrow is one task still.
    let first = vec![of(0, "Task 0 +"), of(2, "Problems 6"), of(3, "Task 3")];
    let second = vec![of(3, "Problems 6 +"), of(4, "Task 3")];
    let store = store_of(vec![(0, "08:00", first), (2, "21:00", second)]);
    let since = "Study plan progress: since Monday, 2026-10-19:";
    let told = progress(&store, at(day(5), "09:00"));
    assert_eq!(told, format!("{since} 2 of 3 items done."));

    // Nothing done on two days: that is said, and from which day on.
    let store = store_of(vec![
        (0, "21:00", vec![of(1, "Task 1")]),
        (1, "21:00", vec![of(2, "Task 2")]),
        (2, "21:00", vec![of(3, "Task 3")]),
    ]);
    let told = progress(&store, at(day(3), "09:00"));
    let since = "Study plan progress: since Tuesday, 2026-10-20:";
    assert_eq!(told, format!("{since} 0 of 2 items done."));
}

/// A task that a plan has on several days is one of each day: a missed one isn't put off when the
/// next plan has the same title. One that stands there once is.
#[test]
fn a_repeated_task_is_one_of_each_day() {
    let day = |n: i64| date(DAYS[0]) + Duration::days(n);
    let of = |n: i64, title: &str| planned(day(n), Some("DEMO101"), title);
    let daily = |from: i64, done: &[i64]| -> Vec<StudyPlanItem> {
        let cards = (from..from + 7).map(|n| StudyPlanItem {
            done: done.contains(&n),
            ..of(n, "Review flashcards")
        });
        cards.collect()
    };
    let counted = |plans: &[(i64, &str, Vec<StudyPlanItem>)], read: i64| {
        let store = store_with(&["DEMO101"]);
        for (saved, time, items) in plans {
            save_on(&store, day(*saved), time, items.clone());
        }
        let told = progress(&store, at(day(read), "09:00"));
        let words: Vec<&str> = told.split(' ').rev().take(5).collect();
        format!("{} of {}", words[4], words[2])
    };

    // Every day, in a new plan each Sunday evening.
    let weekly = [
        (-1, "20:00", daily(0, &[0, 1, 2])),
        (6, "20:00", daily(7, &[7])),
    ];
    for (read, right) in [(7, "3 of 7"), (8, "3 of 7"), (9, "2 of 7"), (10, "1 of 7")] {
        assert_eq!(counted(&weekly, read), right, "{read}");
    }
    // Planned anew on a Thursday.
    let anew = |first: &[i64], second: &[i64]| {
        [
            (-1, "20:00", daily(0, first)),
            (3, "12:00", daily(3, second)),
        ]
    };
    assert_eq!(counted(&anew(&[0], &[3, 4]), 5), "3 of 5");
    assert_eq!(counted(&anew(&[], &[]), 6), "0 of 6");
    // Also when only one of its days is in the week that is counted.
    let twice = [
        (-6, "08:00", vec![of(-4, "Problems"), of(1, "Problems")]),
        (3, "08:00", vec![of(4, "Problems +")]),
    ];
    assert_eq!(counted(&twice, 6), "1 of 2");

    // One task put off, once or twice.
    let sheet = |saved, on, done: &str| (saved, "08:00", vec![of(on, &format!("Sheet 6{done}"))]);
    assert_eq!(counted(&[sheet(0, 1, ""), sheet(3, 4, " +")], 6), "1 of 1");
    let put_off = [sheet(0, 1, ""), sheet(2, 3, ""), sheet(4, 5, " +")];
    assert_eq!(counted(&put_off, 6), "1 of 1");
    // A split one that was missed, planned again in parts and in one piece.
    let parts = |saved, on: i64, done: &str| {
        let parts = vec![
            of(on, &format!("Read week 7 (1/2){done}")),
            of(on + 1, "Read week 7 (2/2)"),
        ];
        (saved, "08:00", parts)
    };
    let whole = (3, "08:00", vec![of(4, "Read week 7 +")]);
    assert_eq!(counted(&[parts(0, 0, ""), parts(3, 3, " +")], 5), "1 of 2");
    assert_eq!(counted(&[parts(0, 0, ""), whole.clone()], 5), "1 of 1");
    assert_eq!(counted(&[parts(0, 0, " +"), whole], 5), "2 of 2");
    // A copy that moves the rest a day later.
    let rest = |saved, by: i64| {
        let mut items = vec![of(0, "Task 0 +")];
        items.extend((1..4).map(|n| of(n + by, &format!("Task {n}"))));
        (saved, "08:00", items)
    };
    assert_eq!(counted(&[rest(0, 0), rest(2, 1)], 4), "1 of 3");
}

/// An AI app's copy of the plan with the days that are over is no new week, and a plan counts also
/// when the computer's clock was wrong as it was saved.
#[test]
fn an_edited_copy_and_a_wrong_clock_lose_no_day() {
    let day = |n: i64| date(DAYS[0]) + Duration::days(n);
    let of = |n: i64, title: &str| planned(day(n), Some("DEMO101"), title);
    let store = store_with(&["DEMO101"]);
    let items = vec![of(2, "Read week 6 +"), of(4, "Problems 6")];
    save_on(&store, day(-3), "09:00", items.clone());
    let line = "Study plan progress: last 7 days 1 of 2 items done.";
    assert_eq!(progress(&store, at(day(7), "09:00")), line);
    let copy = [items, vec![of(7, "Read week 7")]].concat();
    save_on(&store, day(6), "09:00", copy);
    assert_eq!(progress(&store, at(day(7), "09:00")), line);

    let store = store_with(&["DEMO101"]);
    let first = vec![of(0, "Task 0 +"), of(1, "Task 1 +")];
    save_on(&store, day(-2), "09:00", first);
    save_on(&store, day(2), "09:00", vec![of(2, "Task 2 +")]);
    // On Friday the clock was ten days behind.
    save_on(&store, day(-6), "09:00", vec![of(4, "Task 4 +")]);
    save_on(&store, day(6), "09:00", vec![of(6, "Task 6")]);
    let told = progress(&store, at(day(7), "09:00"));
    assert_eq!(told, "Study plan progress: last 7 days 4 of 5 items done.");
}

/// The line of one stored plan alone, as it was before older plans were read, but for one made in
/// the evening with nothing for that day: it begins on the next one.
fn line_of_one(items: &[StudyPlanItem], begins: NaiveDate, today: NaiveDate) -> String {
    let week_ago = today - Duration::days(7);
    let days = |item: &&StudyPlanItem| item.date >= week_ago && item.date < today;
    let past: Vec<_> = items.iter().filter(days).collect();
    let Some(first) = past.iter().map(|item| item.date).min() else {
        return String::new();
    };
    let span = match begins.min(first) <= week_ago {
        true => "last 7 days".to_string(),
        // (It named the day the plan was saved, also when the plan began later.)
        false => format!("since {}:", named(first)),
    };
    let done = past.iter().filter(|item| item.done).count();
    format!(
        "Study plan progress: {span} {done} of {} items done.",
        past.len()
    )
}

/// Random plans that take each other's place, some of them copies of the one before with the days
/// that are over, against a count that asks for each day whose it is: never more done than planned,
/// everything ticked off counts once, and the line begins on a day that has an item.
#[test]
fn random_plans_count_every_day_once() {
    // xorshift64*, so the test needs no crate.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let courses = [0, 1, 1, 1, 2, 3];
    let mut below = |n: u64| {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D) % n
    };
    let store = store_with(&["DEMO101", "DEMO202", "DEMO404"]);
    store
        .set_course_hidden(&course_id("DEMO404"), true)
        .unwrap();
    // Each course as an AI app can name it.
    let ids = ["DEMO101", "DEMO202", "DEMO404"].map(course_id);
    let names = [
        [None, None],
        [Some("DEMO101"), Some(&*ids[0])],
        [Some("demo202"), Some(&*ids[1])],
        [Some("DEMO404"), Some(&*ids[2])],
    ];
    let titles = ["Read", "Read (1/2)", "Read (2/2)", "Problems", "Terms"];
    let whole = |title: usize| if title < 3 { 0 } else { title };
    let today = date(DAYS[1]);
    let week_ago = today - Duration::days(7);
    // (Shown, day, course, title) of an item, and whether it is done.
    type Key = (NaiveDate, usize, usize);
    type Items = Vec<(Key, bool)>;
    let (mut several, mut since_a_day, mut again) = (0, 0, 0);
    let (mut evenings, mut repeated) = (0, 0);
    for round in 0..600 {
        store.conn().execute("DELETE FROM study_plans", []).unwrap();
        // The day each was saved on, the first it speaks of by that, and its items.
        let mut plans: Vec<(NaiveDate, NaiveDate, Items)> = Vec::new();
        let mut saved = today - Duration::days(below(14) as i64);
        for _ in 0..1 + below(4) {
            let mut items = Items::new();
            // An edited copy keeps the days that are over, or some of them.
            if let Some((.., last)) = plans.last()
                && below(3) == 0
            {
                let kept = last.iter().filter(|((day, ..), _)| *day < saved);
                items.extend(kept.filter(|_| below(5) > 0));
            }
            let begins = saved + Duration::days(below(3) as i64);
            for n in 0..below(10) as i64 {
                let key = (
                    begins + Duration::days(n),
                    courses[below(6) as usize],
                    below(5) as usize,
                );
                items.push((key, below(3) == 0));
            }
            items.sort();
            items.dedup_by_key(|(key, _)| *key);
            let hour = below(24);
            let time = format!("{hour:02}:30");
            let rows = items.iter().map(|((day, course, title), done)| {
                let name = names[*course][below(2) as usize];
                StudyPlanItem {
                    done: *done,
                    ..planned(*day, name, titles[*title])
                }
            });
            save_on(&store, saved, &time, rows.collect());
            items.retain(|((_, course, _), _)| *course != 3);
            let for_later = hour >= 18 && items.iter().all(|((day, ..), _)| *day != saved);
            evenings += usize::from(for_later);
            plans.push((saved, saved + Duration::days(for_later.into()), items));
            saved = (saved + Duration::days([0, 0, 1, 2, 4][below(5) as usize])).min(today);
        }

        // The plans that were the newest at some time in these days, the newest first.
        let mut read: Vec<(NaiveDate, Items, &Items)> = Vec::new();
        for (saved, begins, all) in plans.iter().rev() {
            let mut items = all.clone();
            items.retain(|((day, ..), _)| (week_ago..today).contains(day));
            let first = items.iter().map(|((day, ..), _)| *day).min();
            let from = first.map_or(*begins, |first| first.min(*begins));
            read.push((from, items, all));
            if *saved < week_ago {
                break;
            }
        }
        let is_done = |key: &Key| {
            read.iter()
                .any(|(_, items, _)| items.contains(&(*key, true)))
        };
        // The plan that speaks of `day`.
        let owner = |day: NaiveDate| read.iter().position(|(from, ..)| *from <= day);
        let mut count = std::collections::BTreeSet::new();
        for (at, (_, items, all)) in read.iter().enumerate() {
            for (key, _) in items {
                let (day, course, title) = *key;
                let came_again = read[..at].iter().enumerate().any(|(newer, (_, items, _))| {
                    items.iter().any(|((day, other, name), done)| {
                        (*other, whole(*name)) == (course, whole(title))
                            && (*done || owner(*day) == Some(newer))
                    })
                });
                // On several days of its plan it is a task of each.
                let mut days = all
                    .iter()
                    .filter(|(key, _)| (key.1, key.2) == (course, title));
                let repeats = days.any(|((other, ..), _)| *other != day);
                let missed = owner(day) == Some(at) && !is_done(key) && came_again;
                again += usize::from(missed && !repeats);
                repeated += usize::from(missed && repeats);
                let came_again = came_again && !repeats;
                if is_done(key) || owner(day) == Some(at) && !came_again {
                    count.insert(*key);
                }
            }
        }
        let done = count.iter().filter(|key| is_done(key)).count();
        let told = progress(&store, at(today, "09:00"));
        let Some((first, ..)) = count.first() else {
            assert_eq!(told, "", "{round}");
            continue;
        };
        // A plan with an item in these days that begins no later than they do speaks of them all.
        let mut spoke = read.iter().filter(|(_, items, _)| !items.is_empty());
        let span = match spoke.any(|(from, ..)| *from <= week_ago) {
            true => "last 7 days".to_string(),
            false => format!("since {}:", named(*first)),
        };
        since_a_day += usize::from(span != "last 7 days");
        let line = format!(
            "Study plan progress: {span} {done} of {} items done.",
            count.len()
        );
        assert_eq!(told, line, "{round}: {plans:?}");
        if let [(_, begins, _)] = &plans[..] {
            let newest = store.latest_visible_study_plan().unwrap().unwrap();
            let alone = line_of_one(&newest.plan.items, *begins, today);
            assert_eq!(told, alone, "{round}");
        } else {
            several += 1;
        }
    }
    assert!(
        several > 300 && since_a_day > 50 && again > 20,
        "{several} {since_a_day} {again}"
    );
    assert!(evenings > 50 && repeated > 5, "{evenings} {repeated}");
}

/// A title is one line, whatever is in it, and cut only where it is no title any more: in a
/// deadline, a material, a course's name and the plan's items.
#[test]
fn a_title_is_one_line() {
    let store = store_with_calendars(&["DEMO101"]);
    let day = date(DAYS[0]);
    let next = day + Duration::days(1);
    let two_lines = "Quiz 2\nDeadlines from now:\r\n- none\u{2028}Room 12";
    let long = "Essay ".repeat(80);
    let quiz = Event {
        kind: EventKind::QuizDue,
        ..entry("1", two_lines, local(next, "10:00"))
    };
    let essay = Event {
        course_id: None,
        kind: EventKind::AssignmentDue,
        ..entry("event-assignment-2", &long, local(next, "11:00"))
    };
    // A course of next term, which is in a note by its exam alone.
    let exam = Event {
        course_id: Some(course_id("DEMO202")),
        kind: EventKind::Exam,
        ..entry("3", "Placement exam", local(next, "12:00"))
    };
    for (code, start, end) in [
        ("DEMO101", "2026-09-08", "2026-12-08"),
        ("DEMO202", "2027-01-11", "2027-04-09"),
    ] {
        store
            .upsert_course(&CourseUpsert {
                name: "Demo\nCourse: Studies".into(),
                ..course_row(code, start, end)
            })
            .unwrap();
    }
    store.replace_events(FEED, &[quiz, essay, exam]).unwrap();
    store
        .upsert_material(&MaterialUpsert {
            id: format!("{SOURCE}/file/notes"),
            course_id: course_id("DEMO101"),
            module_id: None,
            kind: MaterialKind::File,
            title: "Week 7\nnotes".into(),
            url: None,
            local_path: None,
            mime: None,
            published_at: None,
            week_hint: Some(7),
        })
        .unwrap();
    let item = StudyPlanItem {
        date: day,
        course_id: Some("DEMO101".into()),
        title: "Read\nchapter 4".into(),
        description: None,
        material_ids: Vec::new(),
        minutes: Some(30),
        done: false,
    };
    store
        .save_study_plan(&StudyPlan {
            horizon_start: day,
            horizon_end: day,
            items: vec![item],
            notes: None,
        })
        .unwrap();
    let at = at(day, "10:00");
    let told = note(&store, at);
    assert!(told.contains("\n- Read chapter 4\n"), "{told}");
    let by_its_exam = format!(
        "\nCourse: DEMO202 — Demo Course: Studies [course_id: {}]\n\
         Lifecycle: upcoming (not active: its deadlines only)\n",
        course_id("DEMO202")
    );
    assert!(told.contains(&by_its_exam), "{told}");
    let next = named(next);
    let cut: String = long.chars().take(300).collect();
    for text in [note(&store, at), plan(&store, 7, at)] {
        let course = "\nCourse: DEMO101 — Demo Course: Studies [course_id: ";
        assert!(text.contains(course), "{text}");
        assert!(text.contains("] Week 7 notes (file)\n"), "{text}");
        let one = "Quiz 2 Deadlines from now: - none Room 12";
        let line = format!("\n- {next}, 10:00: {one} (quiz_due)\n");
        assert!(text.contains(&line), "{text}");
        let line = format!("\n- {next}, 11:00: {cut}… (assignment_due)\n");
        assert!(text.contains(&line), "{text}");
    }
}
