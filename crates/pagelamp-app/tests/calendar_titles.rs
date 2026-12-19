//! What PageLamp takes an entry of a calendar for, by its title: a table of ordinary titles in
//! English, French, German, Spanish and Chinese, each read the four ways an entry can come, through
//! a real sync. A quiz, an exam or a due date that passes for a class is never reminded of, and a
//! break or a lecture that passes for an exam reminds for nothing. Where a title can be read both
//! ways, it is the exam. Synthetic data only; no run leaves this computer.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use pagelamp_app::{App, SyncRequest};
use pagelamp_core::model::EventKind;
use pagelamp_core::secrets::MemorySecrets;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Exams.
const EXAMS: &[&str] = &[
    // With the room, the class it is held in, or what it covers.
    "Midterm 1",
    "Midterm1",
    "Midterm II",
    "Midterm",
    "Midterm 1 - Lecture Hall 3",
    "Midterm 1 (Lectures 1-8)",
    "Midterm 1 (Section 2)",
    "Midterm 1 (no lecture today)",
    "Midterm 1 (covers the review sheet)",
    "Midterm 2 (after Quiz 3)",
    "Midterm, week 7",
    "Midterm 2 - week 10",
    "Midterm section 2",
    "Midterm exam DEMO101",
    "DEMO101 Midterm",
    "Week 6: Midterm 1",
    "Exam 1 (in lecture)",
    "Exam 2 during tutorial",
    "Make-up midterm",
    "Second midterm",
    "Final exam",
    "Final exam (Lecture Theatre B)",
    "Final exam (evening session)",
    "Final examination",
    "Take-home final released",
    "Oral final",
    "Final",
    "Finals",
    "No lecture: Midterm 2 this evening",
    "Lecture Hall 3: Midterm",
    "Lecture Hall 3 final",
    "Lecture 24 final",
    "Session 12: Final presentations",
    "Lecture Theatre B - final exam",
    // A class that is the exam.
    "Lecture 12: Midterm 1",
    "Lecture 12: Midterm",
    "Lecture 24 - Final exam",
    "Lecture 12: in-class midterm",
    "Lecture midterm",
    "Class 14 - Final exam",
    "Class 12: Midterm",
    "Session 10: Midterm exam",
    "Tutorial 6 (midterm on chapters 1-4)",
    "DEMO101 Lecture 12: Midterm",
    // Other languages, with a word that is the same there.
    "Examen final",
    "Examen final de chimie",
    "Cours 14 : examen final",
    "Examen final de química",
    "Clase 20: examen final",
    "Vorlesung 14: Midterm",
    "期中 Midterm",
    "第 8 讲：Midterm",
];

/// Quizzes and tests.
const QUIZZES: &[&str] = &[
    "Quiz 3",
    "Quiz3",
    "Term test",
    "Term test 2",
    "Class test 2",
    "Lecture quiz 4",
    "Lecture quiz on chapter 4",
    "Tutorial quiz 3",
    "Tutorial quiz",
    "Discussion quiz 2",
    "Review quiz 3",
    "Quiz 2 (in tutorial)",
    "Quiz 3: Lectures 5-7",
    "Quiz 3 (Week 5)",
    "Quiz week 5",
    "Quiz 4 - Section 3.2",
    "Quiz section 3.2",
    "Quiz 3 (after the break)",
    "Quiz 3 (midterm week)",
    "Quiz 2 before the midterm",
    "Quiz 2 and peer review",
    "Quiz 5 (Unit 3 review)",
    "Pop quiz",
    "Practice quiz 1",
    "Makeup quiz",
    "In-class test",
    "Unit 3 test",
    "Online quiz opens",
    "Midterm test",
    "Tutorial 5: Quiz 2",
    "Tutorial 5: Quiz",
    "Tutorial 6 (quiz today)",
    "Tutorial 6 + quiz",
    "Tutorial 6 + test",
    "Review and quiz 2",
    "Quiz 101 - Lecture 3",
    "Discussion 5: Quiz 2",
    "Lecture 10: Term test",
    "Lecture 13: Chapter 3 test",
    "Lecture 10 and quiz 2",
    "Lab 4: Quiz",
    "Seminar 9: test",
    // Other languages.
    "Test 2 de chimie",
    "Quiz 3 sur les chapitres 1 à 4",
    "Cours 8 : quiz",
    "Séance 5 - Test 1",
    "Test 1 Organische Chemie",
    "Übung 5: Test 2",
    "Vorlesung 9: Quiz",
    "Quiz 2 de vocabulario",
    "Clase 7: Test 3",
    "Quiz 2（第三章）",
    "第五讲：Quiz 2",
    "第 3 周 Quiz",
];

/// Work to hand in.
const WORK: &[&str] = &[
    "Assignment 2 due",
    "Assignment 1 is due",
    "Assignment 4",
    "Homework 2",
    "hw2",
    "HW 3",
    "Problem Set 3",
    "Problem Set3",
    "Final project due",
    "Final lecture: portfolio due",
    "Submit the form",
    "Essay submission",
    "Peer review due",
    "Submit peer review",
    "Literature review due",
    "Midterm review sheet due",
    "Review 2 due",
    "Review assignment 3",
    "Homework 3 solutions due",
    "Assignment 2 (help session Friday)",
    "Assignment 3 due before the final exam",
    "No class - Assignment 3 due",
    "Lecture 4: Assignment 1 due",
    "Lecture reflection due",
    "Tutorial assignment 4",
    "Tutorial assignment 4 part B",
    "Upload Homework 3 solutions",
    "Essay draft due to your TA by noon",
    "Tutorial 3 homework",
    "Tutorial 5: Homework 3",
    "Lab 3: report submission",
    "Week 5 due: field notes",
    // Other languages, with a word that is the same there.
    "Assignment 3 (Chinesisch)",
    "Homework 4 第二章",
    "作业三 due",
    "Cours 3 : submission du rapport",
    "Entrega: homework 5",
];

/// What nobody has to be ready for: classes, meetings, and notices about quizzes and exams.
const NOTHING_DUE: &[&str] = &[
    // A class, and what it is about.
    "Lecture 5",
    "Lecture 7: Hypothesis test",
    "Lecture 5: hypothesis test",
    "Lecture: hypothesis test",
    "DEMO101 Lecture 7: Hypothesis test",
    "Week 7 lecture: hypothesis test",
    "Guest lecture: the final frontier",
    "Lecture 12: Test-driven development",
    "Lecture 3: Test statistics",
    "Lecture 4: Test for independence",
    "Lecture 22: Final exam format",
    "Lecture 22: Final remarks",
    "Lecture 1: Course overview, assignments and exams",
    "Lecture 10: Midterm 1 review",
    "Lecture 12: Review - Midterm 1",
    "Tutorial 5: Homework 3 questions",
    "Lecture 5: Assignment 2 overview",
    "Tutorial 7: Quiz2 discussion",
    "Lecture 9 (last one before the midterm)",
    "Tutorial",
    "Tutorial 3: exam questions",
    "Tutorial 4 (quiz solutions)",
    "Tutorial for Quiz 2",
    "Extra tutorial for the final exam",
    "Class 12: t-test",
    "Class 12 (t-test)",
    "Seminar 5: Turing test",
    "Recitation 3 - Hypothesis test",
    "Lab 3",
    "Lab 3: Titration test",
    "Workshop: t-test in practice",
    "Final lecture",
    "Final class",
    "Final tutorial",
    "Final seminar",
    "Last lecture before the midterm",
    "Office hours",
    "Office hours before the midterm",
    "Office hours: Midterm 1",
    "Guest speaker",
    // To prepare for one, or to go through it.
    "Review session",
    "Review session: Midterm 1",
    "Review for the final exam",
    "Midterm review",
    "Midterm 1 review",
    "Midterm 1: Review",
    "Midterm review session",
    "Midterm and final review",
    "Final exam review",
    "Final review",
    "Quiz review session",
    "Exam content review",
    "Homework help session",
    "Quiz 3 help session",
    "Help session: Homework 3",
    "Midterm prep",
    "Final exam preparation",
    "Midterm Q&A",
    "Q&A for the final exam",
    "Exam office hours",
    "Midterm 2 recap",
    "Midterm 1 solutions",
    "Solutions to Homework 3",
    "Study session: Quiz 4",
    "Study for the final",
    "Midterm study session",
    "No class: study for midterm 2",
    "Quiz Section AB",
    // Notices.
    "Midterm Break - No Classes",
    "Midterm break",
    "Reading week",
    "Exam period begins",
    "Final exam period",
    "Final examination period",
    "Exams begin",
    "Finals week",
    "Exam week",
    "Last day of exams",
    "No class (midterm week)",
    "No class",
    "No quiz this week",
    "No homework due",
    "Lecture cancelled due to snow",
    "No class due to the holiday",
    "Midterm 1 - CANCELLED",
    "Cancelled: Quiz 2",
    "Final grades posted",
    "Midterm 1 grades posted",
    "Quiz 2 results",
    "Results of midterm 1",
    "Final exam schedule posted",
    "Exam information session",
    "Thanksgiving",
    // Other languages.
    "Cours 8 : test de Student",
    "Cours 5 : introduction",
    "Révision pour le quiz 2",
    "Révision examen final",
    "Correction du test 1",
    "Corrigé du quiz 3",
    "Résultats du quiz 2",
    "Semaine de relâche",
    "Vorlesung 7: t-Test",
    "Vorlesung 7: Turing-Test",
    "Seminar 4: Test von Hypothesen",
    "Wiederholung Test 2",
    "Test 2 Nachbesprechung",
    "Vorlesungsfreie Zeit",
    "Repaso examen final",
    "Repaso para el final",
    "Clase 9: test de hipótesis",
    "Resultados del quiz 2",
    "Semana de receso",
    "第 7 讲：t-test",
    "复习：Quiz 3",
    "Quiz 2 讲解",
    "Midterm 复习课",
    "期中复习",
    "停课",
];

/// Graded work in words PageLamp has no kind for: nobody is reminded of it, as before.
const WORDS_WITHOUT_A_KIND: &[&str] = &[
    "Essay 1",
    "Essay draft",
    "Lab report 2",
    "Presentation 2",
    "Reading response 4",
    "Examen parcial",
    "Examen de mi-session",
    "Contrôle continu 2",
    "Devoir surveillé",
    "Devoir 3 à rendre",
    "Rapport de laboratoire",
    "Klausur",
    "Klausur Organische Chemie",
    "Abgabe Übungsblatt 3",
    "Hausarbeit",
    "Parcial 2",
    "Entrega del ensayo",
    "Tarea 4",
    "期中考试",
    "期末考试",
    "测验二",
    "作业三",
    "实验报告三",
];

const TABLE: [(EventKind, &[&str]); 5] = [
    (EventKind::Exam, EXAMS),
    (EventKind::QuizDue, QUIZZES),
    (EventKind::AssignmentDue, WORK),
    (EventKind::ClassEvent, NOTHING_DUE),
    (EventKind::ClassEvent, WORDS_WITHOUT_A_KIND),
];

/// The ways an entry comes: in Canvas's feed, from Canvas's planner with a token, and in another
/// calendar, with a length or at one moment. The last one is Canvas's feed again, for an entry
/// that Canvas calls an assignment.
const CANVAS_FEED: &str = "event-calendar-event-";
const CANVAS_TOKEN: &str = "/planner/calendar_event/";
const LASTING: &str = "lasting-";
const MOMENT: &str = "moment-";
const ASSIGNMENT: &str = "event-assignment-";

/// Every title of the table with its number.
fn titles() -> impl Iterator<Item = (usize, &'static str, EventKind)> {
    let all = TABLE
        .iter()
        .flat_map(|(kind, titles)| titles.iter().map(|title| (*title, *kind)));
    all.enumerate().map(|(n, (title, kind))| (n, title, kind))
}

fn entry(uid: &str, title: &str, when: DateTime<Utc>, minutes: i64) -> String {
    let stamp = |at: DateTime<Utc>| at.format("%Y%m%dT%H%M%SZ").to_string();
    let title = title.replace(',', "\\,").replace(';', "\\;");
    format!(
        "BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:{title}\r\nEND:VEVENT\r\n",
        stamp(when),
        stamp(when + Duration::minutes(minutes))
    )
}

async fn serve(server: &MockServer, at: &str, body: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(body)
        .mount(server)
        .await;
}

#[tokio::test]
async fn a_title_says_what_an_entry_is_wherever_it_comes_from() {
    let temp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::new());
    let app = App::open_at_with_secrets(temp.path().join("data"), secrets).unwrap();
    let when = Utc::now() + Duration::days(3);
    let server = MockServer::start().await;

    let mut feed = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Demo//EN\r\n");
    let mut planner = Vec::new();
    for (n, title, _) in titles() {
        let in_canvas = format!("{title} [DEMO101]");
        feed += &entry(&format!("{CANVAS_FEED}{n}"), &in_canvas, when, 60);
        feed += &entry(&format!("{ASSIGNMENT}{n}"), &in_canvas, when, 0);
        feed += &entry(&format!("{LASTING}{n}"), title, when, 60);
        feed += &entry(&format!("{MOMENT}{n}"), title, when, 0);
        planner.push(
            json!({"plannable_id": n, "plannable_type": "calendar_event",
            "course_id": 101, "plannable_date": when.to_rfc3339(), "plannable": {"title": title}}),
        );
    }
    feed += "END:VCALENDAR\r\n";
    let courses = json!([{"id": 101, "name": "Intro to Demo Studies", "course_code": "DEMO101",
        "workflow_state": "available", "time_zone": "America/Toronto"}]);
    let student = json!({"id": 1, "name": "Demo Student"});
    for (at, body) in [
        ("/users/self", student.clone()),
        ("/users/self/profile", student),
        ("/courses", courses),
        ("/planner/items", json!(planner)),
    ] {
        let body = ResponseTemplate::new(200).set_body_json(body);
        serve(&server, &format!("/api/v1{at}"), body).await;
    }
    let feed = ResponseTemplate::new(200).set_body_string(feed);
    serve(&server, "/feed.ics", feed).await;
    // A course with nothing else in it.
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .with_priority(10)
        .mount(&server)
        .await;
    let address = server.uri();
    let feed = format!("{address}/feed.ics");
    let canvas = app.add_canvas_source(&address, "demo-not-a-real-token");
    let canvas = canvas.await.unwrap().id;
    let feed = app.add_ical_source(&feed, None).await.unwrap().id;
    for source in [&canvas, &feed] {
        let sync = app.sync_source(source, SyncRequest::default(), |_| {});
        sync.await.unwrap();
    }

    let found: BTreeMap<String, (String, EventKind)> = app
        .list_deadlines(None, 7, 0)
        .unwrap()
        .into_iter()
        .map(|d| (d.event.id, (d.event.title, d.event.kind)))
        .collect();
    let mut wrong = Vec::new();
    for (n, title, kind) in titles() {
        for (way, id) in [
            ("Canvas feed", format!("{feed}/event/{CANVAS_FEED}{n}")),
            ("Canvas token", format!("{canvas}{CANVAS_TOKEN}{n}")),
            ("lasting", format!("{feed}/event/{LASTING}{n}")),
            ("moment", format!("{feed}/event/{MOMENT}{n}")),
        ] {
            let (stored, got) = found.get(&id).unwrap_or_else(|| panic!("{title}: no {id}"));
            assert_eq!(stored, title, "{way}");
            if *got != kind {
                wrong.push(format!("{title} | {way} | {got:?}, not {kind:?}"));
            }
        }
        // What Canvas calls an assignment is due, whatever its title says.
        let (_, got) = &found[&format!("{feed}/event/{ASSIGNMENT}{n}")];
        if *got == EventKind::ClassEvent {
            wrong.push(format!("{title} | Canvas's assignment | {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}
