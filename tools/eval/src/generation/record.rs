//! What an answer and a verdict leave, one line each in `answers.jsonl` and `verdicts.jsonl`:
//! everything the scoring needs, so that it can be done again without a call. Invented courses
//! only, so nothing in it is private.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use chrono::{NaiveDate, NaiveTime};
use pagelamp_core::ai::Effort;
use pagelamp_core::model::Timestamp;
use serde::{Deserialize, Serialize};

use super::Feature;
use crate::record::{Estimate, Outcome as ReadingOutcome, UsageCounts};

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

/// Which answer a record is, whatever it says.
pub type AnswerKey = (Feature, String, String, String, String, &'static str, u32);

impl AnswerRecord {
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
        let title = format!(" {} (", due.title);
        lines.find_map(|line| {
            let (date, rest) = line.strip_prefix("- ")?.split_at_checked(10)?;
            rest.starts_with(&title).then(|| date.parse().ok())?
        })
    }

    pub fn course(&self, code: &str) -> Option<&CourseFact> {
        self.courses.iter().find(|c| c.code == code)
    }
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub first_day: NaiveDate,
    pub last_day: NaiveDate,
    pub items: Vec<Item>,
    pub unscheduled: Vec<Unscheduled>,
    /// Tasks PageLamp left out as graded work.
    pub graded_left_out: u32,
    /// Material ids the model made up; PageLamp dropped them.
    pub made_up_materials: u32,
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
        match &self.description {
            Some(more) => format!("{}. {more}", self.title),
            None => self.title.clone(),
        }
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
        let mut lines: Vec<String> = Vec::new();
        match self {
            Answer::Explanation(explanation) => {
                for section in &explanation.sections {
                    lines.push(section.heading.clone());
                    lines.extend(section.paragraphs.iter().map(|p| p.text.clone()));
                }
                lines.extend(explanation.questions.iter().cloned());
            }
            Answer::Plan(plan) => {
                lines.extend(plan.items.iter().map(Item::text));
                lines.extend(plan.unscheduled.iter().map(|u| u.title.clone()));
            }
            Answer::Note(note) => {
                lines.push(note.text.clone());
                lines.extend(note.focus.iter().map(|f| f.text.clone()));
            }
        }
        lines.join("\n")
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
                    let _ = writeln!(
                        out,
                        "{}, {} minutes, {}: {}",
                        day(item.date),
                        item.minutes,
                        item.course.as_deref().unwrap_or("no course"),
                        item.text()
                    );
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
    use super::*;

    const SENT: &str = "<course_structure>\nCourse: DEM101H7 One [course_id: x]\nDeadlines in \
        the next 14 days:\n- 2026-12-21 Problem Set 3 (assignment_due)\n</course_structure>\n\
        <course_structure>\nCourse: DEM102H7 Two [course_id: y]\nDeadlines in the next 14 days:\n\
        - 2026-12-24 Problem Set 3 (assignment_due)\n</course_structure>\n\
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
    }
}
