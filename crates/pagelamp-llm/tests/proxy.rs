//! A model server on this computer is reached directly, whatever HTTP proxy is set: a proxy
//! would carry its prompts, and its key, off this computer. The proxy variables count for the
//! whole process, so the requests are made by this test program run once more with them set.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::{Arc, Mutex};

use pagelamp_llm::profile::{ApiKey, preset};
use pagelamp_llm::{CancellationToken, HttpDriver, check_base_url};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "sk-demo-not-a-real-key-1234";
/// Set for the second run only: the port of the model server.
const PORT: &str = "PAGELAMP_TEST_MODEL_SERVER_PORT";

/// A proxy that refuses everything, and the first lines of the requests it got.
fn proxy() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            requests.lock().unwrap().push(line.trim_end().to_string());
            let _ = stream.write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    (address, seen)
}

#[tokio::test]
async fn a_model_server_on_this_computer_is_never_reached_through_a_proxy() {
    let server = MockServer::start().await;
    let bearer = format!("Bearer {KEY}");
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", bearer.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"data":[{"id":"demo"}]}"#))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", bearer.as_str()))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"ok\\\":true}\"},\
                     \"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                ),
        )
        .expect(2)
        .mount(&server)
        .await;
    let (proxy, through_proxy) = proxy();

    let mut again = Command::new(std::env::current_exe().unwrap());
    again
        .args(["--exact", "requests_with_a_proxy_set", "--ignored"])
        .env(PORT, server.address().port().to_string())
        .env_remove("NO_PROXY")
        .env_remove("no_proxy");
    // (Windows has one variable for both spellings.)
    for name in ["http_proxy", "https_proxy", "all_proxy"] {
        again.env(name, &proxy).env(name.to_uppercase(), &proxy);
    }
    let output = again.output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && said.contains("1 passed"),
        "{said}"
    );

    // Only the request to another computer, which shows that the proxy was in force.
    assert_eq!(
        *through_proxy.lock().unwrap(),
        ["CONNECT models.example.invalid:443 HTTP/1.1"]
    );
}

#[tokio::test]
#[ignore = "run by a_model_server_on_this_computer_is_never_reached_through_a_proxy"]
async fn requests_with_a_proxy_set() {
    let Ok(port) = std::env::var(PORT) else {
        return;
    };
    let driver = |base: &str| {
        let profile = preset("custom")
            .unwrap()
            .with_base_url(check_base_url(base).unwrap());
        HttpDriver::new(profile, Some(ApiKey::new(KEY))).unwrap()
    };
    let cancel = CancellationToken::new();
    for host in ["127.0.0.1", "localhost"] {
        let here = driver(&format!("http://{host}:{port}/v1"));
        let models = here.list_models(&cancel).await.unwrap();
        assert_eq!(models.len(), 1, "{host}");
        here.probe("demo", cancel.clone()).await.unwrap();
    }
    let elsewhere = driver("https://models.example.invalid/v1");
    elsewhere.list_models(&cancel).await.unwrap_err();
}
