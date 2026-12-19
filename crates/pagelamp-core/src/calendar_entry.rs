//! What an entry of a calendar is. Calendars give a title and a time, not a kind: the words of the
//! title tell it, and Canvas's own feed names the kind in the entry's UID. Shared by the calendar
//! feeds and Canvas's planner, so that an exam is one wherever it comes from.

use std::sync::LazyLock;

use chrono::{NaiveTime, Timelike};
use regex::Regex;

use crate::ai_gate::looks_like_assessment;
use crate::model::{Event, EventKind};

fn words(words: &str) -> Regex {
    Regex::new(&format!(r"(?i)\b(?:{words})\b")).expect("valid regex")
}

static QUIZ: LazyLock<Regex> = LazyLock::new(|| words(r"(?:quiz|quizzes|test)\d*"));
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    words(r"(?:assignments?|homework|hw|problem sets?|submissions?)\d*|due|submit")
});
static EXAM: LazyLock<Regex> = LazyLock::new(|| words(r"(?:exams?|midterms?|finals?)\d*"));
static CLASS: LazyLock<Regex> = LazyLock::new(|| words(r"(?:lectures?|tutorials?|reviews?)\d*"));

/// The kind a title or a description names: quiz → QuizDue; assignment/due/homework/submission →
/// AssignmentDue; exam/midterm/final → Exam. A number may touch the word ("Midterm1").
pub fn named_kind(text: &str) -> Option<EventKind> {
    [
        (&QUIZ, EventKind::QuizDue),
        (&ASSIGNMENT, EventKind::AssignmentDue),
        (&EXAM, EventKind::Exam),
    ]
    .into_iter()
    .find_map(|(named, kind)| named.is_match(text).then_some(kind))
}

/// What an entry that takes some time is, by its title. One that says it is a lecture, a tutorial
/// or a review is a class, whatever it is about ("Lecture 7: Hypothesis test", "Midterm review").
pub fn meeting_kind(title: &str) -> EventKind {
    if CLASS.is_match(title) {
        return EventKind::ClassEvent;
    }
    named_kind(title).unwrap_or(EventKind::ClassEvent)
}

/// What Canvas's feed says an entry is, by its UID, whatever its title is and in whichever
/// language: "event-assignment-12", "event-assignment-override-12" (a due date of the student's
/// own or of their section) and "event-sub-assignment-12" are due dates, "event-calendar-event-12"
/// is any other entry of the calendar. `None` in another calendar.
pub fn canvas_feed_kind(uid: &str) -> Option<EventKind> {
    let due = ["event-assignment-", "event-sub-assignment-"];
    if due.iter().any(|prefix| uid.starts_with(prefix)) {
        Some(EventKind::AssignmentDue)
    } else if uid.starts_with("event-calendar-event-") {
        Some(EventKind::ClassEvent)
    } else {
        None
    }
}

/// The UID an event of a calendar feed has in it (`<source>/event/<UID>`).
fn feed_uid(event: &Event) -> Option<&str> {
    let uid = event.id.strip_prefix(event.source_id.as_str())?;
    uid.strip_prefix("/event/")
        .filter(|_| event.source_id.starts_with("ical:"))
}

/// Whether an event is for a whole day, so that its time (`local`, the student's) says nothing: an
/// all-day entry of a calendar feed is stored at the last second of its day, and one of Canvas's
/// calendar comes from its planner at midnight.
pub fn is_all_day(event: &Event, local: NaiveTime) -> bool {
    is_all_day_in_a_feed(event)
        || local == NaiveTime::MIN && event.id.contains("/planner/calendar_event/")
}

fn is_all_day_in_a_feed(event: &Event) -> bool {
    feed_uid(event).is_some() && event.due_at.is_some_and(|due| due.second() == 59)
}

/// One moment of a day in a feed, without a length: how calendars write work to hand in. (A class
/// has a length there; Canvas's planner gives lectures without one, so it says nothing there.)
fn is_moment_in_a_feed(event: &Event) -> bool {
    let canvas = feed_uid(event).map(canvas_feed_kind);
    canvas == Some(None) && event.due_at.is_some() && !is_all_day_in_a_feed(event)
}

/// What a study plan and a weekly note list `event` as, among the deadlines; `None` for one that
/// is no deadline.
///
/// What PageLamp knows to be due, and an exam, is its kind. A class event can be one too: an
/// earlier version stored it, or its words are in none of the lists of `named_kind`. Canvas says
/// in its UID that it is an assignment, its title looks like graded work in some language, or it
/// is one moment of a day in another calendar. Of the last two PageLamp doesn't know the kind:
/// "calendar_entry".
///
/// An event no course is linked to can be the student's own ("Buy a lab coat"): only what says by
/// its kind, its UID or its title that it is graded work is listed.
pub fn deadline_kind(event: &Event) -> Option<&'static str> {
    let of_a_course = event.course_id.is_some();
    match event.kind {
        EventKind::PlannerItem if !of_a_course => None,
        kind if kind.is_deadline() => Some(kind.as_str()),
        EventKind::ClassEvent => {
            if feed_uid(event).and_then(canvas_feed_kind) == Some(EventKind::AssignmentDue) {
                return Some(EventKind::AssignmentDue.as_str());
            }
            let may_be_due =
                looks_like_assessment(&event.title) || of_a_course && is_moment_in_a_feed(event);
            may_be_due.then_some("calendar_entry")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::EventKind::{AssignmentDue, ClassEvent, Exam, QuizDue};
    use super::*;

    #[test]
    fn a_title_s_words_name_its_kind() {
        for (title, kind) in [
            ("Quiz 3", Some(QuizDue)),
            ("Quiz3", Some(QuizDue)),
            ("Term test", Some(QuizDue)),
            ("Homework 2", Some(AssignmentDue)),
            ("hw2", Some(AssignmentDue)),
            ("Problem Set3", Some(AssignmentDue)),
            ("Final project due", Some(AssignmentDue)),
            ("Submit the form", Some(AssignmentDue)),
            ("Midterm1", Some(Exam)),
            ("Final exam", Some(Exam)),
            // Whole words only.
            ("Latest examples", None),
            ("Residue theorem", None),
            ("Essay 1", None),
        ] {
            assert_eq!(named_kind(title), kind, "{title}");
        }
    }

    #[test]
    fn a_meeting_about_a_test_is_a_class() {
        for (title, kind) in [
            ("Lecture 7: Hypothesis test", ClassEvent),
            ("Final lecture", ClassEvent),
            ("Midterm review session", ClassEvent),
            ("Tutorial 4 (quiz solutions)", ClassEvent),
            ("Office hours", ClassEvent),
            ("Midterm 1", Exam),
            ("Term test 2", QuizDue),
        ] {
            assert_eq!(meeting_kind(title), kind, "{title}");
        }
    }

    #[test]
    fn canvas_names_the_kind_in_the_uid() {
        for (uid, kind) in [
            ("event-assignment-1", Some(AssignmentDue)),
            ("event-assignment-override-1", Some(AssignmentDue)),
            ("event-sub-assignment-1", Some(AssignmentDue)),
            ("event-calendar-event-1", Some(ClassEvent)),
            ("event-1", None),
            ("assignment-1", None),
            ("my-event-assignment-1", None),
            ("", None),
        ] {
            assert_eq!(canvas_feed_kind(uid), kind, "{uid}");
        }
    }
}
