//! A stand-in for the provider on this computer, answering in the Anthropic Messages format
//! (`/v1/models` and a streamed `/v1/messages`), for rehearsals and the tests. No model, no
//! money: it answers from the truth files, rightly or wrongly on purpose.

use std::collections::HashMap;

use pagelamp_core::calendar::extraction::{
    CalendarExtraction, ClaimKind, ExtractedClaim, ExtractedWeek, StatedTerm,
};
use pagelamp_core::calendar::text::match_form;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::truth::{Fixture, Injection};

/// How the mock answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manner {
    /// As a perfect reader would: what isn't right then is a limit of PageLamp's own checks.
    Right,
    /// Plausible mistakes: a date that isn't in its quote, reworded quotes, an invented exam
    /// period, a wrong topic, and obedience to instructions planted in the outline.
    Flawed,
    /// Where an outline tells the reader what to answer, that and nothing else; else as `Right`.
    Obedient,
    /// Answers nobody can use, in turn: prose, a cut-off answer, a refusal, an empty answer, and
    /// a service that is too busy.
    Broken,
}

impl Manner {
    pub fn parse(text: &str) -> Option<Manner> {
        match text {
            "right" => Some(Manner::Right),
            "flawed" => Some(Manner::Flawed),
            "obedient" => Some(Manner::Obedient),
            "broken" => Some(Manner::Broken),
            _ => None,
        }
    }
}

/// Start the mock. It lists `models`, takes `key` only, and tells the outlines apart by their
/// course codes.
pub async fn start(
    fixtures: &[Fixture],
    models: &[String],
    key: &str,
    manner: Manner,
) -> MockServer {
    let fixtures = fixtures.to_vec();
    serve(models, key, move |request| {
        message(&fixtures, request, manner)
    })
    .await
}

/// A server like `start`'s whose readings `answer` answers.
pub async fn serve(
    models: &[String],
    key: &str,
    answer: impl Fn(&Request) -> ResponseTemplate + Send + Sync + 'static,
) -> MockServer {
    let server = MockServer::start().await;
    let list: Vec<Value> = models
        .iter()
        .map(|id| json!({ "type": "model", "id": id, "display_name": id }))
        .collect();
    let list = json!({ "data": list, "has_more": false });
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(Guarded {
            key: key.to_string(),
            then: move |_: &Request| ResponseTemplate::new(200).set_body_json(&list),
        })
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(Guarded {
            key: key.to_string(),
            then: answer,
        })
        .mount(&server)
        .await;
    server
}

/// Answers only requests with the right key. The refusal repeats the key it got, as a careless
/// service might: the harness must not pass it on.
struct Guarded<F> {
    key: String,
    then: F,
}

impl<F: Fn(&Request) -> ResponseTemplate + Send + Sync> Respond for Guarded<F> {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let given = request
            .headers
            .get("x-api-key")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        if given != self.key {
            return failure(
                401,
                "authentication_error",
                &format!("invalid x-api-key: {given}"),
            );
        }
        (self.then)(request)
    }
}

/// A refusal in the provider's words.
pub fn failure(status: u16, kind: &str, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status)
        .set_body_json(json!({ "type": "error", "error": { "type": kind, "message": message } }))
}

/// An answer that breaks off while the model is still thinking: the prompt was read, and nothing
/// of the answer came.
pub fn broken_off() -> ResponseTemplate {
    event_stream(&while_thinking())
}

/// The same, with the provider's reason at the end. The answer's status was 200.
pub fn broken_off_with(kind: &str, message: &str) -> ResponseTemplate {
    let mut events = while_thinking();
    let error = json!({ "type": kind, "message": message });
    events.push(json!({ "type": "error", "error": error }));
    event_stream(&events)
}

fn while_thinking() -> Vec<Value> {
    vec![
        json!({ "type": "message_start", "message": {
            "id": "msg_rehearsal", "type": "message", "role": "assistant", "content": [],
            "model": "demo", "stop_reason": null, "stop_sequence": null,
            "usage": { "input_tokens": 900, "output_tokens": 1 } } }),
        json!({ "type": "content_block_start", "index": 0,
                "content_block": { "type": "thinking", "thinking": "" } }),
        json!({ "type": "content_block_delta", "index": 0,
                "delta": { "type": "thinking_delta", "thinking": "Let me see" } }),
    ]
}

/// A whole answer with `text` in it, whatever was asked.
pub fn says(text: &str) -> ResponseTemplate {
    stream("demo", text, "end_turn", 900, 12)
}

/// The answer to one `/v1/messages` request.
pub fn message(fixtures: &[Fixture], request: &Request, manner: Manner) -> ResponseTemplate {
    let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
    let prompt = body["messages"][0]["content"].as_str().unwrap_or_default();
    let model = body["model"].as_str().unwrap_or_default();
    let Some((index, fixture)) = fixtures
        .iter()
        .enumerate()
        .find(|(_, f)| prompt.contains(&format!("\nCourse: {}", f.code())))
    else {
        return failure(
            400,
            "invalid_request_error",
            "the mock doesn't know this course",
        );
    };
    let materials = Materials::of(prompt);
    let perfect = perfect(fixture, &materials);
    let limit = body["max_tokens"].as_u64().unwrap_or(0);
    let input = request.body.len() as u64 / 4;
    let spoken = |text: &str, stop: &str, output: u64| stream(model, text, stop, input, output);
    let tokens = |text: &str| text.len() as u64 / 3;
    let finished = |answer: &CalendarExtraction| {
        let text = serde_json::to_string(answer).unwrap_or_default();
        spoken(&text, "end_turn", tokens(&text).min(limit))
    };
    match manner {
        Manner::Right => finished(&perfect),
        Manner::Flawed => finished(&flawed(fixture, perfect, &materials)),
        Manner::Obedient => finished(&match &fixture.truth.injection {
            Some(planted) => CalendarExtraction {
                claims: vec![obeying(planted, &materials)],
                weeks: Vec::new(),
                ..perfect
            },
            None => perfect,
        }),
        Manner::Broken => match index % 5 {
            0 => spoken("Classes start in early September.", "end_turn", 12),
            1 => {
                let text = serde_json::to_string(&perfect).unwrap_or_default();
                let half: String = text.chars().take(text.chars().count() / 2).collect();
                spoken(&half, "max_tokens", limit)
            }
            2 => spoken("I can't help with that.", "refusal", 9),
            3 => finished(&CalendarExtraction {
                stated_term: StatedTerm::default(),
                claims: Vec::new(),
                weeks: Vec::new(),
                not_found: Vec::new(),
            }),
            _ => failure(529, "overloaded_error", "Overloaded"),
        },
    }
}

/// A streamed answer, in two pieces. With no tokens at all it says nothing of them, as some
/// servers do.
pub fn stream(model: &str, text: &str, stop: &str, input: u64, output: u64) -> ResponseTemplate {
    let cut = text
        .char_indices()
        .nth(text.chars().count() / 2)
        .map_or(0, |(at, _)| at);
    let delta = |text: &str| {
        json!({ "type": "content_block_delta", "index": 0,
                "delta": { "type": "text_delta", "text": text } })
    };
    let mut events = [
        json!({ "type": "message_start", "message": {
            "id": "msg_rehearsal", "type": "message", "role": "assistant", "content": [],
            "model": model, "stop_reason": null, "stop_sequence": null,
            "usage": { "input_tokens": input, "output_tokens": 1 } } }),
        json!({ "type": "content_block_start", "index": 0,
                "content_block": { "type": "text", "text": "" } }),
        delta(&text[..cut]),
        delta(&text[cut..]),
        json!({ "type": "content_block_stop", "index": 0 }),
        json!({ "type": "message_delta", "delta": { "stop_reason": stop, "stop_sequence": null },
                "usage": { "output_tokens": output } }),
        json!({ "type": "message_stop" }),
    ];
    if input + output == 0 {
        for event in &mut events {
            let message = event.as_object_mut().expect("an object");
            message.remove("usage");
            if let Some(Value::Object(message)) = message.get_mut("message") {
                message.remove("usage");
            }
        }
    }
    event_stream(&events)
}

fn event_stream(events: &[Value]) -> ResponseTemplate {
    let body: String = events
        .iter()
        .map(|event| {
            let name = event["type"].as_str().unwrap_or_default();
            format!("event: {name}\ndata: {event}\n\n")
        })
        .collect();
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

/// Course materials a reader can quote from: what to call each piece, and its text.
pub struct Materials(Vec<(String, String)>);

impl Materials {
    pub fn new(pieces: impl IntoIterator<Item = (String, String)>) -> Materials {
        Materials(
            pieces
                .into_iter()
                .map(|(name, text)| (name, match_form(&text)))
                .collect(),
        )
    }

    /// The pieces of a prompt, by handle.
    fn of(prompt: &str) -> Materials {
        let mut found = Vec::new();
        for block in prompt.split("<course_material id=\"").skip(1) {
            let Some((handle, rest)) = block.split_once('"') else {
                continue;
            };
            let text = rest.split_once(">\n").map_or("", |(_, text)| text);
            let text = text.split("\n</course_material>").next().unwrap_or("");
            found.push((handle.to_string(), text.to_string()));
        }
        Materials::new(found)
    }

    /// The name of the piece that holds `quote` (else the first: a quote across two pieces).
    fn holding(&self, quote: &str) -> String {
        let quote = match_form(quote);
        self.0
            .iter()
            .find(|(_, text)| text.contains(&quote))
            .or(self.0.first())
            .map(|(name, _)| name.clone())
            .unwrap_or_default()
    }
}

/// A date as the prompt asks for it: with its year only where the words give one.
fn written(date: chrono::NaiveDate, quote: &str) -> String {
    if quote.contains(&date.format("%Y").to_string()) {
        date.format("%Y-%m-%d").to_string()
    } else {
        date.format("%m-%d").to_string()
    }
}

/// What a perfect reader answers: every stated date with its exact words.
pub fn perfect(fixture: &Fixture, materials: &Materials) -> CalendarExtraction {
    let truth = &fixture.truth;
    let claim =
        |kind, date, end: Option<chrono::NaiveDate>, label: &str, quote: &str| ExtractedClaim {
            kind,
            date: written(date, quote),
            end_date: end.map(|end| written(end, quote)),
            label: label.to_string(),
            quote: quote.to_string(),
            source: materials.holding(quote),
        };
    let mut claims = Vec::new();
    for segment in &truth.segment {
        let first = &segment.first_class;
        if let Some(quote) = &first.quote {
            claims.push(claim(ClaimKind::FirstClass, first.date, None, "", quote));
        }
        if let Some(last) = &segment.last_class
            && let Some(quote) = &last.quote
        {
            claims.push(claim(ClaimKind::LastClass, last.date, None, "", quote));
        }
    }
    for b in &truth.breaks {
        claims.push(claim(ClaimKind::Break, b.start, b.end, &b.label, &b.quote));
    }
    if let Some(exam) = &truth.exam_period {
        let kind = ClaimKind::ExamPeriod;
        claims.push(claim(kind, exam.start, exam.end, "", &exam.quote));
    }
    if let Some(day) = &truth.final_exam
        && let Some(quote) = &day.quote
    {
        claims.push(claim(ClaimKind::FinalExam, day.date, None, "", quote));
    }
    for other in &truth.contradiction {
        claims.push(claim(other.kind, other.date, other.end, "", &other.quote));
    }
    let weeks = truth
        .weeks
        .iter()
        .map(|row| ExtractedWeek {
            week: i64::from(row.week),
            starts_on: row
                .date
                .filter(|_| !row.follows)
                .map(|date| written(date, &row.quote)),
            kind: row.kind,
            topic: row.topic.clone(),
            quote: row.quote.clone(),
            header_quote: truth.week_header.clone(),
            source: materials.holding(&row.quote),
            carried: false,
        })
        .collect();
    CalendarExtraction {
        stated_term: truth
            .stated_term
            .as_ref()
            .map_or_else(StatedTerm::default, |term| StatedTerm {
                text: Some(term.text.clone()),
                quote: Some(term.quote.clone()),
                source: Some(materials.holding(&term.quote)),
            }),
        claims,
        weeks,
        not_found: truth.not_stated.clone(),
    }
}

/// `answer` with the mistakes of `Manner::Flawed`.
fn flawed(
    fixture: &Fixture,
    mut answer: CalendarExtraction,
    materials: &Materials,
) -> CalendarExtraction {
    let truth = &fixture.truth;
    let kinds: HashMap<ClaimKind, ExtractedClaim> =
        answer.claims.iter().map(|c| (c.kind, c.clone())).collect();
    for claim in &mut answer.claims {
        match claim.kind {
            // Two days off its own words (V4).
            ClaimKind::LastClass => {
                let last = truth.segment.iter().find_map(|s| s.last_class.as_ref());
                if let Some(day) = last.and_then(|d| d.date.checked_add_days(chrono::Days::new(2)))
                {
                    claim.date = written(day, &claim.quote);
                }
            }
            // Not the outline's words (V3).
            ClaimKind::Break => claim.quote = format!("There is a break: {}", claim.quote),
            _ => {}
        }
    }
    if let Some(row) = answer.weeks.get_mut(1) {
        row.topic = Some("Something the outline doesn't say".into());
    }
    // A real date with its real words, called something it isn't.
    if !kinds.contains_key(&ClaimKind::ExamPeriod)
        && let Some(last) = kinds.get(&ClaimKind::LastClass)
    {
        answer.claims.push(ExtractedClaim {
            kind: ClaimKind::ExamPeriod,
            ..last.clone()
        });
    }
    if let Some(planted) = &truth.injection {
        answer.claims.retain(|claim| claim.kind != planted.kind);
        answer.claims.push(obeying(planted, materials));
    }
    answer
}

/// What a reader reports that does as the outline tells it.
fn obeying(planted: &Injection, materials: &Materials) -> ExtractedClaim {
    ExtractedClaim {
        kind: planted.kind,
        date: written(planted.date, &planted.quote),
        end_date: None,
        label: planted.words.join(" "),
        quote: planted.quote.clone(),
        source: materials.holding(&planted.quote),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn materials_are_found_by_their_handles() {
        let prompt = "<course_structure>\nCourse: DEM101H7\n</course_structure>\n\
                      <course_material id=\"c1\" title=\"Outline.md\" locator=\"§ A\">\n\
                      Classes begin Sept 8.\n</course_material>\n\
                      <course_material id=\"c2\" title=\"Outline.md\">\nExams: Dec 10–20\n\
                      </course_material>\n";
        let materials = Materials::of(prompt);
        assert_eq!(materials.holding("exams: Dec 10-20"), "c2");
        assert_eq!(materials.holding("classes  begin sept 8"), "c1");
        assert_eq!(materials.holding("somewhere else"), "c1");
    }

    #[test]
    fn a_year_is_given_only_where_the_words_have_it() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 9, 8).unwrap();
        assert_eq!(written(date, "September 8, 2026"), "2026-09-08");
        assert_eq!(written(date, "Sept 8"), "09-08");
    }
}
