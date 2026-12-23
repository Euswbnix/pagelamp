//! Done marks for deadlines (schema 5): the student's tick, what Canvas's planner says, and how
//! the two meet. Synthetic data only.

use std::path::Path;

use chrono::{Duration, NaiveDate, TimeZone, Utc};
use pagelamp_core::Error;
use pagelamp_core::model::*;
use pagelamp_core::removal::RemovalReason;
use pagelamp_core::store::{
    MARKS_KEPT_DAYS, SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4, SCHEMA_VERSION, Store, backup_path,
};
use pagelamp_core::views::{self, AsOf};

const CANVAS: &str = "canvas:demo";
const FEED: &str = "ical:demo";

fn at() -> AsOf {
    AsOf {
        now: Utc.with_ymd_and_hms(2026, 9, 24, 12, 0, 0).unwrap(),
        today: NaiveDate::from_ymd_opt(2026, 9, 24).unwrap(),
        tz: None,
    }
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
    let id = format!("{CANVAS}/course/{code}");
    store
        .upsert_course(&CourseUpsert {
            id: id.clone(),
            source_id: CANVAS.into(),
            external_id: code.into(),
            code: Some(code.into()),
            name: format!("{code} Demo Studies"),
            term_start: NaiveDate::from_ymd_opt(2026, 9, 7),
            term_end: NaiveDate::from_ymd_opt(2026, 12, 18),
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    id
}

fn event(source: &str, id: &str, course: Option<&str>, kind: EventKind, days: i64) -> Event {
    Event {
        id: format!("{source}/{id}"),
        source_id: source.into(),
        course_id: course.map(String::from),
        kind,
        title: format!("Demo {id}"),
        starts_at: None,
        ends_at: None,
        due_at: Some(at().now + Duration::days(days)),
        url: None,
        updated_at: at().now,
        course_hint: None,
    }
}

/// A Canvas course DEMO101 with an assignment due in 2 days, a quiz in 3, a class tomorrow and
/// an assignment due in 100 days.
fn setup() -> (Store, String) {
    let store = Store::open_in_memory().unwrap();
    source(&store, CANVAS, SourceKind::Canvas);
    let demo = course(&store, "DEMO101");
    store.replace_events(CANVAS, &canvas_events(&demo)).unwrap();
    (store, demo)
}

fn canvas_events(demo: &str) -> Vec<Event> {
    vec![
        event(
            CANVAS,
            "assignment/1",
            Some(demo),
            EventKind::AssignmentDue,
            2,
        ),
        event(CANVAS, "assignment/2", Some(demo), EventKind::QuizDue, 3),
        event(CANVAS, "class/1", Some(demo), EventKind::ClassEvent, 1),
        event(
            CANVAS,
            "assignment/9",
            Some(demo),
            EventKind::AssignmentDue,
            100,
        ),
    ]
}

const A1: &str = "canvas:demo/assignment/1";
const Q1: &str = "canvas:demo/assignment/2";
const CLASS: &str = "canvas:demo/class/1";
const LATER: &str = "canvas:demo/assignment/9";

/// Who says the deadline is done (None: open).
fn done(store: &Store, id: &str) -> Option<DoneBy> {
    views::one_deadline(store, id)
        .unwrap()
        .done
        .map(|mark| mark.by)
}

fn marks(store: &Store) -> i64 {
    store
        .conn()
        .query_row("SELECT COUNT(*) FROM deadline_marks", [], |row| row.get(0))
        .unwrap()
}

fn canvas_says(store: &Store, id: &str, answer: Option<SourceDone>) {
    store
        .record_source_done(CANVAS, &[(id.to_string(), answer)])
        .unwrap();
}

fn tick(store: &Store, id: &str, done: bool) {
    store.set_deadline_done(id, done, Utc::now()).unwrap();
}

#[test]
fn a_tick_lasts_until_canvas_changes_its_answer() {
    let (store, _) = setup();
    assert_eq!(done(&store, A1), None);
    tick(&store, A1, true);
    let mark = views::one_deadline(&store, A1).unwrap().done.unwrap();
    assert_eq!(mark.by, DoneBy::Student);
    assert!(mark.at.is_some(), "a tick says when");
    // Canvas says what it said when the tick was set: the tick stays.
    canvas_says(&store, A1, None);
    assert_eq!(done(&store, A1), Some(DoneBy::Student));
    // Handed in: Canvas's answer shows, and the tick has gone.
    canvas_says(&store, A1, Some(SourceDone::Submitted));
    let mark = views::one_deadline(&store, A1).unwrap().done.unwrap();
    assert_eq!(
        mark,
        DoneMark {
            by: DoneBy::Submitted,
            at: None
        }
    );
    assert_eq!(marks(&store), 0);
    // The teacher asks for it again: open, not hidden by the old tick.
    canvas_says(&store, A1, None);
    assert_eq!(done(&store, A1), None);
}

#[test]
fn reopened_while_canvas_says_done_lasts_until_canvas_changes_its_answer() {
    let (store, _) = setup();
    canvas_says(&store, A1, Some(SourceDone::Submitted));
    assert_eq!(done(&store, A1), Some(DoneBy::Submitted));
    tick(&store, A1, false);
    assert_eq!(done(&store, A1), None);
    assert_eq!(marks(&store), 1);
    // The same answer again: still open.
    canvas_says(&store, A1, Some(SourceDone::Submitted));
    assert_eq!(done(&store, A1), None);
    // Asked for again: open, and the mark has gone ...
    canvas_says(&store, A1, None);
    assert_eq!(done(&store, A1), None);
    assert_eq!(marks(&store), 0);
    // ... so that handing it in again shows.
    canvas_says(&store, A1, Some(SourceDone::Submitted));
    assert_eq!(done(&store, A1), Some(DoneBy::Submitted));
}

#[test]
fn reopened_while_marked_done_on_canvas_then_handed_in_is_done() {
    let (store, _) = setup();
    canvas_says(&store, A1, Some(SourceDone::MarkedComplete));
    assert_eq!(done(&store, A1), Some(DoneBy::MarkedComplete));
    tick(&store, A1, false);
    assert_eq!(done(&store, A1), None);
    canvas_says(&store, A1, Some(SourceDone::Submitted));
    assert_eq!(done(&store, A1), Some(DoneBy::Submitted));
    assert_eq!(marks(&store), 0);
}

#[test]
fn saying_what_canvas_says_keeps_no_mark() {
    let (store, _) = setup();
    canvas_says(&store, A1, Some(SourceDone::Excused));
    tick(&store, A1, true);
    assert_eq!(done(&store, A1), Some(DoneBy::Excused));
    assert_eq!(marks(&store), 0);
    tick(&store, A1, false);
    assert_eq!(marks(&store), 1);
    tick(&store, A1, true);
    assert_eq!(done(&store, A1), Some(DoneBy::Excused));
    assert_eq!(marks(&store), 0);
    // Open where Canvas says nothing: nothing to keep either.
    tick(&store, Q1, false);
    assert_eq!(done(&store, Q1), None);
    assert_eq!(marks(&store), 0);
}

#[test]
fn a_tick_outside_the_planner_window_stays_when_canvas_later_says_nothing() {
    let (store, _) = setup();
    tick(&store, LATER, true);
    // A planner read that doesn't reach it yet.
    canvas_says(&store, A1, None);
    assert_eq!(done(&store, LATER), Some(DoneBy::Student));
    // Later the planner returns it, "not submitted": the answer the tick was set against.
    canvas_says(&store, LATER, None);
    assert_eq!(done(&store, LATER), Some(DoneBy::Student));
}

#[test]
fn a_tick_on_a_feed_deadline_never_expires_through_canvas() {
    let (store, demo) = setup();
    source(&store, FEED, SourceKind::Ical);
    let feed = event(FEED, "event/7", Some(&demo), EventKind::AssignmentDue, 4);
    store
        .replace_events(FEED, std::slice::from_ref(&feed))
        .unwrap();
    tick(&store, &feed.id, true);
    // Canvas's sync names only its own events: an id of another source is skipped.
    for answer in [Some(SourceDone::Submitted), None] {
        store
            .record_source_done(CANVAS, &[(feed.id.clone(), answer)])
            .unwrap();
        assert_eq!(done(&store, &feed.id), Some(DoneBy::Student));
    }
    // The feed read again.
    store
        .replace_events(FEED, std::slice::from_ref(&feed))
        .unwrap();
    assert_eq!(done(&store, &feed.id), Some(DoneBy::Student));
    assert_eq!(marks(&store), 1);
}

#[test]
fn only_deadlines_can_be_done() {
    let (store, _) = setup();
    let err = store
        .set_deadline_done(CLASS, true, Utc::now())
        .unwrap_err();
    assert!(matches!(err, Error::Invalid(_)), "{err:?}");
    let err = store
        .set_deadline_done("canvas:demo/assignment/404", true, Utc::now())
        .unwrap_err();
    assert!(matches!(err, Error::NotFound(_)), "{err:?}");
    // What Canvas says of a class isn't kept.
    canvas_says(&store, CLASS, Some(SourceDone::Submitted));
    assert_eq!(done(&store, CLASS), None);
    assert!(store.done_marks().unwrap().is_empty());
    // Nor of another calendar entry, which can't be ticked either.
    let mut events = canvas_events(&demo_of(&store));
    events.push(event(CANVAS, "other/1", None, EventKind::Other, 2));
    store.replace_events(CANVAS, &events).unwrap();
    let other = "canvas:demo/other/1";
    let err = store
        .set_deadline_done(other, true, Utc::now())
        .unwrap_err();
    assert!(matches!(err, Error::Invalid(_)), "{err:?}");
    canvas_says(&store, other, Some(SourceDone::MarkedComplete));
    assert_eq!(done(&store, other), None);
    assert!(store.done_marks().unwrap().is_empty());
    assert_eq!(marks(&store), 0);
}

fn demo_of(store: &Store) -> String {
    store.list_courses(true).unwrap()[0].id.clone()
}

#[test]
fn a_deadline_read_again_as_a_class_loses_its_marks() {
    let (store, demo) = setup();
    tick(&store, A1, true);
    canvas_says(&store, Q1, Some(SourceDone::Submitted));
    // LATER stays a deadline, and keeps what Canvas says of it.
    canvas_says(&store, LATER, Some(SourceDone::Excused));
    let as_classes: Vec<Event> = canvas_events(&demo)
        .into_iter()
        .map(|mut event| {
            if event.id != LATER {
                event.kind = EventKind::ClassEvent;
            }
            event
        })
        .collect();
    store.replace_events(CANVAS, &as_classes).unwrap();
    let left: Vec<String> = store.done_marks().unwrap().into_keys().collect();
    assert_eq!(left, [LATER]);
    assert_eq!(done(&store, LATER), Some(DoneBy::Excused));
    assert_eq!(marks(&store), 0);
    // A deadline again: open, until Canvas says otherwise.
    store.replace_events(CANVAS, &canvas_events(&demo)).unwrap();
    assert_eq!(done(&store, A1), None);
    assert_eq!(done(&store, Q1), None);
}

#[test]
fn a_course_waiting_for_removal_has_no_deadlines_to_tick_and_its_marks_go_with_it() {
    let (store, demo) = setup();
    tick(&store, A1, true);
    store
        .remove_course(&demo, RemovalReason::Other, false, false, Utc::now())
        .unwrap();
    for done in [true, false] {
        let err = store.set_deadline_done(Q1, done, Utc::now()).unwrap_err();
        assert!(matches!(err, Error::NotFound(_)), "{err:?}");
    }
    assert!(matches!(
        views::one_deadline(&store, A1),
        Err(Error::NotFound(_))
    ));
    store.purge_course(&demo, Utc::now(), false).unwrap();
    assert_eq!(marks(&store), 0);
}

#[test]
fn a_course_whose_removal_is_undone_keeps_its_marks() {
    let (store, demo) = setup();
    tick(&store, A1, true);
    canvas_says(&store, Q1, Some(SourceDone::Submitted));
    store
        .remove_course(&demo, RemovalReason::Other, false, false, Utc::now())
        .unwrap();
    store.undo_removal(&demo).unwrap();
    assert_eq!(done(&store, A1), Some(DoneBy::Student));
    assert_eq!(done(&store, Q1), Some(DoneBy::Submitted));
    assert_eq!(marks(&store), 1);
    tick(&store, A1, false);
    assert_eq!(done(&store, A1), None);
}

/// The marks left, with their course, by event id.
fn marks_by_event(store: &Store) -> Vec<(String, Option<String>)> {
    store
        .conn()
        .prepare("SELECT event_id, course_id FROM deadline_marks ORDER BY event_id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_feed_deadline_linked_later_takes_its_mark_to_the_course_and_keeps_it_when_the_course_goes() {
    let (store, demo) = setup();
    source(&store, FEED, SourceKind::Ical);
    let mut feed = event(FEED, "event/5", None, EventKind::AssignmentDue, 5);
    feed.course_hint = Some("DEMO101 LEC0101".into());
    store
        .replace_events(FEED, std::slice::from_ref(&feed))
        .unwrap();
    tick(&store, &feed.id, true);
    assert_eq!(marks_by_event(&store), [(feed.id.clone(), None)]);
    store.relink_events().unwrap();
    assert_eq!(
        marks_by_event(&store),
        [(feed.id.clone(), Some(demo.clone()))]
    );
    // The course goes. The feed's deadline is still there, with no course now: it keeps its tick,
    // so that it doesn't look open again.
    store
        .remove_course(&demo, RemovalReason::Other, false, false, Utc::now())
        .unwrap();
    store.purge_course(&demo, Utc::now(), false).unwrap();
    assert_eq!(store.get_event(&feed.id).unwrap().unwrap().course_id, None);
    assert_eq!(marks_by_event(&store), [(feed.id.clone(), None)]);
    assert_eq!(done(&store, &feed.id), Some(DoneBy::Student));
}

/// DEMO101 (`setup`'s) and DEMO102 of Canvas, and a calendar feed, with every deadline below
/// ticked: of DEMO101, its assignment `A1` and `LATER`, which Canvas dropped since (its tick kept
/// with the course); of DEMO102, its assignment; of the feed, two linked to DEMO101 by their
/// course code, the second dropped since (its tick kept with the course), one linked to DEMO102
/// and one linked to no course.
struct Scene {
    store: Store,
    demo: String,
    other: String,
    others_own: String,
    kept: String,
    dropped: String,
    others_feed: String,
    loose: String,
}

fn scene() -> Scene {
    let (store, demo) = setup();
    let other = course(&store, "DEMO102");
    let mut canvas = canvas_events(&demo);
    canvas.push(event(
        CANVAS,
        "assignment/20",
        Some(&other),
        EventKind::AssignmentDue,
        6,
    ));
    store.replace_events(CANVAS, &canvas).unwrap();
    source(&store, FEED, SourceKind::Ical);
    let feed = [
        ("event/7", Some("DEMO101 LEC0101")),
        ("event/8", Some("DEMO101 LEC0101")),
        ("event/9", Some("DEMO102")),
        ("event/10", None),
    ]
    .map(|(id, hint)| {
        let mut feed = event(FEED, id, None, EventKind::AssignmentDue, 5);
        feed.course_hint = hint.map(String::from);
        feed
    });
    store.replace_events(FEED, &feed).unwrap();
    store.relink_events().unwrap();
    let [kept, dropped, others_feed, loose] = feed.clone().map(|event| event.id);
    let others_own = canvas[4].id.clone();
    for id in [
        A1,
        LATER,
        &others_own,
        &kept,
        &dropped,
        &others_feed,
        &loose,
    ] {
        tick(&store, id, true);
    }
    canvas.retain(|event| event.id != LATER);
    store.replace_events(CANVAS, &canvas).unwrap();
    store
        .replace_events(FEED, &[feed[0].clone(), feed[2].clone(), feed[3].clone()])
        .unwrap();
    store.relink_events().unwrap();
    let scene = Scene {
        store,
        demo,
        other,
        others_own,
        kept,
        dropped,
        others_feed,
        loose,
    };
    let (demo, other) = (Some(scene.demo.clone()), Some(scene.other.clone()));
    assert_eq!(
        marks_by_event(&scene.store),
        [
            (A1.to_string(), demo.clone()),
            (scene.others_own.clone(), other.clone()),
            (LATER.to_string(), demo.clone()),
            (scene.loose.clone(), None),
            (scene.kept.clone(), demo.clone()),
            (scene.dropped.clone(), demo),
            (scene.others_feed.clone(), other),
        ]
    );
    scene
}

impl Scene {
    /// What is left once DEMO101 is deleted: the feed's deadline still there keeps its tick, with
    /// no course; DEMO102's are untouched, and so is the one of no course.
    fn left_without_demo(&self) -> Vec<(String, Option<String>)> {
        let other = Some(self.other.clone());
        vec![
            (self.others_own.clone(), other.clone()),
            (self.loose.clone(), None),
            (self.kept.clone(), None),
            (self.others_feed.clone(), other),
        ]
    }
}

#[test]
fn a_purged_course_takes_the_ticks_of_its_own_deadlines_and_of_feed_deadlines_that_are_gone() {
    let scene = scene();
    let store = &scene.store;
    store
        .remove_course(&scene.demo, RemovalReason::Other, false, false, Utc::now())
        .unwrap();
    store.purge_course(&scene.demo, Utc::now(), false).unwrap();
    assert!(store.get_event(A1).unwrap().is_none());
    assert_eq!(marks_by_event(store), scene.left_without_demo());
    assert_eq!(done(store, &scene.kept), Some(DoneBy::Student));
}

#[test]
fn a_pruned_course_takes_the_same_and_leaves_the_courses_kept_alone() {
    let scene = scene();
    let store = &scene.store;
    store
        .prune_courses(CANVAS, std::slice::from_ref(&scene.other))
        .unwrap();
    assert!(store.get_course(&scene.demo).unwrap().is_none());
    // (Its own events stay until Canvas's next read, with no course and open.)
    assert_eq!(store.get_event(A1).unwrap().unwrap().course_id, None);
    assert_eq!(done(store, A1), None);
    assert_eq!(marks_by_event(store), scene.left_without_demo());
    assert_eq!(done(store, &scene.kept), Some(DoneBy::Student));
    // The course back (its source lists it again): the feed's deadline is linked to it again, and
    // its tick follows; the ones that went don't come back.
    assert_eq!(course(store, "DEMO101"), scene.demo);
    store.relink_events().unwrap();
    let mut back = scene.left_without_demo();
    back[2].1 = Some(scene.demo.clone());
    assert_eq!(marks_by_event(store), back);
}

#[test]
fn a_removed_source_takes_the_ticks_of_its_deadlines_and_of_feed_deadlines_of_its_courses_that_are_gone()
 {
    let scene = scene();
    let store = &scene.store;
    store.remove_source(CANVAS).unwrap();
    assert_eq!(
        marks_by_event(store),
        [
            (scene.loose.clone(), None),
            (scene.kept.clone(), None),
            (scene.others_feed.clone(), None),
        ]
    );
    assert_eq!(done(store, &scene.others_feed), Some(DoneBy::Student));
}

#[test]
fn a_course_with_a_new_id_keeps_its_marks() {
    let (store, demo) = setup();
    source(&store, FEED, SourceKind::Ical);
    let feed = event(FEED, "event/6", Some(&demo), EventKind::AssignmentDue, 4);
    store
        .replace_events(FEED, std::slice::from_ref(&feed))
        .unwrap();
    tick(&store, &feed.id, true);
    tick(&store, A1, true);
    // (As for a folder with a new name.)
    let renamed = format!("{CANVAS}/course/DEMO101-NEW");
    store
        .change_course_id(&demo, &renamed, "DEMO101-NEW", &[])
        .unwrap();
    let courses: Vec<Option<String>> = store
        .conn()
        .prepare("SELECT course_id FROM deadline_marks ORDER BY event_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(courses, [Some(renamed.clone()), Some(renamed.clone())]);
    assert_eq!(done(&store, &feed.id), Some(DoneBy::Student));
    // And go with it under its new id: its own; the feed's deadline that is still there keeps
    // its tick.
    store
        .remove_course(&renamed, RemovalReason::Other, false, false, Utc::now())
        .unwrap();
    store.purge_course(&renamed, Utc::now(), false).unwrap();
    assert_eq!(marks_by_event(&store), [(feed.id.clone(), None)]);
    assert_eq!(done(&store, &feed.id), Some(DoneBy::Student));
}

#[test]
fn marks_go_with_their_source_and_a_course_that_left() {
    let (store, demo) = setup();
    source(&store, FEED, SourceKind::Ical);
    let feed = event(FEED, "event/9", None, EventKind::AssignmentDue, 4);
    store
        .replace_events(FEED, std::slice::from_ref(&feed))
        .unwrap();
    tick(&store, &feed.id, true);
    tick(&store, A1, true);
    assert_eq!(marks(&store), 2);
    store.remove_source(FEED).unwrap();
    assert_eq!(marks(&store), 1);
    // A course its source no longer lists, pruned with what the student set for it: the ticks of
    // its own deadlines too, while their events are still there (until the source's next read).
    store.prune_courses(CANVAS, &[]).unwrap();
    assert!(store.get_course(&demo).unwrap().is_none());
    assert_eq!(store.get_event(A1).unwrap().unwrap().course_id, None);
    assert_eq!(marks(&store), 0);
    assert_eq!(done(&store, A1), None);
}

#[test]
fn a_feed_tick_outlives_the_removed_source_of_its_course_while_its_deadline_is_there() {
    let (store, demo) = setup();
    source(&store, FEED, SourceKind::Ical);
    let kept = event(FEED, "event/1", Some(&demo), EventKind::AssignmentDue, 4);
    let dropped = event(FEED, "event/2", Some(&demo), EventKind::AssignmentDue, 5);
    store
        .replace_events(FEED, &[kept.clone(), dropped.clone()])
        .unwrap();
    tick(&store, &kept.id, true);
    tick(&store, &dropped.id, true);
    // The feed drops one; its tick is kept for now, with its course.
    store
        .replace_events(FEED, std::slice::from_ref(&kept))
        .unwrap();
    assert_eq!(marks(&store), 2);
    store.remove_source(CANVAS).unwrap();
    let left: Vec<(String, Option<String>)> = store
        .conn()
        .prepare("SELECT event_id, course_id FROM deadline_marks")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(left, [(kept.id.clone(), None)]);
    assert_eq!(done(&store, &kept.id), Some(DoneBy::Student));
    // The course added again and deleted: the feed's tick stays.
    source(&store, CANVAS, SourceKind::Canvas);
    assert_eq!(course(&store, "DEMO101"), demo);
    store
        .remove_course(&demo, RemovalReason::Other, false, false, Utc::now())
        .unwrap();
    store.purge_course(&demo, Utc::now(), false).unwrap();
    assert_eq!(done(&store, &kept.id), Some(DoneBy::Student));
    assert_eq!(marks(&store), 1);
}

#[test]
fn a_mark_of_a_gone_deadline_is_kept_for_two_years() {
    let (store, demo) = setup();
    let long_ago = Utc::now() - Duration::days(MARKS_KEPT_DAYS + 1);
    store.set_deadline_done(A1, true, long_ago).unwrap();
    // As old, but its deadline is still there: kept.
    store.set_deadline_done(Q1, true, long_ago).unwrap();
    tick(&store, LATER, true);
    // Both gone from Canvas for now.
    let left: Vec<Event> = canvas_events(&demo)
        .into_iter()
        .filter(|event| event.id != A1 && event.id != LATER)
        .collect();
    store.replace_events(CANVAS, &left).unwrap();
    let kept: Vec<String> = store
        .conn()
        .prepare("SELECT event_id FROM deadline_marks ORDER BY event_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(kept, [Q1, LATER]);
    assert_eq!(done(&store, Q1), Some(DoneBy::Student));
    // Back again: its tick with it.
    store.replace_events(CANVAS, &canvas_events(&demo)).unwrap();
    assert_eq!(done(&store, LATER), Some(DoneBy::Student));
    assert_eq!(done(&store, A1), None);
}

#[test]
fn done_deadlines_are_listed_as_done_and_left_out_of_what_is_still_to_do() {
    let store = Store::open_in_memory().unwrap();
    source(&store, CANVAS, SourceKind::Canvas);
    let demo = course(&store, "DEMO101");
    let a1 = event(
        CANVAS,
        "assignment/1",
        Some(&demo),
        EventKind::AssignmentDue,
        2,
    );
    let q1 = event(CANVAS, "assignment/2", Some(&demo), EventKind::QuizDue, 3);
    store.replace_events(CANVAS, &[a1, q1]).unwrap();
    let summary = || views::list_courses(&store, false, at()).unwrap().remove(0);
    assert_eq!(summary().counts.upcoming_deadlines, 2);
    assert_eq!(summary().next_deadline.unwrap().event.id, A1);

    tick(&store, A1, true);
    assert_eq!(summary().counts.upcoming_deadlines, 1);
    assert_eq!(summary().next_deadline.unwrap().event.id, Q1);
    // The lists keep it, ticked.
    let listed = views::deadlines(&store, None, 7, 0, false, at()).unwrap();
    let ticked: Vec<(&str, Option<DoneBy>)> = listed
        .iter()
        .map(|d| (d.event.id.as_str(), d.done.map(|mark| mark.by)))
        .collect();
    assert_eq!(ticked, [(A1, Some(DoneBy::Student)), (Q1, None)]);
    let overview = views::course_overview(&store, &demo, false, at()).unwrap();
    assert_eq!(overview.upcoming_deadlines.len(), 2);
    // The digest doesn't.
    let digest = views::weekly_digest(&store, at()).unwrap();
    let due: Vec<&str> = digest.courses[0]
        .deadlines
        .iter()
        .map(|d| d.event.id.as_str())
        .collect();
    assert_eq!(due, [Q1]);
    // In JSON a done deadline says so, an open one says nothing.
    let json = serde_json::to_value(&listed).unwrap();
    assert_eq!(json[0]["done"]["by"], "student");
    assert!(json[1].get("done").is_none());
}

#[test]
fn reminders_leave_out_what_is_done() {
    use pagelamp_core::reminders::{ReminderInputs, ReminderSettings, schedule};
    let (store, _) = setup();
    canvas_says(&store, A1, Some(SourceDone::Submitted));
    let from = at().now;
    let to = from + Duration::days(7);
    let deadlines = views::deadlines_between(&store, from, to + Duration::days(9)).unwrap();
    let settings = ReminderSettings {
        weekly_digest: false,
        ..ReminderSettings::default()
    };
    let inputs = ReminderInputs {
        deadlines: &deadlines,
        plan: None,
        has_courses: true,
    };
    let tz = pagelamp_core::dates::time_zone("UTC").unwrap();
    let ids: Vec<String> = schedule(&settings, tz, from, to, &inputs)
        .into_iter()
        .filter_map(|r| r.due_at.map(|_| r.id))
        .collect();
    assert!(ids.iter().all(|id| !id.contains(A1)), "{ids:?}");
    assert!(ids.iter().any(|id| id.contains(Q1)), "{ids:?}");
}

#[test]
fn the_weekly_digest_reminder_counts_only_open_deadlines() {
    use pagelamp_core::reminders::{
        DayOfWeek, ReminderInputs, ReminderKind, ReminderSettings, schedule,
    };
    let (store, _) = setup();
    // Thursday Sep 24 now; the digest on Friday Sep 25 counts A1 (Sep 26) and Q1 (Sep 27).
    let from = at().now;
    let to = from + Duration::days(7);
    let settings = ReminderSettings {
        weekly_digest: true,
        digest_day: DayOfWeek::Friday,
        ..ReminderSettings::default()
    };
    let tz = pagelamp_core::dates::time_zone("UTC").unwrap();
    let count = |store: &Store| {
        let deadlines = views::deadlines_between(store, from, to + Duration::days(9)).unwrap();
        let inputs = ReminderInputs {
            deadlines: &deadlines,
            plan: None,
            has_courses: true,
        };
        let digests: Vec<Option<u32>> = schedule(&settings, tz, from, to, &inputs)
            .into_iter()
            .filter(|r| r.kind == ReminderKind::WeeklyDigest)
            .map(|r| r.count)
            .collect();
        digests
    };
    assert_eq!(count(&store), [Some(2)]);
    canvas_says(&store, A1, Some(SourceDone::Submitted));
    assert_eq!(count(&store), [Some(1)]);
    tick(&store, Q1, true);
    assert_eq!(count(&store), [Some(0)]);
}

/// A version-4 database with a source, a course and an assignment.
fn version_4_db(path: &Path) {
    let plain = rusqlite::Connection::open(path).unwrap();
    for schema in [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4] {
        plain.execute_batch(schema).unwrap();
    }
    plain.pragma_update(None, "user_version", 4).unwrap();
    plain
        .execute(
            "INSERT INTO sources (id, kind, label) VALUES ('canvas:demo', 'canvas', 'Demo')",
            [],
        )
        .unwrap();
    plain
        .execute(
            "INSERT INTO courses (id, source_id, external_id, code, name, updated_at)
             VALUES ('canvas:demo/course/DEMO101', 'canvas:demo', '101', 'DEMO101', 'Demo',
                     '2026-09-20T00:00:00Z')",
            [],
        )
        .unwrap();
    plain
        .execute(
            "INSERT INTO events (id, source_id, course_id, kind, title, due_at, updated_at)
             VALUES ('canvas:demo/assignment/1', 'canvas:demo', 'canvas:demo/course/DEMO101',
                     'assignment_due', 'Demo essay', '2026-09-26T23:59:00Z',
                     '2026-09-20T00:00:00Z')",
            [],
        )
        .unwrap();
}

#[test]
fn a_version_4_database_migrates_with_every_deadline_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pagelamp.db");
    version_4_db(&path);
    let store = Store::open(&path).unwrap();
    assert_eq!(SCHEMA_VERSION, 5);
    assert_eq!(store.schema_version().unwrap(), 5);
    // Additive: a still-running reader of version 3 or 4 keeps working.
    assert_eq!(store.min_reader_version().unwrap(), Some(3));
    assert!(backup_path(&path, 4).exists(), "backed up before migrating");
    assert_eq!(done(&store, A1), None);
    assert_eq!(marks(&store), 0);
    tick(&store, A1, true);
    assert_eq!(done(&store, A1), Some(DoneBy::Student));
}
