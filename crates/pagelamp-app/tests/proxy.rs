//! A calendar feed or a Canvas on this computer is reached directly, whatever HTTP proxy is
//! set: a proxy would get the feed's secret address, and the token. (Model servers: the same in
//! pagelamp-llm.) The proxy variables count for the whole process, so the requests are made by
//! this test program run once more with them set.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::{Arc, Mutex};

use pagelamp_canvas::{CanvasConfig, check_token};
use pagelamp_local::fetch_ical;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "demo-token-not-real";
/// Set for the second run only: the address of the server here.
const SERVER: &str = "PAGELAMP_TEST_SERVER";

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
async fn a_feed_or_a_canvas_on_this_computer_is_never_reached_through_a_proxy() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/feed/private-token-abc.ics"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n"),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/users/self"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_string(r#"{"id":1,"name":"Demo Student"}"#),
        )
        .expect(1)
        .mount(&server)
        .await;
    let (proxy, through_proxy) = proxy();

    let mut again = Command::new(std::env::current_exe().unwrap());
    again
        .args(["--exact", "requests_with_a_proxy_set", "--ignored"])
        .env(SERVER, server.uri())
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
        ["CONNECT calendar.example.invalid:443 HTTP/1.1"]
    );
}

#[tokio::test]
#[ignore = "run by a_feed_or_a_canvas_on_this_computer_is_never_reached_through_a_proxy"]
async fn requests_with_a_proxy_set() {
    let Ok(server) = std::env::var(SERVER) else {
        return;
    };
    fetch_ical(&format!("{server}/feed/private-token-abc.ics"))
        .await
        .unwrap();
    let canvas = CanvasConfig {
        base_url: server,
        token: TOKEN.into(),
    };
    assert_eq!(check_token(&canvas).await.unwrap(), "Demo Student");
    fetch_ical("https://calendar.example.invalid/feed.ics")
        .await
        .unwrap_err();
}
