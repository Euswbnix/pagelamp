//! What an entry of a calendar is. Calendars give a title and a time, not a kind: the words of the
//! title tell it, and Canvas's own feed names the kind in the entry's UID. Shared by the calendar
//! feeds and Canvas's planner, so that an exam is one wherever it comes from.
//!
//! The rules hold for two things at once: no quiz, exam or due date may pass for a class, because
//! then nobody is reminded of it, and what only has such a word in it ("Midterm break", "Lecture 7:
//! Hypothesis test") is none. Where a title can be read both ways, it is the exam. The table in
//! pagelamp-app's `tests/calendar_titles.rs` has titles of every sort, in five languages.

use std::sync::LazyLock;

use chrono::{NaiveTime, Timelike};
use regex::Regex;

use crate::ai_gate::looks_like_assessment;
use crate::model::{Event, EventKind};

fn pattern(pattern: &str) -> Regex {
    Regex::new(&format!("(?i){pattern}")).expect("valid regex")
}

fn words(words: &str) -> Regex {
    pattern(&format!(r"\b(?:{words})\b"))
}

static QUIZ: LazyLock<Regex> = LazyLock::new(|| words(r"(?:quiz|quizzes|test)\d*"));
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    words(r"(?:assignments?|homework|hw|problem sets?|submissions?)\d*|due|submit")
});
static EXAM: LazyLock<Regex> = LazyLock::new(|| words(r"(?:exams?|midterms?|finals?)\d*"));

/// The kind a title or a description names: quiz → QuizDue; assignment/due/homework/submission →
/// AssignmentDue; exam/midterm/final → Exam. A number may touch the word ("Midterm1"). It goes by
/// the words alone: "Midterm break" has one, too (`meeting_kind`).
pub fn named_kind(text: &str) -> Option<EventKind> {
    [
        (&QUIZ, EventKind::QuizDue),
        (&ASSIGNMENT, EventKind::AssignmentDue),
        (&EXAM, EventKind::Exam),
    ]
    .into_iter()
    .find_map(|(named, kind)| named.is_match(text).then_some(kind))
}

/// What an entry of a calendar is by its title, unless the calendar itself says it. The words of
/// `named_kind` count where they name the entry ("Midterm 1 - Lecture Hall 3", "Tutorial 5: Quiz
/// 2"), not where they only say
/// - what is about a quiz or an exam ("Midterm break", "Final grades posted": `without_notices`),
/// - what a class or a meeting is about ("Lecture 7: Hypothesis test", "Review for the final").
pub fn meeting_kind(title: &str) -> EventKind {
    static HAND_IN: LazyLock<Regex> = LazyLock::new(|| words("upload|(?:hand|turn)[ -]in"));
    if HAND_IN.is_match(title) {
        return named_kind(title).unwrap_or(EventKind::ClassEvent);
    }
    let title = without_notices(title);
    let kind = if let Some((_, topic)) = begins_with(&CLASS_FIRST, &title) {
        kind_of_class(topic)
    } else if let Some((first, topic)) = begins_with(&ABOUT_FIRST, &title) {
        kind_of_review(first, topic)
    } else {
        named_kind(&title)
    };
    kind.unwrap_or(EventKind::ClassEvent)
}

/// What an entry is that Canvas says is an assignment: its title can say that it is a quiz or an
/// exam. "Final" alone can't where there is something to write: a final project and a midterm
/// essay are handed in.
pub fn assignment_kind(title: &str) -> EventKind {
    match named_kind(title) {
        Some(EventKind::Exam) if PAPER.is_match(title) && !EXAM_ITSELF.is_match(title) => {
            EventKind::AssignmentDue
        }
        kind => kind.unwrap_or(EventKind::AssignmentDue),
    }
}

/// Whether a description begins by saying that the entry is an exam ("Final exam, seat 43"). What
/// else it says is about something else as often as not ("Assignment 2 is due on Friday").
pub fn describes_an_exam(description: &str) -> bool {
    static FIRST: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"^\W*(?:final\s+exam|exam|midterm)\d*\b"));
    FIRST.is_match(&without_notices(description))
}

/// Whether a title says that its entry is a lecture, a tutorial or a review.
pub fn names_a_class(title: &str) -> bool {
    static CLASS: LazyLock<Regex> =
        LazyLock::new(|| words(r"(?:lectures?|tutorials?|reviews?)\d*"));
    CLASS.is_match(title)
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

static DUE: LazyLock<Regex> = LazyLock::new(|| words(r"submissions?\d*|due|submit"));
/// Something to write and hand in.
static PAPER: LazyLock<Regex> = LazyLock::new(|| {
    words("projects?|papers?|essays?|reports?|presentations?|portfolios?|drafts?|proposals?")
});
static EXAM_ITSELF: LazyLock<Regex> = LazyLock::new(|| words(r"exams?\d*"));

/// Words for graded work, one or more in a row ("final exam"), as a part of a pattern.
const WORK: &str = r"\b(?:(?:quiz|quizzes|tests?|exams?|examinations?|midterms?|finals?|homework|hw|assignments?|problem sets?)\d*\b\s*)+";
/// The number of one of them, if it has one: "2", "#2", "2b", "II".
const NUMBER: &str = r"(?:#?\d+[a-z]?|[ivx]+\b)?";

/// `title` without the words for graded work that only say what is about it: a break, its marks, a
/// session to prepare for it, the days before it. Each with its number, so that another one in the
/// title still counts ("Quiz 3 (midterm week)").
fn without_notices(title: &str) -> String {
    /// What is cut out, and what may not come right after it.
    struct Notice(Regex, Option<Regex>);
    static NOTICES: LazyLock<Vec<Notice>> = LazyLock::new(|| {
        let number_next = r"^\s*#?\d";
        let about = r"\b(?:before|after|until|(?:study|studying|prepare|preparing|prep|preparation|reviews?|reviewing|revision|practice|questions?|info|information)\s+(?:session\s+)?(?:for|of|on|about)|(?:révisions?|préparation|correction|corrigé|résultats)\s+(?:du|de|des|pour|d['’])|(?:repaso|preparación|resultados)\s+(?:del?|para)|(?:wiederholung|vorbereitung|besprechung|ergebnisse)\s+(?:für|zu|zum|zur|auf|von|der|des))\s*(?:(?:the|le|la|les|el|den|die|das|l['’])\s*)?";
        let notice = |cut: String, unless: Option<&str>| Notice(pattern(&cut), unless.map(pattern));
        vec![
            // "Midterm 1 grades posted", "Homework help session", "Midterm 1: solutions",
            // "Midterm and final review", "Test 2 Nachbesprechung", "Quiz 2 讲解".
            notice(
                format!(
                    r"(?:\b(?:midterms?|finals?)\s*(?:and|&|/)\s*)?{WORK}{NUMBER}(?:\s*(?:复习|讲解|讲评|答疑|成绩)|[\s:(–—-]*\b(?:(?:concept |content |problem )?reviews?|recap|solutions?|grades?|marks?|results?|corrigé|besprechung|nachbesprechung|vorbereitung|wiederholung|repaso|révision|résultats|resultados|ergebnisse)\b|\s*\b(?:schedules?|help|prep|preparation|info|information|practice|study|answers?|office hours?|q ?& ?a)\b)"
                ),
                Some(r"^\s*room\b"),
            ),
            // "Midterm break", "Final exam period begins"; but "Quiz week 5" is a quiz.
            notice(
                format!(r"{WORK}(?:breaks?|periods?|weeks?)\b"),
                Some(number_next),
            ),
            // A class of its own at some schools: "Quiz Section AB"; but "Quiz section 3.2".
            notice(
                r"\b(?:quiz|homework)\s+sections?\b".into(),
                Some(number_next),
            ),
            notice(
                r"\b(?:(?:final|midterm)\s+)?(?:exams|finals|midterms)\s+(?:begin|start|end)\b"
                    .into(),
                None,
            ),
            notice(format!(r"\b(?:first|last)\s+day\s+of\s+{WORK}"), None),
            notice(format!(r"\bno\s+{WORK}(?:due\b)?"), None),
            notice(format!(r"^\W*cancell?ed\W+{WORK}{NUMBER}"), None),
            notice(
                format!(r"{WORK}{NUMBER}[\s:(–—-]*\bcancell?ed\b"),
                Some(r"^\s*\w"),
            ),
            // "Office hours before the midterm", "No class: study for midterm 2", "Tutorial 6: review of
            // quiz 2", "Cours 12 : correction du quiz 3".
            notice(format!("{about}{WORK}{NUMBER}"), None),
            // The last one of its kind; but "Final class project".
            notice(
                r"\bfinal\s+(?:lecture|class|classes|tutorial|seminar|session|meeting|day)\b"
                    .into(),
                Some(r"^\s*(?:project|paper|essay|report|presentation)s?\b"),
            ),
            // Statistics and programming.
            notice(r"\b(?:[tzf]-tests?|test-driven)\b".into(), None),
        ]
    });
    static CHANGED: LazyLock<Regex> =
        LazyLock::new(|| words("no|cancell?ed|closed|moved|postponed|rescheduled"));
    static DUE_TO: LazyLock<Regex> = LazyLock::new(|| words(r"due\s+to"));
    let mut text = title.to_string();
    for Notice(cut, unless) in NOTICES.iter() {
        let mut rest = String::new();
        let mut from = 0;
        for found in cut.find_iter(&text) {
            let next = &text[found.end()..];
            if unless.as_ref().is_some_and(|unless| unless.is_match(next)) {
                continue;
            }
            rest.push_str(&text[from..found.start()]);
            // So that the words on both sides don't come together.
            rest.push_str("; ");
            from = found.end();
        }
        rest.push_str(&text[from..]);
        text = rest;
    }
    // "Lecture cancelled due to snow".
    if CHANGED.is_match(&text) {
        text = DUE_TO.replace_all(&text, "; ").into_owned();
    }
    text
}

/// What may come before the word for a class or a meeting: its course, the week, which one it is.
const LEAD: &str = r"^\W*(?:(?:[a-z]{2,5}[ -]?\d{3}[a-z0-9]*|week\s*\d+|guest|extra|optional|online|recorded|live|make-?up|first|last|second|weekly|evening|cancell?ed)\b\W+)*";

/// A title that begins with a class: lectures and tutorials, and others by their number ("Class 12:
/// …", "Cours 8 : …"). "Class test 2" and "Discussion quiz" begin otherwise.
static CLASS_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r"{LEAD}(?:(?:lectures?|tutorials?)\d*\b|(?P<class>(?:class|lec|tut|seminars?|discussion|recitation|lab|workshop|session|séminaire|cours|séance|td|tp|vorlesung|übung|clase|sesión|seminario)\s*#?\d+[a-z]?\b|第\s*[\d一二三四五六七八九十]+\s*[讲课节])\s*(?:[:：(（,，–—]|-\s))"
    ))
});

/// A title that begins with what prepares for a quiz or an exam, or comes after it.
static ABOUT_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r"{LEAD}(?:(?:reviews?|reviewing|revision|study\s+(?:for|session|group|hall)|studying|(?:prep|prepare|preparing|preparation)\s+for|prep\s+session|office\s+hours?|help\s+(?:session|desk|room)|q ?& ?a|info(?:rmation)?\s+session|(?:results?|grades?|marks?|solutions?|answers?)\s+(?:of|for|to)|révisions?|(?:corrigé|correction|résultats)\s+d(?:u|e|es)|repaso|repasar|resultados|wiederholung|vorbereitung|besprechung|nachbesprechung|ergebnisse)\b|复习|讲解|答疑)"
    ))
});

/// The class or the meeting a title begins with and what comes after it; `None` if it begins
/// otherwise.
fn begins_with<'a>(first: &Regex, title: &'a str) -> Option<(&'a str, &'a str)> {
    static ROOM: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"^\s*(?:hall|theatre|theater|room)\b"));
    let found = first.captures(title)?;
    let end = found.name("class").or(found.get(0))?.end();
    let (first, topic) = title.split_at(end);
    // "Quiz 101 lecture" isn't a course, and "Lecture Hall 3" is a place.
    (named_kind(first).is_none() && !ROOM.is_match(topic)).then_some((first, topic))
}

/// What a title that begins with a review or the like says after it: it can be due, and there can be
/// a quiz as well ("Review and quiz 2"). A "review quiz" is a quiz.
fn kind_of_review(first: &str, topic: &str) -> Option<EventKind> {
    static REVIEW: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(?:review|revision)$"));
    static QUIZ_OF_IT: LazyLock<Regex> = LazyLock::new(|| pattern(&format!(r"^\s+{WORK}")));
    static AS_WELL: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"^\s*(?:(?:class|session)\b\s*)?(?:[,+&/]|\band\b)\s*(?:then\s+)?{WORK}|{WORK}{NUMBER}\s*\btoday\b"
        ))
    });
    if AS_WELL.is_match(topic) || REVIEW.is_match(first) && QUIZ_OF_IT.is_match(topic) {
        return named_kind(topic);
    }
    DUE.is_match(topic).then_some(EventKind::AssignmentDue)
}

/// What a title that begins with a class says after it, where that is a quiz, an exam or work that
/// is due and not only what the class is about. A quiz, an exam or a midterm is one with a number
/// of its own ("Tutorial 5: Quiz 2"), right after the class ("Lecture quiz on chapter 4") or
/// wherever nothing is said about it ("Lecture 12: Midterm", but "Lecture 22: exam format"). "Test"
/// and "final" have other meanings ("Hypothesis test", "Final remarks"), and several exams or
/// homework can be a topic, so these count only where the title has nothing else.
fn kind_of_class(topic: &str) -> Option<EventKind> {
    static QUIZZES: LazyLock<Regex> = LazyLock::new(|| words(r"(quiz|quizzes|test)\d*"));
    static HOMEWORK: LazyLock<Regex> =
        LazyLock::new(|| words(r"(assignments?|homework|hw|problem sets?)\d*"));
    static EXAMS: LazyLock<Regex> = LazyLock::new(|| words(r"(exams?|midterms?|finals?)\d*"));
    static FOR: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"^[\s\d]*(?:session\s+)?(?:for|about|on)\s+(?:the\s+)?{WORK}{NUMBER}"
        ))
    });
    static NUMBERED: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*(?:#?\d+[a-z]?\b)?\W*"));
    let topic = FOR.replace(topic, "; ");
    let name = &topic[NUMBERED.find(&topic).map_or(0, |number| number.end())..];
    if let Some((first, topic)) = begins_with(&ABOUT_FIRST, name) {
        return kind_of_review(first, topic);
    }
    let says = |words: &Regex| {
        let mut found = words.captures_iter(&topic);
        found.any(|found| {
            let (all, word) = (found.get(0).expect("a match"), &found[1]);
            let numbered = all.len() > word.len();
            is_the_class(word, numbered, &topic[..all.start()], &topic[all.end()..])
        })
    };
    if says(&QUIZZES) {
        Some(EventKind::QuizDue)
    } else if DUE.is_match(&topic) || says(&HOMEWORK) {
        Some(EventKind::AssignmentDue)
    } else if says(&EXAMS) {
        Some(EventKind::Exam)
    } else {
        None
    }
}

/// Whether a `word` for graded work in the title of a class, with what is `before` and `next` to
/// it, says what is done there.
fn is_the_class(word: &str, numbered: bool, before: &str, next: &str) -> bool {
    /// "In-class", "unit 3", "the", "examen": what can stand before the word.
    const SORT: &str = r"(?:(?:the|an?|in-?\s?class|class|term|unit|chapter|module|topic|pop|online|oral|written|practical|lab|short|first|second|third|last|examen|prueba|épreuve|évaluation|evaluación)\b\s*\d*\s*)*";
    static OWN_NUMBER: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*(?:#?\d|[ivx]+\b)"));
    static WITH_NUMBER: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*#?\d+[a-z]?\b"));
    static ENDS: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"^\s*(?:$|[^\w\s-]|-\s|(?:today|tonight|tomorrow|this|on|in|at|room|due|instead|covering|covers|during|starts?|begins?)\b)",
        )
    });
    static ABOUT_IT: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"^\s*(?:questions?|problems?|examples?|formats?|structure|styles?|strategy|strategies|tips|skills|stress|anxiety|logistics|overview|expectations|coverage|advice|discussion|design|feedback|debrief|walkthrough)\b",
        )
    });
    static PRESENTED: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"^\s*(?:(?:project|group|oral|paper)\s+)*(?:projects?|papers?|presentations?|reports?|essays?)\s*(?:$|[^\w\s])",
        )
    });
    static BEGINS: LazyLock<Regex> =
        LazyLock::new(|| pattern(&format!(r"^\s*(?:#?\d+[a-z]?\b)?[\s:：(（–—-]*{SORT}$")));
    static PART: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"(?:[:：;,，(（/+&–—]|\s-|\b(?:and|with|plus)\b)\s*{SORT}$"
        ))
    });
    let numbered = numbered || OWN_NUMBER.is_match(next);
    match word.to_lowercase().as_str() {
        _ if before.trim().is_empty() => true,
        "quiz" | "exam" | "midterm" => !ABOUT_IT.is_match(next),
        "final" if PRESENTED.is_match(next) => true,
        "test" | "final" => {
            numbered || ENDS.is_match(next) && (BEGINS.is_match(before) || PART.is_match(before))
        }
        _ => ENDS.is_match(&WITH_NUMBER.replace(next, "")) && BEGINS.is_match(before),
    }
}

/// The UID an event of a calendar feed has in it (`<source>/event/<UID>`).
fn feed_uid(event: &Event) -> Option<&str> {
    let uid = event.id.strip_prefix(event.source_id.as_str())?;
    uid.strip_prefix("/event/")
        .filter(|_| event.source_id.starts_with("ical:"))
}

/// An entry of a calendar in Canvas, which comes from its planner.
fn is_in_canvas_s_calendar(event: &Event) -> bool {
    let id = event.id.strip_prefix(event.source_id.as_str());
    id.is_some_and(|id| id.starts_with("/planner/calendar_event/"))
}

/// Whether an event is for a whole day, so that its time (`local`, the student's) says nothing. An
/// all-day entry of a feed or of Canvas's calendar is stored at the last second of its day
/// (`dates::end_of_day`): another time of day for a student who has travelled since, but still the
/// 59th second of a minute. An entry that really begins then is told without its time, too, since
/// people enter whole minutes. An earlier version stored Canvas's at midnight, where they stay until
/// the next sync.
pub fn is_all_day(event: &Event, local: NaiveTime) -> bool {
    is_all_day_in_a_feed(event)
        || is_in_canvas_s_calendar(event) && (local == NaiveTime::MIN || is_last_second(event))
}

fn is_last_second(event: &Event) -> bool {
    event.due_at.is_some_and(|due| due.second() == 59)
}

fn is_all_day_in_a_feed(event: &Event) -> bool {
    feed_uid(event).is_some() && is_last_second(event)
}

/// One moment of a day in a feed, without a length: how calendars write work to hand in. (A class
/// has a length there; Canvas's planner gives lectures without one, so it says nothing there.)
fn is_moment_in_a_feed(event: &Event) -> bool {
    let canvas = feed_uid(event).map(canvas_feed_kind);
    canvas == Some(None) && event.due_at.is_some() && !is_all_day_in_a_feed(event)
}

/// Whether Canvas says that an event no course is linked to is the student's own: an event of a
/// course always has it in Canvas's planner, and its name in brackets in Canvas's feed.
fn is_the_student_s_own(event: &Event) -> bool {
    let in_the_feed = feed_uid(event).and_then(canvas_feed_kind) == Some(EventKind::ClassEvent);
    event.course_id.is_none()
        && (is_in_canvas_s_calendar(event) || in_the_feed && event.course_hint.is_none())
}

/// What a study plan and a weekly note list `event` as, among the deadlines; `None` for one that
/// is no deadline.
///
/// What PageLamp knows to be due, and an exam, is its kind. A class event can be one too: an
/// earlier version stored it, or its words are in none of the lists of `named_kind`. Canvas says
/// in its UID that it is an assignment, its title looks like graded work in some language, or it
/// is one moment of a day in another calendar. Of the last two PageLamp doesn't know the kind:
/// "calendar_entry". A title that only says what a class or a notice is about ("Midterm break",
/// `meeting_kind`) makes it none of these.
///
/// An event no course is linked to can be the student's own. Where Canvas says so, it is never
/// listed ("Eye exam"). Another calendar doesn't say it: there only what says by its UID, its
/// title or the bracket behind it that it is graded work is listed, not what only its description
/// made a deadline ("Dentist": "Payment due at the desk").
pub fn deadline_kind(event: &Event) -> Option<&'static str> {
    let of_a_course = event.course_id.is_some();
    let is_assignment =
        feed_uid(event).and_then(canvas_feed_kind) == Some(EventKind::AssignmentDue);
    if !of_a_course && !is_assignment {
        let says_graded_work =
            |text: &str| named_kind(text).is_some() || looks_like_assessment(text);
        let said = says_graded_work(&event.title)
            || event.course_hint.as_deref().is_some_and(says_graded_work);
        if is_the_student_s_own(event) || !said {
            return None;
        }
    }
    match event.kind {
        EventKind::PlannerItem if !of_a_course => None,
        kind if kind.is_deadline() => Some(kind.as_str()),
        EventKind::ClassEvent if is_assignment => Some(EventKind::AssignmentDue.as_str()),
        EventKind::ClassEvent => {
            let title = &event.title;
            let only_about_it =
                named_kind(title).is_some() && meeting_kind(title) == EventKind::ClassEvent;
            let may_be_due =
                looks_like_assessment(title) || of_a_course && is_moment_in_a_feed(event);
            (may_be_due && !only_about_it).then_some("calendar_entry")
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
            ("Review session: Midterm 1", ClassEvent),
            ("Midterm Break - No Classes", ClassEvent),
            ("Office hours", ClassEvent),
            ("Midterm 1", Exam),
            ("Midterm 1 - Lecture Hall 3", Exam),
            ("Term test 2", QuizDue),
            ("Tutorial 5: Quiz 2", QuizDue),
            ("Peer review due", AssignmentDue),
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
