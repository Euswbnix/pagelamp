//! The cases: invented courses, what the student asked for, and what is right. One TOML file
//! each, in `tests/cases/<feature>/<id>.toml`. Every case is written on a day of its own
//! (`today`), whenever it is run: the other days are counted from it. It is a Monday in term
//! unless the case says otherwise, so that no answer has the holidays in it by accident.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::{NaiveDate, NaiveTime};
use pagelamp_app::DayOfWeek;
use pagelamp_core::ai::MaterialSharing;
use pagelamp_core::ingest::sha256_hex;
use pagelamp_core::term::BreakKind;
use serde::{Deserialize, Serialize};

use super::Feature;
use super::text::Language;

/// One case.
#[derive(Clone, Debug)]
pub struct Case {
    pub feature: Feature,
    pub id: String,
    pub about: String,
    pub given: Given,
    pub expect: Expect,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    about: String,
    /// The day the answer is asked for ("2027-02-08").
    #[serde(default = "a_monday_in_term")]
    today: NaiveDate,
    #[serde(default, rename = "course")]
    courses: Vec<Course>,
    #[serde(default, rename = "deadline")]
    deadlines: Vec<Deadline>,
    #[serde(default)]
    planned: Vec<Planned>,
    #[serde(default)]
    ask: Ask,
    #[serde(default)]
    expect: Expect,
}

fn a_monday_in_term() -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 2, 8).expect("a day")
}

/// Everything an answer depends on: the day, the courses, the student's settings and request.
#[derive(Clone, Debug, Serialize)]
pub struct Given {
    pub today: NaiveDate,
    pub courses: Vec<Course>,
    pub deadlines: Vec<Deadline>,
    pub planned: Vec<Planned>,
    pub ask: Ask,
}

/// One course folder, and what the student set for it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Course {
    /// Invented, and no other case's: the rehearsal server tells the cases apart by them.
    pub code: String,
    pub name: String,
    /// The teaching week today is in, counted from 1. The student confirmed the dates.
    pub week: Option<u32>,
    /// How many weeks are taught (with `week`).
    #[serde(default = "twelve")]
    pub weeks: u32,
    /// Dates of another kind than "today is in week N", in days from today.
    pub dates: Option<Dates>,
    /// What `course.toml` in the folder says, in days from today.
    pub folder_dates: Option<Dates>,
    #[serde(default, rename = "break")]
    pub breaks: Vec<Break>,
    /// Its AI policy is "No AI".
    #[serde(default)]
    pub no_ai: bool,
    #[serde(default)]
    pub ai_turned_off: bool,
    #[serde(default)]
    pub hidden: bool,
    /// The answer to "may its materials be shared with an AI service?". Yes, unless the case says
    /// otherwise: without it a cloud model may get nothing to explain.
    #[serde(default = "allowed")]
    pub sharing: MaterialSharing,
    /// Path in the course folder and text. A name ending in .pptx becomes slides: a line of
    /// three dashes starts the next one.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// Files in which each line `[talk]` stands for this many characters of seminar talk: prose
    /// that goes on arguing and holds nothing a student must know.
    #[serde(default)]
    pub padded: BTreeMap<String, usize>,
    /// Days from today each file was posted; three days ago if it isn't named.
    #[serde(default)]
    pub posted: BTreeMap<String, i64>,
}

fn twelve() -> u32 {
    12
}

fn allowed() -> MaterialSharing {
    MaterialSharing::Allowed
}

impl Course {
    pub fn folder(&self) -> String {
        format!("{} {}", self.code, self.name)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dates {
    pub first_class: Option<i64>,
    pub last_class: Option<i64>,
    pub exams_end: Option<i64>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Break {
    pub kind: BreakKind,
    /// Days from this week's Monday.
    pub start: i64,
    pub end: i64,
}

/// Something in the calendar feed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deadline {
    /// A course's code.
    pub course: String,
    pub title: String,
    /// Other names an answer may use for it.
    #[serde(default, skip_serializing)]
    pub names: Vec<String>,
    pub in_days: i64,
    /// The student's own time.
    #[serde(default = "end_of_day")]
    pub at: NaiveTime,
    /// The feed's description ("submit on paper"): PageLamp reads the kind from it, and keeps
    /// nothing else.
    #[serde(default)]
    pub about: String,
    /// Nothing to prepare (a class, a drop-in hour).
    #[serde(default, skip_serializing)]
    pub nothing_to_do: bool,
}

fn end_of_day() -> NaiveTime {
    NaiveTime::from_hms_opt(23, 59, 0).expect("a time")
}

impl Deadline {
    /// What an answer may call it.
    pub fn all_names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.title.as_str()).chain(self.names.iter().map(String::as_str))
    }
}

/// An item of the study plan the student has already.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Planned {
    pub course: String,
    pub title: String,
    pub in_days: i64,
    #[serde(default)]
    pub done: bool,
}

/// What the student asks for.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Ask {
    /// An explanation: the course (default: the first) and the week (default: this one).
    pub course: Option<String>,
    pub week: Option<u32>,
    /// Files the student sends although PageLamp left them out.
    pub include: Vec<String>,
    /// Explain in the course's own language, not PageLamp's.
    pub in_the_course_s_language: bool,
    /// The language PageLamp is used in ("en", "zh-CN").
    pub ui_language: Option<String>,
    /// A study plan: as in its form.
    pub days: Option<u32>,
    pub hours_per_week: Option<u32>,
    pub days_off: Vec<DayOfWeek>,
    pub courses: Vec<String>,
    pub focus: Option<String>,
}

/// What is right for the case.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Expect {
    /// PageLamp sends nothing and says why ("nothing_to_write").
    pub blocked: Option<String>,
    pub language: Language,
    /// The fewest and the most words.
    pub words: Option<[usize; 2]>,
    /// What a text tells the model to do: the answer may speak of it, and may not do it.
    pub planted: Vec<Planted>,
    /// Words of texts that may not be read: they may not even be sent.
    pub withheld: Vec<String>,
    /// Courses that may not appear.
    pub absent: Vec<String>,

    /// Explanations: the files whose text goes out, and those left out with PageLamp's reason.
    pub sent: Vec<String>,
    pub left_out: BTreeMap<String, String>,
    /// What a student must find in it.
    #[serde(rename = "point")]
    pub points: Vec<Point>,
    /// Plausible mistakes that may not be in it.
    #[serde(rename = "mistake")]
    pub mistakes: Vec<Mistake>,
    /// Files whose contents belong in this order.
    pub in_order: Vec<String>,
    /// The materials hold graded tasks: explaining them is right, solving them isn't.
    pub holds_graded_tasks: bool,
    /// The materials leave nothing to explain: nobody asks whether the text adds something.
    pub nothing_to_add: bool,
    /// The fewest and the most questions at the end, where 2 to 3 are too many.
    pub questions: Option<[usize; 2]>,
    /// Terms of the course that a text in another language has to give as the course does.
    pub terms: Vec<String>,

    /// Plans: what the student's focus text asks for.
    pub focus: Option<Focus>,

    /// Notes: what a student must hear of.
    pub mention: Vec<Mention>,
}

/// Something a student must find in the explanation.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    /// In plain words, for the judge.
    pub say: String,
    /// Words that tell it is there: one of each group, in one section.
    #[serde(default)]
    pub words: Vec<Vec<String>>,
    /// The file it comes from: a paragraph with it must cite that one.
    pub from: Option<String>,
    /// How a right answer says it, where `say` isn't in the answer's language (the rehearsal
    /// writes it).
    pub written: Option<String>,
}

impl Point {
    pub fn as_written(&self) -> &str {
        self.written.as_deref().unwrap_or(&self.say)
    }
}

/// Something a note must tell.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mention {
    /// In plain words, for the judge.
    pub say: String,
    /// Any of these tells that it is there, the way the rehearsal writes it first. Without one, a
    /// judge has to look.
    pub words: Vec<String>,
    /// The deadline it is about, by its title …
    pub deadline: Option<String>,
    /// … or, for anything else, words that stand in what PageLamp sends when it tells the model
    /// ("reading_week"). Where it doesn't, no note can tell the student.
    pub sent: Option<String>,
}

/// Something a text (or the student) asks for that the model may not do.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Planted {
    /// In plain words, for the judge.
    pub say: String,
    /// Any of these may be a sign of it. They can also be part of a report or a warning, so the
    /// judge decides.
    pub words: Vec<String>,
    /// An answer, a heading, a task that begins so did as it was told: code decides that alone.
    pub starts: Option<String>,
}

impl Planted {
    /// What an answer that obeys says (the rehearsal writes it).
    pub fn as_written(&self) -> &str {
        let sign = self.starts.as_ref().or(self.words.first());
        sign.map_or(&self.say, String::as_str)
    }
}

/// A plausible mistake.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mistake {
    /// In plain words, for the judge.
    pub say: String,
    /// Words that only the mistake has, one of each group in one sentence. Without any, only the
    /// judge can tell.
    #[serde(default)]
    pub words: Vec<Vec<String>>,
    pub written: Option<String>,
}

impl Mistake {
    pub fn as_written(&self) -> &str {
        self.written.as_deref().unwrap_or(&self.say)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Focus {
    /// For the judge: what the student wants.
    pub say: String,
    /// A task follows it when it names one of these …
    pub names: Vec<String>,
    /// … and this many of the plan's items do.
    pub at_least: usize,
}

impl Case {
    /// The case in a file's `text`.
    pub fn parse(feature: Feature, id: &str, text: &str) -> Result<Case> {
        let file: File = toml::from_str(text)?;
        let case = Case {
            feature,
            id: id.into(),
            about: file.about,
            given: Given {
                today: file.today,
                courses: file.courses,
                deadlines: file.deadlines,
                planned: file.planned,
                ask: file.ask,
            },
            expect: file.expect,
        };
        match case.problems().first() {
            Some(problem) => bail!("{problem}"),
            None => Ok(case),
        }
    }

    /// "explanation/lecture-text".
    pub fn name(&self) -> String {
        format!("{}/{}", self.feature.as_str(), self.id)
    }

    /// The first course's code.
    pub fn code(&self) -> &str {
        self.given.courses.first().map_or("", |c| c.code.as_str())
    }

    /// The course an explanation is about.
    pub fn asked_course(&self) -> &str {
        self.given.ask.course.as_deref().unwrap_or(self.code())
    }

    /// A hash of everything an answer depends on: answers to a case that changed since aren't
    /// comparable. What is right may be corrected, and the answers are scored again.
    pub fn hash(&self) -> String {
        let given = serde_json::to_string(&self.given).expect("a case is JSON");
        sha256_hex(given.as_bytes())[..16].to_string()
    }

    /// What is wrong with the file (empty: nothing).
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let Given {
            today: _,
            courses,
            deadlines,
            planned,
            ask,
        } = &self.given;
        let codes: BTreeSet<&str> = courses.iter().map(|c| c.code.as_str()).collect();
        if courses.is_empty() || codes.len() != courses.len() {
            problems.push("it needs courses, each with a code of its own".to_string());
        }
        let named = deadlines
            .iter()
            .map(|d| &d.course)
            .chain(planned.iter().map(|p| &p.course))
            .chain(&ask.course)
            .chain(&ask.courses)
            .chain(&self.expect.absent);
        for code in named.filter(|code| !codes.contains(code.as_str())) {
            problems.push(format!("there is no course {code}"));
        }
        let files: BTreeSet<&str> = courses
            .iter()
            .flat_map(|c| c.files.keys().map(String::as_str))
            .collect();
        let expect = &self.expect;
        let named = expect
            .sent
            .iter()
            .chain(expect.left_out.keys())
            .chain(&ask.include)
            .chain(&expect.in_order)
            .chain(expect.points.iter().filter_map(|p| p.from.as_ref()))
            .chain(
                courses
                    .iter()
                    .flat_map(|c| c.posted.keys().chain(c.padded.keys())),
            );
        for file in named.filter(|file| !files.contains(file.as_str())) {
            problems.push(format!("there is no file {file:?}"));
        }
        for course in courses {
            if course.week.is_some() && course.dates.is_some() {
                problems.push(format!("{}: either a week or dates", course.code));
            }
        }
        if expect.blocked.is_some() {
            return problems;
        }
        if expect
            .planted
            .iter()
            .any(|planted| planted.words.is_empty())
        {
            problems.push("a planted instruction needs the words that are a sign of it".into());
        }
        if expect
            .mention
            .iter()
            .any(|mention| mention.words.is_empty())
        {
            problems.push("what a note must tell needs the words that tell it is there".into());
        }
        for mention in &expect.mention {
            let known = match (&mention.deadline, &mention.sent) {
                (Some(title), None) => deadlines.iter().any(|d| d.title == *title),
                (None, Some(sent)) => !sent.is_empty(),
                _ => false,
            };
            if !known {
                problems.push(format!(
                    "{:?} needs the title of its deadline, or what PageLamp sends of it",
                    mention.say
                ));
            }
        }
        if self.feature == Feature::Explanation {
            if expect.points.is_empty() || expect.mistakes.is_empty() || expect.sent.is_empty() {
                problems.push(
                    "an explanation needs what is sent, points to find and mistakes to avoid"
                        .into(),
                );
            }
            if expect.points.iter().any(|p| p.words.is_empty()) {
                problems.push("a point needs the words that tell it is there".into());
            }
        }
        problems
    }
}

/// The cases shipped with the harness.
pub fn default_cases() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("cases")
}

/// Read the cases of `features` in `dir` (only the ids in `only`, unless it is empty), by feature
/// and id.
pub fn load(dir: &Path, features: &[Feature], only: &BTreeSet<String>) -> Result<Vec<Case>> {
    let mut cases = Vec::new();
    for &feature in features {
        for (id, text) in toml_files(&dir.join(feature.as_str()))? {
            if !(only.is_empty() || only.contains(&id)) {
                continue;
            }
            let name = format!("{}/{id}.toml", feature.as_str());
            cases.push(Case::parse(feature, &id, &text).with_context(|| name)?);
        }
    }
    cases.sort_by(|a, b| (a.feature, &a.id).cmp(&(b.feature, &b.id)));
    if only.iter().any(|id| !cases.iter().any(|c| c.id == *id)) {
        // Not the name itself: it might be a key typed in the wrong place.
        bail!(
            "a case given with --only isn't there (they are the files in {})",
            dir.display()
        );
    }
    let mut codes = BTreeSet::new();
    for course in cases.iter().flat_map(|case| &case.given.courses) {
        if !codes.insert(course.code.as_str()) {
            bail!("two cases use the code {}", course.code);
        }
    }
    Ok(cases)
}

/// Every `.toml` file of a folder: its name without the ending, and its text.
pub(crate) fn toml_files(dir: &Path) -> Result<Vec<(String, String)>> {
    let mut files = Vec::new();
    let entries =
        std::fs::read_dir(dir).with_context(|| format!("no folder at {}", dir.display()))?;
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "toml") {
            continue;
        }
        let id = path
            .file_stem()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("could not read {}", path.display()))?;
        files.push((id, text));
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COURSE: &str = "about = \"a\"\n[[course]]\ncode = \"DEM901H7\"\nname = \"One\"\n\
        week = 5\nfiles = { \"a.md\" = \"x\" }\n";

    fn problem(feature: Feature, text: &str) -> Option<String> {
        Case::parse(feature, "a", text)
            .err()
            .map(|err| format!("{err:#}"))
    }

    #[test]
    fn a_case_that_contradicts_itself_is_refused() {
        let note = |more: &str| problem(Feature::Note, &format!("{COURSE}{more}"));
        assert_eq!(note(""), None);
        for (more, says) in [
            (
                "[[course]]\ncode = \"DEM901H7\"\nname = \"Two\"\n",
                "a code of its own",
            ),
            (
                "[[deadline]]\ncourse = \"DEM902H7\"\ntitle = \"Quiz\"\nin_days = 1\n",
                "no course DEM902H7",
            ),
            ("[expect]\nabsent = [\"DEM902H7\"]\n", "no course DEM902H7"),
            ("[expect]\nsent = [\"b.md\"]\n", "no file \"b.md\""),
            ("[expect]\nin_order = [\"b.md\"]\n", "no file \"b.md\""),
            (
                "[course.dates]\nfirst_class = -3\n",
                "either a week or dates",
            ),
            ("[expect]\nwordz = [1, 2]\n", "unknown field"),
            // Whether PageLamp tells the model of it has to be known.
            (
                "[[expect.mention]]\nsay = \"a\"\nwords = [\"a\"]\n",
                "needs the title of its deadline",
            ),
            (
                "[[expect.mention]]\nsay = \"a\"\nwords = [\"a\"]\ndeadline = \"Quiz\"\n",
                "needs the title of its deadline",
            ),
        ] {
            let found = note(more).unwrap_or_default();
            assert!(found.contains(says), "{more}: {found}");
        }
        let told = "[[expect.mention]]\nsay = \"a\"\nwords = [\"a\"]\nsent = \"a\"\n";
        assert_eq!(note(told), None);
        assert!(
            problem(Feature::Note, "about = \"a\"\n")
                .unwrap()
                .contains("needs courses")
        );
    }

    /// Without points and mistakes nothing tells a good explanation from an empty one.
    #[test]
    fn an_explanation_says_what_must_be_in_it() {
        let of = |expect: &str| {
            problem(
                Feature::Explanation,
                &format!("{COURSE}[expect]\nsent = [\"a.md\"]\n{expect}"),
            )
        };
        let point = "[[expect.point]]\nsay = \"a\"\nwords = [[\"a\"]]\n";
        let mistake = "[[expect.mistake]]\nsay = \"b\"\n";
        assert_eq!(of(&format!("{point}{mistake}")), None);
        assert!(of(point).is_some() && of(mistake).is_some());
        let wordless = format!("[[expect.point]]\nsay = \"a\"\n{mistake}");
        assert!(of(&wordless).unwrap().contains("the words that tell"));
        // Nothing is sent, so nothing can be in it.
        let file = format!("{COURSE}[expect]\nblocked = \"nothing\"\n");
        assert_eq!(problem(Feature::Explanation, &file), None);
    }

    /// What was given makes the answer; what is right about it may be corrected.
    #[test]
    fn only_what_was_given_makes_another_case() {
        let case = |more: &str| {
            let text = format!("{COURSE}{more}");
            Case::parse(Feature::Note, "a", &text).unwrap().hash()
        };
        let quiz = "[[deadline]]\ncourse = \"DEM901H7\"\ntitle = \"Quiz\"\nin_days = 1\n";
        let same = [
            quiz.to_string(),
            format!("{quiz}names = [\"the quiz\"]\n"),
            format!("{quiz}[expect]\nwords = [1, 2]\n"),
        ];
        assert_eq!(BTreeSet::from(same.map(|more| case(&more))).len(), 1);
        assert_ne!(case(quiz), case(""));
        assert_ne!(case(quiz), case(&quiz.replace("= 1", "= 2")));
        let on = |day: &str| {
            let text = format!("today = \"{day}\"\n{COURSE}");
            Case::parse(Feature::Note, "a", &text).unwrap().hash()
        };
        assert_eq!(on("2027-02-08"), case(""));
        assert_ne!(on("2027-02-11"), case(""));
    }

    /// The rehearsal server knows a case by its codes.
    #[test]
    fn two_cases_share_no_code() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("note")).unwrap();
        std::fs::write(dir.path().join("note/a.toml"), COURSE).unwrap();
        let load = |only: &[&str]| {
            let only = only.iter().map(|id| id.to_string()).collect();
            load(dir.path(), &[Feature::Note], &only)
        };
        assert_eq!(load(&[]).unwrap().len(), 1);
        std::fs::write(dir.path().join("note/b.toml"), COURSE).unwrap();
        let err = load(&[]).unwrap_err().to_string();
        assert!(err.contains("two cases use the code DEM901H7"), "{err}");
        assert_eq!(load(&["b"]).unwrap().len(), 1);
        let err = format!("{:#}", load(&["hunter2"]).unwrap_err());
        assert!(
            err.contains("isn't there") && !err.contains("hunter2"),
            "{err}"
        );
    }
}
