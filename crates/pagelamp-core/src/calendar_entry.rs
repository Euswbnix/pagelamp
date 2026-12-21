//! What an entry of a calendar is. Calendars give a title and a time, not a kind: the words of the
//! title tell it, and Canvas's own feed names the kind in the entry's UID. Shared by the calendar
//! feeds and Canvas's planner, so that an exam is one wherever it comes from.
//!
//! A title that names a quiz, an exam or work that is due is a deadline, unless the whole title has
//! one of these forms:
//! 1. What comes before or after it stands right behind it: "Midterm review chapters 1-5", "Quiz 3
//!    results", "Midterm 1 grades posted", "Exam information session".
//! 2. The same behind a dash or a colon or in brackets, where it says nothing more than that: "Final
//!    exam - review session", "Midterm 1 (solutions)"; but "Midterm 1 (results by Friday)" and "Exam
//!    1: Review, limits, derivatives" are exams and "Quiz 4: Solutions and mixtures" is a quiz.
//! 3. The days of the exams or around them: "Finals week", "Midterm break", "Exams begin", "Last day
//!    of exams"; but "Final exam period: Tuesday 8-10am" is one sitting.
//! 4. It doesn't take place: "No quiz this week", "Midterm 1 - cancelled".
//! 5. It says when something else is, or what it is for: "Office hours before the midterm", "Study
//!    for the final". Also "Start chapter 6 after the test": the test has an entry of its own.
//! 6. The title begins with a review, a help session, office hours or the like, and nothing to sit or
//!    hand in stands beside it: "Review session: Midterm 1"; but "Review of chapter 5, quiz 2" and
//!    "Review of chapter 4 - Quiz 3" are quizzes.
//! 7. The title begins with a class, and the word is its topic or only said about it: "Lecture 7:
//!    Hypothesis test", "Tutorial 5: Homework 3 questions", "Lecture 22: Final remarks".
//! 8. The word has another meaning: "Final lecture", "t-test", "Class cancelled due to snow".
//!
//! A reminder too many is a small harm, a missed exam isn't: where a title can be read both ways, it
//! is the exam. So a form says in full what belongs to it, and what isn't in it is a deadline. The
//! table in pagelamp-app's `tests/calendar_titles.rs` has titles of every form, in five languages.
//! French, German, Spanish and Chinese names are read as the English ones (`in_english`).

use std::sync::LazyLock;

/// The calendar feed reader's version: raise it by hand whenever what a feed entry becomes
/// changes (its kind, dates or course: the rules here, or pagelamp-local's feed reader), not for
/// other changes. A feed last read by a lower version is read again
/// (`crate::auto_sync::FeedReads`).
///
/// 1: one set of rules for what is due and what is a class, more names of exams and five
/// languages (v0.3.0-alpha.3).
pub const READER_VERSION: u32 = 1;

use chrono::{NaiveTime, Timelike};
use regex::{Captures, Regex};

use crate::ai_gate::looks_like_assessment;
use crate::model::{Event, EventKind};

mod in_english;

use in_english::in_english;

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
static EXAM: LazyLock<Regex> = LazyLock::new(|| words(r"(?:exams?|mid-?\s?terms?|finals?)\d*"));

/// The kind a title or a description names: quiz → QuizDue; assignment/due/homework/submission →
/// AssignmentDue; exam/midterm/final → Exam. A number may touch the word ("Midterm1"), and a midterm
/// is written "mid-term" too. The same in the other languages, and for an essay's deadline, a prelim
/// and a lab practical (`in_english`). It goes by the words alone: "Midterm break" has one
/// (`meeting_kind`).
pub fn named_kind(text: &str) -> Option<EventKind> {
    kind_by_words(&in_english(text))
}

/// The same for a text that is in English already.
fn kind_by_words(text: &str) -> Option<EventKind> {
    [
        (&QUIZ, EventKind::QuizDue),
        (&ASSIGNMENT, EventKind::AssignmentDue),
        (&EXAM, EventKind::Exam),
    ]
    .into_iter()
    .find_map(|(named, kind)| named.is_match(text).then_some(kind))
}

/// What an entry of a calendar is by its title, unless the calendar itself says it: what its words
/// name (`named_kind`), or a class where the title has one of the forms above.
pub fn meeting_kind(title: &str) -> EventKind {
    static HAND_IN: LazyLock<Regex> = LazyLock::new(|| words("upload|(?:hand|turn)[ -]in"));
    if HAND_IN.is_match(title) {
        return named_kind(title).unwrap_or(EventKind::ClassEvent);
    }
    let title = without_notices(&in_english(title));
    let kind = if let Some((_, topic)) = begins_with(&CLASS_FIRST, &title) {
        kind_of_class(topic)
    } else if let Some((first, topic)) = begins_with(&ABOUT_FIRST, &title) {
        kind_of_review(first, topic)
    } else {
        kind_by_words(&title)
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

/// What the description says an entry is whose title says nothing: the exam or the quiz that it
/// begins with ("Final exam, seat 43", "DEMO101 Term test 1"; a quiz and a test only with a number,
/// "Test your code") or that a line of its own names ("Intro to Demo Studies", "Final exam", "Gym A"),
/// or when the entry is due ("Due 11:59 pm"). What else it says is about something else as often as
/// not ("Assignment 2 is due on Friday").
///
/// In a lecture or a tutorial a quiz can be held, but not where the words put it on another day
/// ("Midterm in two weeks"), and what is due there is homework. A review is about the exam.
pub fn described_kind(title: &str, description: &str) -> Option<EventKind> {
    const SORT: &str = r"(?:(?:final|mid-?\s?term|term|unit|oral|written|in-?\s?class|in-?\s?person|online|lab|practical|cumulative|deferred|first|second|third|1st|2nd|make-?up|take-?home|(?:closed|open)[ -]book|pop|weekly|mid-?\s?semester)\s+)";
    static REVIEW: LazyLock<Regex> = LazyLock::new(|| words(r"reviews?\d*"));
    static CLASS: LazyLock<Regex> = LazyLock::new(|| words(r"(?:lectures?|tutorials?)\d*"));
    static FIRST: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"^(?:<[^<>]*>|[^\w<])*(?:(?:[a-z]{{2,5}}[ -]?\d{{2,4}}[a-z0-9]*|type)\b\W*)?(?:(?P<exam>{SORT}*(?:exams?|mid-?\s?terms?)\d*\b|{SORT}+examinations?\b|finals?\s*[,:])|{SORT}*(?:quiz|test)\s*#?\d)"
        ))
    });
    static ANOTHER_DAY: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"^\w*\s*{NUMBER}\W*(?:(?:is|will\s+be)\b[^.,;:!?(\n]{{0,40}}?\b{DAY}|(?:(?:is|will\s+be)\s+)?(?:in\s+(?:an?|\d+|one|two|three|four|five|six)\s+(?:weeks?|days?)|next\s+(?:week|class|lecture|time)|tomorrow|on\s+{DAY})\b)"
        ))
    });
    static LINE_END: LazyLock<Regex> = LazyLock::new(|| pattern(r"\n|<br\s*/?>|</(?:p|div)>"));
    static BULLET: LazyLock<Regex> = LazyLock::new(|| pattern(r"<li\b[^<>]*>"));
    static TAG: LazyLock<Regex> = LazyLock::new(|| pattern("<[^<>]*>"));
    // Not "Midterm 30%", "- Midterm" and "Final exam:", which are lines of a course's outline.
    static WHOLE_LINE: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"^[^\w•·▪◦‣*+–—-]*(?:(?:(?:event|activity|class)\s+)?(?:type|category|activity|component)\s*[:：–-]\s*)?{SORT}*(?:(?P<exam>(?:exam|mid-?\s?term|final|examination)\d?)|(?:quiz|test)\d?)\s*(?:#?\d[a-z]?|[ivx]+)?\s*(?:\((?:cumulative|in[ -]class|online|written)\))?[^\w%:：]*$"
        ))
    });
    static DUE_THEN: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"^(?:<[^<>]*>|[^\w<])*(?:(?:(?:assignment|essay|report|draft)\s+)?(?:due|deadline)\b|(?:please\s+)?submit\b[^.\n]*\b(?:by|before)\b)",
        )
    });
    // "Due next week: homework 3", and "Deadline to drop courses", where nothing is handed in.
    static NOT_THEN: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"^\W*(?:(?:on\s+)?(?:next\b|{DAY})|to\s+(?:drop|enroll?|register|withdraw|add)\b)"
        ))
    });
    if REVIEW.is_match(title) {
        return None;
    }
    let in_a_class = CLASS.is_match(title);
    let kind = |found: &Captures<'_>| match found.name("exam") {
        Some(_) => EventKind::Exam,
        None => EventKind::QuizDue,
    };
    let description = description.replace("&nbsp;", " ");
    let text = without_notices(&description);
    if let Some(found) = FIRST.captures(&text) {
        let next = &text[found.get(0).expect("a match").end()..];
        if !in_a_class || !ANOTHER_DAY.is_match(next) {
            return Some(kind(&found));
        }
    }
    let on_a_line = LINE_END.split(&description).find_map(|line| {
        let line = BULLET.replace_all(line, "- ");
        let line = TAG.replace_all(&line, " ");
        WHOLE_LINE.captures(&line).map(|found| kind(&found))
    });
    let due = || {
        let found = DUE_THEN.find(&text).filter(|_| !in_a_class)?;
        (!NOT_THEN.is_match(&text[found.end()..])).then_some(EventKind::AssignmentDue)
    };
    on_a_line.or_else(due)
}

/// The kind that a calendar names in brackets behind a course's code ("[DEMO101 Midterm 1]"). A word
/// that a course's name can have counts with a number or at the end only: "[DEMO210 Test Design]",
/// "[DEMO101 Final Year Project]", "[DEMO210 Due Process]" and "[DEMO101 Lab Practical]" are courses.
pub fn kind_behind_a_code(text: &str) -> Option<EventKind> {
    static QUIZ: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"\b(?:(?:quiz|quizzes)\d*\b|test\s*#?\d+[a-z]?\b|(?:(?:term|unit)\s+test|test\s+[ivx]+)\s*$)",
        )
    });
    static WORK: LazyLock<Regex> = LazyLock::new(|| {
        pattern(r"\b(?:(?:assignments?|homework|hw|problem sets?)\s*#?\d+\b|due\s*$)")
    });
    static EXAM: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"\b(?:(?:exams?|mid-?\s?terms?)\d*\b|final\s*$)"));
    static LAB: LazyLock<Regex> = LazyLock::new(|| pattern(r"\blab\s+practicals?\s*$"));
    if LAB.is_match(text) {
        return None;
    }
    let text = without_notices(&in_english(text.trim_start()));
    [
        (&QUIZ, EventKind::QuizDue),
        (&WORK, EventKind::AssignmentDue),
        (&EXAM, EventKind::Exam),
    ]
    .into_iter()
    .find_map(|(named, kind)| named.is_match(&text).then_some(kind))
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
const WORK: &str = r"\b(?:(?:quiz|quizzes|tests?|exams?|examinations?|mid-?\s?terms?|finals?|homework|hw|assignments?|problem sets?)\d*\b\s*)+";
/// Those that nobody hands in or has every week: they have no topic of their own, so "Final exam:
/// review" is a review, and "Homework 1: Review" is homework.
const EXAMS: &str = r"\b(?:(?:exams?|examinations?|mid-?\s?terms?|finals?)\d*\b\s*)+";
/// The number of one of them, if it has one: "2", "#2", "2b", "II".
const NUMBER: &str = r"(?:#?\d+[a-z]?\b|[ivx]+\b)?";
/// A day of the week, and a day of a month: "Dec 12", "March 3".
const DAY: &str = r"(?:(?:am\s+)?(?:(?:mon|tues|wednes|thurs|fri|satur|sun)days?|mon|tues?|wed|thurs?|fri|montag|dienstag|mittwoch|donnerstag|freitag|samstag|lundi|mardi|mercredi|jeudi|vendredi|samedi|lunes|martes|miércoles|jueves|viernes|sábado)\b|(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sept?(?:ember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\b\.?\s+\d)";
/// An hour: "8:00", "10am".
const HOUR: &str = r"\d{1,2}(?::\d\d|\s*[ap]\.?m\b)";
/// A part of the course or of the class, by its number or letter: "chapters 1-3", "group A", "du
/// chapitre 3".
const PART: &str = r"(?:(?:of|for|over|du|de|sur|zu|zum|über|del|sobre)\s+(?:(?:les?|la|el)\s+)?)?(?:ch(?:apters?)?|units?|sections?|lessons?|modules?|pages?|pp|weeks?|period|parts?|groups?|teams?|day|version|chapitres?|leçons?|unité|unidad|tema|lecci[oó]n|kapitel|lektion)\b\.?\s*(?:\d|(?:[ivx]+|[a-d])\b)";
/// What a title says of a quiz, an exam or work that is held or due then, besides the end and
/// punctuation: the day, the hour, the room, the part, how it is held, what happens to it.
const REMARK: &str = r"\d{1,2}(?::\d\d|\s*[ap]\.?m\b)|[a-z]\d{2,4}\b|[a-z]{2,4}\s?\d{3,4}\b|(?:today|tonight|tomorrow|this|at|by|room|gym|due|is|will\s+be\s+(?:held|given|on|in|at)|during|starts?|begins?|opens?|closes?|ends?|bring|seat|worth|covers|covering|closed|open[ -]?(?:book|notes?)|take-?home|multiple[ -]choice|in[ -](?:class|person)|en\s+classe|am\s+ende|make-?up|deferred|alternate|accommodated|invigilated|proctored|mandatory|moved|postponed|rescheduled|held|given|takes\s+place|instead|only)\b|no\s+(?:class|lecture|tutorial|calculators?|notes|aids)\b|for\s+all\b|(?:before|after)\s+(?:the|reading)\b|(?:first|second|last)\s+(?:half|class|\d)";

/// `title` without the words for graded work that only say what is about it (the forms 1 to 5 and 8
/// above), each with its number, so that another one in the title still counts ("Quiz 3 (midterm
/// week)").
fn without_notices(title: &str) -> String {
    /// What is cut out, but for a part named "keep" at its beginning, and what may not come right
    /// after it.
    struct Notice(Regex, Option<Regex>);
    static NOTICES: LazyLock<Vec<Notice>> = LazyLock::new(|| {
        /// What is done again before or after it, and what comes back from it.
        const REVIEW: &str = r"(?:(?:concept |content |problem )?review|recap|révision|repaso|wiederholung|vorbereitung)";
        const RESULT: &str = r"(?:solutions?|results?|corrigé|besprechung|nachbesprechung|résultats|resultados|ergebnisse)";
        const MARKS: &str = r"(?:grades?|marks?)";
        const GIVEN: &str = r"(?:posted|released|available|returned|out)";
        let notice = |cut: String, unless: &str| {
            Notice(
                pattern(&cut),
                (!unless.is_empty()).then(|| pattern(&format!("^{unless}"))),
            )
        };
        // Right behind the work, and then one of `next` or nothing more.
        let closed = |words: &str, next: &str| {
            format!(r"{WORK}{NUMBER}\s*\b(?:{words})(?:\s+(?:{next})\b|\s*(?:$|[,;.!?]))")
        };
        let number_next = r"\s*#?\d{1,2}\b";
        // What it is worth: "marks: 20%", "marks out of 50".
        let worth = r"\s*(?::?\s*\d|(?:out )?of\b|counts?\b|weigh)";
        let about = r"\b(?:before|after|until|(?:study|studying|prepare|preparing|prep|preparation|reviews?|reviewing|revision|practice|questions?|q ?& ?a|info|information)\s+(?:session\s+)?(?:for|of|on|about)|(?:révisions?|préparation|correction|corrigé|résultats)\s+(?:du|de|des|pour|d['’])|(?:repaso|preparación|resultados)\s+(?:del?|para)|(?:wiederholung|vorbereitung|besprechung|ergebnisse)\s+(?:für|zu|zum|zur|auf|von|der|des))\s*(?:(?:the|le|la|les|el|den|die|das|l['’])\s*)?";
        vec![
            // 1. "Midterm 1 review Tuesday", "Midterm and final review", "Test 2 Nachbesprechung",
            // "Quiz 2 讲解".
            notice(
                format!(
                    r"(?:\b(?:mid-?\s?terms?|finals?)\s*(?:and|&|/)\s*)?{WORK}{NUMBER}\s*(?:复习|讲解|讲评|答疑|成绩|\b(?:{REVIEW}|{RESULT}|office hours?|q ?& ?a)\b)"
                ),
                r"\s*room\b",
            ),
            // "Quiz 3 reviews chapters 1-4" says what the quiz does.
            notice(format!(r"{WORK}{NUMBER}\s*\breviews\b"), r"\s+\w"),
            // "Midterm 1 grades posted"; but "Final exam Grade 11 Math".
            notice(format!(r"{WORK}{NUMBER}\s*\bgrades?\b"), worth),
            // "Quiz 3 marks"; but "Midterm 40 marks" says what it is worth.
            notice(
                format!(r"{WORK}(?:#?\d[a-z]?\b|[ivx]+\b)?\s*\b(?:marks\b|mark\s*$)"),
                worth,
            ),
            notice(format!(r"{WORK}{NUMBER}\s*\bmarks?\s+{GIVEN}\b"), ""),
            // "Homework help hours", "Exam prep chapter 4"; but "Midterm help sheet allowed".
            notice(
                format!(r"{WORK}{NUMBER}\s*\b(?:help|prep|preparation)\b"),
                r"\s*(?:sheets?\b|guide\b|of\b|\d)",
            ),
            // "Final exam schedule posted", "Exam information session"; but "Final exam info: room
            // B12", "Homework 4 Information Theory" and "Midterm study chapters 1-5".
            notice(
                closed("schedules?", &format!("{GIVEN}|published")),
                "",
            ),
            notice(
                closed(
                    "info|information",
                    &format!("{GIVEN}|sessions?|meeting|night|evening"),
                ),
                "",
            ),
            notice(
                closed(
                    "study",
                    "sessions?|groups?|hours?|time|night|break|tips|skills|with|for",
                ),
                "",
            ),
            notice(
                closed("answers", &format!("{GIVEN}|sessions?|to|explained")),
                "",
            ),
            notice(
                closed(
                    r"practice(?:\s+(?:problems?|questions?))?",
                    &format!("{GIVEN}|sessions?|class|workshop"),
                )
                .replace("homework|hw|assignments?|problem sets?", "tests?"),
                "",
            ),
            // 2. "Midterm 1: Review (chapters 1-5)", "Midterm 2 - Review, Tuesday"; but "Midterm 2 -
            // Review chapters 5-8" and "Exam 1: Review, limits, derivatives" say what it is on.
            notice(
                format!(
                    r"{EXAMS}{NUMBER}\s*[:：–—-]+\s*{REVIEW}\s*(?:$|[()（）\[\].;!?–—]|-(?:\s|$)|[,，]\s*(?:{DAY}|{HOUR}|room\b|[a-z]\d{{2,4}}\b))"
                ),
                "",
            ),
            // "Final exam - marks released Jan 5"; but "Midterm 1: Results-based budgeting".
            notice(
                format!(
                    r"{EXAMS}{NUMBER}\s*[:：–—-]+\s*(?:{RESULT}|{MARKS})\s*(?:$|[^\w\s-]|-(?:\s|$))"
                ),
                r"\s*\d+\s*%",
            ),
            // "Quiz 3 - solutions posted"; but "Quiz 3 - solutions posted afterwards" and "Exam 1 -
            // review class notes".
            notice(
                format!(
                    r"{WORK}{NUMBER}\s*[:：–—-]+\s*(?:{REVIEW}|{RESULT}|{MARKS})\s+(?:{GIVEN}|sessions?|class|lecture|workshop|day)\b"
                ),
                r"\s+(?:of|notes|slides|materials?|readings?|after|afterwards|later)\b",
            ),
            // "Midterm 1 (review)", "Quiz 2 (solutions posted)"; but "Quiz 2 (review)" is on it.
            notice(
                format!(
                    r"(?:{WORK}{NUMBER}\s*[(（\[]\s*(?:(?:{REVIEW}|{RESULT}|{MARKS})\s+(?:{GIVEN}|sessions?|class)|{RESULT}|{MARKS})|{EXAMS}{NUMBER}\s*[(（\[]\s*{REVIEW})\s*(?:$|[)）\]])"
                ),
                "",
            ),
            // 3. "Final exam period begins", "Exam week of Dec 7"; but "Exam week 2", and "Homework
            // week of Oct 5" and "Midterm week of Oct 19" say when it is.
            notice(
                r"\b(?:(?:final|mid-?\s?term)\s+)?(?:exams?|examinations?|finals?)\s+(?:breaks?|periods|weeks?)\b"
                    .into(),
                number_next,
            ),
            notice(
                r"\bmid-?\s?terms?\s+(?:breaks?|holidays?|recess|vacation|reading\s+week|periods|weeks?)\b"
                    .into(),
                r"\s*(?:#?\d{1,2}\b|of\b|(?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve)\b)",
            ),
            // "Final exam period: Dec 9-20"; but with an hour or a room it is the one sitting.
            notice(
                r"\b(?:(?:final|mid-?\s?term)\s+)?(?:exams?|examinations?|finals?|mid-?\s?terms?)\s+period\b"
                    .into(),
                &format!(r"(?:\s*#?\d{{1,2}}\b|[^.;]{{0,40}}?\b(?:{HOUR}|room\b))"),
            ),
            notice(
                r"\b(?:(?:final|mid-?\s?term)\s+)?(?:exams|finals|mid-?\s?terms)\s+(?:begin|start|end)\b"
                    .into(),
                &format!(r"\s*(?:at\s+)?(?:{HOUR}|noon\b)"),
            ),
            // "Last day of exams"; but "Last day of midterm exam (testing centre)" is its end.
            notice(
                r"\b(?:first|last)\s+day\s+of\s+(?:(?:final|mid-?\s?term)\s+)?(?:exams|examinations|finals|mid-?\s?terms|quizzes|tests)\b"
                    .into(),
                "",
            ),
            // 4.
            notice(format!(r"\bno\s+{WORK}(?:due\b)?"), ""),
            notice(format!(r"^\W*cancell?ed\W+{WORK}{NUMBER}"), ""),
            notice(
                format!(r"{WORK}{NUMBER}[\s:：(（–—-]*\bcancell?ed\b"),
                r"\s*\w",
            ),
            // 5. "Office hours before the midterm", "No class: study for midterm 2", "Tutorial 6:
            // review of quiz 2", "Cours 12 : correction du quiz 3".
            notice(format!("(?P<keep>{about}){WORK}{NUMBER}"), ""),
            // 8. The last one of its kind; but "Final class project".
            notice(
                r"\bfinal\s+(?:lecture|class|classes|tutorial|seminar|session|meeting|day)\b"
                    .into(),
                &format!(r"\s*[:–—-]?\s*{PERFORMED}\b"),
            ),
            // A meeting every week: "Homework session", "Recitation (homework questions)"; but "Homework
            // questions: 1-12 odd" is the homework.
            notice(
                r"\b(?:homework|hw|assignments?|problem sets?)\s+(?:(?:sessions?|hours?|workshops?|recitations?)\s*(?:$|[^\w\s])|questions?\s*(?:$|[)）\]]))"
                    .into(),
                "",
            ),
            // Statistics and programming.
            notice(r"\b(?:[tzf]-tests?|test-driven)\b".into(), ""),
            // A class of its own at some schools: "Quiz Section AB"; but "Quiz section 3.2".
            notice(
                r"\b(?:quiz|homework)\s+sections?\b".into(),
                number_next,
            ),
        ]
    });
    // "Peer review of Assignment 2" is work, not a review session.
    static PEER_REVIEW: LazyLock<Regex> =
        LazyLock::new(|| words(r"(peer|literature)[ -]reviews?\s+(?:of|for)"));
    let mut text = without_reasons(&PEER_REVIEW.replace_all(title, "$1-work"));
    for Notice(cut, unless) in NOTICES.iter() {
        let mut rest = String::new();
        let mut from = 0;
        for found in cut.captures_iter(&text) {
            let all = found.get(0).expect("a match");
            let next = &text[all.end()..];
            if unless.as_ref().is_some_and(|unless| unless.is_match(next)) {
                continue;
            }
            let start = found.name("keep").map_or(all.start(), |keep| keep.end());
            rest.push_str(&text[from..start]);
            // So that the words on both sides don't come together.
            rest.push_str("; ");
            from = all.end();
        }
        rest.push_str(&text[from..]);
        text = rest;
    }
    text
}

/// `title` without each "due to" that says why something is so and not where work goes: "Class online
/// due to snow", "Office hours moved to 3-4pm due to a conflict"; but "Essay due to your TA, no
/// extensions".
fn without_reasons(title: &str) -> String {
    static DUE_TO: LazyLock<Regex> = LazyLock::new(|| words(r"due\s+to"));
    static REASON: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"^\s+(?:(?:the|an?)\s+)?(?:(?:bad|inclement|severe|extreme|heavy|scheduling|instructor|public|national|religious)\s+)?(?:weather|snow|(?:snow|ice )?storms?|illness|emergency|strike|construction|holidays?|conflicts?|closure|outage)\b",
        )
    });
    /// Where work goes: "No class, outline due to Canvas by midnight"; but "Class moved online due
    /// to Canvas outage".
    static HANDED_IN_AT: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"^\s+(?:canvas|turnitin|gradescope|moodle|blackboard|brightspace|dropbox|(?:(?:the|your)\s+)?ta)\s*(?:$|[^\w\s]|(?:by|at|on|before|today|tonight)\b)",
        )
    });
    static CHANGED: LazyLock<Regex> =
        LazyLock::new(|| words("no|cancell?ed|closed|moved|postponed|rescheduled"));
    static WORK_TO_HAND_IN: LazyLock<Regex> =
        LazyLock::new(|| words(r"(?:assignments?|homework|hw|problem sets?)\d*"));
    let mut rest = String::new();
    let (mut from, mut seen) = (0, 0);
    // What the title has said before this "due to".
    let (mut something, mut changed, mut work) = (false, false, false);
    for found in DUE_TO.find_iter(title) {
        let before = &title[seen..found.start()];
        something |= seen > 0 || before.contains(char::is_alphanumeric);
        changed |= CHANGED.is_match(before);
        work |= PAPER.is_match(before) || WORK_TO_HAND_IN.is_match(before);
        seen = found.end();
        let next = &title[seen..];
        let is_reason = !something || changed && !work || REASON.is_match(next);
        if is_reason && !HANDED_IN_AT.is_match(next) {
            rest.push_str(&title[from..found.start()]);
            rest.push_str("; ");
            from = found.end();
        }
    }
    rest.push_str(&title[from..]);
    rest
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
    let found = first.captures(title)?;
    let end = found.name("class").or(found.get(0))?.end();
    let (first, topic) = title.split_at(end);
    // "Quiz 101 lecture" isn't a course.
    kind_by_words(first).is_none().then_some((first, topic))
}

/// What can stand between a class, a review or a comma and the word for graded work, and belongs to
/// it: "in-class", "unit 3", "the", "examen".
const SORT: &str = r"(?:(?:the|an?|in-?\s?class|class|term|mid-?\s?term|unit|chapters?|ch\.|module|topic|pop|mini|short|online|oral|written|practical|lab|individual|final|make-?up|take|write|two|three|first|second|third|last|examen|prueba|épreuve|évaluation|evaluación)\b\s*(?:\d+(?:\s*[–-]\s*\d+)?)?\s*)*";
/// One more of them that isn't on the list: "skills", "cumulative".
const A_WORD: &str = r"[^\W\d][\w-]*";
/// What a title says about a quiz, an exam or work that isn't held or due then: "exam format".
static ABOUT_IT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^\s*(?:questions?|problems?|examples?|formats?|structure|styles?|strategy|strategies|tips|skills|stress|anxiety|logistics|overview|expectations|coverage|advice|discussion|design|feedback|debrief|walkthrough)\b",
    )
});
/// What is done last in a course in place of an exam, or with it.
const PERFORMED: &str = r"(?:projects?|papers?|presentations?|reports?|essays?|portfolios?|orals?|practicals?|performances?|recitals?|speech(?:es)?|debates?|critiques?|crits?|jur(?:y|ies)|shows?|showcases?|pitch(?:es)?|demos?|posters?|poster\s+sessions?|assessments?|evaluations?|examinations?|defen[cs]es?|klausur(?:en)?)";
static WITH_NUMBER: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*(?:#?\d+[a-z]?|[ivx]+)\b"));

/// What a title that begins with a review or the like says after it: it can be due, and there can be
/// a quiz as well, behind a comma, "and" and the like ("Review and Ch. 5 quiz"). Where the review has
/// an object of its own, a dash or a colon does it too ("Review of chapter 4 - Quiz 3"), and behind
/// "Review week" any sign. In brackets alone it is the name of the review ("Review (midterm 1)"). A
/// "review quiz" is a quiz.
fn kind_of_review(first: &str, topic: &str) -> Option<EventKind> {
    static REVIEW: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(?:review|revision)$"));
    static QUIZ_OF_IT: LazyLock<Regex> = LazyLock::new(|| pattern(&format!(r"^\s+{WORK}")));
    // "(midterm 1)", "(midterm and final exam)".
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        let work = format!(r"{SORT}(?:{A_WORD}\s+)??{SORT}{WORK}{NUMBER}\s*");
        pattern(&format!(
            r"[(（]\s*{work}(?:(?:[,，/&+]|\b(?:and|et|y|und)\b)\s*{work})*(?:$|[)）])"
        ))
    });
    /// Points that separate nothing: "Ch. 5", "pp. 3-9", "3.2".
    static POINT: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"\b(?:(?:ch|sec|pp)\.|\d+(?:\.\d+)+)"));
    static WEEK: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*week\b"));
    static OF: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(?:of|to|du|de|des)$"));
    static REVIEW_OF: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"\b(?:reviews?|revision|révisions?|repaso|wiederholung)$"));
    static OBJECT: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"^\s*(?:(?:of|du|de|del)\b|(?:ch(?:apters?)?|units?|sections?|sec|lessons?|modules?|chapitres?|capítulos?|kapitel)\b\s*\d)",
        )
    });
    let topic = POINT.replace_all(topic, |found: &Captures<'_>| {
        let without = if found[0].ends_with('.') { " " } else { "-" };
        found[0].replace('.', without)
    });
    if REVIEW.is_match(first) && QUIZ_OF_IT.is_match(&topic) {
        return kind_by_words(&topic);
    }
    let a_week = REVIEW.is_match(first) && WEEK.is_match(&topic);
    let of_its_own =
        a_week || OF.is_match(first) || REVIEW_OF.is_match(first) && OBJECT.is_match(&topic);
    let topic = if a_week {
        topic
    } else {
        NAME.replace_all(&topic, "; ").into_owned().into()
    };
    kind_of_work(&topic, |found| {
        stands_beside(&BESIDE_IT, found.before)
            || of_its_own && stands_beside(&BEHIND_IT, found.before)
    })
}

/// Whether one of the signs of `separators` stands before a quiz or an exam, and up to five words
/// that belong to it: ", Ch. 5 ", "and medical terminology ". With "for" or the like among them it is
/// what they are about: "and problem solving for ".
fn stands_beside(separators: &Regex, before: &str) -> bool {
    static ABOUT: LazyLock<Regex> = LazyLock::new(|| words("for|of|on|about|before|after|from|to"));
    let Some(found) = separators.captures(before) else {
        return false;
    };
    let between = &found["words"];
    match ABOUT.find_iter(between).last() {
        Some(about) => separators.is_match(&between[about.end()..]),
        None => true,
    }
}

/// What a title that begins with a class says after it, where that is a quiz, an exam or work that
/// is due and not only what the class is about.
fn kind_of_class(topic: &str) -> Option<EventKind> {
    static FOR: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"^[\s\d]*(?:session\s+)?(?:for|about|on)\s+(?:the\s+)?{WORK}{NUMBER}"
        ))
    });
    static NUMBERED: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*(?:#?\d+[a-z]?\b)?\W*"));
    static LAW: LazyLock<Regex> = LazyLock::new(|| words("due (?:process|diligence)"));
    /// "Wrap-up, oral exams" are held then; "Course overview, assignments and exams" isn't.
    static HELD_TOGETHER: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"\b(?:oral|practical|lab|skills|speaking)\s+$"));
    let topic = LAW.replace_all(topic, "; ");
    let topic = FOR.replace(&topic, "; ");
    let name = &topic[NUMBERED.find(&topic).map_or(0, |number| number.end())..];
    if let Some((first, topic)) = begins_with(&ABOUT_FIRST, name) {
        return kind_of_review(first, topic);
    }
    kind_of_work(&topic, |found| {
        !found.is_several()
            || HELD_TOGETHER.is_match(found.before)
            || BEGINS.is_match(found.before)
            || !BESIDE.is_match(found.before)
    })
}

/// The kind of the work that `topic` names where it is held or due, by the words that `counts`
/// takes.
fn kind_of_work(topic: &str, counts: impl Fn(&Word<'_>) -> bool) -> Option<EventKind> {
    static QUIZZES: LazyLock<Regex> = LazyLock::new(|| words(r"(quiz|quizzes|test)\d*"));
    static HOMEWORK: LazyLock<Regex> =
        LazyLock::new(|| words(r"(assignments?|homework|hw|problem sets?)\d*"));
    static EXAMS: LazyLock<Regex> = LazyLock::new(|| {
        words(r"((?:final|mid-?\s?term)\s+examinations?|exams?|mid-?\s?terms?|finals?)\d*")
    });
    let says = |words: &Regex, is_it: fn(&Word<'_>) -> bool| {
        words.captures_iter(topic).any(|found| {
            let (all, word) = (found.get(0).expect("a match"), &found[1]);
            let next = &topic[all.end()..];
            let word = Word {
                word,
                numbered: all.len() > word.len() || WITH_NUMBER.is_match(next),
                before: &topic[..all.start()],
                next,
            };
            counts(&word) && is_it(&word)
        })
    };
    if says(&QUIZZES, is_held) {
        Some(EventKind::QuizDue)
    } else if DUE.is_match(topic) || says(&HOMEWORK, is_given) {
        Some(EventKind::AssignmentDue)
    } else if says(&EXAMS, is_held) {
        Some(EventKind::Exam)
    } else {
        None
    }
}

/// A word for graded work in the title of a class or a review, with what stands before it and next
/// to it.
struct Word<'a> {
    word: &'a str,
    /// It has a number of its own ("Test 2").
    numbered: bool,
    before: &'a str,
    next: &'a str,
}

impl Word<'_> {
    /// "Exams", "quizzes", "assignments".
    fn is_several(&self) -> bool {
        self.word.ends_with(['s', 'S'])
    }
}

/// Where the title, or what it says of the word, ends behind it: "Test", "Test on Friday", "Final
/// (40%)", "Test chapters 1-3"; but not "Test statistics".
static ENDS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r"^\s*(?:$|[^\w\s-]|-\s|{DAY}|{PART}|{REMARK}|(?:on|over|in|and|then|et|y|und|deadline|collected|released|available|posted|returned)\b|(?:one|two|three|[a-d]|final|cumulative|oral|online|written|noté|écrit|escrito|sommatif|pratique|práctico|corto)\s*(?:$|[^\w\s])|de\s+(?:mi-?session|fin|synthèse|vocabulaire|grammaire|compréhension|lecture|laboratoire|vocabulario|gramática|lectura)\b|考)"
    ))
});

/// What stands between the beginning of a class's title and a word where that is what is done there:
/// which class it is, "Section 0101", "L0101", "1-5".
static BEGINS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r"^\s*(?:(?:section\s*|sec\.?\s*|l)?#?\d+[a-z]?\b(?:\s*(?:[–-]|to)\s*\d+)?)?(?:[\s:：(（,，;/+&–—-]|and\b)*{SORT}$"
    ))
});

/// What separates a word from something else that is there as well.
const AND: &str =
    r"[,，;；.+&/→(（]|->|\b(?:and|then|with|plus|followed by|et|puis|y|luego|und|dann)\b";
/// What stands before a word that is one of several things: "quizzes, exams", "and weekly quizzes".
static BESIDE: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!(r"(?:{AND})\s*{SORT}(?:{A_WORD}\s+)??{SORT}$")));
/// What stands before a word that is there as well as something else: ", quiz", "and a ten-minute
/// quiz". The words between are on no list, but there are five at most (`stands_beside`).
const FIVE_WORDS: &str = r"\s*(?P<words>(?:\w[\w:'’–-]*\s+){0,5})$";
static BESIDE_IT: LazyLock<Regex> = LazyLock::new(|| pattern(&format!("(?:{AND}){FIVE_WORDS}")));
static BEHIND_IT: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!(r"(?:{AND}|[:：|–—]|\s-\s){FIVE_WORDS}")));

/// Whether a quiz or an exam is held in a class, and not its topic. A quiz, an exam and a midterm
/// are, unless the title says something about them ("Lecture 22: exam format"). "Test" and "final"
/// have other meanings, so they count with a number or where the title ends behind them, and a test
/// not if it is one of those that classes are about ("Hypothesis test").
fn is_held(found: &Word<'_>) -> bool {
    /// Tests that nobody sits: in statistics, in mathematics and in a laboratory.
    static TOPIC: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"\b(?:hypothes[ei]s|significance|turing|litmus|titration|ratio|root|integral|comparison|derivative|limit|divergence|convergence|alternating series|tensile|compression|hardness|impact|fatigue|flame|iodine|gram|chi-?\s?squared?|student|fisher|wald|wilcoxon|whitney|wallis|kolmogorov|smirnov|shapiro|wilk|levene|bartlett|anova|likelihood|permutation|rank|sign|independence|homogeneity|normality|fit|samples?|tailed|sided|(?:vertical|horizontal) line|primality|rorschach|marshmallow|bechdel|stress|benedict|a/b|[tzfu])(?:['’]?s)?(?:\s+|-)$",
        )
    });
    /// What is done last in a course in place of an exam; "Final report on climate change" isn't.
    /// Presentations have any name: "Final design presentations and wrap-up".
    static PRESENTED: LazyLock<Regex> = LazyLock::new(|| {
        let then = format!(
            r"\s*(?:$|[^\w\s-]|-\s|{DAY}|{PART}|{REMARK}|(?:\d+|[ivx]+|[a-d]|cont(?:inued)?)\b|online\b|on\s+(?:\d|{DAY}|zoom\b)|in\s+(?:lecture|tutorial)\b"
        );
        pattern(&format!(
            r"^\s*(?:(?:(?:projects?|group|oral|paper|student|individual|team|class|course|poster|research|video|lab|skills)\s+)*{PERFORMED}{then})|(?:{A_WORD}\s+){{0,2}}presentations?{then}|\s*and\b))"
        ))
    });
    match found.word.to_lowercase().as_str() {
        "final" if PRESENTED.is_match(found.next) => true,
        "test" if !found.numbered && TOPIC.is_match(found.before) => false,
        "test" | "final" => found.numbered || ENDS.is_match(found.next),
        _ if found.is_several() => found.numbered || ENDS.is_match(found.next),
        _ => !ABOUT_IT.is_match(found.next),
    }
}

/// Whether homework in the title of a class is due, and not its topic. With a number it is, unless
/// the title says something about it ("Tutorial 5: Homework 3 questions", "Assignment 1 released").
/// Without one only where the title has nothing else ("Tutorial 3: Reading assignment", but "Lecture
/// 4: Random assignment").
fn is_given(found: &Word<'_>) -> bool {
    static GIVEN_OUT: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"^\s*(?:released|posted|out|explained|introduced|assigned|returned|work\s+(?:time|session|period))\b",
        )
    });
    static OF_A_SORT: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"(?:^|\W)(?:final|reading|writing|group|individual|take-?home|pre-?lab|graded|programming)\s+$",
        )
    });
    let next = WITH_NUMBER.replace(found.next, "");
    if ABOUT_IT.is_match(&next) || GIVEN_OUT.is_match(&next) {
        return false;
    }
    found.numbered
        || ENDS.is_match(&next)
            && (BEGINS.is_match(found.before)
                || !found.is_several() && OF_A_SORT.is_match(found.before))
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

/// A note the student wrote themselves in Canvas's planner, perhaps for a course.
fn is_a_planner_note(event: &Event) -> bool {
    let id = event.id.strip_prefix(event.source_id.as_str());
    id.is_some_and(|id| id.starts_with("/planner/planner_note/"))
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

/// Whether Canvas says that an entry is the student's own. In its planner, an event of a course
/// always has the course. In its feed, the entry's address says whose calendar it is in, whatever
/// the student typed in brackets behind their own ("Eye exam [left]"); where it doesn't say, an
/// entry without a course in brackets is theirs.
fn is_the_student_s_own(event: &Event) -> bool {
    let names_no_course = event.course_id.is_none() && event.course_hint.is_none();
    if feed_uid(event).and_then(canvas_feed_kind) == Some(EventKind::ClassEvent) {
        return is_in_the_student_s_calendar(event).unwrap_or(names_no_course);
    }
    is_a_planner_note(event) || is_in_canvas_s_calendar(event) && event.course_id.is_none()
}

/// Whose calendar an entry of Canvas's feed is in: its address is that of the calendar's page with
/// `include_contexts=user_1`, or `course_1`, `course_section_1`, `group_1` or `account_1`. `None`
/// where it has none of them.
fn is_in_the_student_s_calendar(event: &Event) -> Option<bool> {
    let (_, context) = event.url.as_deref()?.split_once("include_contexts=")?;
    if context.starts_with("user_") {
        return Some(true);
    }
    let others = ["course_", "group_", "account_"];
    let of_others = others.iter().any(|other| context.starts_with(other));
    of_others.then_some(false)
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
/// What Canvas says is the student's own is never listed: their planner notes, also those for a
/// course, and the entries of their own calendar ("Eye exam"). Another calendar doesn't say it: of
/// what no course is linked to there, only what says by its UID, its title or the bracket behind it
/// that it is graded work is listed, not what only its description made a deadline ("Dentist":
/// "Payment due at the desk").
pub fn deadline_kind(event: &Event) -> Option<&'static str> {
    if is_the_student_s_own(event) {
        return None;
    }
    let of_a_course = event.course_id.is_some();
    let is_assignment =
        feed_uid(event).and_then(canvas_feed_kind) == Some(EventKind::AssignmentDue);
    if !of_a_course && !is_assignment {
        let says_graded_work =
            |text: &str| named_kind(text).is_some() || looks_like_assessment(text);
        let said = says_graded_work(&event.title)
            || event.course_hint.as_deref().is_some_and(says_graded_work);
        if !said {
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
            ("Essay 2 deadline", Some(AssignmentDue)),
            ("Turn in lab notebook", Some(AssignmentDue)),
            ("Prelim 1", Some(Exam)),
            ("Lab practical 1", Some(Exam)),
            ("Contrôle 2", Some(QuizDue)),
            ("Klausur", Some(Exam)),
            ("Entrega 1", Some(AssignmentDue)),
            ("期中考试", Some(Exam)),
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
