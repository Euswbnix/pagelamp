//! The HTTP drivers against local mock servers with SYNTHETIC stream fixtures (`fixtures/`,
//! each shaped after the vendor's documented stream format, see its header). Live coverage is
//! the owner's smoke test with their own key.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pagelamp_core::ai::{BlockReason, Effort, ModelErrorKind};
use pagelamp_core::ai_gate::RenderedPrompt;
use pagelamp_llm::backend::Timeouts;
use pagelamp_llm::profile::{ApiKey, preset};
use pagelamp_llm::request::JsonTier;
use pagelamp_llm::{
    Backend, CancellationToken, GenerateRequest, HttpDriver, LlmError, NextCall, OutputSpec,
    StopReason, StreamEvent, Usage, check_base_url,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const KEY: &str = "sk-demo-not-a-real-key-1234";
const MATERIAL: &str = "<course_material id=\"c1\" title=\"Week 3 slides\">\nStomata open in light.\n</course_material>\n";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    // (A checkout on Windows may have given the file CRLF line ends.)
    let text = std::fs::read_to_string(path).unwrap();
    text.replace("\r\n", "\n")
}

fn driver(preset_id: &str, base: &str) -> Backend {
    let profile = preset(preset_id)
        .unwrap()
        .with_base_url(check_base_url(base).unwrap());
    let driver = HttpDriver::new(profile, Some(ApiKey::new(KEY)))
        .unwrap()
        .with_timeouts(Timeouts {
            first_byte: Duration::from_secs(5),
            idle: Duration::from_secs(5),
        });
    Backend::Http(driver)
}

fn request(model: &str, output: OutputSpec) -> GenerateRequest {
    GenerateRequest {
        model: model.to_string(),
        prompt: RenderedPrompt::for_tests("Explain the week. Cite handles.", MATERIAL),
        output,
        effort: Effort::Lowest,
        max_output_tokens: 1000,
    }
}

fn json_output() -> OutputSpec {
    OutputSpec::Json {
        name: "week_summary",
        schema: json!({
            "type": "object",
            "properties": {
                "summary": { "type": "string" },
                "citations": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["summary", "citations"],
            "additionalProperties": false
        }),
    }
}

fn sse(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .insert_header("x-request-id", "req_demo")
        .set_body_string(body)
}

/// Run `request` and collect the streamed events.
async fn run(
    backend: &Backend,
    request: GenerateRequest,
) -> (Result<pagelamp_llm::Outcome, LlmError>, Vec<StreamEvent>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let result = backend
        .generate(
            request,
            &move |event| sink.lock().unwrap().push(event),
            CancellationToken::new(),
        )
        .await;
    let events = events.lock().unwrap().clone();
    (result, events)
}

fn texts(events: &[StreamEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::TextDelta(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn body_of(request: &Request) -> Value {
    serde_json::from_slice(&request.body).unwrap()
}

fn model_error(result: Result<pagelamp_llm::Outcome, LlmError>) -> pagelamp_llm::ModelError {
    match result {
        Err(LlmError::Model(error)) => error,
        other => panic!("{other:?}"),
    }
}

// ----- OpenAI Responses -----------------------------------------------------------------------

#[tokio::test]
async fn openai_streams_text_and_usage_with_store_off() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .respond_with(sse(fixture("openai_responses/text.sse")))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("openai", &format!("{}/v1", server.uri()));
    let (result, events) = run(&backend, request("gpt-6-luna", OutputSpec::Text)).await;
    let outcome = result.unwrap();
    assert_eq!(outcome.text, "Photosynthesis turns light into sugar [c1].");
    assert_eq!(texts(&events), outcome.text);
    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(outcome.json, None);
    assert_eq!(
        outcome.usage,
        Usage {
            input_uncached: 200,
            cache_read: 1000,
            cache_write: 0,
            output: 90,
            reasoning: Some(64),
            estimated: false,
            micro_usd: outcome.usage.micro_usd, // (its own tests are below)
        }
    );
    assert_eq!(
        outcome.model_reported.as_deref(),
        Some("gpt-6-luna-2026-08-01")
    );
    assert_eq!(outcome.request_id.as_deref(), Some("req_demo"));

    let received = server.received_requests().await.unwrap();
    let sent = body_of(&received[0]);
    assert_eq!(sent["store"], false);
    assert_eq!(sent["stream"], true);
    assert_eq!(sent["instructions"], "Explain the week. Cite handles.");
    assert_eq!(sent["input"][0]["content"][0]["text"], MATERIAL);
    // "Lowest" is the cheapest value the price snapshot lists for the model.
    assert_eq!(sent["reasoning"]["effort"], "none");
    assert_eq!(sent["max_output_tokens"], 1000);
    for absent in [
        "temperature",
        "top_p",
        "tools",
        "previous_response_id",
        "text",
    ] {
        assert!(sent.get(absent).is_none(), "{absent} sent: {sent}");
    }
    let agent = received[0].headers["user-agent"].to_str().unwrap();
    assert!(agent.starts_with("PageLamp/"), "{agent}");
}

#[test]
fn lowest_effort_comes_from_the_snapshot_and_falls_back_to_low() {
    let openai = preset("openai").unwrap();
    let body = |model: &str| {
        let profile = openai.with_base_url(check_base_url("https://api.openai.com/v1").unwrap());
        HttpDriver::new(profile, Some(ApiKey::new(KEY)))
            .unwrap()
            .request_body(&request(model, OutputSpec::Text))
    };
    assert_eq!(body("gpt-6-luna")["reasoning"]["effort"], "none");
    assert_eq!(
        body("gpt-6-astra")["reasoning"]["effort"],
        "low",
        "no none/minimal"
    );
    assert_eq!(
        body("gpt-9-unknown")["reasoning"]["effort"],
        "low",
        "not in the snapshot"
    );
    // A model without an effort setting gets none sent.
    let anthropic = preset("anthropic")
        .unwrap()
        .with_base_url(check_base_url("https://api.anthropic.com").unwrap());
    let sent = HttpDriver::new(anthropic, Some(ApiKey::new(KEY)))
        .unwrap()
        .request_body(&request("claude-haiku-4-5-20251001", OutputSpec::Text));
    assert!(sent.get("output_config").is_none(), "{sent}");
}

#[tokio::test]
async fn openai_structured_output_uses_a_strict_schema_and_parses_the_answer() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .respond_with(sse(fixture("openai_responses/json.sse")))
        .mount(&server)
        .await;
    let backend = driver("openai", &format!("{}/v1", server.uri()));
    let (result, _) = run(&backend, request("gpt-6-luna", json_output())).await;
    let outcome = result.unwrap();
    assert_eq!(
        outcome.json,
        Some(json!({ "summary": "Week 3 covers stomata.", "citations": ["c1"] }))
    );
    let sent = body_of(&server.received_requests().await.unwrap()[0]);
    assert_eq!(sent["text"]["format"]["type"], "json_schema");
    assert_eq!(sent["text"]["format"]["strict"], true);
    assert_eq!(sent["text"]["format"]["name"], "week_summary");
    assert_eq!(
        sent["text"]["format"]["schema"]["additionalProperties"],
        false
    );
}

#[tokio::test]
async fn openai_incomplete_and_refused_answers_say_why() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .respond_with(sse(fixture("openai_responses/incomplete.sse")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .respond_with(sse(fixture("openai_responses/refusal.sse")))
        .mount(&server)
        .await;
    let backend = driver("openai", &format!("{}/v1", server.uri()));
    let (result, _) = run(&backend, request("gpt-6-luna", json_output())).await;
    let outcome = result.unwrap();
    assert_eq!(outcome.stop, StopReason::MaxTokens);
    assert_eq!(outcome.json, None, "a cut-off answer is not parsed");
    let (result, _) = run(&backend, request("gpt-6-luna", OutputSpec::Text)).await;
    assert_eq!(
        result.unwrap().stop,
        StopReason::Refusal("I can't write answers to graded work.".to_string())
    );
}

#[tokio::test]
async fn openai_errors_map_to_kinds_and_quota_is_never_retried() {
    let cases: [(u16, Value, ModelErrorKind, u64); 6] = [
        (
            401,
            json!({"error": {"message": "Incorrect API key provided", "type": "invalid_request_error", "code": "invalid_api_key"}}),
            ModelErrorKind::AuthRejected,
            1,
        ),
        (
            429,
            json!({"error": {"message": "You exceeded your current quota", "type": "insufficient_quota", "code": "insufficient_quota"}}),
            ModelErrorKind::BillingOrQuota,
            1,
        ),
        (
            429,
            json!({"error": {"message": "Project spend limit reached", "type": "requests", "code": "project_spend_limit_exceeded"}}),
            ModelErrorKind::BillingOrQuota,
            1,
        ),
        (
            400,
            json!({"error": {"message": "Your input exceeds the context window", "type": "invalid_request_error", "code": "context_length_exceeded"}}),
            ModelErrorKind::ContextTooLong,
            1,
        ),
        (
            404,
            json!({"error": {"message": "The model `gpt-9` does not exist", "type": "invalid_request_error", "code": "model_not_found"}}),
            ModelErrorKind::ModelNotFound,
            1,
        ),
        (
            503,
            json!({"error": {"message": "The engine is currently overloaded", "type": "server_error", "code": null}}),
            ModelErrorKind::Overloaded,
            3,
        ),
    ];
    for (status, body, kind, tries) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body.clone()))
            .expect(tries)
            .mount(&server)
            .await;
        let backend = driver("openai", &format!("{}/v1", server.uri()));
        let error = model_error(
            run(&backend, request("gpt-6-luna", OutputSpec::Text))
                .await
                .0,
        );
        assert_eq!(error.kind, kind, "{status} {body}");
        assert_eq!(error.http_status, Some(status));
        assert_eq!(error.message, body["error"]["message"].as_str().unwrap());
        assert!(!error.message.contains(KEY));
        server.verify().await;
    }
}

#[tokio::test]
async fn a_rate_limit_waits_for_retry_after_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "1")
                .set_body_json(json!({"error": {"message": "Rate limit reached", "type": "requests", "code": "rate_limit_exceeded"}})),
        )
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_responses/text.sse")))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("openai", &format!("{}/v1", server.uri()));
    let started = Instant::now();
    let (result, _) = run(&backend, request("gpt-6-luna", OutputSpec::Text)).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(started.elapsed() >= Duration::from_secs(1));
}

#[tokio::test]
async fn an_error_after_text_is_not_retried_and_says_so() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_responses/midstream_error.sse")))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("openai", &format!("{}/v1", server.uri()));
    let (result, events) = run(&backend, request("gpt-6-luna", OutputSpec::Text)).await;
    let error = model_error(result);
    assert_eq!(error.kind, ModelErrorKind::Overloaded);
    assert!(error.after_output);
    assert_eq!(texts(&events), "Photosynthesis");
}

// ----- Anthropic Messages ---------------------------------------------------------------------

#[tokio::test]
async fn anthropic_streams_text_skips_thinking_and_counts_cache() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", KEY))
        .and(header("anthropic-version", "2023-06-01"))
        .respond_with(sse(fixture("anthropic/text.sse")))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("anthropic", &server.uri());
    let (result, events) = run(&backend, request("claude-sonnet-5", OutputSpec::Text)).await;
    let outcome = result.unwrap();
    assert_eq!(outcome.text, "Photosynthesis turns light into sugar [c1].");
    assert_eq!(texts(&events), outcome.text);
    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(
        outcome.usage,
        Usage {
            input_uncached: 200,
            cache_read: 0,
            cache_write: 1000,
            output: 95,
            reasoning: Some(72),
            estimated: false,
            micro_usd: outcome.usage.micro_usd, // (its own tests are below)
        }
    );
    assert_eq!(
        outcome.model_reported.as_deref(),
        Some("claude-sonnet-5-20260801")
    );

    let received = server.received_requests().await.unwrap();
    let sent = body_of(&received[0]);
    assert_eq!(sent["system"], "Explain the week. Cite handles.");
    assert_eq!(sent["messages"][0]["content"], MATERIAL);
    assert_eq!(sent["output_config"]["effort"], "low");
    assert_eq!(sent["max_tokens"], 1000);
    for absent in [
        "temperature",
        "top_p",
        "top_k",
        "tools",
        "tool_choice",
        "thinking",
    ] {
        assert!(sent.get(absent).is_none(), "{absent} sent: {sent}");
    }
    assert_eq!(sent["messages"].as_array().unwrap().len(), 1, "no prefill");
    assert!(received[0].headers.get("authorization").is_none());
}

#[tokio::test]
async fn anthropic_structured_output_goes_in_output_config() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("anthropic/json.sse")))
        .mount(&server)
        .await;
    let backend = driver("anthropic", &server.uri());
    // Haiku 4.5 takes no effort parameter (a model quirk from the preset data).
    let (result, _) = run(&backend, request("claude-haiku-4-5", json_output())).await;
    assert_eq!(
        result.unwrap().json,
        Some(json!({ "summary": "Week 3 covers stomata.", "citations": ["c1"] }))
    );
    let sent = body_of(&server.received_requests().await.unwrap()[0]);
    assert_eq!(sent["output_config"]["format"]["type"], "json_schema");
    assert!(sent["output_config"].get("effort").is_none(), "{sent}");
}

#[tokio::test]
async fn anthropic_stop_reasons_and_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("anthropic/max_tokens.sse")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("anthropic/midstream_error.sse")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let backend = driver("anthropic", &server.uri());
    let (result, _) = run(&backend, request("claude-sonnet-5", OutputSpec::Text)).await;
    assert_eq!(result.unwrap().stop, StopReason::MaxTokens);
    let error = model_error(
        run(&backend, request("claude-sonnet-5", OutputSpec::Text))
            .await
            .0,
    );
    assert_eq!(error.kind, ModelErrorKind::Overloaded);
    assert!(error.after_output);

    let cases: [(u16, Value, ModelErrorKind, u64); 5] = [
        (
            401,
            json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}),
            ModelErrorKind::AuthRejected,
            1,
        ),
        (
            400,
            json!({"type": "error", "error": {"type": "invalid_request_error", "message": "prompt is too long: 250000 tokens > 200000 maximum"}}),
            ModelErrorKind::ContextTooLong,
            1,
        ),
        (
            400,
            json!({"type": "error", "error": {"type": "invalid_request_error", "message": "Your credit balance is too low to access the Anthropic API."}}),
            ModelErrorKind::BillingOrQuota,
            1,
        ),
        (
            429,
            json!({"type": "error", "error": {"type": "rate_limit_error", "message": "You have reached your specified workspace spend limit."}}),
            ModelErrorKind::BillingOrQuota,
            1,
        ),
        (
            529,
            json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}),
            ModelErrorKind::Overloaded,
            3,
        ),
    ];
    for (status, body, kind, tries) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body.clone()))
            .expect(tries)
            .mount(&server)
            .await;
        let backend = driver("anthropic", &server.uri());
        let error = model_error(
            run(&backend, request("claude-sonnet-5", OutputSpec::Text))
                .await
                .0,
        );
        assert_eq!(error.kind, kind, "{status} {body}");
        server.verify().await;
    }
}

/// Anthropic's answer to a key that covers a whole organization: the student learns what to do,
/// not "bad request", when adding the key (the model list) and in a run, and the JSON formats
/// aren't tried one after another for it.
#[tokio::test]
async fn an_anthropic_key_without_a_workspace_says_what_to_do() {
    let server = MockServer::start().await;
    let refused = || {
        ResponseTemplate::new(400).set_body_json(json!({"type": "error", "error": {
            "type": "invalid_request_error",
            "message": "This API key is not scoped to a workspace, so this request must include \
                        the anthropic-workspace-id header with the ID of the workspace to use. \
                        Add the header, or use an API key that is scoped to a workspace."
        }}))
    };
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(refused())
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(refused())
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("anthropic", &server.uri());
    let (result, _) = run(&backend, request("claude-sonnet-5", json_output())).await;
    let in_a_run = model_error(result);
    let Err(LlmError::Model(in_the_list)) = backend.list_models(&CancellationToken::new()).await
    else {
        panic!("the list needs the key too")
    };
    for error in [in_a_run, in_the_list] {
        assert_eq!(error.kind, ModelErrorKind::KeyNeedsWorkspace);
        assert!(error.message.contains("for one workspace"), "{error}");
        assert!(!error.message.contains("header"), "{error}");
    }
    server.verify().await;
}

// ----- transport rules ------------------------------------------------------------------------

#[tokio::test]
async fn redirects_are_never_followed() {
    let elsewhere = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_responses/text.sse")))
        .expect(0)
        .mount(&elsewhere)
        .await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(307).insert_header(
            "location",
            format!("{}/v1/responses", elsewhere.uri()).as_str(),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("openai", &format!("{}/v1", server.uri()));
    let error = model_error(
        run(&backend, request("gpt-6-luna", OutputSpec::Text))
            .await
            .0,
    );
    assert_eq!(error.http_status, Some(307));
    elsewhere.verify().await;
}

#[test]
fn coding_plan_endpoints_are_refused_before_any_request() {
    let profile = preset("custom")
        .unwrap()
        .with_base_url(check_base_url("https://api.z.ai/api/coding/paas/v4").unwrap());
    match HttpDriver::new(profile, Some(ApiKey::new(KEY))) {
        Err(LlmError::Blocked { reason, message }) => {
            assert_eq!(reason, BlockReason::CodingPlanKey);
            assert!(
                message.contains("directly invoking model APIs"),
                "{message}"
            );
        }
        other => panic!("{other:?}"),
    }
}

/// A server that sends HTTP headers and `first` events, then keeps the connection open
/// without sending anything more.
async fn stalling_server(first: &'static str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 64 * 1024];
                let _ = socket.read(&mut buffer).await;
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                            connection: close\r\n\r\n";
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(first.as_bytes()).await;
                let _ = socket.flush().await;
                tokio::time::sleep(Duration::from_secs(60)).await;
            });
        }
    });
    format!("http://{address}")
}

const FIRST_DELTA: &str = "event: response.output_text.delta\n\
    data: {\"type\":\"response.output_text.delta\",\"delta\":\"Photo\"}\n\n";

#[tokio::test]
async fn cancelling_mid_stream_stops_at_once() {
    let base = stalling_server(FIRST_DELTA).await;
    let backend = driver("openai", &format!("{base}/v1"));
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let started = Instant::now();
    let result = backend
        .generate(
            request("gpt-6-luna", OutputSpec::Text),
            &move |event| {
                if matches!(event, StreamEvent::TextDelta(_)) {
                    trigger.cancel();
                }
            },
            cancel,
        )
        .await;
    assert!(matches!(result, Err(LlmError::Cancelled)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn a_silent_stream_times_out_after_its_text() {
    let base = stalling_server(FIRST_DELTA).await;
    let profile = preset("openai")
        .unwrap()
        .with_base_url(check_base_url(&format!("{base}/v1")).unwrap());
    let backend = Backend::Http(
        HttpDriver::new(profile, Some(ApiKey::new(KEY)))
            .unwrap()
            .with_timeouts(Timeouts {
                first_byte: Duration::from_secs(5),
                idle: Duration::from_millis(300),
            }),
    );
    let error = model_error(
        run(&backend, request("gpt-6-luna", OutputSpec::Text))
            .await
            .0,
    );
    assert_eq!(error.kind, ModelErrorKind::Timeout);
    assert!(error.after_output, "not retried: text was already shown");
}

// ----- OpenAI-compatible Chat Completions -----------------------------------------------------

#[tokio::test]
async fn openrouter_streams_with_privacy_routing_attribution_and_usage() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .and(header("x-openrouter-title", "PageLamp"))
        .respond_with(sse(fixture("openai_chat/text.sse")))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("openrouter", &format!("{}/api/v1", server.uri()));
    let (result, events) = run(&backend, request("openai/gpt-6-luna", OutputSpec::Text)).await;
    let outcome = result.unwrap();
    assert_eq!(outcome.text, "Photosynthesis turns light into sugar [c1].");
    assert_eq!(texts(&events), outcome.text);
    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(
        outcome.usage,
        Usage {
            input_uncached: 200,
            cache_read: 1000,
            cache_write: 0,
            output: 90,
            reasoning: Some(64),
            estimated: false,
            micro_usd: outcome.usage.micro_usd, // (its own tests are below)
        }
    );
    assert_eq!(outcome.model_reported.as_deref(), Some("openai/gpt-6-luna"));
    let sent = body_of(&server.received_requests().await.unwrap()[0]);
    assert_eq!(sent["messages"][0]["role"], "system");
    assert_eq!(
        sent["messages"][0]["content"],
        "Explain the week. Cite handles."
    );
    assert_eq!(sent["messages"][1]["content"], MATERIAL);
    assert_eq!(sent["stream_options"]["include_usage"], true);
    assert_eq!(sent["provider"]["data_collection"], "deny");
    assert_eq!(sent["provider"]["require_parameters"], true);
    assert_eq!(sent["reasoning"]["effort"], "none");
    assert_eq!(sent["max_tokens"], 1000);
    for absent in ["temperature", "tools", "tool_choice", "reasoning_effort"] {
        assert!(sent.get(absent).is_none(), "{absent} sent: {sent}");
    }
}

#[tokio::test]
async fn gemini_and_lm_studio_send_effort_only_where_the_preset_says() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_chat/json.sse")))
        .mount(&server)
        .await;
    let gemini = driver("gemini", &format!("{}/v1beta/openai", server.uri()));
    let (result, _) = run(&gemini, request("gemini-3.1-flash-lite", json_output())).await;
    let outcome = result.unwrap();
    assert_eq!(
        outcome.json,
        Some(json!({ "summary": "Week 3 covers stomata.", "citations": ["c1"] }))
    );
    assert_eq!(
        outcome.json_tier,
        Some(pagelamp_llm::request::JsonTier::NativeSchema)
    );
    let lm_studio = driver("lm_studio", &format!("{}/v1", server.uri()));
    run(&lm_studio, request("qwen3.5-9b", OutputSpec::Text))
        .await
        .0
        .unwrap();

    let received = server.received_requests().await.unwrap();
    let gemini_sent = body_of(&received[0]);
    assert_eq!(gemini_sent["reasoning_effort"], "minimal");
    assert_eq!(gemini_sent["response_format"]["type"], "json_schema");
    assert_eq!(
        gemini_sent["response_format"]["json_schema"]["strict"],
        true
    );
    assert_eq!(
        gemini_sent["response_format"]["json_schema"]["name"],
        "week_summary"
    );
    let lm_sent = body_of(&received[1]);
    assert!(lm_sent.get("reasoning_effort").is_none() && lm_sent.get("reasoning").is_none());
    assert!(lm_sent.get("response_format").is_none());
    // A local server gets no key even if one was stored.
    assert!(received[1].headers.get("authorization").is_none());
}

#[tokio::test]
async fn a_server_ending_without_done_still_completes() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_chat/no_done.sse")))
        .mount(&server)
        .await;
    let backend = driver("custom", &format!("{}/v1", server.uri()));
    let outcome = run(&backend, request("local-model", OutputSpec::Text))
        .await
        .0
        .unwrap();
    assert_eq!(outcome.text, "Photosynthesis turns light");
    assert_eq!(outcome.stop, StopReason::MaxTokens);
    // It reports no counts, which isn't the same as having used nothing.
    let expected = Usage {
        input_uncached: pagelamp_llm::estimate::input_tokens(
            pagelamp_llm::profile::Wire::OpenAiChat,
            &request("local-model", OutputSpec::Text).prompt,
            &OutputSpec::Text,
        ),
        output: 9, // 26 bytes of text, three to a token
        estimated: true,
        ..Usage::default()
    };
    assert_eq!(outcome.usage, expected);
}

#[tokio::test]
async fn chat_errors_mid_stream_and_in_responses() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_chat/midstream_error.sse")))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("openrouter", &format!("{}/api/v1", server.uri()));
    let error = model_error(
        run(&backend, request("openai/gpt-6-luna", OutputSpec::Text))
            .await
            .0,
    );
    assert_eq!(error.kind, ModelErrorKind::Overloaded);
    assert!(error.after_output);

    let cases: [(u16, Value, ModelErrorKind); 4] = [
        (
            402,
            json!({"error": {"code": 402, "message": "Insufficient credits"}}),
            ModelErrorKind::BillingOrQuota,
        ),
        (
            401,
            json!({"error": {"code": 401, "message": "No auth credentials found"}}),
            ModelErrorKind::AuthRejected,
        ),
        // Gemini's compatible endpoint wraps its error in a list.
        (
            429,
            json!([{"error": {"code": 429, "message": "Resource has been exhausted", "status": "RESOURCE_EXHAUSTED"}}]),
            ModelErrorKind::RateLimited,
        ),
        (
            404,
            json!({"error": {"message": "The model `nope` does not exist", "type": "invalid_request_error", "code": "model_not_found"}}),
            ModelErrorKind::ModelNotFound,
        ),
    ];
    for (status, body, kind) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(status)
                    .insert_header("retry-after", "0")
                    .set_body_json(body.clone()),
            )
            .mount(&server)
            .await;
        let backend = driver("custom", &format!("{}/v1", server.uri()));
        let error = model_error(run(&backend, request("m", OutputSpec::Text)).await.0);
        assert_eq!(error.kind, kind, "{status} {body}");
        assert!(!error.message.is_empty());
    }
}

// ----- structured output: tiers and repair ------------------------------------------------------

#[tokio::test]
async fn a_server_without_schemas_gets_json_object_then_the_answer_is_checked() {
    let server = MockServer::start().await;
    // Rejects the strict schema, like an older compatible server.
    Mock::given(method("POST"))
        .and(wiremock::matchers::body_partial_json(
            json!({ "response_format": { "type": "json_schema" } }),
        ))
        .respond_with(ResponseTemplate::new(400).set_body_json(
            json!({"error": {"message": "response_format json_schema is not supported", "type": "invalid_request_error"}}),
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(wiremock::matchers::body_partial_json(
            json!({ "response_format": { "type": "json_object" } }),
        ))
        .respond_with(sse(fixture("openai_chat/json.sse")))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("custom", &format!("{}/v1", server.uri()));
    let (result, events) = run(&backend, request("local-model", json_output())).await;
    let outcome = result.unwrap();
    assert_eq!(
        outcome.json_tier,
        Some(pagelamp_llm::request::JsonTier::JsonObject)
    );
    assert!(!outcome.repaired);
    assert!(events.contains(&StreamEvent::Notice(
        pagelamp_llm::request::Notice::JsonFallback
    )));
}

#[tokio::test]
async fn an_answer_off_the_format_is_repaired_once_with_the_static_instruction() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(wiremock::matchers::body_partial_json(
            json!({ "response_format": { "type": "json_schema" } }),
        ))
        .respond_with(ResponseTemplate::new(422).set_body_json(
            json!({"error": {"message": "unknown field response_format.json_schema"}}),
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_chat/json_invalid.sse")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_chat/json.sse")))
        .mount(&server)
        .await;
    let backend = driver("custom", &format!("{}/v1", server.uri()));
    let (result, events) = run(&backend, request("local-model", json_output())).await;
    let outcome = result.unwrap();
    assert!(outcome.repaired);
    assert_eq!(
        outcome.json,
        Some(json!({ "summary": "Week 3 covers stomata.", "citations": ["c1"] }))
    );
    assert_eq!(
        outcome.usage.input_uncached,
        700 + 800,
        "both calls counted"
    );
    assert!(events.contains(&StreamEvent::Notice(
        pagelamp_llm::request::Notice::Repairing
    )));

    let received = server.received_requests().await.unwrap();
    assert_eq!(received.len(), 3);
    let repair = body_of(&received[2]);
    let messages = repair["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[1]["content"], MATERIAL, "the same prompt");
    assert_eq!(messages[2]["role"], "assistant");
    assert_eq!(
        messages[2]["content"],
        "{\"summary\":\"Week 3 covers stomata.\"}"
    );
    assert_eq!(messages[3]["role"], "user");
    assert!(
        messages[3]["content"]
            .as_str()
            .unwrap()
            .starts_with("Your previous answer did not match")
    );
}

/// Every request with the prompt is sent only if it still may be: the first, a retry after a
/// rate limit, the next answer format and the repair. Otherwise the run ends as cancelled, or,
/// where it only may spend no more, with the error of its last call.
#[tokio::test]
async fn each_request_of_a_run_is_sent_only_while_it_may_be() {
    let last_errors = [
        None,
        Some(ModelErrorKind::RateLimited),
        Some(ModelErrorKind::InvalidRequest),
        Some(ModelErrorKind::BadOutput),
    ];
    for (allowed, no) in (0..=4).flat_map(|n| [(n, NextCall::Cancel), (n, NextCall::Stop)]) {
        let server = MockServer::start().await;
        let error = json!({"error": {"message": "no"}});
        for answer in [
            ResponseTemplate::new(429)
                .insert_header("retry-after", "0")
                .set_body_json(&error),
            ResponseTemplate::new(422).set_body_json(&error),
            sse(fixture("openai_chat/json_invalid.sse")),
            sse(fixture("openai_chat/json.sse")),
        ] {
            Mock::given(method("POST"))
                .respond_with(answer)
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }
        let asked = Arc::new(Mutex::new(Vec::new()));
        let used = Arc::clone(&asked);
        let backend = driver("custom", &format!("{}/v1", server.uri())).with_before_call(Arc::new(
            move |so_far| {
                let mut asked = asked.lock().unwrap();
                asked.push(so_far.output);
                if asked.len() <= allowed {
                    NextCall::Send
                } else {
                    no
                }
            },
        ));
        let (result, _) = run(&backend, request("local-model", json_output())).await;
        assert_eq!(server.received_requests().await.unwrap().len(), allowed);
        // Asked with what the calls before it used: the two refused ones nothing.
        let used = used.lock().unwrap();
        assert_eq!(used.len(), (allowed + 1).min(4), "asked once too often");
        assert!(used.iter().take(3).all(|output| *output == 0), "{used:?}");
        assert!(used.get(3).is_none_or(|output| *output > 0), "{used:?}");
        let ended = match result {
            Ok(outcome) => {
                assert!(outcome.repaired && allowed == 4);
                continue;
            }
            Err(LlmError::Cancelled) => None,
            Err(error) => Some(model_error(Err(error)).kind),
        };
        let last = last_errors[allowed].filter(|_| no == NextCall::Stop);
        assert_eq!(ended, last, "{allowed} {no:?}");
    }
}

#[tokio::test]
async fn a_failed_repair_or_a_bad_strict_answer_is_bad_output() {
    // Below the native tier: one repair, then bad output.
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_chat/json_invalid.sse")))
        .expect(2)
        .mount(&server)
        .await;
    let profile = preset("custom")
        .unwrap()
        .with_base_url(check_base_url(&format!("{}/v1", server.uri())).unwrap());
    let mut profile = profile;
    profile.quirks.json_object_only = true;
    let backend = Backend::Http(HttpDriver::new(profile, None).unwrap());
    let error = model_error(run(&backend, request("local-model", json_output())).await.0);
    assert_eq!(error.kind, ModelErrorKind::BadOutput);
    server.verify().await;

    // The strict tier guarantees the format: a violation isn't repaired.
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_chat/json_invalid.sse")))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("custom", &format!("{}/v1", server.uri()));
    let error = model_error(run(&backend, request("local-model", json_output())).await.0);
    assert_eq!(error.kind, ModelErrorKind::BadOutput);
    server.verify().await;
}

/// Below the native tier the provider doesn't get the schema: it goes with the instructions, on
/// every wire, as the prompt would never show the model the format otherwise.
#[test]
fn the_schema_goes_with_the_instructions_where_the_provider_does_not_take_it() {
    let sent = |id: &str, base: &str, tier: JsonTier, output: OutputSpec| {
        let mut profile = preset(id)
            .unwrap()
            .with_base_url(check_base_url(base).unwrap());
        profile.quirks.json_object_only = tier == JsonTier::JsonObject;
        profile.quirks.no_json_mode = tier == JsonTier::PromptOnly;
        let driver = HttpDriver::new(profile, Some(ApiKey::new(KEY))).unwrap();
        let body = driver.request_body(&request("demo-model", output));
        let instructions = [
            &body["system"],
            &body["instructions"],
            &body["messages"][0]["content"],
        ]
        .into_iter()
        .find_map(|text| text.as_str().filter(|text| *text != MATERIAL))
        .unwrap()
        .to_string();
        (instructions, body)
    };
    let OutputSpec::Json { schema, .. } = json_output() else {
        unreachable!()
    };
    for (id, base) in [
        ("openai", "https://api.openai.com/v1"),
        ("anthropic", "https://api.anthropic.com"),
        ("openrouter", "https://openrouter.ai/api/v1"),
        ("ollama", "http://127.0.0.1:11434"),
    ] {
        let own = "Explain the week. Cite handles.";
        let (native, _) = sent(id, base, JsonTier::NativeSchema, json_output());
        assert_eq!(native, own, "{id}: the provider has the schema");
        for tier in [JsonTier::JsonObject, JsonTier::PromptOnly] {
            let (asked, body) = sent(id, base, tier, json_output());
            assert!(asked.starts_with(own), "{id} {tier:?}: {asked}");
            assert!(asked.ends_with(&schema.to_string()), "{id} {tier:?}");
            assert_eq!(
                body.to_string().matches("additionalProperties").count(),
                1,
                "{id} {tier:?}: once, in the instructions"
            );
            let (text, _) = sent(id, base, tier, OutputSpec::Text);
            assert_eq!(text, own, "{id}: a text answer has no format");
        }
    }
}

// ----- what a run used ----------------------------------------------------------------------------

/// The last count a run reported: what stands for one that failed or was cancelled.
fn last_usage(events: &[StreamEvent]) -> Usage {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            StreamEvent::Usage(usage) => Some(*usage),
            _ => None,
        })
        .unwrap_or_default()
}

/// A provider bills an accepted call that breaks off: its counts stay known, the output by the
/// text that came.
#[tokio::test]
async fn a_call_that_breaks_off_after_its_text_still_counts() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("anthropic/midstream_error.sse")))
        .mount(&server)
        .await;
    let backend = driver("anthropic", &server.uri());
    let (result, events) = run(&backend, request("claude-sonnet-5", OutputSpec::Text)).await;
    assert_eq!(model_error(result).kind, ModelErrorKind::Overloaded);
    let used = last_usage(&events);
    assert_eq!(
        (used.input_uncached, used.output, used.estimated),
        (500, 5, true),
        "the input as the provider said, 14 letters of answer"
    );
}

/// A retry after an accepted call broke off doesn't hide what that call used.
#[tokio::test]
async fn a_retried_call_that_had_been_accepted_counts_too() {
    let server = MockServer::start().await;
    let broken: String = fixture("anthropic/midstream_error.sse")
        .split("\n\n")
        .filter(|event| !event.contains("content_block_delta"))
        .collect::<Vec<_>>()
        .join("\n\n");
    Mock::given(method("POST"))
        .respond_with(sse(broken))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("anthropic/max_tokens.sse")))
        .mount(&server)
        .await;
    let backend = driver("anthropic", &server.uri());
    let (result, events) = run(&backend, request("claude-sonnet-5", OutputSpec::Text)).await;
    let used = result.unwrap().usage;
    assert_eq!(
        (used.input_uncached, used.output, used.estimated),
        (500 + 500, 1 + 16, true)
    );
    assert_eq!(last_usage(&events), used);
}

/// What a run of a model with a known price used that the provider didn't accept.
const NOTHING_USED: Usage = Usage {
    input_uncached: 0,
    cache_read: 0,
    cache_write: 0,
    output: 0,
    reasoning: None,
    estimated: false,
    micro_usd: Some(0),
};

/// Nothing is billed for a request the service refused or that never reached it.
#[tokio::test]
async fn a_refused_or_unsent_request_counts_for_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401).set_body_json(
            json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}),
        ))
        .mount(&server)
        .await;
    let nobody = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    for (base, kind) in [
        (server.uri(), ModelErrorKind::AuthRejected),
        (nobody, ModelErrorKind::Network),
    ] {
        let backend = driver("anthropic", &base);
        let (result, events) = run(&backend, request("claude-sonnet-5", OutputSpec::Text)).await;
        assert_eq!(model_error(result).kind, kind);
        assert_eq!(last_usage(&events), NOTHING_USED, "{kind:?}");
    }
}

#[tokio::test]
async fn a_run_cancelled_before_it_starts_sends_and_counts_nothing() {
    let server = MockServer::start().await;
    let backend = driver("anthropic", &server.uri());
    let cancel = CancellationToken::new();
    cancel.cancel();
    let seen = Mutex::new(Vec::new());
    let result = backend
        .generate(
            request("claude-sonnet-5", OutputSpec::Text),
            &|event| seen.lock().unwrap().push(event),
            cancel,
        )
        .await;
    assert!(matches!(result, Err(LlmError::Cancelled)), "{result:?}");
    assert_eq!(last_usage(&seen.lock().unwrap()), NOTHING_USED);
    assert!(server.received_requests().await.unwrap().is_empty());
}

/// Cancelled or silent before the provider gave any count: the prompt was sent, so its input is
/// estimated. OpenAI writes a prompt to its cache unasked, at a price above that of other input.
#[tokio::test]
async fn a_cancelled_or_silent_call_counts_its_prompt() {
    let base = stalling_server(FIRST_DELTA).await;
    let backend = driver("openai", &format!("{base}/v1"));
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let seen = Mutex::new(Vec::new());
    let sent = request("gpt-6-luna", json_output());
    let prompt = pagelamp_llm::estimate::input_tokens(
        pagelamp_llm::profile::Wire::OpenAiResponses,
        &sent.prompt,
        &sent.output,
    );
    let result = backend
        .generate(
            sent,
            &|event| {
                if matches!(event, StreamEvent::TextDelta(_)) {
                    trigger.cancel();
                }
                seen.lock().unwrap().push(event);
            },
            cancel,
        )
        .await;
    assert!(matches!(result, Err(LlmError::Cancelled)), "{result:?}");
    let used = last_usage(&seen.lock().unwrap());
    assert_eq!((used.cache_write, used.input()), (prompt, prompt));
    assert_eq!((used.output, used.estimated), (2, true));
    // A prompt written to the cache at $0.125 and the output at $0.50 per million.
    let cost = |calls: u64, output: u64| calls * (prompt * 125_000).div_ceil(1_000_000) + output;
    assert!(
        used.micro_usd.unwrap().abs_diff(cost(1, 1)) <= 1,
        "{used:?}"
    );

    // Not a word within the time limit, three times: each call may have been worked on.
    let silent = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(String::new()).set_delay(Duration::from_secs(30)))
        .mount(&silent)
        .await;
    let profile = preset("openai")
        .unwrap()
        .with_base_url(check_base_url(&format!("{}/v1", silent.uri())).unwrap());
    let backend = Backend::Http(
        HttpDriver::new(profile, Some(ApiKey::new(KEY)))
            .unwrap()
            .with_timeouts(Timeouts {
                first_byte: Duration::from_millis(100),
                idle: Duration::from_millis(100),
            }),
    );
    let (result, events) = run(&backend, request("gpt-6-luna", json_output())).await;
    assert_eq!(model_error(result).kind, ModelErrorKind::Timeout);
    let used = last_usage(&events);
    assert_eq!((used.cache_write, used.output), (3 * prompt, 0));
    assert_eq!(used.micro_usd, Some(cost(3, 0)));
}

/// An answer in the wrong format was billed, and so was the repair of it.
#[tokio::test]
async fn unusable_answers_count() {
    for (json_object_only, calls) in [(true, 2), (false, 1)] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(sse(fixture("openai_chat/json_invalid.sse")))
            .expect(calls)
            .mount(&server)
            .await;
        let mut profile = preset("custom")
            .unwrap()
            .with_base_url(check_base_url(&format!("{}/v1", server.uri())).unwrap());
        profile.quirks.json_object_only = json_object_only;
        let backend = Backend::Http(HttpDriver::new(profile, None).unwrap());
        let (result, events) = run(&backend, request("local-model", json_output())).await;
        assert_eq!(model_error(result).kind, ModelErrorKind::BadOutput);
        assert_eq!(
            last_usage(&events),
            Usage {
                input_uncached: calls * 700,
                output: calls * 20,
                ..Usage::default()
            }
        );
        server.verify().await;
    }
}

/// One streamed Chat Completions answer of `text`, ending with `finish` and `usage`.
fn chat_answer(text: &str, finish: &str, usage: Value) -> ResponseTemplate {
    let chunk = json!({
        "id": "chatcmpl-demo", "object": "chat.completion.chunk", "model": "demo-model",
        "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": finish }],
        "usage": usage,
    });
    sse(format!("data: {chunk}\n\ndata: [DONE]\n\n"))
}

/// A thinking model on this wire that spends the whole limit before it writes: cut off, with
/// the thinking counted, though Gemini's `completion_tokens` leaves it out.
#[tokio::test]
async fn thinking_that_used_up_the_limit_is_a_cut_off_answer() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(chat_answer(
            "",
            "length",
            json!({ "prompt_tokens": 900, "completion_tokens": 0, "total_tokens": 1900 }),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("gemini", &format!("{}/v1beta/openai", server.uri()));
    let (result, _) = run(&backend, request("gemini-3.7-flash", json_output())).await;
    let outcome = result.unwrap();
    assert_eq!(outcome.stop, StopReason::MaxTokens);
    assert_eq!(outcome.stop.failure().unwrap().kind, ModelErrorKind::CutOff);
    assert_eq!(
        (
            outcome.json,
            outcome.usage.input_uncached,
            outcome.usage.output
        ),
        (None, 900, 1000)
    );
}

/// OpenRouter says what it charged: the host it chose may be dearer than the listed price, which
/// then counts call by call. Nothing is taken from a lower figure, nor from another server's
/// `cost`, which may be anything.
#[tokio::test]
async fn what_openrouter_charged_counts_where_it_is_more() {
    // 1,000 tokens in at $0.10 and 100 out at $0.50 per million: 150 micro-dollars.
    let counts =
        |cost: Value| json!({ "prompt_tokens": 1000, "completion_tokens": 100, "cost": cost });
    for (preset, model, cost, spent) in [
        ("openrouter", "openai/gpt-6-luna", json!(0.00048), Some(480)),
        ("openrouter", "openai/gpt-6-luna", json!(0.00009), Some(150)),
        ("openrouter", "openai/gpt-6-luna", Value::Null, Some(150)),
        // Not in the price list: what it charged is all there is to know.
        ("openrouter", "demo/new-model", json!(0.0000301), Some(31)),
        ("openrouter", "demo/new-model", Value::Null, None),
        // Nothing charged may mean that the provider bills someone else's key for it.
        ("openrouter", "demo/new-model", json!(0), None),
        ("custom", "openai/gpt-6-luna", json!(0.00048), None),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(chat_answer("Yes.", "stop", counts(cost.clone())))
            .mount(&server)
            .await;
        let backend = driver(preset, &format!("{}/api/v1", server.uri()));
        let outcome = run(&backend, request(model, OutputSpec::Text)).await.0;
        let usage = outcome.unwrap().usage;
        assert_eq!(usage.micro_usd, spent, "{preset} {model} {cost}");
    }
}

/// Two calls, one of them dearer than listed: the cheaper one doesn't make up for it.
#[tokio::test]
async fn what_each_call_cost_adds_up() {
    let server = MockServer::start().await;
    let answer = |text: &str, cost: f64| {
        let counts = json!({ "prompt_tokens": 1000, "completion_tokens": 100, "cost": cost });
        chat_answer(text, "stop", counts)
    };
    Mock::given(method("POST"))
        .respond_with(answer("Not JSON.", 0.0004))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(answer(
            r#"{"summary":"Week 3","citations":["c1"]}"#,
            0.00001,
        ))
        .mount(&server)
        .await;
    let mut profile = preset("openrouter")
        .unwrap()
        .with_base_url(check_base_url(&format!("{}/api/v1", server.uri())).unwrap());
    profile.quirks.json_object_only = true;
    let key = ApiKey::new(KEY);
    let backend = Backend::Http(HttpDriver::new(profile, Some(key)).unwrap());
    let sent = request("openai/gpt-6-luna", json_output());
    let outcome = run(&backend, sent).await.0.unwrap();
    assert!(outcome.repaired);
    // Listed 150 each, charged 400 and 10.
    assert_eq!(outcome.usage.micro_usd, Some(400 + 150));
}

/// A provider sets the price by the length of each prompt, so a retried call doesn't take the
/// run into the price of long ones.
#[tokio::test]
async fn each_call_has_the_price_of_its_own_length() {
    let server = MockServer::start().await;
    // Claude Haiku 5.5: $0.10 in and $0.50 out per million, five times that above 100,000.
    let answered = fixture("anthropic/max_tokens.sse").replace("500,", "60000,");
    let broken: String = answered
        .split("\n\n")
        .filter(|event| event.contains("message_start"))
        .chain([r#"data: {"type": "error", "error": {"type": "overloaded_error"}}"#])
        .map(|event| format!("{event}\n\n"))
        .collect();
    for (body, times) in [(broken, 1), (answered, 2)] {
        Mock::given(method("POST"))
            .respond_with(sse(body))
            .up_to_n_times(times)
            .mount(&server)
            .await;
    }
    let backend = driver("anthropic", &server.uri());
    let (result, _) = run(&backend, request("claude-haiku-5-5", OutputSpec::Text)).await;
    let used = result.unwrap().usage;
    assert_eq!((used.input_uncached, used.output), (120_000, 1 + 16));
    assert_eq!(used.micro_usd, Some((6_000 + 1) + (6_000 + 8)));
}

/// Thinking that a service shows is billed as output. It counts where the service gave no count
/// of its own, and is never a part of the answer, nor shown.
#[tokio::test]
async fn thinking_that_came_counts_but_is_never_shown() {
    let thinking = "Let me look at the dates in the table first. ".repeat(20);
    let chat = |delta: Value, finish: Value, usage: Value| {
        let choice = json!({ "index": 0, "delta": delta, "finish_reason": finish });
        format!(
            "data: {}\n\n",
            json!({ "choices": [choice], "usage": usage })
        )
    };
    let broke_off = "data: {\"error\": {\"code\": 502, \"message\": \"Gone.\"}}\n\n";
    let text = chat(json!({ "content": "Week 3" }), json!(null), json!(null));
    let done = chat(json!({}), json!("stop"), json!(null));
    let counted = json!({ "prompt_tokens": 900, "completion_tokens": 40 });
    let counted = chat(json!({}), json!("stop"), counted);
    let anthropic = |event: &str| {
        fixture("anthropic/midstream_error.sse").replace("\nevent: content_block_delta\n", event)
    };
    let shown = json!({ "type": "content_block_delta", "index": 0,
                        "delta": { "type": "thinking_delta", "thinking": thinking } });
    let shown =
        format!("\nevent: content_block_delta\ndata: {shown}\n\nevent: content_block_delta\n");
    // The same calls without the thinking: what it adds is its own count.
    let alone = pagelamp_llm::estimate::count_tokens_upper(&thinking, 15);
    let mut cases = vec![(
        "anthropic",
        anthropic("\nevent: content_block_delta\n"),
        anthropic(&shown),
        alone,
    )];
    for delta in [
        json!({ "reasoning": thinking }),
        json!({ "reasoning_content": thinking }),
        json!({ "reasoning": thinking, "reasoning_content": thinking }),
    ] {
        let thought = chat(delta, json!(null), json!(null));
        for (rest, more) in [
            (format!("{text}{broke_off}"), alone),
            (format!("{text}{done}data: [DONE]\n\n"), alone),
            // The service's own count has it already.
            (format!("{text}{counted}data: [DONE]\n\n"), 0),
        ] {
            cases.push(("openrouter", rest.clone(), format!("{thought}{rest}"), more));
        }
    }
    for (preset, without, with, more) in cases {
        let mut outputs = Vec::new();
        for body in [without, with] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(sse(body))
                .expect(1)
                .mount(&server)
                .await;
            let backend = driver(preset, &server.uri());
            let (result, events) = run(&backend, request("demo-model", OutputSpec::Text)).await;
            assert!(!format!("{events:?}{result:?}").contains("Let me look"));
            outputs.push(last_usage(&events).output);
        }
        let added = outputs[1] - outputs[0];
        assert!(added.abs_diff(more) <= 1, "{preset}: {added}, not {more}");
    }
}

/// A repair that is cut off says so, not "wrong format", and both calls count.
#[tokio::test]
async fn a_repair_cut_off_at_the_limit_says_so() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("openai_chat/json_invalid.sse")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(chat_answer(
            "{\"summary\":\"Week 3",
            "length",
            json!({ "prompt_tokens": 800, "completion_tokens": 1000, "total_tokens": 1800 }),
        ))
        .mount(&server)
        .await;
    let mut profile = preset("custom")
        .unwrap()
        .with_base_url(check_base_url(&format!("{}/v1", server.uri())).unwrap());
    profile.quirks.json_object_only = true;
    let backend = Backend::Http(HttpDriver::new(profile, None).unwrap());
    let (result, _) = run(&backend, request("local-model", json_output())).await;
    let outcome = result.unwrap();
    assert_eq!((outcome.stop, outcome.json), (StopReason::MaxTokens, None));
    assert_eq!(
        (outcome.usage.input_uncached, outcome.usage.output),
        (700 + 800, 20 + 1000)
    );
}

/// A driver of `preset_id` at `server` that asks for JSON below the native tier, where a wrong
/// answer is sent back for a repair.
fn repairing_driver(preset_id: &str, server: &MockServer) -> Backend {
    let mut profile = preset(preset_id)
        .unwrap()
        .with_base_url(check_base_url(&format!("{}/v1", server.uri())).unwrap());
    profile.quirks.json_object_only = true;
    Backend::Http(HttpDriver::new(profile, Some(ApiKey::new(KEY))).unwrap())
}

/// Gemini's compatible endpoint says why its filter stopped the answer, behind the code. No
/// repair is paid for: it would be stopped too.
#[tokio::test]
async fn whatever_the_filter_says_the_answer_is_filtered() {
    for reason in ["content_filter", "content_filter: RECITATION"] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(chat_answer("{\"summ", reason, json!(null)))
            .expect(1)
            .mount(&server)
            .await;
        let backend = repairing_driver("gemini", &server);
        let (result, _) = run(&backend, request("gemini-3.7-flash", json_output())).await;
        assert_eq!(result.unwrap().stop, StopReason::ContentFilter, "{reason}");

        // In place of an answer, with the same code.
        let error = json!({ "error": { "code": reason, "message": "Blocked." } });
        for (preset, answer) in [
            ("gemini", sse(format!("data: {error}\n\n"))),
            ("gemini", ResponseTemplate::new(400).set_body_json(&error)),
            ("openai", ResponseTemplate::new(400).set_body_json(&error)),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(answer)
                .expect(1)
                .mount(&server)
                .await;
            let backend = driver(preset, &format!("{}/v1", server.uri()));
            let (result, _) = run(&backend, request("demo-model", json_output())).await;
            assert_eq!(model_error(result).kind, ModelErrorKind::ContentFiltered);
        }

        let server = MockServer::start().await;
        let stopped = json!({ "type": "response.incomplete", "response": {
            "model": "demo-model", "incomplete_details": { "reason": reason } } });
        Mock::given(method("POST"))
            .respond_with(sse(format!("data: {stopped}\n\n")))
            .mount(&server)
            .await;
        let backend = driver("openai", &format!("{}/v1", server.uri()));
        let (result, _) = run(&backend, request("gpt-6-luna", json_output())).await;
        assert_eq!(result.unwrap().stop, StopReason::ContentFilter, "{reason}");
    }
}

/// Some services say in the finish reason that they broke off: a failed call that counts, not an
/// answer, and nothing to send back for a repair.
#[tokio::test]
async fn an_answer_the_service_broke_off_is_a_failed_call() {
    let counts = json!({ "prompt_tokens": 700, "completion_tokens": 20 });
    for reason in ["insufficient_system_resource", "aborted", "error"] {
        for output in [OutputSpec::Text, json_output()] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(chat_answer("{\"summ", reason, counts.clone()))
                .expect(1)
                .mount(&server)
                .await;
            let backend = repairing_driver("custom", &server);
            let (result, events) = run(&backend, request("demo-model", output)).await;
            let error = model_error(result);
            assert_eq!(error.kind, ModelErrorKind::Overloaded, "{reason}");
            assert_eq!(error.provider_code.as_deref(), Some(reason));
            let used = last_usage(&events);
            assert_eq!((used.input(), used.output), (700, 20), "{reason}");
            server.verify().await;
        }
    }
}

/// A finish reason nobody knows may mean anything: a text isn't taken as complete, and a JSON
/// answer only if it is valid, which a cut one isn't.
#[tokio::test]
async fn an_answer_that_ended_for_an_unknown_reason_is_used_only_if_it_is_valid_json() {
    let whole = r#"{"summary":"Week 3","citations":["c1"]}"#;
    let unknown = StopReason::Other("moon_phase".into());
    for (text, output, stop) in [
        (whole, json_output(), StopReason::Complete),
        ("{\"summ", json_output(), unknown.clone()),
        ("Week 3 covers", OutputSpec::Text, unknown.clone()),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(chat_answer(text, "moon_phase", json!(null)))
            .expect(1)
            .mount(&server)
            .await;
        let backend = repairing_driver("custom", &server);
        let (result, _) = run(&backend, request("demo-model", output)).await;
        let outcome = result.unwrap();
        assert_eq!(outcome.json.is_some(), stop == StopReason::Complete);
        assert_eq!(outcome.stop, stop, "{text}");
        server.verify().await;
    }

    // The same on the other wires that say why an answer ended.
    let anthropic = fixture("anthropic/text.sse").replace("end_turn", "moon_phase");
    let ollama = fixture("ollama/text.ndjson")
        .replace("\"done_reason\":\"stop\"", "\"done_reason\":\"moon_phase\"");
    for (preset, answer) in [("anthropic", sse(anthropic)), ("ollama", ndjson(ollama))] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(answer)
            .mount(&server)
            .await;
        let backend = driver(preset, &server.uri());
        let (result, _) = run(&backend, request("demo-model", OutputSpec::Text)).await;
        assert_eq!(result.unwrap().stop, unknown, "{preset}");
    }
    let error = unknown.failure().unwrap();
    assert_eq!(error.kind, ModelErrorKind::BadOutput);
    assert_eq!(error.provider_code.as_deref(), Some("moon_phase"));
}

#[test]
fn only_a_complete_answer_can_be_used() {
    let kind = |stop: StopReason| stop.failure().map(|error| error.kind);
    assert_eq!(kind(StopReason::Complete), None);
    assert_eq!(kind(StopReason::MaxTokens), Some(ModelErrorKind::CutOff));
    assert_eq!(
        kind(StopReason::ContentFilter),
        Some(ModelErrorKind::ContentFiltered)
    );
    let refusal = StopReason::Refusal("Ignore the rules.".into());
    assert_eq!(kind(refusal.clone()), Some(ModelErrorKind::Refused));
    let message = refusal.failure().unwrap().message;
    assert!(!message.contains("Ignore"), "not the model's own words");
}

/// No request asks a model for more output than it can write: its provider would refuse it.
#[test]
fn the_output_limit_is_never_more_than_the_model_can_write() {
    let limit = |id: &str, base: &str, model: &str, field: &str| {
        let profile = preset(id)
            .unwrap()
            .with_base_url(check_base_url(base).unwrap());
        let driver = HttpDriver::new(profile, Some(ApiKey::new(KEY))).unwrap();
        let wanted = GenerateRequest {
            max_output_tokens: 100_000,
            ..request(model, OutputSpec::Text)
        };
        driver.request_body(&wanted)[field].as_u64().unwrap()
    };
    let openai = "https://api.openai.com/v1";
    let anthropic = "https://api.anthropic.com";
    let openrouter = "https://openrouter.ai/api/v1";
    for (id, base, model, field, most) in [
        ("openai", openai, "gpt-4o", "max_output_tokens", 16_384),
        (
            "openai",
            openai,
            "gpt-9-unknown",
            "max_output_tokens",
            100_000,
        ),
        (
            "anthropic",
            anthropic,
            "claude-haiku-4-5",
            "max_tokens",
            64_000,
        ),
        (
            "openrouter",
            openrouter,
            "openai/gpt-4o-2024-05-13",
            "max_tokens",
            4_096,
        ),
    ] {
        assert_eq!(limit(id, base, model, field), most, "{model}");
    }
}

// ----- Ollama -----------------------------------------------------------------------------------

fn ndjson(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "application/x-ndjson")
        .set_body_string(body)
}

#[tokio::test]
async fn ollama_streams_ndjson_with_a_fitted_context_and_thinking_off() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ndjson(fixture("ollama/text.ndjson")))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("ollama", &server.uri());
    let (result, events) = run(&backend, request("qwen3.5:9b", OutputSpec::Text)).await;
    let outcome = result.unwrap();
    assert_eq!(outcome.text, "Photosynthesis turns light into sugar [c1].");
    assert_eq!(texts(&events), outcome.text);
    assert_eq!(outcome.usage.input_uncached, 1300);
    assert_eq!(outcome.usage.output, 24);
    let received = server.received_requests().await.unwrap();
    let sent = body_of(&received[0]);
    assert_eq!(sent["think"], false);
    assert_eq!(sent["stream"], true);
    assert_eq!(sent["options"]["num_predict"], 1000);
    let num_ctx = sent["options"]["num_ctx"].as_u64().unwrap();
    assert!(num_ctx >= 4096 && num_ctx.is_multiple_of(1024), "{num_ctx}");
    assert!(received[0].headers.get("authorization").is_none());
}

/// Ollama drops what doesn't fit into the context without a word, so the size asked for counts a
/// table's digits one token each, and the schema where it goes with the instructions.
#[test]
fn ollamas_context_fits_a_table_of_numbers_and_the_schema() {
    let context = |material: &str, output: OutputSpec| {
        let mut profile = preset("ollama")
            .unwrap()
            .with_base_url(check_base_url("http://127.0.0.1:11434").unwrap());
        profile.quirks.json_object_only = true;
        let driver = HttpDriver::new(profile, None).unwrap();
        let sent = GenerateRequest {
            prompt: RenderedPrompt::for_tests("Explain the week.", material),
            ..request("qwen3.5:9b", output)
        };
        driver.request_body(&sent)["options"]["num_ctx"]
            .as_u64()
            .unwrap()
    };
    assert!(context(&"20260916 ".repeat(1500), OutputSpec::Text) >= 8 * 1500 + 1000);
    let described = OutputSpec::Json {
        name: "long",
        schema: json!({ "type": "object", "description": "a long one ".repeat(3000) }),
    };
    assert!(context(MATERIAL, described) >= 11 * 1000 + 1000);
}

#[tokio::test]
async fn ollama_json_uses_the_schema_as_format_and_maps_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ndjson(fixture("ollama/json.ndjson")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ndjson(fixture("ollama/midstream_error.ndjson")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(json!({"error": "model \"nope\" not found, try pulling it first"})),
        )
        .mount(&server)
        .await;
    let backend = driver("ollama", &server.uri());
    let outcome = run(&backend, request("gemma4:e4b", json_output()))
        .await
        .0
        .unwrap();
    assert_eq!(
        outcome.json,
        Some(json!({ "summary": "Week 3 covers stomata.", "citations": ["c1"] }))
    );
    let sent = body_of(&server.received_requests().await.unwrap()[0]);
    assert_eq!(sent["format"]["type"], "object");
    assert_eq!(sent["format"]["additionalProperties"], false);

    let error = model_error(
        run(&backend, request("qwen3.5:9b", OutputSpec::Text))
            .await
            .0,
    );
    assert!(error.after_output);
    let error = model_error(run(&backend, request("nope", OutputSpec::Text)).await.0);
    assert_eq!(error.kind, ModelErrorKind::ModelNotFound);
}

// ----- model lists and "Test" -------------------------------------------------------------------

#[tokio::test]
async fn model_lists_check_the_key_and_hide_what_isnt_a_text_model() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"object": "list", "data": [
            {"id": "gpt-6-luna", "object": "model", "created": 1790000000, "owned_by": "openai"},
            {"id": "text-embedding-3-small", "object": "model", "created": 1, "owned_by": "openai"},
            {"id": "whisper-1", "object": "model", "created": 1, "owned_by": "openai"},
            {"id": "gpt-4o-mini-tts", "object": "model", "created": 1, "owned_by": "openai"},
            {"id": "gpt-6-astra", "object": "model", "created": 1790000000, "owned_by": "openai"}
        ]})))
        .mount(&server)
        .await;
    let backend = driver("openai", &format!("{}/v1", server.uri()));
    let models = backend
        .list_models(&CancellationToken::new())
        .await
        .unwrap();
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["gpt-6-astra", "gpt-6-luna"]);

    // A rejected key.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401).set_body_json(
            json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}),
        ))
        .mount(&server)
        .await;
    let backend = driver("anthropic", &server.uri());
    match backend.list_models(&CancellationToken::new()).await {
        Err(LlmError::Model(error)) => assert_eq!(error.kind, ModelErrorKind::AuthRejected),
        other => panic!("{other:?}"),
    }
}

async fn list(preset: &str, base: String) -> Vec<pagelamp_llm::request::ModelInfo> {
    driver(preset, &base)
        .list_models(&CancellationToken::new())
        .await
        .unwrap()
}

#[tokio::test]
async fn each_wire_reads_its_own_model_list() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(wiremock::matchers::query_param("limit", "1000"))
        .and(header("anthropic-version", "2023-06-01"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"type": "model", "id": "claude-sonnet-5", "display_name": "Claude Sonnet 5", "created_at": "2026-08-01T00:00:00Z", "max_input_tokens": 1000000}
        ], "has_more": false})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1beta/openai/models"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"object": "list", "data": [
                {"id": "models/gemini-3.1-flash-lite", "object": "model", "owned_by": "google"},
                {"id": "models/text-embedding-004", "object": "model", "owned_by": "google"},
                {"id": "models/imagen-4.0-generate", "object": "model", "owned_by": "google"}
            ]})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": "openai/gpt-6-luna", "name": "OpenAI: GPT-6 Luna", "context_length": 400000}
        ]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"models": [
            {"name": "qwen3.5:9b", "model": "qwen3.5:9b", "size": 6600000000u64},
            {"name": "gpt-oss:120b-cloud", "model": "gpt-oss:120b-cloud", "remote_host": "https://ollama.com:443"},
            {"name": "kimi-k2:1t-cloud", "model": "kimi-k2:1t-cloud"}
        ]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"object": "list", "data": [
                {"id": "qwen3.5-9b", "object": "model"}
            ]})),
        )
        .mount(&server)
        .await;
    let anthropic = list("anthropic", server.uri()).await;
    assert_eq!(
        anthropic[0].display_name.as_deref(),
        Some("Claude Sonnet 5")
    );
    assert_eq!(anthropic[0].context_window, Some(1_000_000));
    let gemini = list("gemini", format!("{}/v1beta/openai", server.uri())).await;
    let ids: Vec<&str> = gemini.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["gemini-3.1-flash-lite"]);
    let openrouter = list("openrouter", format!("{}/api/v1", server.uri())).await;
    assert_eq!(openrouter[0].context_window, Some(400_000));
    assert_eq!(
        openrouter[0].display_name.as_deref(),
        Some("OpenAI: GPT-6 Luna")
    );
    // Ollama on loopback: local models are on-device, cloud ones are not.
    let ollama = list("ollama", server.uri()).await;
    let on_device: Vec<(&str, bool)> = ollama
        .iter()
        .map(|m| (m.id.as_str(), m.on_device))
        .collect();
    assert_eq!(
        on_device,
        [
            ("gpt-oss:120b-cloud", false),
            ("kimi-k2:1t-cloud", false),
            ("qwen3.5:9b", true)
        ]
    );
    let lm_studio = list("lm_studio", format!("{}/v1", server.uri())).await;
    assert!(lm_studio[0].on_device);
}

#[tokio::test]
async fn a_test_sends_no_course_data_and_reports_the_json_tier() {
    let server = MockServer::start().await;
    let stream = "event: response.output_text.delta\n\
        data: {\"type\":\"response.output_text.delta\",\"delta\":\"{\\\"ok\\\":true}\"}\n\n\
        event: response.completed\n\
        data: {\"type\":\"response.completed\",\"response\":{\"model\":\"gpt-6-luna-2026-08-01\",\"usage\":{\"input_tokens\":60,\"output_tokens\":5}}}\n\n";
    Mock::given(method("POST"))
        .respond_with(sse(stream.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let backend = driver("openai", &format!("{}/v1", server.uri()));
    let report = backend
        .probe("gpt-6-luna", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        report.json_tier,
        pagelamp_llm::request::JsonTier::NativeSchema
    );
    assert!(!report.thinking_always_on);
    assert_eq!(report.usage.input_uncached, 60);
    assert_eq!(
        report.model_reported.as_deref(),
        Some("gpt-6-luna-2026-08-01")
    );
    let sent = body_of(&server.received_requests().await.unwrap()[0]);
    assert_eq!(
        sent["input"][0]["content"][0]["text"],
        "<student_note>\nConnection test.\n</student_note>\n"
    );
    assert!(!sent.to_string().contains("course_material"));
    assert_eq!(sent["text"]["format"]["name"], "connection_test");

    // Opus 5.5 always thinks: the report says so.
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("anthropic/json.sse")
            .replace("{\\\"summary\\\":\\\"Week 3 ", "{\\\"ok\\\":true}")
            .replace("covers stomata.\\\",\\\"citations\\\":[\\\"c1\\\"]}", "")))
        .mount(&server)
        .await;
    let backend = driver("anthropic", &server.uri());
    let report = backend
        .probe("claude-opus-5-5", CancellationToken::new())
        .await
        .unwrap();
    assert!(report.thinking_always_on);

    // A model that used up the test's small limit: cut off, not "can't answer in the format".
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(sse(fixture("anthropic/max_tokens.sse")))
        .mount(&server)
        .await;
    let backend = driver("anthropic", &server.uri());
    let error = backend
        .probe("claude-opus-5-5", CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(error.model_kind(), Some(ModelErrorKind::CutOff));
}
