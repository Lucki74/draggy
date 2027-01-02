//! Model mode through the router: bodies that go to the model, what comes back, and the wait for a slot. A fake
//! backend stands in for the chat gateway.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use draggy_api::log::LogEntry;
use draggy_api::search::Hit;
use draggy_api::server::{
    Backend, BackendError, ByteStream, CompletionRequest, DEFAULT_PORT, Env, ForwardReply, Mode,
    ModelEntry, Reply, Sink, router,
};
use draggy_api::settings::ApiSettings;
use futures_util::stream;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

const KEY: &str = "draggy-test-key-0123456789";
const PATH: &str = "/v1/chat/completions";

#[derive(Clone)]
struct TestEnv {
    mode: Mode,
    wait: Duration,
    settings: ApiSettings,
    logged: Arc<Mutex<Vec<LogEntry>>>,
}

impl Env for TestEnv {
    fn record(&self, entry: LogEntry) {
        self.logged
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(entry);
    }

    fn api_key(&self) -> String {
        KEY.to_owned()
    }

    fn now_unix(&self) -> i64 {
        1_700_000_000
    }

    fn fill_random(&self, buffer: &mut [u8]) {
        buffer.fill(0xab);
    }

    fn default_mode(&self) -> Mode {
        self.mode
    }

    fn queue_wait(&self) -> Duration {
        self.wait
    }

    fn settings(&self) -> ApiSettings {
        self.settings.clone()
    }
}

fn env() -> TestEnv {
    TestEnv {
        mode: Mode::Agent,
        wait: Duration::from_millis(100),
        settings: ApiSettings::default(),
        logged: Arc::default(),
    }
}

/// Answers a forwarded body with the chunks it is given, and records what it saw.
#[derive(Clone)]
struct Forwarding {
    chunks: Vec<String>,
    status: u16,
    release: Option<watch::Receiver<bool>>,
    forwarded: Arc<Mutex<Vec<Value>>>,
    asked: Arc<Mutex<Vec<String>>>,
    agent_calls: Arc<Mutex<usize>>,
    /// Replies handed out first, one per forward, before `chunks` is used.
    queue: Arc<Mutex<VecDeque<String>>>,
    searched: Arc<Mutex<Vec<String>>>,
    /// What the tokenizer says a request takes, when it is asked.
    counted: Option<u64>,
}

impl Forwarding {
    fn replying(chunks: &[&str]) -> Self {
        Self {
            chunks: chunks.iter().map(|chunk| (*chunk).to_owned()).collect(),
            status: 200,
            release: None,
            forwarded: Arc::default(),
            asked: Arc::default(),
            agent_calls: Arc::default(),
            queue: Arc::default(),
            searched: Arc::default(),
            counted: None,
        }
    }

    fn counting(mut self, tokens: u64) -> Self {
        self.counted = Some(tokens);
        self
    }

    /// Answers the first forwards with these chat replies, in order.
    fn then(self, replies: &[Value]) -> Self {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        queue.extend(replies.iter().map(Value::to_string));
        drop(queue);
        self
    }

    fn searched(&self) -> Vec<String> {
        self.searched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn json(body: &Value) -> Self {
        Self::replying(&[&body.to_string()])
    }

    fn forwarded(&self) -> Vec<Value> {
        self.forwarded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Backend for Forwarding {
    async fn list_models(&self) -> Result<Vec<ModelEntry>, BackendError> {
        let names = ["local-model", "m", "qwen", "weights.gguf"];
        Ok(names.into_iter().map(ModelEntry::local).collect())
    }

    async fn generate(
        &self,
        _request: CompletionRequest,
        sink: Sink,
        _cancel: CancellationToken,
    ) -> Result<Reply, BackendError> {
        *self
            .agent_calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner) += 1;
        sink.text("agent");
        Ok(Reply {
            model: "local-model".to_owned(),
            content: "agent".to_owned(),
            usage: Default::default(),
            finish: Default::default(),
        })
    }

    async fn prepare_model(
        &self,
        requested: &str,
        _cancel: CancellationToken,
    ) -> Result<String, BackendError> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(requested.to_owned());
        Ok(if requested == "gpt-4o" || requested.is_empty() {
            "local-model".to_owned()
        } else {
            requested.to_owned()
        })
    }

    async fn count_tokens(&self, _chat: &Value, _cancel: CancellationToken) -> Option<u64> {
        self.counted
    }

    async fn web_search(
        &self,
        query: &str,
        _cancel: CancellationToken,
    ) -> Result<Vec<Hit>, BackendError> {
        self.searched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(query.to_owned());
        Ok(vec![Hit {
            title: format!("About {query}"),
            url: "https://example.com/a".to_owned(),
            snippet: "A snippet.".to_owned(),
        }])
    }

    async fn forward(
        &self,
        body: Value,
        _cancel: CancellationToken,
    ) -> Result<ForwardReply, BackendError> {
        self.forwarded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(body);
        if let Some(release) = &self.release {
            let mut release = release.clone();
            let _ = release.wait_for(|open| *open).await;
        }
        let queued = self
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front();
        let chunks: Vec<Result<Bytes, BackendError>> = match queued {
            Some(reply) => vec![Ok(Bytes::from(reply))],
            None => self
                .chunks
                .iter()
                .map(|chunk| Ok(Bytes::from(chunk.clone())))
                .collect(),
        };
        let body: ByteStream = Box::pin(stream::iter(chunks));
        Ok(ForwardReply {
            status: self.status,
            body,
        })
    }
}

fn post(body: &Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(PATH)
        .header("host", format!("127.0.0.1:{DEFAULT_PORT}"))
        .header("authorization", format!("Bearer {KEY}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap_or_else(|error| panic!("bad test request: {error}"))
}

async fn send(app: Router, request: Request<Body>) -> (StatusCode, axum::http::HeaderMap, String) {
    let response = app
        .oneshot(request)
        .await
        .unwrap_or_else(|never: Infallible| match never {});
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .map(|collected| collected.to_bytes())
        .unwrap_or_default();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|error| panic!("not JSON ({error}): {text}"))
}

/// The JSON of each `data:` frame of a stream, and whether `[DONE]` closed it.
fn read_stream(text: &str) -> (Vec<Value>, bool) {
    let mut chunks = Vec::new();
    let mut done = false;
    for frame in text.split("\n\n").filter(|frame| !frame.is_empty()) {
        let data = frame.strip_prefix("data: ").unwrap_or(frame);
        if data == "[DONE]" {
            done = true;
        } else {
            chunks.push(json_of(data));
        }
    }
    (chunks, done)
}

fn app(backend: &Forwarding) -> Router {
    router(DEFAULT_PORT, backend.clone(), env())
}

fn completion() -> Value {
    json!({
        "id": "chatcmpl-up",
        "object": "chat.completion",
        "created": 1,
        "model": "weights.gguf",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": null}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}
    })
}

#[tokio::test]
async fn a_request_with_tools_goes_to_the_model_untouched() {
    let backend = Forwarding::json(&completion());
    let sent = json!({
        "model": "gpt-4o",
        "messages": [{"role": "user", "content": "weather?"}],
        "tools": [{"type": "function", "function": {"name": "get", "parameters": {"type": "object"}}}],
        "tool_choice": "auto",
        "temperature": 0.2,
        "x_unknown": {"keep": [1, 2]}
    });

    let (status, _, text) = send(app(&backend), post(&sent)).await;
    let body = json_of(&text);

    assert_eq!(status, StatusCode::OK);
    let mut expected = sent.clone();
    expected["model"] = json!("local-model");
    assert_eq!(backend.forwarded(), vec![expected]);
    assert_eq!(*backend.agent_calls.lock().unwrap(), 0);
    // Our own model name replaces the engine's, and a missing finish reason reads stop.
    assert_eq!(body["model"], "local-model");
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
    assert_eq!(body["usage"]["total_tokens"], 4);
}

#[tokio::test]
async fn tool_messages_and_null_content_are_accepted() {
    let backend = Forwarding::json(&completion());
    let sent = json!({
        "model": "local-model",
        "messages": [
            {"role": "user", "content": "weather?"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "c1", "type": "function", "function": {"name": "get", "arguments": "{}"}}]},
            {"role": "tool", "tool_call_id": "c1", "content": "sunny"}
        ]
    });

    let (status, _, _) = send(app(&backend), post(&sent)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(backend.forwarded(), vec![sent]);
}

#[tokio::test]
async fn an_image_part_is_accepted() {
    let backend = Forwarding::json(&completion());
    let sent = json!({
        "model": "local-model",
        "messages": [{"role": "user", "content": [
            {"type": "text", "text": "what is this?"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}]}]
    });

    let (status, _, _) = send(app(&backend), post(&sent)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(backend.forwarded(), vec![sent]);
}

#[tokio::test]
async fn streamed_tool_call_deltas_pass_through_and_done_ends_the_stream() {
    let first = json!({"id": "x", "choices": [{"index": 0, "delta": {"tool_calls": [
        {"index": 0, "id": "c1", "type": "function", "function": {"name": "get", "arguments": ""}}]}, "finish_reason": null}]});
    let second = json!({"id": "x", "choices": [{"index": 0, "delta": {"tool_calls": [
        {"index": 0, "function": {"arguments": "{\"a\":1}"}}]}, "finish_reason": null}]});
    let last =
        json!({"id": "x", "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]});
    let frames: Vec<String> = [&first, &second, &last]
        .iter()
        .map(|chunk| format!("data: {chunk}\n\n"))
        .collect();
    let refs: Vec<&str> = frames.iter().map(String::as_str).collect();
    // The upstream never sends [DONE].
    let backend = Forwarding::replying(&refs);
    let sent = json!({"model": "local-model", "stream": true, "tools": [{"type": "function"}],
        "messages": [{"role": "user", "content": "go"}]});

    let (status, headers, text) = send(app(&backend), post(&sent)).await;
    let (chunks, done) = read_stream(&text);

    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "text/event-stream");
    assert!(done);
    assert_eq!(chunks.len(), 3);
    assert_eq!(
        chunks[0]["choices"][0]["delta"]["tool_calls"],
        first["choices"][0]["delta"]["tool_calls"]
    );
    assert_eq!(
        chunks[1]["choices"][0]["delta"]["tool_calls"],
        second["choices"][0]["delta"]["tool_calls"]
    );
    assert_eq!(chunks[2]["choices"][0]["finish_reason"], "tool_calls");
    assert!(chunks.iter().all(|chunk| chunk["model"] == "local-model"));
}

#[tokio::test]
async fn include_usage_gets_a_final_usage_chunk_when_the_upstream_sends_none() {
    let text = json!({"id": "x", "choices": [{"index": 0, "delta": {"content": "hi"}, "finish_reason": null}],
        "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6}});
    let stop = json!({"id": "x", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
    let a = format!("data: {text}\n\n");
    let b = format!("data: {stop}\n\ndata: [DONE]\n\n");
    let backend = Forwarding::replying(&[&a, &b]);
    let sent = json!({"model": "local-model", "stream": true, "stream_options": {"include_usage": true},
        "tools": [{"type": "function"}], "messages": [{"role": "user", "content": "go"}]});

    let (_, _, body) = send(app(&backend), post(&sent)).await;
    let (chunks, done) = read_stream(&body);

    assert!(done);
    assert!(body.ends_with("data: [DONE]\n\n"));
    let last = chunks.last().cloned().unwrap_or_default();
    assert_eq!(last["choices"], json!([]));
    assert_eq!(last["usage"]["total_tokens"], 6);
    // Only one [DONE], and it comes after the usage chunk.
    assert_eq!(body.matches("[DONE]").count(), 1);
}

#[tokio::test]
async fn a_usage_chunk_from_the_upstream_is_not_doubled() {
    let text = json!({"id": "x", "choices": [{"index": 0, "delta": {"content": "hi"}, "finish_reason": null}]});
    let usage = json!({"id": "x", "choices": [], "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}});
    let a = format!("data: {text}\n\ndata: {usage}\n\ndata: [DONE]\n\n");
    let backend = Forwarding::replying(&[&a]);
    let sent = json!({"model": "local-model", "stream": true, "stream_options": {"include_usage": true},
        "tools": [{"type": "function"}], "messages": [{"role": "user", "content": "go"}]});

    let (_, _, body) = send(app(&backend), post(&sent)).await;
    let (chunks, _) = read_stream(&body);

    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[1]["usage"]["total_tokens"], 2);
}

#[tokio::test]
async fn draggy_agent_forces_agent_mode_even_with_tools() {
    let backend = Forwarding::json(&completion());
    let sent = json!({"model": "draggy-agent", "tools": [{"type": "function"}],
        "messages": [{"role": "user", "content": "hi"}]});

    let (status, _, text) = send(app(&backend), post(&sent)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&text)["choices"][0]["message"]["content"], "agent");
    assert!(backend.forwarded().is_empty());
}

#[tokio::test]
async fn a_plain_request_follows_the_default_mode() {
    let backend = Forwarding::json(&completion());
    let sent = json!({"model": "local-model", "messages": [{"role": "user", "content": "hi"}]});
    let model_first = TestEnv {
        mode: Mode::Model,
        wait: Duration::from_millis(100),
        settings: ApiSettings::default(),
        logged: Arc::default(),
    };

    let (_, _, text) = send(
        router(DEFAULT_PORT, backend.clone(), model_first),
        post(&sent),
    )
    .await;
    assert_eq!(json_of(&text)["choices"][0]["message"]["content"], "ok");
    assert_eq!(backend.forwarded().len(), 1);

    let (_, _, text) = send(app(&backend), post(&sent)).await;
    assert_eq!(json_of(&text)["choices"][0]["message"]["content"], "agent");
    assert_eq!(backend.forwarded().len(), 1);
}

#[tokio::test]
async fn max_completion_tokens_is_copied_to_max_tokens() {
    let backend = Forwarding::json(&completion());
    let alias = json!({"model": "local-model", "max_completion_tokens": 77, "tools": [{"type": "function"}],
        "messages": [{"role": "user", "content": "hi"}]});
    let both = json!({"model": "local-model", "max_completion_tokens": 77, "max_tokens": 5,
        "tools": [{"type": "function"}], "messages": [{"role": "user", "content": "hi"}]});

    send(app(&backend), post(&alias)).await;
    send(app(&backend), post(&both)).await;
    let seen = backend.forwarded();

    assert_eq!(seen[0]["max_tokens"], 77);
    assert_eq!(seen[0]["max_completion_tokens"], 77);
    assert_eq!(seen[1]["max_tokens"], 5);
}

#[tokio::test]
async fn a_model_mode_body_gets_a_light_check_only() {
    let backend = Forwarding::json(&completion());
    let bad_role = json!({"model": "m", "tools": [{"type": "function"}],
        "messages": [{"role": "robot", "content": "hi"}]});
    let none = json!({"model": "m", "tools": [{"type": "function"}], "messages": []});

    let (status, _, text) = send(app(&backend), post(&bad_role)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        json_of(&text)["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("messages[0].role")
    );
    let (status, _, _) = send(app(&backend), post(&none)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(backend.forwarded().is_empty());
}

#[tokio::test]
async fn an_upstream_error_keeps_its_status_and_gets_a_type() {
    let mut backend = Forwarding::json(&json!({"error": {"kind": "x", "message": "no model"}}));
    backend.status = 404;
    let sent = json!({"model": "m", "tools": [{"type": "function"}],
        "messages": [{"role": "user", "content": "hi"}]});

    let (status, _, text) = send(app(&backend), post(&sent)).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json_of(&text)["error"]["message"], "no model");
    assert_eq!(json_of(&text)["error"]["type"], "invalid_request_error");
}

fn tools_request() -> Value {
    json!({"model": "local-model", "tools": [{"type": "function"}],
        "messages": [{"role": "user", "content": "hi"}]})
}

#[tokio::test]
async fn a_request_waits_for_a_free_slot_and_is_then_answered() {
    let (release_tx, release_rx) = watch::channel(false);
    let mut backend = Forwarding::json(&completion());
    backend.release = Some(release_rx);
    let waiting = TestEnv {
        mode: Mode::Agent,
        wait: Duration::from_secs(5),
        settings: ApiSettings::default(),
        logged: Arc::default(),
    };
    let app = router(DEFAULT_PORT, backend.clone(), waiting);

    let handles: Vec<_> = (0..3)
        .map(|_| tokio::spawn(app.clone().oneshot(post(&tools_request()))))
        .collect();
    // Two are in the model, and the third is waiting.
    for _ in 0..200 {
        if backend.forwarded().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(backend.forwarded().len(), 2);

    release_tx.send_replace(true);
    for handle in handles {
        let response = handle
            .await
            .unwrap_or_else(|error| panic!("task failed: {error}"))
            .unwrap_or_else(|never: Infallible| match never {});
        assert_eq!(response.status(), StatusCode::OK);
    }
    assert_eq!(backend.forwarded().len(), 3);
}

#[tokio::test]
async fn a_request_that_waits_too_long_gets_429_with_retry_after() {
    let (_release_tx, release_rx) = watch::channel(false);
    let mut backend = Forwarding::json(&completion());
    backend.release = Some(release_rx);
    let app = router(DEFAULT_PORT, backend.clone(), env());

    let _held: Vec<_> = (0..2)
        .map(|_| tokio::spawn(app.clone().oneshot(post(&tools_request()))))
        .collect();
    for _ in 0..200 {
        if backend.forwarded().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let (status, headers, text) = send(app, post(&tools_request())).await;

    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key("retry-after"));
    assert_eq!(json_of(&text)["error"]["type"], "rate_limit_error");
}

fn with_settings(patch: Value) -> TestEnv {
    TestEnv {
        settings: ApiSettings::default().patched(&patch),
        ..env()
    }
}

fn plain() -> Value {
    json!({"model": "gpt-4o", "messages": [{"role": "user", "content": "hi"}], "tools": [{"type": "function"}]})
}

#[tokio::test]
async fn an_alias_is_applied_before_routing() {
    let backend = Forwarding::json(&completion());
    let env = with_settings(json!({"aliases": {"gpt-4o": "qwen"}}));

    send(router(DEFAULT_PORT, backend.clone(), env), post(&plain())).await;

    assert_eq!(
        backend.asked.lock().unwrap().clone(),
        vec!["qwen".to_owned()]
    );
}

#[tokio::test]
async fn an_alias_stands_for_its_model_on_every_route() {
    let auth = || ("authorization", format!("Bearer {KEY}"));
    let chat = json!({"model": "mine", "max_tokens": 5, "tools": [{"type": "function"}],
        "messages": [{"role": "user", "content": "hi"}]});
    let mut messages = chat.clone();
    messages["tools"] = json!([]);
    for (path, body) in [
        (PATH, chat),
        ("/v1/messages", messages),
        ("/v1/responses", json!({"model": "mine", "input": "hi"})),
        ("/v1/completions", json!({"model": "mine", "prompt": "hi"})),
    ] {
        let backend = Forwarding::json(&completion());
        let app = router(
            DEFAULT_PORT,
            backend.clone(),
            with_settings(json!({"aliases": {"mine": "qwen"}})),
        );
        let (_, _, text) = send(app, post_to(path, auth(), &body)).await;
        let asked = backend.asked.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(*asked, ["qwen"], "{path}: {text}");
    }
}

#[tokio::test]
async fn the_system_prompt_and_sampling_defaults_reach_the_model() {
    let backend = Forwarding::json(&completion());
    let env = with_settings(json!({
        "systemPrompt": "Be brief.",
        "sampling": {"temperature": 0.3, "top_k": 20}
    }));
    let mut sent = plain();
    sent["temperature"] = json!(1.0);

    send(router(DEFAULT_PORT, backend.clone(), env), post(&sent)).await;

    let seen = backend.forwarded();
    assert_eq!(
        seen[0]["messages"][0],
        json!({"role": "system", "content": "Be brief."})
    );
    assert_eq!(seen[0]["temperature"], json!(1.0));
    assert_eq!(seen[0]["top_k"], json!(20));
}

#[tokio::test]
async fn reasoning_is_stripped_from_a_whole_reply_when_off() {
    let reply = json!({"choices": [{"message": {"role": "assistant", "content": "ok", "reasoning_content": "hm"}}]});
    let backend = Forwarding::json(&reply);

    let (_, _, text) = send(
        router(
            DEFAULT_PORT,
            backend.clone(),
            with_settings(json!({"sendReasoning": false})),
        ),
        post(&plain()),
    )
    .await;
    assert!(
        json_of(&text)["choices"][0]["message"]
            .get("reasoning_content")
            .is_none()
    );

    let (_, _, text) = send(app(&backend), post(&plain())).await;
    assert_eq!(
        json_of(&text)["choices"][0]["message"]["reasoning_content"],
        "hm"
    );
}

#[tokio::test]
async fn reasoning_is_stripped_from_streamed_deltas_when_off() {
    let backend = Forwarding::replying(&[
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hm\",\"content\":\"a\"}}]}

",
        "data: [DONE]

",
    ]);
    let mut sent = plain();
    sent["stream"] = json!(true);

    let (_, _, text) = send(
        router(
            DEFAULT_PORT,
            backend,
            with_settings(json!({"sendReasoning": false})),
        ),
        post(&sent),
    )
    .await;
    let (chunks, done) = read_stream(&text);

    assert!(done);
    assert_eq!(chunks[0]["choices"][0]["delta"], json!({"content": "a"}));
}

#[tokio::test]
async fn a_body_past_the_configured_limit_is_refused() {
    let backend = Forwarding::json(&completion());
    let mut sent = plain();
    sent["pad"] = json!("x".repeat(1024 * 1024 + 10));

    let (status, _, _) = send(app(&backend), post(&sent)).await;
    assert_eq!(status, StatusCode::OK);

    let env = with_settings(json!({"maxBodyMb": 1}));
    let (status, _, _) = send(router(DEFAULT_PORT, backend, env), post(&sent)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

fn post_to(path: &str, key_header: (&str, String), body: &Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("host", format!("127.0.0.1:{DEFAULT_PORT}"))
        .header(key_header.0, key_header.1)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap_or_else(|error| panic!("bad request: {error}"))
}

#[tokio::test]
async fn responses_route_translates_the_body_and_the_reply() {
    let backend = Forwarding::json(&completion());
    let sent =
        json!({"model": "gpt-4o", "instructions": "Be brief.", "input": "hi", "store": true});

    let request = post_to(
        "/v1/responses",
        ("authorization", format!("Bearer {KEY}")),
        &sent,
    );
    let (status, _, text) = send(app(&backend), request).await;
    let reply: Value = serde_json::from_str(&text).unwrap_or_default();

    assert_eq!(status, StatusCode::OK);
    assert_eq!(reply["object"], "response");
    assert_eq!(reply["output"][0]["content"][0]["text"], "ok");
    assert_eq!(reply["usage"]["total_tokens"], 4);
    let forwarded = backend.forwarded();
    assert_eq!(
        forwarded[0]["messages"][0],
        json!({"role": "system", "content": "Be brief."})
    );
    assert_eq!(forwarded[0]["model"], "local-model");
}

#[tokio::test]
async fn responses_route_streams_events() {
    let chunk = json!({"id": "x", "choices": [{"index": 0, "delta": {"content": "Hi"}, "finish_reason": "stop"}]});
    let usage =
        json!({"id": "x", "choices": [], "usage": {"prompt_tokens": 2, "completion_tokens": 1}});
    let frames = [
        format!("data: {chunk}\n\n"),
        format!("data: {usage}\n\n"),
        "data: [DONE]\n\n".to_owned(),
    ];
    let refs: Vec<&str> = frames.iter().map(String::as_str).collect();
    let backend = Forwarding::replying(&refs);
    let sent = json!({"model": "m", "input": "hi", "stream": true});

    let request = post_to(
        "/v1/responses",
        ("authorization", format!("Bearer {KEY}")),
        &sent,
    );
    let (status, _, text) = send(app(&backend), request).await;

    assert_eq!(status, StatusCode::OK);
    assert!(text.starts_with("event: response.created\n"));
    assert!(text.contains("event: response.output_text.delta\n"));
    assert!(text.trim_end().ends_with('}'));
    assert!(text.contains("event: response.completed\n"));
    assert_eq!(
        backend.forwarded()[0]["stream_options"],
        json!({"include_usage": true})
    );
}

fn call_to(method: &str, path: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("127.0.0.1:{DEFAULT_PORT}"))
        .header("authorization", format!("Bearer {KEY}"))
        .body(Body::empty())
        .unwrap_or_else(|error| panic!("bad request: {error}"))
}

#[tokio::test]
async fn an_unknown_previous_response_id_is_a_404() {
    let backend = Forwarding::json(&completion());
    let sent = json!({"model": "m", "input": "hi", "previous_response_id": "resp_1"});

    let request = post_to(
        "/v1/responses",
        ("authorization", format!("Bearer {KEY}")),
        &sent,
    );
    let (status, _, text) = send(app(&backend), request).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    let error = &json_of(&text)["error"];
    assert_eq!(error["code"], "previous_response_not_found");
    assert_eq!(error["param"], "previous_response_id");
    assert!(backend.forwarded().is_empty());
}

#[tokio::test]
async fn a_response_is_kept_and_continued() {
    let backend = Forwarding::json(&completion());
    let app = app(&backend);
    let first = json!({"model": "m", "instructions": "Old rules.", "input": "one"});
    let auth = || ("authorization", format!("Bearer {KEY}"));
    let (_, _, text) = send(app.clone(), post_to("/v1/responses", auth(), &first)).await;
    let id = json_of(&text)["id"].as_str().unwrap_or_default().to_owned();

    let second = json!({"model": "m", "input": "two", "previous_response_id": id, "instructions": "New rules."});
    let (status, _, text) = send(app.clone(), post_to("/v1/responses", auth(), &second)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&text)["previous_response_id"], json!(id));
    let sent = &backend.forwarded()[1]["messages"];
    assert_eq!(
        *sent,
        json!([
            {"role": "system", "content": "New rules."},
            {"role": "user", "content": "one"},
            {"role": "assistant", "content": "ok"},
            {"role": "user", "content": "two"},
        ])
    );

    let (status, _, text) = send(app.clone(), call_to("GET", &format!("/v1/responses/{id}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&text)["id"], json!(id));

    let (_, _, text) = send(
        app.clone(),
        call_to("GET", &format!("/v1/responses/{id}/input_items")),
    )
    .await;
    let list = json_of(&text);
    assert_eq!(list["object"], "list");
    assert_eq!(list["data"][0]["content"][0]["text"], "two");

    let (status, _, text) = send(
        app.clone(),
        call_to("DELETE", &format!("/v1/responses/{id}")),
    )
    .await;
    assert_eq!(
        (status, json_of(&text)["deleted"].clone()),
        (StatusCode::OK, json!(true))
    );
    let (status, _, _) = send(app, call_to("GET", &format!("/v1/responses/{id}"))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn store_false_keeps_nothing_and_a_stream_is_kept() {
    let chunk = json!({"id": "x", "choices": [{"index": 0, "delta": {"content": "Hi"}, "finish_reason": "stop"}]});
    let frames = [format!("data: {chunk}\n\n"), "data: [DONE]\n\n".to_owned()];
    let refs: Vec<&str> = frames.iter().map(String::as_str).collect();
    let backend = Forwarding::replying(&refs);
    let app = app(&backend);
    let auth = || ("authorization", format!("Bearer {KEY}"));

    let hidden = json!({"model": "m", "input": "hi", "stream": true, "store": false});
    let (_, _, text) = send(app.clone(), post_to("/v1/responses", auth(), &hidden)).await;
    let id = format!("resp_{}", "ab".repeat(12));
    assert!(text.contains(&id));
    let (status, _, _) = send(app.clone(), call_to("GET", &format!("/v1/responses/{id}"))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let kept = json!({"model": "m", "input": "hi", "stream": true});
    send(app.clone(), post_to("/v1/responses", auth(), &kept)).await;
    let (_, _, text) = send(app, call_to("GET", &format!("/v1/responses/{id}"))).await;
    assert_eq!(json_of(&text)["output"][0]["content"][0]["text"], "Hi");
}

#[tokio::test]
async fn messages_route_takes_x_api_key_and_answers_in_the_anthropic_shape() {
    let backend = Forwarding::json(&completion());
    let sent = json!({"model": "claude-sonnet-4", "max_tokens": 10, "messages": [{"role": "user", "content": "hi"}]});

    let request = post_to("/v1/messages", ("x-api-key", KEY.to_owned()), &sent);
    let (status, _, text) = send(app(&backend), request).await;
    let reply: Value = serde_json::from_str(&text).unwrap_or_default();

    assert_eq!(status, StatusCode::OK);
    assert_eq!(reply["type"], "message");
    assert_eq!(reply["content"][0], json!({"type": "text", "text": "ok"}));
    assert_eq!(reply["stop_reason"], "end_turn");
    assert_eq!(
        reply["usage"],
        json!({"input_tokens": 3, "output_tokens": 1})
    );
    assert_eq!(
        backend
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone(),
        vec!["claude-sonnet-4"]
    );
}

#[tokio::test]
async fn messages_route_errors_use_the_anthropic_shape() {
    let backend = Forwarding::json(&completion());

    let request = post_to(
        "/v1/messages",
        ("x-api-key", "wrong".to_owned()),
        &json!({}),
    );
    let (status, _, text) = send(app(&backend), request).await;
    let reply: Value = serde_json::from_str(&text).unwrap_or_default();

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(reply["type"], "error");
    assert_eq!(reply["error"]["type"], "authentication_error");
}

#[tokio::test]
async fn count_tokens_estimates_without_calling_the_model() {
    let backend = Forwarding::json(&completion());
    let sent = json!({"model": "m", "messages": [{"role": "user", "content": "hello there"}]});

    let request = post_to(
        "/v1/messages/count_tokens",
        ("x-api-key", KEY.to_owned()),
        &sent,
    );
    let (status, _, text) = send(app(&backend), request).await;
    let reply: Value = serde_json::from_str(&text).unwrap_or_default();

    assert_eq!(status, StatusCode::OK);
    assert!(reply["input_tokens"].as_u64().unwrap_or(0) > 0);
    assert!(backend.forwarded().is_empty());
}

#[tokio::test]
async fn one_model_is_read_by_id() {
    let backend = Forwarding::json(&completion());
    let get = |id: &str| {
        Request::builder()
            .method("GET")
            .uri(format!("/v1/models/{id}"))
            .header("host", format!("127.0.0.1:{DEFAULT_PORT}"))
            .header("authorization", format!("Bearer {KEY}"))
            .body(Body::empty())
            .unwrap_or_else(|error| panic!("bad request: {error}"))
    };

    let (found, _, text) = send(app(&backend), get("local-model")).await;
    let (missing, _, _) = send(app(&backend), get("nope")).await;

    assert_eq!(found, StatusCode::OK);
    assert!(text.contains("\"id\":\"local-model\""));
    assert_eq!(missing, StatusCode::NOT_FOUND);
}

fn searching(query: &str) -> Value {
    let arguments = json!({"query": query}).to_string();
    let call = json!({"id": "call_s", "type": "function", "function": {"name": "web_search", "arguments": arguments}});
    json!({
        "id": "chatcmpl-s", "object": "chat.completion",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": null, "tool_calls": [call]}, "finish_reason": "tool_calls"}],
        "usage": {"prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7},
    })
}

fn answering(text: &str) -> Value {
    json!({
        "id": "chatcmpl-a", "object": "chat.completion",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 9, "completion_tokens": 3, "total_tokens": 12},
    })
}

fn sse_events(text: &str) -> Vec<(String, Value)> {
    text.split("\n\n")
        .filter_map(|frame| {
            let name = frame
                .lines()
                .find_map(|line| line.strip_prefix("event: "))?;
            let data = frame.lines().find_map(|line| line.strip_prefix("data: "))?;
            Some((name.to_owned(), json_of(data)))
        })
        .collect()
}

#[tokio::test]
async fn responses_web_search_runs_and_is_reported() {
    let backend = Forwarding::replying(&[]).then(&[searching("rust news"), answering("Done.")]);
    let sent = json!({"model": "m", "input": "news?", "tools": [{"type": "web_search_preview"}]});
    let request = post_to(
        "/v1/responses",
        ("authorization", format!("Bearer {KEY}")),
        &sent,
    );
    let (status, _, text) = send(app(&backend), request).await;

    assert_eq!(status, StatusCode::OK);
    let reply = json_of(&text);
    assert_eq!(reply["output"][0]["type"], "web_search_call");
    assert_eq!(reply["output"][0]["action"]["query"], "rust news");
    assert_eq!(
        reply["output"][0]["action"]["sources"][0]["url"],
        "https://example.com/a"
    );
    assert_eq!(reply["output"][1]["content"][0]["text"], "Done.");
    assert_eq!(reply["usage"]["input_tokens"], 14);
    assert_eq!(backend.searched(), ["rust news"]);
    let second = &backend.forwarded()[1]["messages"];
    assert_eq!(second[1]["tool_calls"][0]["id"], "call_s");
    assert_eq!(second[2]["role"], "tool");
    assert!(
        second[2]["content"]
            .as_str()
            .unwrap_or_default()
            .contains("https://example.com/a")
    );
}

#[tokio::test]
async fn responses_web_search_streams_its_items_first() {
    let backend = Forwarding::replying(&[]).then(&[searching("q"), answering("Done.")]);
    let sent =
        json!({"model": "m", "input": "x", "stream": true, "tools": [{"type": "web_search"}]});
    let request = post_to(
        "/v1/responses",
        ("authorization", format!("Bearer {KEY}")),
        &sent,
    );
    let (_, _, text) = send(app(&backend), request).await;

    let names: Vec<String> = sse_events(&text)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let searching_at = names
        .iter()
        .position(|n| n == "response.web_search_call.searching");
    let text_at = names.iter().position(|n| n == "response.output_text.delta");
    assert!(
        searching_at.is_some() && searching_at < text_at,
        "{names:?}"
    );
    assert_eq!(names.last().map(String::as_str), Some("response.completed"));
}

#[tokio::test]
async fn messages_web_search_adds_server_blocks() {
    let backend = Forwarding::replying(&[]).then(&[searching("q"), answering("Done.")]);
    let sent = json!({
        "model": "m", "max_tokens": 50, "messages": [{"role": "user", "content": "x"}],
        "tools": [{"type": "web_search_20250305", "name": "web_search", "max_uses": 3}],
    });
    let request = post_to("/v1/messages", ("x-api-key", KEY.to_owned()), &sent);
    let (_, _, text) = send(app(&backend), request).await;

    let reply = json_of(&text);
    assert_eq!(reply["content"][0]["type"], "server_tool_use");
    assert_eq!(reply["content"][1]["type"], "web_search_tool_result");
    assert_eq!(reply["content"][1]["content"][0]["title"], "About q");
    assert_eq!(reply["content"][2]["text"], "Done.");
    assert_eq!(reply["usage"]["server_tool_use"]["web_search_requests"], 1);
}

#[tokio::test]
async fn max_uses_and_the_setting_stop_a_search() {
    let sent = json!({
        "model": "m", "max_tokens": 50, "messages": [{"role": "user", "content": "x"}],
        "tools": [{"type": "web_search_20250305", "name": "web_search", "max_uses": 1}],
    });
    let backend =
        Forwarding::replying(&[]).then(&[searching("a"), searching("b"), answering("Done.")]);
    let request = post_to("/v1/messages", ("x-api-key", KEY.to_owned()), &sent);
    let (_, _, text) = send(app(&backend), request).await;
    assert_eq!(backend.searched(), ["a"]);
    // After the one allowed search the tool is no longer offered.
    assert!(backend.forwarded()[1].get("tools").is_none());
    assert_eq!(json_of(&text)["content"].as_array().map(Vec::len), Some(3));

    let backend = Forwarding::replying(&[]).then(&[searching("a"), answering("Done.")]);
    let router = router(
        DEFAULT_PORT,
        backend.clone(),
        with_settings(json!({"agentWebTools": false})),
    );
    let request = post_to("/v1/messages", ("x-api-key", KEY.to_owned()), &sent);
    let (_, _, text) = send(router, request).await;
    assert!(backend.searched().is_empty());
    assert_eq!(
        json_of(&text)["content"][1]["content"]["error_code"],
        "unavailable"
    );
}

#[tokio::test]
async fn a_client_function_call_beats_a_search() {
    let call =
        json!({"id": "c1", "type": "function", "function": {"name": "mine", "arguments": "{}"}});
    let mut mixed = searching("q");
    if let Some(calls) = mixed["choices"][0]["message"]["tool_calls"].as_array_mut() {
        calls.push(call);
    }
    let backend = Forwarding::replying(&[]).then(&[mixed]);
    let sent = json!({
        "model": "m", "input": "x",
        "tools": [{"type": "web_search"}, {"type": "function", "name": "mine", "parameters": {"type": "object"}}],
    });
    let request = post_to(
        "/v1/responses",
        ("authorization", format!("Bearer {KEY}")),
        &sent,
    );
    let (_, _, text) = send(app(&backend), request).await;

    let output = json_of(&text)["output"].clone();
    assert_eq!(output.as_array().map(Vec::len), Some(1), "{output}");
    assert_eq!(output[0]["name"], "mine");
    assert!(backend.searched().is_empty());
}

#[tokio::test]
async fn messages_stop_sequences_are_matched_here() {
    let backend = Forwarding::replying(&[]).then(&[answering("one END two")]);
    let sent = json!({
        "model": "m", "max_tokens": 50, "stop_sequences": ["END"],
        "messages": [{"role": "user", "content": "x"}],
    });
    let request = post_to("/v1/messages", ("x-api-key", KEY.to_owned()), &sent);
    let (_, _, text) = send(app(&backend), request).await;

    assert!(backend.forwarded()[0].get("stop").is_none());
    let reply = json_of(&text);
    assert_eq!(reply["stop_reason"], "stop_sequence");
    assert_eq!(reply["stop_sequence"], "END");
    assert_eq!(reply["content"][0]["text"], "one ");
}

#[tokio::test]
async fn count_tokens_uses_the_models_own_count_for_local_models() {
    let backend = Forwarding::replying(&[]).counting(42);
    let count = |model: &str| {
        let sent = json!({"model": model, "messages": [{"role": "user", "content": "x"}]});
        post_to(
            "/v1/messages/count_tokens",
            ("x-api-key", KEY.to_owned()),
            &sent,
        )
    };
    let (_, _, text) = send(app(&backend), count("local-model")).await;
    assert_eq!(json_of(&text)["input_tokens"], 42);
    let (_, _, text) = send(app(&backend), count("@cloud/model")).await;
    assert_ne!(json_of(&text)["input_tokens"], 42);
}

#[tokio::test]
async fn a_messages_stream_starts_with_the_counted_input() {
    let chunk = r#"data: {"choices":[{"index":0,"delta":{"content":"Hi"},"finish_reason":null}]}

"#;
    let backend = Forwarding::replying(&[chunk]).counting(42);
    let sent = json!({"model": "m", "max_tokens": 5, "stream": true, "messages": [{"role": "user", "content": "x"}]});
    let request = post_to("/v1/messages", ("x-api-key", KEY.to_owned()), &sent);
    let (_, _, text) = send(app(&backend), request).await;
    let events = sse_events(&text);
    assert_eq!(events[0].1["message"]["usage"]["input_tokens"], 42);
    assert_eq!(
        events.last().map(|(name, _)| name.as_str()),
        Some("message_stop")
    );
}

#[tokio::test]
async fn a_streamed_reply_is_logged_with_its_tokens() {
    let chunks = [
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3,\"total_tokens\":10}}\n\n",
        "data: [DONE]\n\n",
    ];
    let backend = Forwarding::replying(&chunks);
    let environment = TestEnv {
        mode: Mode::Model,
        ..env()
    };
    let log = environment.logged.clone();
    let sent =
        json!({"model": "m", "stream": true, "messages": [{"role": "user", "content": "x"}]});
    let (_, _, text) = send(
        router(DEFAULT_PORT, backend.clone(), environment),
        post(&sent),
    )
    .await;

    // The client did not ask for usage, so it is asked of the model and kept back.
    assert_eq!(
        backend.forwarded()[0]["stream_options"]["include_usage"],
        true
    );
    assert!(!text.contains("prompt_tokens"), "{text}");
    let entries = log.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(
        (entries[0].prompt_tokens, entries[0].completion_tokens),
        (7, 3)
    );
}

#[tokio::test]
async fn an_unknown_model_is_not_found_in_the_shape_of_each_route() {
    let backend = Forwarding::json(&completion());
    let auth = || ("authorization", format!("Bearer {KEY}"));
    let chat =
        json!({"model": "nope", "max_tokens": 5, "messages": [{"role": "user", "content": "hi"}]});
    let input = json!({"model": "nope", "input": "hi"});
    let prompt = json!({"model": "nope", "prompt": "hi"});

    for (path, body) in [
        (PATH, &chat),
        ("/v1/responses", &input),
        ("/v1/completions", &prompt),
    ] {
        let (status, _, text) = send(app(&backend), post_to(path, auth(), body)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        let error = &json_of(&text)["error"];
        assert_eq!(error["code"], "model_not_found");
        assert_eq!(error["param"], "model");
    }

    let (status, _, text) = send(app(&backend), post_to("/v1/messages", auth(), &chat)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json_of(&text)["type"], "error");
    assert_eq!(json_of(&text)["error"]["type"], "not_found_error");
    let asked = backend.asked.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(asked.is_empty(), "{asked:?}");
}

#[tokio::test]
async fn names_that_clients_send_by_default_are_answered() {
    for (name, status) in [
        ("", StatusCode::OK),
        ("default", StatusCode::OK),
        ("default_model", StatusCode::OK),
        ("GPT-4", StatusCode::OK),
        ("gpt-3.5-turbo", StatusCode::OK),
        ("chatgpt-4o-latest", StatusCode::OK),
        ("o3-mini", StatusCode::OK),
        ("claude-sonnet-4-5", StatusCode::OK),
        ("@account/anything", StatusCode::OK),
        ("gpt-oss-20b", StatusCode::NOT_FOUND),
        ("claudette", StatusCode::NOT_FOUND),
    ] {
        let backend = Forwarding::json(&completion());
        let mut sent = plain();
        sent["model"] = json!(name);
        let (got, _, _) = send(app(&backend), post(&sent)).await;
        assert_eq!(got, status, "{name}");
    }
}
