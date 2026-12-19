//! What an AI app is told about time: every time is on the student's own clock with its UTC
//! offset, and the results say what today is. In UTC, work due at 23:59 in the Americas is
//! dated the next day, and work due early in the morning in Asia and the Pacific the day
//! before, and nothing would tell the AI app so.
//!
//! The server runs on a fixed clock here, so the time zone of the machine doesn't matter.

use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDate, Utc};
use pagelamp_core::auto_sync::{AUTO_SYNC_ATTEMPTS_KEY, LIGHT_SYNC_KEY, LightSync};
use pagelamp_core::dates::{local_to_utc, time_zone};
use pagelamp_core::model::*;
use pagelamp_core::store::Store;
use pagelamp_core::views::AsOf;
use pagelamp_mcp::{PageLampServer, text};
use regex::Regex;
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, GetPromptRequestParams};
use rmcp::service::{RoleClient, RunningService};
use serde_json::{Value, json};

const SOURCE: &str = "canvas:lms.example.edu";
const COURSE: &str = "canvas:lms.example.edu/course/101";

/// Each zone with its offset on 28 September 2026 and on 10 November 2026.
const ZONES: [(&str, &str, &str); 4] = [
    ("America/Toronto", "-04:00", "-05:00"),
    ("Pacific/Kiritimati", "+14:00", "+14:00"),
    ("Pacific/Pago_Pago", "-11:00", "-11:00"),
    ("UTC", "+00:00", "+00:00"),
];

/// A student in `zone` at this time of their day.
fn student(zone: &str, local: &str) -> AsOf {
    let tz = time_zone(zone).unwrap();
    let local = chrono::NaiveDateTime::parse_from_str(local, "%Y-%m-%d %H:%M").unwrap();
    AsOf {
        now: local_to_utc(local, &tz).unwrap(),
        today: local.date(),
        tz: Some(tz),
    }
}

/// One course whose times are all given on the student's clock.
fn fixture(dir: &Path, at: AsOf) -> PathBuf {
    let db = dir.join("pagelamp.db");
    let store = Store::open(&db).unwrap();
    let when = |local: &str| -> DateTime<Utc> {
        let local = chrono::NaiveDateTime::parse_from_str(local, "%Y-%m-%d %H:%M:%S").unwrap();
        local_to_utc(local, &at.tz.unwrap()).unwrap()
    };
    store
        .upsert_source(&SourceRecord {
            id: SOURCE.into(),
            kind: SourceKind::Canvas,
            label: "Demo LMS".into(),
            config: json!({ "base_url": "https://lms.example.edu" }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    store
        .record_sync(SOURCE, when("2026-09-27 22:15:00"), None)
        .unwrap();
    let mut light = LightSync::default();
    light
        .synced_at
        .insert(SOURCE.into(), when("2026-09-28 00:10:00"));
    store.set_setting(LIGHT_SYNC_KEY, &light).unwrap();
    store
        .set_setting(
            AUTO_SYNC_ATTEMPTS_KEY,
            &json!({ "last_ok_at": when("2026-09-28 00:10:00") }),
        )
        .unwrap();
    store
        .upsert_course(&CourseUpsert {
            id: COURSE.into(),
            source_id: SOURCE.into(),
            external_id: "101".into(),
            code: Some("DEMO101".into()),
            name: "Intro to Demo Studies".into(),
            term_start: NaiveDate::from_ymd_opt(2026, 9, 7),
            term_end: NaiveDate::from_ymd_opt(2026, 12, 18),
            url: None,
            syllabus_text: None,
            lms: LmsCourseInfo {
                time_zone: at.tz.map(|tz| tz.name().to_string()),
                ..Default::default()
            },
        })
        .unwrap();
    for (id, kind, published) in [
        ("slides", MaterialKind::File, "2026-09-27 23:30:00"),
        ("news", MaterialKind::Announcement, "2026-09-28 00:05:00"),
    ] {
        let id = format!("{SOURCE}/file/{id}");
        store
            .upsert_material(&MaterialUpsert {
                id: id.clone(),
                course_id: COURSE.into(),
                module_id: None,
                kind,
                title: "Week 4 notes".into(),
                url: None,
                local_path: None,
                mime: None,
                published_at: Some(when(published)),
                week_hint: Some(4),
            })
            .unwrap();
        store
            .set_text_state(&id, TextStatus::Ok, None, Some("h"))
            .unwrap();
        let chunk = Chunk {
            material_id: id.clone(),
            ord: 0,
            locator: None,
            text: "Bring your notebook tomorrow.".into(),
        };
        store.replace_chunks(&id, &[chunk]).unwrap();
    }
    let event = |id: &str, title: &str| Event {
        id: format!("{SOURCE}/assignment/{id}"),
        source_id: SOURCE.into(),
        course_id: Some(COURSE.into()),
        kind: EventKind::AssignmentDue,
        title: title.into(),
        starts_at: None,
        ends_at: None,
        due_at: None,
        url: None,
        updated_at: at.now,
        course_hint: None,
    };
    let events = [
        Event {
            due_at: Some(when("2026-09-29 23:59:00")),
            ..event("1", "Essay plan")
        },
        Event {
            due_at: Some(when("2026-10-02 00:05:00")),
            ..event("2", "Reading log")
        },
        Event {
            due_at: Some(at.end_of_day(NaiveDate::from_ymd_opt(2026, 10, 12).unwrap())),
            ..event("3", "No classes")
        },
        Event {
            starts_at: Some(when("2026-10-14 18:00:00")),
            ends_at: Some(when("2026-10-14 21:00:00")),
            ..event("4", "Evening lab")
        },
        // After the clocks go back in Toronto.
        Event {
            due_at: Some(when("2026-11-10 23:59:00")),
            ..event("5", "Final draft")
        },
    ];
    store.replace_events(SOURCE, &events).unwrap();
    db
}

type Client = RunningService<RoleClient, ()>;

async fn connect(db: PathBuf, at: AsOf) -> Client {
    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    tokio::spawn(async move {
        let server = PageLampServer::new(db).with_clock(move || at);
        let running = server.serve(server_io).await.unwrap();
        let _ = running.waiting().await;
    });
    ().serve(client_io).await.unwrap()
}

async fn call(client: &Client, tool: &str, args: Value) -> String {
    let mut params = CallToolRequestParams::new(tool.to_string());
    if let Value::Object(map) = args {
        params = params.with_arguments(map);
    }
    let result = client.call_tool(params).await.unwrap();
    let text: Vec<String> = result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect();
    assert_ne!(result.is_error, Some(true), "{tool}: {text:?}");
    text.join("\n")
}

async fn json_call(client: &Client, tool: &str, args: Value) -> Value {
    serde_json::from_str(&call(client, tool, args).await).unwrap()
}

#[tokio::test]
async fn deadlines_name_the_students_own_day() {
    for (zone, summer, winter) in ZONES {
        let temp = tempfile::tempdir().unwrap();
        let at = student(zone, "2026-09-28 09:30");
        let client = connect(fixture(temp.path(), at), at).await;
        let list = json_call(&client, "list_deadlines", json!({"days_ahead": 60})).await;
        assert_eq!(
            list["now"],
            format!(
                "Today is Monday, 2026-09-28, 09:30 (UTC{summer}) on the student's clock. Times \
                 with a UTC offset are the student's local time; a date or time written in \
                 course text is the course's own."
            )
        );
        let times = |field: &str| -> Vec<(String, String)> {
            list["deadlines"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|d| {
                    let time = d.get(field)?.as_str()?.to_string();
                    Some((d["title"].as_str()?.to_string(), time))
                })
                .collect()
        };
        let expected = |rows: &[(&str, &str, &str)]| -> Vec<(String, String)> {
            rows.iter()
                .map(|(title, local, offset)| (title.to_string(), format!("{local}{offset}")))
                .collect()
        };
        assert_eq!(
            times("due_at"),
            expected(&[
                ("Essay plan", "2026-09-29T23:59:00", summer),
                ("Reading log", "2026-10-02T00:05:00", summer),
                ("No classes", "2026-10-12T23:59:59", summer),
                ("Final draft", "2026-11-10T23:59:00", winter),
            ]),
            "{zone}"
        );
        assert_eq!(
            times("starts_at"),
            expected(&[("Evening lab", "2026-10-14T18:00:00", summer)])
        );
        assert_eq!(
            times("ends_at"),
            expected(&[("Evening lab", "2026-10-14T21:00:00", summer)])
        );
        client.cancel().await.unwrap();
    }
}

#[tokio::test]
async fn the_other_results_are_on_the_students_clock_too() {
    for (zone, offset, _) in ZONES {
        let temp = tempfile::tempdir().unwrap();
        let at = student(zone, "2026-09-28 09:30");
        let client = connect(fixture(temp.path(), at), at).await;
        let course = || json!({"course": "DEMO101"});
        let full = format!("2026-09-27T22:15:00{offset}");
        let light = format!("2026-09-28T00:10:00{offset}");
        let slides = format!("2026-09-27T23:30:00{offset}");
        let news = format!("2026-09-28T00:05:00{offset}");
        let now = text::now(at.local(at.now));
        let as_of = format!(
            "Materials as of 2026-09-27 22:15 UTC{offset} (the last full sync of this course's \
             source); deadlines and announcements as of 2026-09-28 00:10 UTC{offset}."
        );

        let list = json_call(&client, "list_courses", json!({})).await;
        assert_eq!(list["now"], now, "{zone}");
        let row = &list["courses"][0];
        assert_eq!(row["last_synced_at"], full);
        assert_eq!(row["deadlines_synced_at"], light);
        assert_eq!(
            row["next_deadline"]["due_at"],
            format!("2026-09-29T23:59:00{offset}")
        );

        let overview = json_call(&client, "course_overview", course()).await;
        assert_eq!(overview["now"], now);
        assert_eq!(overview["data_as_of"], as_of);
        assert_eq!(overview["last_synced_at"], full);
        assert_eq!(overview["recent_materials"][0]["published_at"], slides);
        assert_eq!(overview["recent_announcements"][0]["posted_at"], news);
        assert_eq!(
            overview["upcoming_deadlines"][0]["due_at"],
            format!("2026-09-29T23:59:00{offset}")
        );

        for tool in ["week_materials", "list_materials"] {
            let found = json_call(&client, tool, course()).await;
            assert_eq!(found["now"], now, "{tool}");
            assert_eq!(found["data_as_of"], as_of, "{tool}");
            let dates: Vec<&Value> = found["materials"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| &m["published_at"])
                .collect();
            assert!(dates.contains(&&json!(slides)), "{tool}: {dates:?}");
        }

        let read = json!({"material_id": format!("{SOURCE}/file/slides")});
        let read = call(&client, "read_material", read).await;
        assert!(read.lines().any(|line| line == now), "{read}");
        assert!(read.lines().any(|line| line == as_of), "{read}");

        let announcements = call(&client, "get_announcements", course()).await;
        assert_eq!(announcements.lines().nth(1), Some(now.as_str()));
        assert!(
            announcements.contains(&format!("posted=\"{news}\"")),
            "{announcements}"
        );

        let status = json_call(&client, "sync_status", json!({})).await;
        assert_eq!(status["now"], now);
        assert_eq!(status["last_synced_at"], full);
        assert_eq!(status["last_automatic_sync_at"], light);
        assert_eq!(status["sources"][0]["last_synced_at"], full);
        assert_eq!(status["sources"][0]["deadlines_synced_at"], light);

        // Titles and dates are all that is given of a course whose text isn't shared.
        Store::open(&temp.path().join("pagelamp.db"))
            .unwrap()
            .set_course_ai_access(COURSE, false)
            .unwrap();
        let withheld = call(&client, "get_announcements", course()).await;
        assert!(
            withheld.contains(&format!("- Week 4 notes ({news})")),
            "{withheld}"
        );
        client.cancel().await.unwrap();
    }
}

/// No tool gives a time in UTC, or one with another offset than the student's. A new tool has
/// to be added here.
#[tokio::test]
async fn no_tool_gives_a_time_in_utc() {
    let in_utc = Regex::new(r"\d\d:\d\d(:\d\d(\.\d+)?)?(Z| ?UTC\b[^+-])").unwrap();
    let time = Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d([+-]\d\d:\d\d)?").unwrap();
    for (zone, offset) in [
        ("Pacific/Kiritimati", "+14:00"),
        ("Asia/Kathmandu", "+05:45"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let at = student(zone, "2026-09-28 09:30");
        let db = fixture(temp.path(), at);
        // A date for the calendar proposal: it has to be in a material's words.
        let first_class = "Classes begin on Monday, September 7, 2026";
        let slides = format!("{SOURCE}/file/slides");
        let chunk = Chunk {
            material_id: slides.clone(),
            ord: 0,
            locator: None,
            text: format!("Bring your notebook tomorrow. {first_class}."),
        };
        Store::open(&db)
            .unwrap()
            .replace_chunks(&slides, &[chunk])
            .unwrap();
        let client = connect(db, at).await;
        let plan = json!({ "plan": {
            "horizon_start": "2026-09-28", "horizon_end": "2026-10-04",
            "items": [{ "date": "2026-09-29", "title": "Review week 4" }]
        }});
        // (The plan is saved first, so that there is one to give.)
        let saved = json_call(&client, "save_study_plan", plan.clone()).await;
        assert!(
            saved["created_at"].as_str().unwrap().ends_with(offset),
            "{saved}"
        );
        let mut with_times = 0;
        for tool in client.list_all_tools().await.unwrap() {
            let args = match tool.name.as_ref() {
                "list_courses" | "sync_status" | "get_study_plan" | "list_deadlines" => json!({}),
                "course_overview" | "week_materials" | "get_announcements" | "list_materials" => {
                    json!({"course": "DEMO101"})
                }
                "read_material" => json!({"material_id": format!("{SOURCE}/file/slides")}),
                "search_materials" => json!({"query": "notebook"}),
                "save_study_plan" => plan.clone(),
                "propose_course_calendar" => {
                    let extraction = json!({
                        "stated_term": { "text": null, "quote": null, "source": null },
                        "claims": [{
                            "kind": "first_class", "date": "2026-09-07", "end_date": null,
                            "label": "First class", "quote": first_class, "source": slides,
                        }],
                        "weeks": [], "not_found": [],
                    });
                    json!({"course": "DEMO101", "extraction": extraction})
                }
                other => panic!("add the new tool `{other}` to this test"),
            };
            let out = call(&client, &tool.name, args).await;
            assert!(!in_utc.is_match(&out), "{} in UTC: {out}", tool.name);
            for found in time.captures_iter(&out) {
                let given = found.get(1).map(|o| o.as_str());
                assert_eq!(given, Some(offset), "{}: {}", tool.name, &found[0]);
                with_times += 1;
            }
            // Whatever has a date in it says what today is, and its description says whose
            // clock that is.
            if !matches!(
                tool.name.as_ref(),
                "search_materials" | "save_study_plan" | "propose_course_calendar"
            ) {
                assert!(out.contains("Today is Monday, 2026-09-28"), "{out}");
                let description = tool.description.unwrap();
                for said in ["student's local time", "today's date"] {
                    assert!(description.contains(said), "{}: {said}", tool.name);
                }
                // A time a lecturer wrote isn't one of them, and both tools give such text.
                let gives_text = out.contains("<course_material ");
                assert_eq!(
                    gives_text,
                    matches!(tool.name.as_ref(), "read_material" | "get_announcements"),
                    "{}",
                    tool.name
                );
                assert_eq!(
                    description.contains("in the text is the course's own"),
                    gives_text
                );
            }
        }
        assert!(with_times > 10, "only {with_times} times seen");

        // A plan that PageLamp made also says when, in its label.
        let label = pagelamp_core::term::AiLabel {
            backend_label: "Ollama".into(),
            model: "local-model".into(),
            created_at: at.now,
            on_device: true,
        };
        Store::open(&temp.path().join("pagelamp.db"))
            .unwrap()
            .save_study_plan_as(
                &serde_json::from_value(plan["plan"].clone()).unwrap(),
                PlanOrigin::PageLamp,
                None,
                Some(&label),
            )
            .unwrap();
        let out = call(&client, "get_study_plan", json!({})).await;
        assert!(!in_utc.is_match(&out), "{out}");
        let made = format!("\"created_at\":\"2026-09-28T09:30:00{offset}\"");
        assert!(out.contains(&made), "{out}");
        client.cancel().await.unwrap();
    }
    let instructions = text::instructions();
    assert!(instructions.contains("Times with a UTC offset are the student's local time"));
    assert!(instructions.contains("written in course text is the course's own"));
    assert!(instructions.contains("today's date"));
}

/// The prompts count from the student's own day: at 00:30 in Kiritimati it is still the day
/// before in UTC, at 22:30 in Pago Pago already the next one.
#[tokio::test]
async fn prompts_say_what_today_is() {
    for (zone, local) in [
        ("America/Toronto", "2026-09-28 22:30"),
        ("Pacific/Kiritimati", "2026-09-28 00:30"),
        ("Pacific/Pago_Pago", "2026-09-28 22:30"),
        ("UTC", "2026-09-28 12:00"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let at = student(zone, local);
        let client = connect(fixture(temp.path(), at), at).await;
        let prompt = async |name: &str, args: Value| -> String {
            let args = args.as_object().unwrap().clone();
            let params = GetPromptRequestParams::new(name).with_arguments(args);
            let found = client.get_prompt(params).await.unwrap();
            found.messages[0].content.as_text().unwrap().text.clone()
        };
        let plan = prompt("study_plan", json!({})).await;
        assert!(
            plan.contains("next 14 days. Today is Monday, 2026-09-28."),
            "{zone}: {plan}"
        );
        let catch_up = prompt("catch_up", json!({"course": "DEMO101"})).await;
        assert!(
            catch_up.contains("since 2026-09-14. Today is Monday, 2026-09-28."),
            "{zone}: {catch_up}"
        );
        client.cancel().await.unwrap();
    }
}
