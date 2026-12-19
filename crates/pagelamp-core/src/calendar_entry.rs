//! What an entry of a calendar is. Calendars give a title and a time, not a kind: the words of the
//! title tell it, and Canvas's own feed names the kind in the entry's UID. Shared by the calendar
//! feeds and Canvas's planner, so that an exam is one wherever it comes from.

use std::sync::LazyLock;

use regex::Regex;

use crate::model::EventKind;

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
