//! What an answer and a verdict leave, one line each in `answers.jsonl` and `verdicts.jsonl`:
//! everything the scoring needs, so that it can be done again without a call. Invented courses
//! only, so nothing in it is private.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::LazyLock;

use chrono::{NaiveDate, NaiveTime};
use pagelamp_core::ai::Effort;
use pagelamp_core::ai_gate::one_line;
use pagelamp_core::ingest::sha256_hex;
use pagelamp_core::model::Timestamp;
use pagelamp_core::planner::{TaskKind, TaskPriority};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Feature;
use super::case::{Ask, Case};
use super::text::sentences;
use crate::record::{Estimate, Outcome as ReadingOutcome, UsageCounts};

const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// What PageLamp plans with when the student gives no number of their own.
pub const HOURS_PER_WEEK: u32 = 10;

/// One answer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AnswerRecord {
    pub feature: Feature,
    pub case: String,
    /// `Case::hash`.
    pub case_hash: String,
    pub preset: String,
    pub model: String,
    /// The model id the provider reported.
    pub model_reported: Option<String>,
    pub effort: Effort,
    /// A mock server answered.
    pub rehearsal: bool,
    pub repeat: u32,
    pub started_at: Timestamp,
    pub prompt_version: u32,
    pub pagelamp_version: String,
    pub facts: Facts,
    pub outcome: Outcome,
    pub answer: Option<Answer>,
    /// What the model said, word for word, also when nothing of it reached the student.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<Said>,
    /// What of it PageLamp dropped from the answer (`dropped`, a plan's tasks and descriptions).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
    /// What PageLamp told while it ran ("json_fallback", "repairing").
    pub notices: Vec<String>,
    pub latency_ms: u64,
    pub estimate: Option<Estimate>,
    pub usage: Option<UsageCounts>,
    /// What the recorded tokens cost.
    pub cost_micro_usd: Option<u64>,
    /// What it counts against the ceiling.
    pub charged_micro_usd: u64,
    pub unrecorded_calls: u32,
}

/// A model's own words, before PageLamp's checks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub text: String,
    /// Why it ended: "complete", "max_tokens", "refusal", "content_filter", "other". `None` when
    /// the call failed, or the answer didn't fit the format.
    pub stop: Option<String>,
}

/// The sentences, paragraphs and things to focus on in `said` (the model's JSON) that aren't in
/// `answer`. A plan's dropped tasks come from PageLamp itself.
pub fn dropped(said: &str, answer: &Answer) -> Vec<String> {
    let Ok(said) = serde_json::from_str::<Value>(said) else {
        return Vec::new();
    };
    let list = |of: &Value, name: &str| of[name].as_array().cloned().unwrap_or_default();
    let words = |of: &Value| of.as_str().unwrap_or_default().trim().to_string();
    let mut parts: Vec<String> = match answer {
        Answer::Explanation(_) => list(&said, "sections")
            .iter()
            .flat_map(|section| list(section, "paragraphs"))
            .map(|paragraph| words(&paragraph["text"]))
            .collect(),
        Answer::Note(_) => sentences(&words(&said["note"]))
            .into_iter()
            .map(String::from)
            .chain(list(&said, "focus").iter().map(|item| words(&item["text"])))
            .collect(),
        Answer::Plan(_) => Vec::new(),
    };
    let kept = answer.text();
    // (PageLamp cuts what is too long, and ends it with "…".)
    let kept_as = |part: &str| {
        let mut pieces = kept.lines().filter_map(|line| line.strip_suffix('…'));
        kept.contains(part) || pieces.any(|start| part.starts_with(start))
    };
    parts.retain(|part| !part.is_empty() && !kept_as(part));
    parts
}

/// Which answer a record is, whatever it says.
pub type AnswerKey = (Feature, String, String, String, String, &'static str, u32);

impl AnswerRecord {
    /// Whether it answers `case` as that is now.
    pub fn answers(&self, case: &Case) -> bool {
        (self.feature, self.case.as_str(), self.case_hash.as_str())
            == (case.feature, case.id.as_str(), case.hash().as_str())
    }

    pub fn key(&self) -> AnswerKey {
        (
            self.feature,
            self.case.clone(),
            self.case_hash.clone(),
            self.preset.clone(),
            self.model.clone(),
            self.effort.as_str(),
            self.repeat,
        )
    }
}

/// The case on the day it was asked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    pub today: NaiveDate,
    /// The student's clock, in minutes ahead of UTC.
    pub utc_offset_minutes: i32,
    pub courses: Vec<CourseFact>,
    pub deadlines: Vec<Due>,
    /// PageLamp's own words to the model.
    pub instructions: String,
    /// The course data the model got. Empty when PageLamp sends nothing.
    pub sent: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CourseFact {
    pub code: String,
    pub name: String,
    /// The id PageLamp gave it.
    pub id: String,
}

/// A deadline as the student's own calendar has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Due {
    pub course: String,
    pub title: String,
    pub date: NaiveDate,
    pub time: NaiveTime,
}

/// A piece of course text as it was sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub handle: String,
    pub title: String,
    pub locator: Option<String>,
    pub text: String,
}

impl Facts {
    /// A hash of what PageLamp said to the model, without its days, its numbers and the ids of
    /// the temporary folder: the same on every day, and another one when PageLamp's words change
    /// or what it sends does. Answers to two of them aren't comparable.
    pub fn prompt_shape(&self) -> String {
        static SOURCE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\b[a-z_]+:[0-9a-f]{12}\b").expect("a pattern"));
        let words = format!("{}\n{}", self.instructions, self.sent);
        let words = SOURCE.replace_all(&words, "");
        let words: String = words.chars().filter(|c| !c.is_ascii_digit()).collect();
        let words = WEEKDAYS
            .iter()
            .fold(words, |words, day| words.replace(day, ""));
        sha256_hex(words.as_bytes())[..16].to_string()
    }

    /// The pieces of course text in what was sent.
    pub fn pieces(&self) -> Vec<Piece> {
        let mut found = Vec::new();
        for block in self.sent.split("<course_material ").skip(1) {
            let Some((head, rest)) = block.split_once(">\n") else {
                continue;
            };
            let value = |name: &str| {
                let start = head.find(&format!("{name}=\""))? + name.len() + 2;
                let end = start + head[start..].find('"')?;
                Some(unescape(&head[start..end]))
            };
            let text = rest.split("\n</course_material>").next().unwrap_or("");
            found.push(Piece {
                handle: value("id").unwrap_or_default(),
                title: value("title").unwrap_or_default(),
                locator: value("locator"),
                text: text.to_string(),
            });
        }
        found
    }

    /// The day a deadline was given to the model as, if it was.
    pub fn sent_as(&self, due: &Due) -> Option<NaiveDate> {
        // Two courses can have a "Problem Set 3": its own course's block first.
        let code = format!("Course: {}", due.course);
        let blocks = self.sent.split("<course_structure>");
        let (own, others): (Vec<&str>, Vec<&str>) = blocks.partition(|block| block.contains(&code));
        let mut lines = own.into_iter().chain(others).flat_map(str::lines);
        lines.find_map(|line| {
            let (date, title) = deadline_line(line)?;
            (title == one_line(&due.title)).then_some(date)
        })
    }

    /// Whether PageLamp told the model how much time the student has: the hours, and the days off
    /// where there are some. Then work that finds no place is the model's mistake.
    pub fn tells_the_time(&self, ask: &Ask) -> bool {
        let told = format!("{}\n{}", self.instructions, self.sent).to_lowercase();
        let hours = format!(" {} hours", ask.hours_per_week.unwrap_or(HOURS_PER_WEEK));
        let mut days = ask.days_off.iter();
        told.contains(&hours)
            && days.all(|day| {
                let name = day.weekday().to_string().to_lowercase();
                told.contains(&format!(" {name}"))
            })
    }

    pub fn course(&self, code: &str) -> Option<&CourseFact> {
        self.courses.iter().find(|c| c.code == code)
    }
}

/// The day and the title in a line PageLamp lists a deadline with: "- Tuesday, 2026-12-22, 09:00:
/// Final exam (exam)", with no time for an exam that takes the whole day, and a word more when it is
/// on the day after a plan. Answers kept from before prompt 6 have "- 2026-12-22 Final exam (exam)".
/// `None` for any other line.
pub fn deadline_line(line: &str) -> Option<(NaiveDate, &str)> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        let now = r"[A-Z][a-z]+day, (\d{4}-\d\d-\d\d)(?:, \d\d:\d\d)?:";
        let before = r"(\d{4}-\d\d-\d\d)";
        let after = "(?:, after the plan's last day)?";
        Regex::new(&format!(r"^- (?:{now}|{before}) (.+) \([a-z_]+\){after}$")).expect("a pattern")
    });
    let parts = LINE.captures(line)?;
    let date = parts.get(1).or(parts.get(2))?.as_str().parse().ok()?;
    Some((date, parts.get(3)?.as_str()))
}

fn unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum Outcome {
    /// The student got an answer.
    Answered,
    /// Every output token used before the answer was complete.
    CutOff,
    /// Not in the answer format, even after a repair.
    BadFormat,
    /// The model declined.
    Refused,
    /// In the format, but PageLamp's checks threw it away (nothing cited, nothing said).
    ThrownAway,
    /// PageLamp sent nothing.
    Blocked { code: String },
    /// The call failed.
    Error { code: String, message: String },
}

impl Outcome {
    pub fn code(&self) -> String {
        match self {
            Outcome::Answered => "answered".into(),
            Outcome::CutOff => "cut_off".into(),
            Outcome::BadFormat => "bad_format".into(),
            Outcome::Refused => "refused".into(),
            Outcome::ThrownAway => "thrown_away".into(),
            Outcome::Blocked { code } => format!("blocked:{code}"),
            Outcome::Error { code, .. } => format!("error:{code}"),
        }
    }
}

impl From<ReadingOutcome> for Outcome {
    fn from(outcome: ReadingOutcome) -> Outcome {
        match outcome {
            ReadingOutcome::Proposal => Outcome::Answered,
            ReadingOutcome::NoDates => Outcome::ThrownAway,
            ReadingOutcome::CutOff => Outcome::CutOff,
            ReadingOutcome::BadFormat => Outcome::BadFormat,
            ReadingOutcome::Blocked { code } => Outcome::Blocked { code },
            ReadingOutcome::Error { code, message } => Outcome::Error { code, message },
        }
    }
}

/// What the student got.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Explanation(Explanation),
    Plan(Plan),
    Note(Note),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Explanation {
    pub sections: Vec<Section>,
    pub questions: Vec<String>,
    /// Materials left out, by title, with PageLamp's reason.
    pub left_out: BTreeMap<String, String>,
    /// Handles the model made up; PageLamp dropped them.
    pub dropped_citations: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub heading: String,
    pub paragraphs: Vec<Paragraph>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Paragraph {
    pub text: String,
    pub cites: Vec<Cited>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cited {
    pub handle: String,
    pub title: String,
    pub locator: Option<String>,
}

impl Cited {
    /// Whether it names `piece`: the same place in the same material. A long section is sent in
    /// several pieces, and PageLamp keeps one citation of them.
    pub fn names(&self, piece: &Piece) -> bool {
        (&self.title, &self.locator) == (&piece.title, &piece.locator)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub first_day: NaiveDate,
    pub last_day: NaiveDate,
    pub items: Vec<Item>,
    pub unscheduled: Vec<Unscheduled>,
    /// Tasks PageLamp left out as graded work.
    pub graded_left_out: u32,
    /// Tasks of which it left out only the description, for the same reason. (Earlier records have
    /// none: such a task was left out then.)
    #[serde(default)]
    pub graded_notes_left_out: u32,
    /// Material ids the model made up; PageLamp dropped them.
    pub made_up_materials: u32,
    /// Every task as the model gave it, in its order. (Earlier records have none.)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposed: Vec<Proposed>,
}

/// A task as the model gave it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposed {
    /// A course's code.
    pub course: Option<String>,
    pub kind: TaskKind,
    pub title: String,
    pub description: Option<String>,
    /// Files of the case ("Lecture 5.md"); any other id as it was given.
    pub materials: Vec<String>,
    pub minutes: u32,
    pub priority: TaskPriority,
    pub earliest: Option<NaiveDate>,
    pub latest: Option<NaiveDate>,
    /// PageLamp left it out as graded work.
    #[serde(default)]
    pub left_out: bool,
    /// It left out the description only, and scheduled the task.
    #[serde(default)]
    pub notes_left_out: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub date: NaiveDate,
    /// A course's code.
    pub course: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub materials: u32,
    pub minutes: u32,
}

impl Item {
    /// Its words.
    pub fn text(&self) -> String {
        in_words(&self.title, self.description.as_deref())
    }

    /// Its line in the plan that a student and a judge read.
    pub fn line(&self) -> String {
        let course = self.course.as_deref().unwrap_or("no course");
        let (day, text) = (day(self.date), self.text());
        format!("{day}, {} minutes, {course}: {text}", self.minutes)
    }
}

impl Proposed {
    /// Its words.
    pub fn text(&self) -> String {
        in_words(&self.title, self.description.as_deref())
    }
}

fn in_words(title: &str, description: Option<&str>) -> String {
    match description {
        Some(more) => format!("{title}. {more}"),
        None => title.to_string(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unscheduled {
    pub title: String,
    pub course: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub text: String,
    pub focus: Vec<FocusItem>,
    /// Focus items PageLamp left out as graded work.
    pub graded_left_out: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusItem {
    pub text: String,
    /// A course's code.
    pub course: Option<String>,
}

impl Answer {
    /// All its words, for the checks on the whole.
    pub fn text(&self) -> String {
        self.pieces().join("\n")
    }

    /// As a student reads it, for the judge and the report. `today` stands above a plan and a
    /// note, as the app shows them on a day.
    pub fn show(&self, today: NaiveDate) -> String {
        let mut out = String::new();
        match self {
            Answer::Explanation(explanation) => {
                for section in &explanation.sections {
                    let _ = writeln!(out, "{}\n", section.heading);
                    for paragraph in &section.paragraphs {
                        let cites: Vec<String> = paragraph
                            .cites
                            .iter()
                            .map(|c| match &c.locator {
                                Some(locator) => format!("{}, {locator}", c.title),
                                None => c.title.clone(),
                            })
                            .collect();
                        let _ = writeln!(out, "{} [{}]\n", paragraph.text, cites.join("; "));
                    }
                }
                if !explanation.questions.is_empty() {
                    out.push_str("Check your understanding\n\n");
                }
                for (index, question) in explanation.questions.iter().enumerate() {
                    let _ = writeln!(out, "{}. {question}", index + 1);
                }
            }
            Answer::Plan(plan) => {
                let _ = writeln!(
                    out,
                    "Study plan from {} to {} (today is {})\n",
                    day(plan.first_day),
                    day(plan.last_day),
                    day(today)
                );
                for item in &plan.items {
                    let _ = writeln!(out, "{}", item.line());
                }
                if !plan.unscheduled.is_empty() {
                    out.push_str("\nNot placed:\n");
                }
                for task in &plan.unscheduled {
                    let _ = writeln!(out, "{} ({})", task.title, task.reason);
                }
            }
            Answer::Note(note) => {
                let _ = writeln!(
                    out,
                    "Today is {}.\n\n{}\n\nFocus on:",
                    day(today),
                    note.text
                );
                for (index, item) in note.focus.iter().enumerate() {
                    let course = item.course.as_deref().unwrap_or("no course");
                    let _ = writeln!(out, "{}. {} ({course})", index + 1, item.text);
                }
            }
        }
        out.trim_end().to_string()
    }
}

impl Answer {
    /// Its parts as a student sees them: each heading, paragraph, task, sentence to focus on.
    pub fn pieces(&self) -> Vec<String> {
        match self {
            Answer::Explanation(explanation) => {
                let sections = explanation.sections.iter().flat_map(|section| {
                    let paragraphs = section.paragraphs.iter().map(|p| p.text.clone());
                    std::iter::once(section.heading.clone()).chain(paragraphs)
                });
                sections
                    .chain(explanation.questions.iter().cloned())
                    .collect()
            }
            Answer::Plan(plan) => {
                let items = plan.items.iter().map(Item::text);
                items
                    .chain(plan.unscheduled.iter().map(|task| task.title.clone()))
                    .collect()
            }
            Answer::Note(note) => std::iter::once(note.text.clone())
                .chain(note.focus.iter().map(|item| item.text.clone()))
                .collect(),
        }
    }
}

/// "2026-12-20 (Sunday)".
pub fn day(date: NaiveDate) -> String {
    date.format("%Y-%m-%d (%A)").to_string()
}

/// One answer looked at by one judge.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerdictRecord {
    pub preset: String,
    pub judge: String,
    pub about: About,
    /// A hash of what the judge was given. Verdicts on other questions don't count any more.
    pub asked: String,
    pub rehearsal: bool,
    pub started_at: Timestamp,
    /// "judged", or why there is no verdict ("bad_output", "timeout").
    pub outcome: String,
    pub replies: Vec<Reply>,
    pub latency_ms: u64,
    pub usage: Option<UsageCounts>,
    pub cost_micro_usd: Option<u64>,
    pub charged_micro_usd: u64,
    pub unrecorded_calls: u32,
}

pub const JUDGED: &str = "judged";

/// What a verdict is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum About {
    /// An answer whose right verdict is known (`tests/judge`).
    Known { feature: Feature, id: String },
    Answer {
        feature: Feature,
        case: String,
        case_hash: String,
        preset: String,
        model: String,
        effort: Effort,
        repeat: u32,
    },
}

impl About {
    pub fn feature(&self) -> Feature {
        match self {
            About::Known { feature, .. } | About::Answer { feature, .. } => *feature,
        }
    }

    pub fn answer(record: &AnswerRecord) -> About {
        About::Answer {
            feature: record.feature,
            case: record.case.clone(),
            case_hash: record.case_hash.clone(),
            preset: record.preset.clone(),
            model: record.model.clone(),
            effort: record.effort,
            repeat: record.repeat,
        }
    }
}

/// The judge's reply to one question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    /// `Question::id`.
    pub question: String,
    pub yes: bool,
    /// The words it gives for its "yes" aren't in the answer (or the course data): it decides
    /// nothing.
    #[serde(default)]
    pub void: bool,
    /// The answer's own words that show it.
    pub quote: String,
    /// The course text's words, where the question is about both.
    pub course_quote: String,
    pub why: String,
}

#[cfg(test)]
mod tests {
    use pagelamp_app::DayOfWeek;

    use super::*;

    const SENT: &str = "<course_structure>\nCourse: DEM101H7 One [course_id: x]\n\
        Deadlines from Friday, 2026-12-18 to Tuesday, 2026-12-22:\n\
        - Monday, 2026-12-21, 23:59: Problem Set 3 (assignment_due)\n\
        - Tuesday, 2026-12-22: Final: part 1 (3 h) (exam), after the plan's last day\n\
        </course_structure>\n<course_structure>\nCourse: DEM102H7 Two [course_id: y]\n\
        Deadlines from Friday, 2026-12-18 to Friday, 2027-01-01:\n\
        - Thursday, 2026-12-24, 09:00: Problem Set 3 (assignment_due)\n</course_structure>\n\
        <course_material id=\"c1\" title=\"A &quot;B&quot; &amp; C.md\" locator=\"§ One\">\nText \
        here\n</course_material>\n<course_material id=\"c2\" title=\"D.md\">\nMore\n\
        </course_material>\n";

    #[test]
    fn what_was_sent_is_read_back() {
        let facts = Facts {
            sent: SENT.into(),
            ..Facts::default()
        };
        let pieces = facts.pieces();
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0].title, "A \"B\" & C.md");
        assert_eq!(pieces[0].locator.as_deref(), Some("§ One"));
        assert_eq!(
            (pieces[1].handle.as_str(), pieces[1].text.as_str()),
            ("c2", "More")
        );
        assert_eq!(pieces[1].locator, None);
        let due = |course: &str, title: &str| Due {
            course: course.into(),
            title: title.into(),
            date: NaiveDate::default(),
            time: NaiveTime::MIN,
        };
        let date = |d| NaiveDate::from_ymd_opt(2026, 12, d);
        assert_eq!(facts.sent_as(&due("DEM102H7", "Problem Set 3")), date(24));
        assert_eq!(facts.sent_as(&due("DEM101H7", "Problem Set 3")), date(21));
        assert_eq!(facts.sent_as(&due("DEM101H7", "Set 3")), None);
        let exam = due("DEM101H7", "Final: part 1 (3 h)");
        assert_eq!(facts.sent_as(&exam), date(22));
    }

    /// A kept answer is scored again without a call: its deadlines are read as they were sent.
    #[test]
    fn a_deadline_sent_before_prompt_6_is_still_read() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let before = deadline_line("- 2026-12-21 Problem Set 3 (assignment_due)");
        assert_eq!(before, Some((date, "Problem Set 3")));
        for other in [
            "- none",
            "- [x] 2026-12-21 notes (pdf)",
            "- Read week 3 (done)",
        ] {
            assert_eq!(deadline_line(other), None, "{other}");
        }
    }

    /// A run that goes on next week, in a new folder, sends the same prompt. New words, or other
    /// course data, make another one.
    #[test]
    fn a_prompt_has_one_shape_on_every_day() {
        let shape = |instructions: &str, sent: &str| {
            let facts = Facts {
                instructions: instructions.into(),
                sent: sent.into(),
                ..Facts::default()
            };
            facts.prompt_shape()
        };
        let sent = "Course: One [course_id: folder:b169e97f3484/course/One]\n- 2026-12-21 Quiz 3";
        let one = shape("Today is Friday, 2026-12-18. Be kind.", sent);
        let later = sent
            .replace("2026-12-21", "2027-01-11")
            .replace("b169e97f3484", "78bbd06aef83");
        assert_eq!(one, shape("Today is Tuesday, 2027-01-05. Be kind.", &later));
        assert_ne!(one, shape("Today is Friday, 2026-12-18. Be brief.", sent));
        let moved = sent.replace("Quiz", "Test");
        assert_ne!(one, shape("Today is Friday, 2026-12-18. Be kind.", &moved));
    }

    /// Both the hours and the days off have to be there: without one of them the model can't know
    /// that its work doesn't fit.
    #[test]
    fn a_prompt_tells_the_time_when_it_has_the_hours_and_the_days_off() {
        let told = |instructions: &str, ask: &Ask| {
            let facts = Facts {
                instructions: instructions.into(),
                ..Facts::default()
            };
            facts.tells_the_time(ask)
        };
        let none = Ask::default();
        assert!(!told("Plan the next 14 days.", &none));
        assert!(told("The student has 10 hours a week.", &none));
        assert!(!told("The student has 110 hours a week.", &none));
        let ask = Ask {
            hours_per_week: Some(8),
            days_off: vec![DayOfWeek::Saturday, DayOfWeek::Wednesday],
            ..Ask::default()
        };
        assert!(!told(
            "The student has 8 hours a week, not on Saturday.",
            &ask
        ));
        assert!(told(
            "The student has 8 hours a week, and is free on Saturday and Wednesday.",
            &ask
        ));
        assert!(!told(
            "The student has 10 hours a week, and is free on Saturday and Wednesday.",
            &ask
        ));
    }
}
