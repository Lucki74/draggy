//! Whole requests against a small server on this machine, so no provider is asked for anything.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::Instant;

use super::jobs::Jobs;
use super::*;

/// A provider that reads one request and hands the connection to `answer`. Returns its base address.
fn provider(answer: impl FnOnce(TcpStream) + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binds");
    let base = format!("http://{}/v1", listener.local_addr().expect("address"));
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a request");
        let mut asked = Vec::new();
        let mut chunk = [0; 1024];
        while !asked.ends_with(b"}") {
            let read = stream.read(&mut chunk).expect("reads");
            asked.extend_from_slice(&chunk[..read]);
        }
        answer(stream);
    });
    base
}

/// A provider that answers with this status and body.
fn answering(status: u16, body: &str) -> String {
    let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}", body.len());
    let answer = format!("{head}\r\nConnection: close\r\n\r\n{body}");
    provider(move |mut stream| stream.write_all(answer.as_bytes()).expect("writes"))
}

async fn draw(base: &str, limits: Limits) -> Result<Vec<u8>, CloudError> {
    let request = Request {
        base,
        key: "k-test",
        model: "gpt-image",
        prompt: "a fox",
        width: 1024,
        height: 1024,
    };
    generate(Protocol::OpenAiImages, &request, None, limits).await
}

#[tokio::test]
async fn a_stop_ends_the_wait_at_once_and_closes_the_connection() {
    let jobs = Jobs::default();
    let (asked, was_asked) = tokio::sync::oneshot::channel();
    let (closed, was_closed) = tokio::sync::oneshot::channel();
    let base = provider(move |mut stream| {
        asked.send(()).expect("the test waits");
        let _ = closed.send(stream.read(&mut [0]).unwrap_or(0));
    });
    let stop = async {
        was_asked.await.expect("asked");
        assert!(!jobs.cancel("another"));
        assert!(jobs.cancel("r1"));
        Instant::now()
    };
    let (drawn, stopped_at) = tokio::join!(jobs.run("r1", draw(&base, LIMITS)), stop);
    assert!(drawn.is_none());
    assert!(stopped_at.elapsed() < Duration::from_secs(1));
    let read = tokio::time::timeout(Duration::from_secs(5), was_closed).await;
    assert_eq!(read.expect("the connection closes"), Ok(0));
    assert!(!jobs.cancel("r1"));
}

#[tokio::test]
async fn a_picture_that_arrives_after_the_stop_is_not_kept() {
    let jobs = Jobs::default();
    let arrives = async {
        assert!(jobs.cancel("r1"));
        "a picture"
    };
    assert_eq!(jobs.run("r1", arrives).await, None);
    assert_eq!(
        jobs.run("r2", async { "a picture" }).await,
        Some("a picture")
    );
    assert!(!jobs.cancel("r2"), "it is being saved");
}

#[tokio::test]
async fn a_provider_that_goes_silent_is_given_up() {
    let limits = Limits {
        silence: Duration::from_millis(200),
        ..LIMITS
    };
    let (done, wait) = mpsc::channel::<()>();
    let base = provider(move |_stream| {
        let _ = wait.recv();
    });
    let started = Instant::now();
    let (kind, _) = draw(&base, limits).await.unwrap_err().told();
    assert_eq!(kind, ErrorKind::Silent);
    assert!(started.elapsed() < Duration::from_secs(5));
    drop(done);
}

#[tokio::test]
async fn a_refusal_is_named_as_in_a_chat_and_keeps_the_providers_words() {
    let safety = "Your request was rejected by the safety system.";
    let cases = [
        (
            429,
            "insufficient_quota",
            "You exceeded your current quota",
            ErrorKind::NoCredit,
        ),
        (400, "moderation_blocked", safety, ErrorKind::Refused),
        (
            429,
            "slow_down",
            "Rate limit reached",
            ErrorKind::RateLimited,
        ),
        // The chat's sentence for this one points at the chat's model menu.
        (
            404,
            "model_not_found",
            "No such model: m",
            ErrorKind::UnknownError,
        ),
        (
            200,
            "server_error",
            "Try again later",
            ErrorKind::UnknownError,
        ),
    ];
    for (status, code, words, kind) in cases {
        let body = serde_json::json!({ "error": { "code": code, "message": words } });
        let base = answering(status, &body.to_string());
        let failure = draw(&base, LIMITS).await.unwrap_err();
        assert_eq!(failure.told(), (kind, words.to_owned()));
    }
    let page = answering(502, "<html>Bad gateway</html>");
    let (_, words) = draw(&page, LIMITS).await.unwrap_err().told();
    assert_eq!(words, "<html>Bad gateway</html>");
    let empty = answering(503, "");
    let (_, words) = draw(&empty, LIMITS).await.unwrap_err().told();
    assert_eq!(words, "HTTP 503");
}

#[tokio::test]
async fn a_key_the_provider_repeats_is_taken_out() {
    let said = "Incorrect API key provided: k-test. See https://pay.example/?key=abc123def&page=2";
    let body = serde_json::json!({ "error": { "message": said } });
    let base = answering(401, &body.to_string());
    let failure = draw(&base, LIMITS).await.unwrap_err();
    assert!(!format!("{failure:?}").contains("k-test"));
    let (kind, words) = failure.told();
    assert_eq!(kind, ErrorKind::InvalidKey);
    assert_eq!(
        words,
        "Incorrect API key provided: [hidden]. See https://pay.example/?key=[secret:query]&page=2"
    );
}

#[tokio::test]
async fn a_provider_that_is_not_there_and_an_answer_without_a_picture_are_failures() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binds");
    let base = format!("http://{}/v1", listener.local_addr().expect("address"));
    drop(listener);
    let (kind, words) = draw(&base, LIMITS).await.unwrap_err().told();
    assert_eq!(kind, ErrorKind::Unreachable);
    assert!(!words.contains("127.0.0.1"), "{words}");

    let base = answering(200, r#"{"data":[]}"#);
    let (kind, words) = draw(&base, LIMITS).await.unwrap_err().told();
    assert_eq!(kind, ErrorKind::UnknownError);
    assert_eq!(words, "The answer had no picture in it.");
}
