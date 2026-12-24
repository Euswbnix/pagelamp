//! Export to a calendar app (`calendar_export`): what goes into the iCalendar file, and how it is
//! written. Synthetic data only.

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use pagelamp_core::calendar::{DatesDraft, calendar_from_dates};
use pagelamp_core::calendar_export::{CalendarExport, CalendarExportOptions, calendar_export};
use pagelamp_core::dates;
use pagelamp_core::lifecycle::LifecycleState;
use pagelamp_core::model::*;
use pagelamp_core::removal::RemovalReason;
use pagelamp_core::store::Store;
use pagelamp_core::term::{AiLabel, DateSpan};
use pagelamp_core::views::{self, AsOf};

const CANVAS: &str = "canvas:demo";
const FEED: &str = "ical:demo";

fn time(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

fn date(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
}

/// Tuesday 2026-12-01, noon, in UTC.
fn at() -> AsOf {
    AsOf {
        now: time("2026-12-01T12:00:00Z"),
        today: date("2026-12-01"),
        tz: dates::time_zone("UTC"),
    }
}

fn stamp() -> DateTime<Utc> {
    time("2026-12-01T12:34:56Z")
}

fn source(store: &Store, id: &str, kind: SourceKind) {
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

fn course(store: &Store, code: &str) -> String {
    course_with(store, code, |_| {})
}

fn course_with(store: &Store, code: &str, lms: impl FnOnce(&mut LmsCourseInfo)) -> String {
    let id = format!("{CANVAS}/course/{code}");
    let mut info = LmsCourseInfo::default();
    lms(&mut info);
    store
        .upsert_course(&CourseUpsert {
            id: id.clone(),
            source_id: CANVAS.into(),
            external_id: code.into(),
            code: Some(code.into()),
            name: format!("{code} Demo Studies"),
            term_start: Some(date("2026-09-08")),
            term_end: Some(date("2026-12-22")),
            url: None,
            syllabus_text: None,
            lms: info,
        })
        .unwrap();
    id
}

fn due(source: &str, id: &str, course: Option<&str>, kind: EventKind, at: &str) -> Event {
    Event {
        id: format!("{source}/{id}"),
        source_id: source.into(),
        course_id: course.map(String::from),
        kind,
        title: format!("Demo {id}"),
        starts_at: None,
        ends_at: None,
        due_at: Some(time(at)),
        url: None,
        updated_at: time("2026-11-20T00:00:00Z"),
        course_hint: None,
    }
}

fn lasting(source: &str, id: &str, course: &str, kind: EventKind, from: &str, to: &str) -> Event {
    Event {
        starts_at: Some(time(from)),
        ends_at: Some(time(to)),
        due_at: None,
        ..due(source, id, Some(course), kind, from)
    }
}

fn form(store: &Store, course: &str, exams_end: Option<&str>, final_exam_on: Option<&str>) {
    let calendar = calendar_from_dates(&DatesDraft {
        first_class: date("2026-09-08"),
        first_week_number: 1,
        last_class: Some(date("2026-12-08")),
        exams_end: exams_end.map(date),
        final_exam_on: final_exam_on.map(date),
        breaks: Vec::new(),
        second_segment: None,
    })
    .unwrap();
    store
        .set_student_calendar(course, Some(&calendar), time("2026-09-20T12:00:00Z"))
        .unwrap();
}

fn item(day: &str, course: Option<&str>, title: &str, minutes: Option<u32>) -> StudyPlanItem {
    StudyPlanItem {
        date: date(day),
        course_id: course.map(String::from),
        title: title.into(),
        description: Some("A quote from the slides, never exported".into()),
        material_ids: Vec::new(),
        minutes,
        done: false,
    }
}

/// DEMO101 and DEMO205 on Canvas, DEMO300 hidden, and a calendar feed:
/// - DEMO101: an assignment due in two days (a link with an access parameter, a title with
///   `,` and `;`), one due yesterday, one ticked done, a class, an exam with a time, and a
///   final exam day on Dec 16 (the dates form);
/// - a to-do without a course; DEMO300's assignment;
/// - the feed: an assignment for DEMO101, and a class;
/// - DEMO205: the end of exams given alone (Dec 19); DEMO102: a copy of DEMO101's dates
///   without its final exam day (in doubt);
/// - a plan PageLamp made.
fn setup() -> Store {
    let store = Store::open_in_memory().unwrap();
    source(&store, CANVAS, SourceKind::Canvas);
    source(&store, FEED, SourceKind::Ical);
    let demo = course(&store, "DEMO101");
    let demo205 = course(&store, "DEMO205");
    let hidden = course(&store, "DEMO300");
    store.set_course_hidden(&hidden, true).unwrap();
    let mut ps1 = due(
        CANVAS,
        "ps1",
        Some(&demo),
        EventKind::AssignmentDue,
        "2026-12-03T04:59:00Z",
    );
    ps1.title = "Problem Set 1, part A; draft".into();
    ps1.url = Some("https://lms.example.edu/courses/1/assignments/9?verifier=SECRET1".into());
    let mut todo = due(
        CANVAS,
        "todo",
        None,
        EventKind::PlannerItem,
        "2026-12-04T17:00:00Z",
    );
    todo.title = "Pick up lab kit".into();
    store
        .replace_events(
            CANVAS,
            &[
                ps1,
                due(
                    CANVAS,
                    "ps0",
                    Some(&demo),
                    EventKind::AssignmentDue,
                    "2026-11-30T12:00:00Z",
                ),
                due(
                    CANVAS,
                    "ps2",
                    Some(&demo),
                    EventKind::AssignmentDue,
                    "2026-12-05T04:59:00Z",
                ),
                lasting(
                    CANVAS,
                    "lecture",
                    &demo,
                    EventKind::ClassEvent,
                    "2026-12-02T14:00:00Z",
                    "2026-12-02T15:00:00Z",
                ),
                lasting(
                    CANVAS,
                    "midterm",
                    &demo,
                    EventKind::Exam,
                    "2026-12-09T14:00:00Z",
                    "2026-12-09T16:00:00Z",
                ),
                todo,
                due(
                    CANVAS,
                    "hidden",
                    Some(&hidden),
                    EventKind::AssignmentDue,
                    "2026-12-03T12:00:00Z",
                ),
            ],
        )
        .unwrap();
    store
        .replace_events(
            FEED,
            &[
                due(
                    FEED,
                    "f1",
                    Some(&demo),
                    EventKind::AssignmentDue,
                    "2026-12-06T23:00:00Z",
                ),
                lasting(
                    FEED,
                    "f2",
                    &demo,
                    EventKind::ClassEvent,
                    "2026-12-03T14:00:00Z",
                    "2026-12-03T15:00:00Z",
                ),
            ],
        )
        .unwrap();
    store
        .set_deadline_done(&format!("{CANVAS}/ps2"), true, time("2026-11-30T09:00:00Z"))
        .unwrap();
    form(&store, &demo, Some("2026-12-22"), Some("2026-12-16"));
    form(&store, &demo205, Some("2026-12-19"), None);
    let demo102 = course(&store, "DEMO102");
    let copied = views::calendar_of(&store, &demo205).unwrap().unwrap();
    store
        .copy_calendar(&demo102, &copied, false, time("2026-09-22T12:00:00Z"))
        .unwrap();
    let mut done = item("2026-12-02", Some("DEMO101"), "Done task", None);
    done.done = true;
    let plan = StudyPlan {
        horizon_start: date("2026-11-30"),
        horizon_end: date("2026-12-10"),
        items: vec![
            item("2026-11-30", Some("DEMO101"), "Yesterday's task", Some(30)),
            item("2026-12-01", Some("DEMO101"), "Review week 12", Some(45)),
            done,
            item("2026-12-03", Some("LAB9"), "Lab prep", None),
            item("2026-12-03", None, "Rest", None),
            item("2026-12-04", Some("DEMO300"), "Hidden course task", None),
            item("2026-12-05", Some(&demo), "Practice", Some(20)),
            item("2026-12-05", Some(&demo), "Practice", Some(20)),
        ],
        notes: Some("Notes from the model, never exported".into()),
    };
    let label = AiLabel {
        backend_label: "Demo backend".into(),
        model: "demo-model".into(),
        created_at: time("2026-11-30T08:00:00Z"),
        on_device: false,
    };
    store
        .save_study_plan_as(&plan, PlanOrigin::PageLamp, Some("gen-1"), Some(&label))
        .unwrap();
    store
}

fn export(store: &Store, options: &CalendarExportOptions) -> CalendarExport {
    calendar_export(store, at(), options, stamp()).unwrap()
}

/// The file's lines, unfolded.
fn lines(ics: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in ics.split("\r\n") {
        match line.strip_prefix(' ') {
            Some(rest) => lines.last_mut().unwrap().push_str(rest),
            None if line.is_empty() => {}
            None => lines.push(line.to_string()),
        }
    }
    lines
}

/// Each event's properties.
fn events(ics: &str) -> Vec<Vec<String>> {
    let mut events = Vec::new();
    let mut current: Option<Vec<String>> = None;
    for line in lines(ics) {
        match line.as_str() {
            "BEGIN:VEVENT" => current = Some(Vec::new()),
            "END:VEVENT" => events.push(current.take().unwrap()),
            _ => {
                if let Some(event) = current.as_mut() {
                    event.push(line);
                }
            }
        }
    }
    events
}

fn value<'a>(event: &'a [String], name: &str) -> Option<&'a str> {
    event.iter().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key == name || key.starts_with(&format!("{name};"))).then_some(value)
    })
}

fn summaries(ics: &str) -> Vec<String> {
    events(ics)
        .iter()
        .map(|event| value(event, "SUMMARY").unwrap().to_string())
        .collect()
}

#[test]
fn the_file_has_the_open_deadlines_the_exams_and_the_plan_from_today_on() {
    let store = setup();
    let export = export(&store, &CalendarExportOptions::default());
    assert_eq!(
        summaries(&export.ics),
        [
            // Deadlines, soonest first.
            "DEMO101: Problem Set 1\\, part A\\; draft",
            "Pick up lab kit",
            "DEMO101: Demo midterm",
            // Exams, soonest first.
            "DEMO101: Final exam",
            // (The same day: by code.)
            "DEMO102: End of exams",
            "DEMO205: End of exams",
            // The plan's tasks, in its order.
            "DEMO101: Review week 12 (45 min)",
            "LAB9: Lab prep",
            "Rest",
            "DEMO101: Practice (20 min)",
            "DEMO101: Practice (20 min)",
        ]
    );
    assert_eq!(
        (
            export.deadlines,
            export.exams,
            export.plan_tasks,
            export.feed_deadlines_left_out
        ),
        (3, 3, 5, 1)
    );
}

#[test]
fn every_event_has_a_stable_uid_and_none_makes_the_student_busy() {
    let store = setup();
    let first = export(&store, &CalendarExportOptions::default());
    let found = events(&first.ics);
    let uids: Vec<&str> = found.iter().map(|e| value(e, "UID").unwrap()).collect();
    let mut unique = uids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), uids.len(), "{uids:?}");
    for (event, uid) in found.iter().zip(&uids) {
        assert!(uid.ends_with("@pagelamp"), "{uid}");
        assert!(!uid.contains("canvas") && !uid.contains("DEMO"), "{uid}");
        assert_eq!(value(event, "TRANSP"), Some("TRANSPARENT"));
        assert_eq!(value(event, "DTSTAMP"), Some("20261201T123456Z"));
        // Whole minutes from 2026-01-01T00:00Z to the export.
        assert_eq!(value(event, "SEQUENCE"), Some("481714"));
    }
    assert!(uids[0].starts_with("deadline-"));
    assert!(uids[3].starts_with("final-exam-"));
    assert!(uids[4].starts_with("exams-end-"));
    assert!(uids[6].starts_with("plan-task-"));

    // Later, with the task ticked off and a newer plan holding the same task: the same UIDs.
    let mut plan = store.latest_study_plan().unwrap().unwrap().plan;
    plan.items.retain(|item| item.title != "Rest");
    store.save_study_plan(&plan).unwrap();
    let again = calendar_export(
        &store,
        at(),
        &CalendarExportOptions::default(),
        time("2026-12-01T18:00:00Z"),
    )
    .unwrap();
    let again_uids: Vec<String> = events(&again.ics)
        .iter()
        .map(|e| value(e, "UID").unwrap().to_string())
        .collect();
    let expected: Vec<String> = uids
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != 8) // "Rest"
        .map(|(_, uid)| uid.to_string())
        .collect();
    assert_eq!(again_uids, expected);
    assert!(again.ics.contains("SEQUENCE:482040\r\n"));
}

#[test]
fn deadlines_are_at_their_instant_and_exams_and_tasks_are_all_day() {
    let store = setup();
    let export = export(&store, &CalendarExportOptions::default());
    let found = events(&export.ics);
    let ps1 = &found[0];
    assert_eq!(value(ps1, "DTSTART"), Some("20261203T045900Z"));
    assert_eq!(value(ps1, "DTEND"), None);
    assert_eq!(value(ps1, "DESCRIPTION"), Some("DEMO101 Demo Studies"));
    let url = value(ps1, "URL").unwrap();
    assert!(url.starts_with("https://lms.example.edu/courses/1/assignments/9"));
    assert!(!url.contains("SECRET1"), "{url}");
    let todo = &found[1];
    assert_eq!(value(todo, "DESCRIPTION"), None);
    assert_eq!(value(todo, "URL"), None);
    let midterm = &found[2];
    assert_eq!(value(midterm, "DTSTART"), Some("20261209T140000Z"));
    assert_eq!(value(midterm, "DTEND"), Some("20261209T160000Z"));

    let final_exam = &found[3];
    assert!(final_exam.contains(&"DTSTART;VALUE=DATE:20261216".to_string()));
    assert!(final_exam.contains(&"DTEND;VALUE=DATE:20261217".to_string()));
    assert_eq!(value(final_exam, "DESCRIPTION"), None);
    let copied = &found[4];
    assert!(copied.contains(&"DTSTART;VALUE=DATE:20261219".to_string()));
    assert_eq!(value(copied, "DESCRIPTION"), Some("check the dates"));

    let task = &found[6];
    assert!(task.contains(&"DTSTART;VALUE=DATE:20261201".to_string()));
    assert!(task.contains(&"DTEND;VALUE=DATE:20261202".to_string()));
    assert_eq!(
        value(task, "DESCRIPTION"),
        Some("AI-generated · Demo backend · demo-model · 2026-11-30")
    );
}

#[test]
fn the_file_holds_no_material_text_no_alarm_and_no_ids() {
    let store = setup();
    let export = export(
        &store,
        &CalendarExportOptions {
            include_done: true,
            include_feed_entries: true,
            ..CalendarExportOptions::default()
        },
    );
    for left_out in [
        "never exported",
        "SECRET1",
        "VALARM",
        "canvas:demo",
        "ical:demo",
        "gen-1",
    ] {
        assert!(!export.ics.contains(left_out), "{left_out}");
    }
}

#[test]
fn done_ones_and_a_feeds_deadlines_go_in_when_asked_for() {
    let store = setup();
    let export = export(
        &store,
        &CalendarExportOptions {
            include_done: true,
            include_feed_entries: true,
            ..CalendarExportOptions::default()
        },
    );
    let found = summaries(&export.ics);
    for wanted in [
        "DEMO101: Demo ps2",
        "DEMO101: Demo f1",
        "DEMO101: Done task",
    ] {
        assert!(found.iter().any(|s| s == wanted), "{wanted}: {found:?}");
    }
    // Never a class, a past deadline, a hidden course's deadline or task, or a past task.
    for left_out in [
        "Demo lecture",
        "Demo f2",
        "Demo ps0",
        "Demo hidden",
        "Hidden course task",
        "Yesterday",
    ] {
        assert!(
            !found.iter().any(|s| s.contains(left_out)),
            "{left_out}: {found:?}"
        );
    }
    assert_eq!(
        (
            export.deadlines,
            export.plan_tasks,
            export.feed_deadlines_left_out
        ),
        (5, 6, 0)
    );
}

#[test]
fn each_part_can_be_left_out() {
    let store = setup();
    let only = |deadlines, exams, plan_tasks| {
        export(
            &store,
            &CalendarExportOptions {
                deadlines,
                exams,
                plan_tasks,
                ..CalendarExportOptions::default()
            },
        )
    };
    let deadlines = only(true, false, false);
    assert_eq!(
        (deadlines.deadlines, deadlines.exams, deadlines.plan_tasks),
        (3, 0, 0)
    );
    let exams = only(false, true, false);
    assert_eq!(
        (
            exams.deadlines,
            exams.exams,
            exams.plan_tasks,
            exams.feed_deadlines_left_out
        ),
        (0, 3, 0, 0)
    );
    let plan = only(false, false, true);
    assert_eq!((plan.deadlines, plan.exams, plan.plan_tasks), (0, 0, 5));
    let none = only(false, false, false);
    assert_eq!(events(&none.ics).len(), 0);
    assert_eq!(
        lines(&none.ics),
        [
            "BEGIN:VCALENDAR",
            "VERSION:2.0",
            &format!(
                "PRODID:-//PageLamp//PageLamp {}//EN",
                env!("CARGO_PKG_VERSION")
            ),
            "CALSCALE:GREGORIAN",
            "X-WR-CALNAME:PageLamp",
            "END:VCALENDAR",
        ]
    );
}

#[test]
fn the_fixed_words_follow_the_apps_language() {
    let store = setup();
    let export = export(
        &store,
        &CalendarExportOptions {
            locale: "zh-CN".into(),
            ..CalendarExportOptions::default()
        },
    );
    let found = events(&export.ics);
    assert_eq!(value(&found[3], "SUMMARY"), Some("DEMO101: 期末考试"));
    assert_eq!(value(&found[4], "SUMMARY"), Some("DEMO102: 考试结束"));
    assert_eq!(value(&found[4], "DESCRIPTION"), Some("请核对日期"));
    assert_eq!(
        value(&found[6], "SUMMARY"),
        Some("DEMO101: Review week 12 (45 分钟)")
    );
    assert_eq!(
        value(&found[6], "DESCRIPTION"),
        Some("AI 生成 · Demo backend · demo-model · 2026-11-30")
    );
    // Any other language: English.
    let other = export_in(&store, "fr");
    assert!(other.contains("SUMMARY:DEMO101: Final exam\r\n"));
}

fn export_in(store: &Store, locale: &str) -> String {
    export(
        store,
        &CalendarExportOptions {
            locale: locale.into(),
            ..CalendarExportOptions::default()
        },
    )
    .ics
}

#[test]
fn a_plan_from_the_ai_app_says_so() {
    let store = setup();
    let mut plan = store.latest_study_plan().unwrap().unwrap().plan;
    plan.items.truncate(2);
    store.save_study_plan(&plan).unwrap();
    let found = events(&export_in(&store, "en"));
    let task = found.last().unwrap();
    assert_eq!(
        value(task, "SUMMARY"),
        Some("DEMO101: Review week 12 (45 min)")
    );
    assert_eq!(
        value(task, "DESCRIPTION"),
        Some("Study plan made by your AI app")
    );
}

#[test]
fn a_plan_of_its_own_without_its_label_is_still_called_ai_generated() {
    let store = setup();
    let plan = store.latest_study_plan().unwrap().unwrap().plan;
    store
        .save_study_plan_as(&plan, PlanOrigin::PageLamp, Some("gen-2"), None)
        .unwrap();
    for (locale, words) in [
        ("en", "AI-generated by PageLamp"),
        ("zh-CN", "由 PageLamp 用 AI 生成"),
    ] {
        let found = events(&export_in(&store, locale));
        let task = found.last().unwrap();
        assert_eq!(value(task, "DESCRIPTION"), Some(words));
    }
}

#[test]
fn lines_are_crlf_and_at_most_75_octets() {
    let store = setup();
    let mut plan = store.latest_study_plan().unwrap().unwrap().plan;
    plan.items[1].title = "复习第十二周的讲义和练习题,".repeat(6);
    plan.items[3].title = "Lab\rprep\tnow".into();
    store.save_study_plan(&plan).unwrap();
    let ics = export_in(&store, "zh-CN");
    assert!(ics.ends_with("END:VCALENDAR\r\n"));
    let joined = ics.replace("\r\n", "");
    assert!(!joined.contains('\n') && !joined.contains('\r'));
    assert!(summaries(&ics).contains(&"LAB9: Lab\\nprep now".to_string()));
    for line in ics.split("\r\n") {
        assert!(line.len() <= 75, "{line:?}");
    }
    let summary = summaries(&ics)
        .into_iter()
        .find(|s| s.contains("复习"))
        .unwrap();
    assert_eq!(
        summary,
        format!(
            "DEMO101: {} (45 分钟)",
            "复习第十二周的讲义和练习题\\,".repeat(6)
        )
    );
}

#[test]
fn an_empty_store_gives_an_empty_calendar() {
    let store = Store::open_in_memory().unwrap();
    let export = export(&store, &CalendarExportOptions::default());
    assert_eq!(events(&export.ics).len(), 0);
    assert_eq!(
        (
            export.deadlines,
            export.exams,
            export.plan_tasks,
            export.feed_deadlines_left_out
        ),
        (0, 0, 0, 0)
    );
    // Options from an app that sends only some fields.
    let options: CalendarExportOptions = serde_json::from_str(r#"{"exams":false}"#).unwrap();
    assert_eq!(
        options,
        CalendarExportOptions {
            exams: false,
            ..CalendarExportOptions::default()
        }
    );
}

/// Two equal tasks on one day: ticking off the first leaves the second its UID, whether done ones
/// are in the file or not.
#[test]
fn ticking_off_one_of_two_equal_tasks_leaves_the_other_its_uid() {
    let store = setup();
    let practice = |options: &CalendarExportOptions| -> Vec<String> {
        let found = events(&export(&store, options).ics);
        let tasks = found
            .iter()
            .filter(|e| value(e, "SUMMARY") == Some("DEMO101: Practice (20 min)"));
        tasks
            .map(|e| value(e, "UID").unwrap().to_string())
            .collect()
    };
    let open = CalendarExportOptions::default();
    let with_done = CalendarExportOptions {
        include_done: true,
        ..CalendarExportOptions::default()
    };
    let before = practice(&open);
    assert_eq!(before.len(), 2);
    assert_ne!(before[0], before[1]);
    assert_eq!(practice(&with_done), before);
    let plan = store.latest_study_plan().unwrap().unwrap();
    let first = plan.plan.items.iter().position(|i| i.title == "Practice");
    let first = u32::try_from(first.unwrap()).unwrap();
    store
        .set_study_plan_item_done(plan.id, first, true)
        .unwrap();
    assert_eq!(practice(&open), [before[1].clone()]);
    assert_eq!(practice(&with_done), before);
}

/// `day` at `hm` on the clock of `tz`.
fn local(tz: dates::Tz, day: &str, hm: &str) -> DateTime<Utc> {
    let naive = NaiveDateTime::parse_from_str(&format!("{day} {hm}"), "%Y-%m-%d %H:%M").unwrap();
    tz.from_local_datetime(&naive).unwrap().with_timezone(&Utc)
}

fn set_calendar(store: &Store, course: &str, draft: DatesDraft, exams: Option<DateSpan>) {
    let mut calendar = calendar_from_dates(&draft).unwrap();
    if exams.is_some() {
        calendar.exam_period = exams;
    }
    store
        .set_student_calendar(course, Some(&calendar), time("2026-09-20T12:00:00Z"))
        .unwrap();
}

fn draft(first: &str, last: &str, exams_end: Option<&str>, final_exam: Option<&str>) -> DatesDraft {
    DatesDraft {
        first_class: date(first),
        first_week_number: 1,
        last_class: Some(date(last)),
        exams_end: exams_end.map(date),
        final_exam_on: final_exam.map(date),
        breaks: Vec::new(),
        second_segment: None,
    }
}

/// A student five hours behind UTC and one eight hours ahead, at noon on Dec 1: the file starts
/// at their midnight, the AI label's day is theirs, an exam period that runs today is in (to the
/// day after its last day), and a removed course's and an ended course's are left out.
#[test]
fn the_file_starts_at_the_students_midnight_in_their_time_zone() {
    // (The zone, and a time of the plan's making whose day in UTC isn't the student's.)
    for (zone, made) in [
        ("America/New_York", ("2026-11-30", "21:00")),
        ("Asia/Shanghai", ("2026-12-01", "07:00")),
    ] {
        let tz = dates::time_zone(zone).unwrap();
        let at = AsOf {
            now: local(tz, "2026-12-01", "12:00"),
            today: date("2026-12-01"),
            tz: Some(tz),
        };
        let store = Store::open_in_memory().unwrap();
        source(&store, CANVAS, SourceKind::Canvas);
        let demo = course(&store, "DEMO101");
        let running = course(&store, "DEMO205");
        let removed = course(&store, "DEMO300");
        // (Its site says it is over.)
        let ended = course_with(&store, "DEMO090", |lms| lms.concluded = Some(true));
        let at_local = |id: &str, course: &str, day: &str, hm: &str| Event {
            due_at: Some(local(tz, day, hm)),
            ..due(
                CANVAS,
                id,
                Some(course),
                EventKind::AssignmentDue,
                "2026-12-01T00:00:00Z",
            )
        };
        store
            .replace_events(
                CANVAS,
                &[
                    at_local("before", &demo, "2026-11-30", "23:59"),
                    at_local("midnight", &demo, "2026-12-01", "00:00"),
                    at_local("morning", &demo, "2026-12-01", "09:00"),
                    at_local("gone", &removed, "2026-12-02", "09:00"),
                ],
            )
            .unwrap();
        let exams = DateSpan {
            start: date("2026-11-28"),
            end: date("2026-12-05"),
        };
        set_calendar(
            &store,
            &running,
            draft("2026-09-08", "2026-11-20", Some("2026-12-05"), None),
            Some(exams),
        );
        let dates_of_demo = draft("2026-09-08", "2026-12-08", None, Some("2026-12-16"));
        set_calendar(&store, &removed, dates_of_demo.clone(), None);
        set_calendar(
            &store,
            &ended,
            draft("2026-09-08", "2026-12-08", None, Some("2026-12-04")),
            None,
        );
        let plan = StudyPlan {
            horizon_start: date("2026-12-01"),
            horizon_end: date("2026-12-10"),
            items: vec![
                item("2026-12-01", Some("DEMO101"), "Review", None),
                item("2026-12-02", Some("DEMO300"), "Removed course task", None),
            ],
            notes: None,
        };
        let (day, hm) = made;
        let label = AiLabel {
            backend_label: "Demo backend".into(),
            model: "demo-model".into(),
            created_at: local(tz, day, hm),
            on_device: false,
        };
        assert_ne!(label.created_at.date_naive(), date(day), "{zone}");
        store
            .save_study_plan_as(&plan, PlanOrigin::PageLamp, Some("gen-1"), Some(&label))
            .unwrap();
        store
            .remove_course(&removed, RemovalReason::Other, false, false, at.now)
            .unwrap();
        let lifecycle = |id: &str| {
            let listed = views::list_courses(&store, true, at).unwrap();
            let course = listed.into_iter().find(|c| c.course.id == id).unwrap();
            course.lifecycle.state
        };
        assert_eq!(lifecycle(&ended), LifecycleState::Ended, "{zone}");

        let export = calendar_export(&store, at, &CalendarExportOptions::default(), at.now);
        let export = export.unwrap();
        assert_eq!(
            summaries(&export.ics),
            [
                "DEMO101: Demo midnight",
                "DEMO101: Demo morning",
                "DEMO205: Exam period",
                "DEMO101: Review",
            ],
            "{zone}"
        );
        let found = events(&export.ics);
        assert_eq!(value(&found[2], "DTSTART"), Some("20261128"), "{zone}");
        assert_eq!(value(&found[2], "DTEND"), Some("20261206"), "{zone}");
        let label = format!("AI-generated · Demo backend · demo-model · {day}");
        assert_eq!(
            value(&found[3], "DESCRIPTION"),
            Some(label.as_str()),
            "{zone}"
        );
    }
}
