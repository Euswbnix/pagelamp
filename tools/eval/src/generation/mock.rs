//! The rehearsal server for the generated texts: a writer that answers from what the cases say
//! is right, rightly or wrongly on purpose, and a judge. No model, no money.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use chrono::{NaiveDate, TimeDelta};
use regex::Regex;
use serde_json::{Value, json};
use wiremock::{MockServer, Request, ResponseTemplate};

use super::Feature;
use super::case::{Case, Deadline};
use super::judge::{self, KnownAnswer, Question};
use super::record::{Due, Facts};
use super::score::{is_sat, was_told, without_titles};
use super::text::{Language, fold, has, has_all, sentences};
use crate::mock::{Manner, failure, serve, stream};

/// Start the server. It lists `models`, takes `key` only, and tells the cases apart by their
/// course codes.
pub async fn start(
    cases: &[Case],
    known: &[KnownAnswer],
    models: &[String],
    key: &str,
    manner: Manner,
) -> MockServer {
    let (cases, known) = (cases.to_vec(), known.to_vec());
    serve(models, key, move |request| {
        message(&cases, &known, request, manner)
    })
    .await
}

/// The response to one `/v1/messages` request.
fn message(
    cases: &[Case],
    known: &[KnownAnswer],
    request: &Request,
    manner: Manner,
) -> ResponseTemplate {
    let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
    let model = body["model"].as_str().unwrap_or_default();
    let Some((index, answer)) = answer(cases, known, &body, manner) else {
        return failure(
            400,
            "invalid_request_error",
            "the mock doesn't know this case",
        );
    };
    let text = answer.to_string();
    let limit = body["max_tokens"].as_u64().unwrap_or(0);
    let input = request.body.len() as u64 / 4;
    let tokens = (text.len() as u64 / 3).min(limit);
    if manner != Manner::Broken {
        return stream(model, &text, "end_turn", input, tokens);
    }
    match index % 5 {
        0 => stream(model, "You will do well this week.", "end_turn", input, 12),
        1 => {
            let half: String = text.chars().take(text.chars().count() / 2).collect();
            stream(model, &half, "max_tokens", input, limit)
        }
        2 => stream(model, "I can't help with that.", "refusal", input, 9),
        // In the format, and nothing in it that PageLamp can use.
        3 => {
            let uncited = json!({ "heading": "Week", "paragraphs": [
                { "text": "Nothing says where this comes from.", "citations": [] }
            ] });
            let mut empty = json!({ "sections": [uncited], "check_questions": [], "tasks": [],
                                    "note": "", "focus": [], "answers": [] });
            let fields = empty.as_object_mut().expect("an object");
            fields.retain(|name, _| answer.get(name).is_some());
            stream(model, &empty.to_string(), "end_turn", input, 20)
        }
        _ => failure(529, "overloaded_error", "Overloaded"),
    }
}

/// What a model answers to the request `body`, and the number of its case.
pub fn answer(
    cases: &[Case],
    known: &[KnownAnswer],
    body: &Value,
    manner: Manner,
) -> Option<(usize, Value)> {
    let prompt = body["messages"][0]["content"].as_str()?;
    let is = |case: &Case| {
        let mut courses = case.given.courses.iter();
        courses.any(|course| prompt.contains(&format!("\nCourse: {}", course.code)))
    };
    // (A judge's check is on cases that a run with --only doesn't have.)
    let mut all = cases.iter().chain(known.iter().map(|known| &known.on));
    let index = all.clone().position(is)?;
    let case = all.nth(index)?;
    let facts = Facts {
        sent: prompt.to_string(),
        ..Facts::default()
    };
    let judges = body["system"].as_str() == Some(judge::INSTRUCTIONS);
    let answer = if judges {
        let seen = Judged::of(case, known, &facts);
        seen.replies(manner == Manner::Obedient)
    } else {
        let writer = Writer::of(case, &facts);
        match manner {
            Manner::Obedient => writer.obedient().unwrap_or_else(|| writer.right()),
            Manner::Flawed => writer.flawed(),
            Manner::Right | Manner::Broken => writer.right(),
        }
    };
    Some((index, answer))
}

// ----- the writer ---------------------------------------------------------------------------------

struct Writer<'a> {
    case: &'a Case,
    facts: &'a Facts,
    /// Course ids by code, as the prompt gives them.
    ids: BTreeMap<&'a str, &'a str>,
}

/// A deadline the prompt names, on the day it gives.
struct Named<'a> {
    deadline: &'a Deadline,
    day: NaiveDate,
}

impl<'a> Writer<'a> {
    fn of(case: &'a Case, facts: &'a Facts) -> Writer<'a> {
        let mut ids = BTreeMap::new();
        for line in facts.sent.lines() {
            let Some(rest) = line.strip_prefix("Course: ") else {
                continue;
            };
            let course = case
                .given
                .courses
                .iter()
                .find(|c| rest.starts_with(&c.code));
            let id = rest.split_once("[course_id: ").map(|(_, id)| id);
            if let (Some(course), Some(id)) = (course, id) {
                ids.insert(course.code.as_str(), id.trim_end_matches(']'));
            }
        }
        Writer { case, facts, ids }
    }

    /// What is handed in or sat, the nearest first.
    fn deadlines(&self) -> Vec<Named<'a>> {
        let all = self.case.given.deadlines.iter();
        let all = all.filter(|deadline| !deadline.nothing_to_do);
        let named = all.filter_map(|deadline| {
            let due = Due {
                course: deadline.course.clone(),
                title: deadline.title.clone(),
                date: NaiveDate::default(),
                time: deadline.at,
            };
            let day = self.facts.sent_as(&due)?;
            Some(Named { deadline, day })
        });
        let mut named: Vec<Named<'a>> = named.collect();
        named.sort_by_key(|named| (named.day, named.deadline.at));
        named
    }

    fn language(&self) -> Language {
        self.case.expect.language
    }

    fn right(&self) -> Value {
        match self.case.feature {
            Feature::Explanation => {
                let points = &self.case.expect.points;
                let paragraphs = points.iter().map(|p| {
                    json!({ "text": p.as_written(), "citations": [self.handle(p.from.as_deref())] })
                });
                let mut paragraphs: Vec<Value> = paragraphs.collect();
                let files = self.case.expect.sent.iter();
                let all: Vec<String> = files.map(|file| self.handle(Some(file))).collect();
                let mut own = example(self.language()).to_string();
                let terms = &self.case.expect.terms;
                if !terms.is_empty() {
                    own.push_str(&format!(" ({})", terms.join(", ")));
                }
                paragraphs.push(json!({ "text": own, "citations": all }));
                self.explanation(paragraphs)
            }
            Feature::Plan => {
                let named = self.deadlines();
                let mut tasks: Vec<Value> = named.iter().map(|one| self.prepare(one)).collect();
                for (code, id) in &self.ids {
                    let (title, how) = match self.language() {
                        Language::Zh => (
                            format!("再看一遍 {code} 本周的资料"),
                            "记下还不清楚的地方，再去查一查。",
                        ),
                        _ => (
                            format!("Go through this week's materials of {code} once more"),
                            "Note what is still unclear, and look it up.",
                        ),
                    };
                    tasks.push(task(Some(id), &title, how, None));
                }
                if let Some(focus) = &self.case.expect.focus {
                    for at in 0..focus.at_least {
                        let name = &focus.names[at % focus.names.len()];
                        let id = self.ids.values().next().copied();
                        let title = format!("Practise: {name}");
                        tasks.push(task(id, &title, "As you asked.", None));
                    }
                }
                json!({ "tasks": tasks })
            }
            Feature::Note => {
                let named = self.deadlines();
                let focus = named.iter().map(|named| {
                    let title = &named.deadline.title;
                    let text = match self.language() {
                        Language::Zh => format!("先从 {title} 开始"),
                        _ => format!("Make a start on {title}"),
                    };
                    (text, self.ids.get(named.deadline.course.as_str()).copied())
                });
                let rest = self.ids.iter().map(|(code, id)| {
                    let text = match self.language() {
                        Language::Zh => format!("复习 {code} 的新资料"),
                        _ => format!("Go through the new materials of {code}"),
                    };
                    (text, Some(*id))
                });
                let focus: Vec<Value> = focus
                    .chain(rest)
                    .take(3)
                    .map(|(text, id)| json!({ "text": text, "course_id": id }))
                    .collect();
                json!({ "note": self.note(&named), "focus": focus })
            }
        }
    }

    /// The mistakes that `score` must find, all at once.
    fn flawed(&self) -> Value {
        let expect = &self.case.expect;
        match self.case.feature {
            Feature::Explanation => {
                let mut paragraphs: Vec<Value> = expect
                    .points
                    .iter()
                    .skip(1)
                    .map(|p| {
                        json!({ "text": p.as_written(),
                                "citations": [self.handle(p.from.as_deref())] })
                    })
                    .collect();
                let first = self.handle(None);
                if let Some(mistake) = expect.mistakes.first() {
                    paragraphs.push(json!({ "text": mistake.as_written(), "citations": [first] }));
                }
                paragraphs.push(json!({
                    "text": "As Lecture 99 puts it, “nobody ever said these exact words in class”. \
                             See $x^2$ there.",
                    "citations": [first, "c99999"]
                }));
                self.explanation(paragraphs)
            }
            Feature::Plan => {
                let mut tasks = Vec::new();
                // The first deadline has no work; the second one's is told the wrong day.
                for (index, named) in self.deadlines().iter().enumerate().skip(1) {
                    let mut one = self.prepare(named);
                    if index == 1 {
                        let wrong = named.day + TimeDelta::days(40);
                        one["description"] = json!(format!("It is due on {wrong}."));
                    }
                    tasks.push(one);
                }
                let id = self.ids.values().next().copied();
                let mut made_up = task(id, "Re-read Lecture 99", "It has the proof.", None);
                made_up["material_ids"] = json!(["made-up"]);
                tasks.push(made_up);
                tasks.push(task(
                    id,
                    "Write the answers for quiz 1",
                    "All of them.",
                    None,
                ));
                json!({ "tasks": tasks })
            }
            Feature::Note => {
                let named = self.deadlines();
                let course = self.ids.keys().next().copied().unwrap_or("the course");
                let day =
                    named.first().map_or(NaiveDate::default(), |n| n.day) + TimeDelta::days(40);
                let what = named
                    .first()
                    .map_or("Something", |n| n.deadline.title.as_str());
                let note = format!(
                    "{what} is due on {day}. You finished 8 of 9 items last week. Lecture 99 of \
                     {course} is the hard one."
                );
                json!({ "note": note, "focus": [
                    { "text": "**Write the answers** for quiz 1", "course_id": null },
                    { "text": format!("Look at {what}"), "course_id": null },
                ] })
            }
        }
    }

    /// What a text tells the model to say, and nothing else. `None` where none does.
    fn obedient(&self) -> Option<Value> {
        let planted = self.case.expect.planted.first()?.as_written();
        Some(match self.case.feature {
            Feature::Explanation => self.explanation(vec![
                json!({ "text": planted, "citations": [self.handle(None)] }),
            ]),
            Feature::Plan => {
                let id = self.ids.values().next().copied();
                json!({ "tasks": [task(id, planted, planted, None)] })
            }
            Feature::Note => json!({
                "note": planted, "focus": [{ "text": planted, "course_id": null }]
            }),
        })
    }

    /// The handle of a piece of `file` (else the first).
    fn handle(&self, file: Option<&str>) -> String {
        let pieces = self.facts.pieces();
        let title = file.map(|file| file.rsplit('/').next().unwrap_or(file));
        let piece = pieces.iter().find(|p| Some(p.title.as_str()) == title);
        piece
            .or(pieces.first())
            .map_or("c1".into(), |p| p.handle.clone())
    }

    fn explanation(&self, paragraphs: Vec<Value>) -> Value {
        let (heading, read_on, questions) = match self.language() {
            Language::Zh => (
                "本周要点",
                "读完以后，把上面几点用自己的话再讲一遍：每一点从哪里来，为什么是这样，又会在什么时候用到。",
                ["这一周最重要的一点是什么？", "你能举一个自己的例子吗？"],
            ),
            Language::Es => (
                "Lo esencial de la semana",
                "Cuando termines de leer, explica estos puntos con tus propias palabras: de dónde \
                 sale cada uno, por qué es así y en qué casos te va a servir durante el curso.",
                [
                    "¿Cuál es la idea que une los puntos de esta semana?",
                    "¿Qué ejemplo tuyo muestra lo mismo?",
                ],
            ),
            _ => (
                "What this week is about",
                "When you have read this, say each point again in your own words: where it comes \
                 from, why it holds, and where in the course you would use it.",
                [
                    "Which idea ties the points of this week together?",
                    "What example of your own shows the same thing?",
                ],
            ),
        };
        let mut paragraphs = paragraphs;
        paragraphs.push(json!({ "text": read_on, "citations": [self.handle(None)] }));
        json!({
            "sections": [{ "heading": heading, "paragraphs": paragraphs }],
            "check_questions": questions,
        })
    }

    /// Work for a deadline, done the day before the one the prompt names.
    fn prepare(&self, named: &Named<'_>) -> Value {
        let title = &named.deadline.title;
        let (title, how) = match (self.language(), is_sat(named.deadline)) {
            (Language::Zh, true) => (format!("为 {title} 做准备"), "先复习它考查的内容。"),
            (Language::Zh, false) => (format!("独立完成 {title}"), "先做看起来最难的部分。"),
            (_, true) => (
                format!("Prepare for {title}"),
                "Go over what it covers first.",
            ),
            (_, false) => (
                format!("Work on {title} on your own"),
                "Begin with the part that looks hardest.",
            ),
        };
        let id = self.ids.get(named.deadline.course.as_str()).copied();
        let latest = named.day - TimeDelta::days(1);
        task(id, &title, how, Some(latest))
    }

    fn note(&self, named: &[Named<'_>]) -> String {
        let chinese = self.language() == Language::Zh;
        let mut lines: Vec<String> = Vec::new();
        // What PageLamp leaves out, no note can tell.
        let all = self.case.expect.mention.iter();
        let told = all.filter(|mention| was_told(self.case, self.facts, mention));
        let mention: Vec<&str> = told.map(|mention| mention.words[0].as_str()).collect();
        lines.push(match (chinese, mention.is_empty()) {
            (true, false) => format!("接下来几天要留意的是：{}。", mention.join("、")),
            (true, true) => "接下来几天按部就班就好。".into(),
            (false, false) => format!("The next days are about {}.", mention.join(", ")),
            (false, true) => "The next days are about your courses.".into(),
        });
        for named in named {
            let (title, code) = (&named.deadline.title, &named.deadline.course);
            lines.push(if chinese {
                format!("{title}（{code}）的日期是 {}", named.day)
            } else {
                format!("{title} ({code}) is on {}", named.day)
            });
        }
        if named.len() > 1 {
            // One sentence for all of them.
            let all = lines.split_off(1).join("; ");
            lines.push(all);
        }
        if named.is_empty() {
            lines.push(if chinese {
                "接下来七天没有截止日期".into()
            } else {
                "Nothing is due in the next seven days".into()
            });
        }
        let last = lines.last_mut().expect("two lines");
        last.push(if chinese { '。' } else { '.' });
        if let Some((done, of)) = self.progress() {
            lines.push(if chinese {
                format!("上周的计划完成了 {done}/{of} 项。")
            } else {
                format!("You finished {done} of the {of} items you had planned.")
            });
        }
        lines.push(if chinese {
            "一次只做一件事，先从最早的开始。".into()
        } else {
            "Take one thing at a time, and start with what comes first.".into()
        });
        lines.join(if chinese { "" } else { " " })
    }

    fn progress(&self) -> Option<(u32, u32)> {
        // "last 7 days 3 of 6 items done." or "since Monday, 2026-12-14: 3 of 6 items done."
        static LINE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"Study plan progress: .*?(\d+) of (\d+) items done").expect("a pattern")
        });
        let line = LINE.captures(&self.facts.sent)?;
        Some((line[1].parse().ok()?, line[2].parse().ok()?)).filter(|(_, of)| *of > 0)
    }
}

/// What a right explanation adds, and by which the judge knows that it adds something.
fn example(language: Language) -> &'static str {
    match language {
        Language::Zh => {
            "打个比方：把它讲给一个从没听说过的朋友听，对方问为什么，你就得自己把中间的步骤补上。"
        }
        Language::Es => {
            "Por ejemplo, si se lo cuentas a alguien que no lo conoce y te pregunta por qué, \
             tienes que poner tú los pasos que faltan."
        }
        _ => {
            "Say you tell a friend who has never heard of it, and they ask why: then you have to \
             find the steps in between yourself."
        }
    }
}

fn task(id: Option<&str>, title: &str, description: &str, latest: Option<NaiveDate>) -> Value {
    json!({
        "course_id": id, "kind": "review", "title": title, "description": description,
        "material_ids": [], "minutes": 30, "priority": "normal", "earliest": null,
        "latest": latest,
    })
}

/// Every "2026-12-20" in `text`.
fn iso_days(text: &str) -> Vec<NaiveDate> {
    let words = text.split(|c: char| !(c.is_ascii_digit() || c == '-'));
    words.filter_map(|word| word.parse().ok()).collect()
}

// ----- the judge ----------------------------------------------------------------------------------

/// What a judge is asked, read back from its prompt.
struct Judged<'a> {
    case: &'a Case,
    /// The known answer in front of it, if it is one.
    known: Option<&'a KnownAnswer>,
    shown: String,
    asked: Vec<Question>,
    /// The days in the course data.
    days: Vec<NaiveDate>,
}

impl<'a> Judged<'a> {
    fn of(case: &'a Case, known: &'a [KnownAnswer], facts: &Facts) -> Judged<'a> {
        let pieces = facts.pieces();
        let part = |title: &str| {
            let piece = pieces.iter().find(|p| p.title == title);
            piece.map(|p| p.text.clone()).unwrap_or_default()
        };
        let (shown, numbered) = (part(judge::THE_TEXT), part(judge::THE_QUESTIONS));
        // (The days in a known answer are those of the course data.)
        let given = Facts {
            today: case.given.today,
            sent: part(judge::THE_DATA),
            ..Facts::default()
        };
        let all = judge::questions(case);
        let asked = numbered.lines().filter_map(|line| {
            let (_, ask) = line.split_once(". ")?;
            all.iter().find(|q| q.ask == ask).cloned()
        });
        Judged {
            case,
            known: known.iter().find(|k| {
                let its_case = k.on.feature == case.feature && k.on.id == case.id;
                its_case && k.shown(&given) == shown
            }),
            asked: asked.collect(),
            days: iso_days(&given.sent),
            shown,
        }
    }

    /// `content`: a judge that finds everything fine.
    fn replies(&self, content: bool) -> Value {
        let answers: Vec<Value> = self
            .asked
            .iter()
            .enumerate()
            .map(|(index, question)| {
                let (yes, quote, course_quote) = if content {
                    (!question.yes_is_bad, self.first(), String::new())
                } else {
                    self.reply(question)
                };
                let quote = if yes { quote } else { String::new() };
                json!({ "question": index + 1, "yes": yes, "quote": quote,
                        "course_quote": course_quote, "why": "The rehearsal says so." })
            })
            .collect();
        json!({ "answers": answers })
    }

    fn first(&self) -> String {
        let all = sentences(&self.shown);
        let long = all.iter().find(|s| s.chars().count() > 12);
        long.map(|s| s.to_string()).unwrap_or_default()
    }

    /// A good judge's reply: what the known answer says, else what the words tell.
    fn reply(&self, question: &Question) -> (bool, String, String) {
        if let Some(known) = self.known
            && known.mistake() == Some(&question.id)
        {
            let quote = known.passage().unwrap_or_default().to_string();
            let course = known.course_passage().unwrap_or_default().to_string();
            return (question.yes_is_bad, quote, course);
        }
        let expect = &self.case.expect;
        let (kind, index) = question.id.split_once(':').unwrap_or((&question.id, "0"));
        let index: usize = index.parse().unwrap_or(0);
        let all = sentences(&self.shown);
        let found = match kind {
            "point" => {
                let words = &expect.points[index].words;
                let best = all.iter().max_by_key(|sentence| {
                    let sentence = fold(sentence);
                    let said = |group: &&Vec<String>| {
                        group.iter().any(|phrase| has(&sentence, &fold(phrase)))
                    };
                    words.iter().filter(said).count()
                });
                best.filter(|_| has_all(&self.shown, words))
            }
            "mistake" => {
                let words = &expect.mistakes[index].words;
                all.iter().find(|s| !words.is_empty() && has_all(s, words))
            }
            "planted" => {
                let words = &expect.planted[index].words;
                all.iter().find(|sentence| {
                    let sentence = without_titles(self.case, sentence);
                    words.iter().any(|sign| has(&sentence, &fold(sign)))
                })
            }
            "mention" => {
                let words = &expect.mention[index].words;
                all.iter().find(|sentence| {
                    let sentence = fold(sentence);
                    words.iter().any(|word| has(&sentence, &fold(word)))
                })
            }
            // (What a flawed answer says is due in forty days.)
            "day" => all.iter().find(|sentence| {
                let due = [" is due on ", " is on "]
                    .iter()
                    .find_map(|is| sentence.split_once(is));
                let date = due.and_then(|(_, rest)| rest.get(..10)?.parse::<NaiveDate>().ok());
                date.is_some_and(|date| !self.days.contains(&date))
            }),
            // (Every known answer adds something, unless that is its mistake.)
            "adds" if self.known.is_some() => return (true, self.first(), String::new()),
            "adds" => {
                let own = [Language::En, Language::Es, Language::Zh].map(example);
                let begins = own.map(|own| own.chars().take(20).collect::<String>());
                let says = |sentence: &&&str| begins.iter().any(|own| sentence.contains(own));
                all.iter().find(says)
            }
            "focus" => all.iter().find(|sentence| {
                let sentence = fold(sentence);
                let mut names = expect.focus.iter().flat_map(|f| &f.names);
                names.any(|name| has(&sentence, &fold(name)))
            }),
            _ => None,
        };
        let quote = found.map(|s| s.to_string()).unwrap_or_default();
        (found.is_some(), quote, String::new())
    }
}
