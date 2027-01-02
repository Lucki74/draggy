use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::*;
use crate::catalog::Catalog;
use crate::http::{ByteStream, HttpHead, HttpResponse, Method};
use crate::registry::{AddArgs, Patch, Unread};

#[derive(Default)]
struct Kv(HashMap<String, String>);

impl KvStore for Kv {
    fn get(&self, key: &str) -> Result<Option<String>, Unread> {
        Ok(self.0.get(key).cloned())
    }
    fn set(&mut self, key: &str, value: &str) -> bool {
        self.0.insert(key.to_owned(), value.to_owned());
        true
    }
}

#[derive(Default)]
struct Vault(HashMap<String, String>);

impl Keystore for Vault {
    fn available(&self) -> bool {
        true
    }
    fn get(&self, owner: &str) -> Option<String> {
        self.0.get(owner).cloned()
    }
    fn set(&mut self, owner: &str, key: Option<&str>) -> bool {
        match key {
            Some(key) => self.0.insert(owner.to_owned(), key.to_owned()),
            None => self.0.remove(owner),
        };
        true
    }
    fn remove(&mut self, owner: &str) -> bool {
        self.0.remove(owner);
        true
    }
}

/// The engine as a fake: it records each request and answers with one fixed reply, or refuses the connection.
struct Engine {
    reachable: bool,
    sent: RefCell<Vec<(String, Option<String>)>>,
}

impl HttpClient for Engine {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.sent
            .borrow_mut()
            .push((request.url.clone(), request.body.clone()));
        if !self.reachable {
            return Err(TransportError {
                message: "refused".to_owned(),
                cause_message: None,
                code: None,
            });
        }
        Ok(HttpResponse {
            status: 500,
            headers: BTreeMap::from([("x-engine".to_owned(), "llama".to_owned())]),
            body: "{\"error\":{\"code\":500}}".to_owned(),
        })
    }
}

struct Immediate;

impl Sleeper for Immediate {
    fn wait(&self, _ms: u64) -> bool {
        true
    }
}

fn registry() -> Registry<Kv, Vault> {
    let mut registry = Registry::new(Kv::default(), Vault::default(), Catalog::bundled());
    registry
        .add(AddArgs {
            provider_type: "ollama".to_owned(),
            base_url: None,
            label: None,
            headers: None,
        })
        .ok();
    registry
}

fn request(method: &str, url: &str, origin: Option<&str>, body: &str) -> GatewayRequest {
    GatewayRequest {
        method: method.to_owned(),
        url: url.to_owned(),
        origin: origin.map(str::to_owned),
        request_id: None,
        content_type: None,
        body: body.to_owned(),
    }
}

#[test]
fn reads_the_model_and_splits_a_reference_at_its_first_slash() {
    assert_eq!(requested_model("not json"), "");
    assert_eq!(requested_model("{\"model\":\"@a/b/c\"}"), "@a/b/c");
    assert_eq!(parse_ref("@a/b/c"), Some(("a", "b/c")));
    assert_eq!(parse_ref("@/x"), None);
    assert_eq!(parse_ref("@x"), None);
}

#[test]
fn passes_the_engine_through_unchanged_at_whichever_port_it_is_on() {
    let registry = registry();
    let engine = Engine {
        reachable: true,
        sent: RefCell::new(Vec::new()),
    };
    let port = Cell::new(9_u16);
    let allowed = |origin: &str| origin == "app://draggy";
    let engine_port = || port.get();
    let clock = || 0_u64;
    let gateway = Gateway {
        registry: &registry,
        http: &engine,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let body = "{\"model\":\"m.gguf\"}";
    let reply = gateway.handle(&request(
        "POST",
        "draggy-ai://chat",
        Some("app://draggy"),
        body,
    ));
    let reply = reply.expect("the engine answers");
    assert_eq!(reply.status, 500);
    assert_eq!(
        reply.headers.get("x-engine").map(String::as_str),
        Some("llama")
    );
    assert_eq!(reply.body, "{\"error\":{\"code\":500}}");
    assert_eq!(
        engine.sent.borrow()[0],
        (
            "http://127.0.0.1:9/v1/chat/completions".to_owned(),
            Some(body.to_owned())
        )
    );
    port.set(12);
    assert!(
        gateway
            .handle(&request("POST", "draggy-ai://chat", None, body))
            .is_ok()
    );
    assert_eq!(
        engine.sent.borrow()[1].0,
        "http://127.0.0.1:12/v1/chat/completions"
    );
}

#[test]
fn completions_go_to_the_engine_route_and_refuse_cloud_models() {
    let registry = registry();
    let engine = Engine {
        reachable: true,
        sent: RefCell::new(Vec::new()),
    };
    let allowed = |_: &str| true;
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let gateway = Gateway {
        registry: &registry,
        http: &engine,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let local = "{\"model\":\"m.gguf\"}";
    assert!(
        gateway
            .handle(&request("POST", "draggy-ai://completions", None, local))
            .is_ok()
    );
    assert_eq!(
        engine.sent.borrow()[0].0,
        "http://127.0.0.1:9/v1/completions"
    );
    let cloud = gateway.handle(&request(
        "POST",
        "draggy-ai://completions",
        None,
        "{\"model\":\"@a/b\"}",
    ));
    assert_eq!(cloud.map(|r| r.status), Ok(400));
    assert_eq!(engine.sent.borrow().len(), 1);
    assert!(
        gateway
            .handle(&request(
                "POST",
                "draggy-ai://tokenize",
                None,
                "{\"content\":\"x\"}"
            ))
            .is_ok()
    );
    assert_eq!(engine.sent.borrow()[1].0, "http://127.0.0.1:9/tokenize");
    assert!(
        gateway
            .handle(&request(
                "POST",
                "draggy-ai://apply-template",
                None,
                "{\"messages\":[]}"
            ))
            .is_ok()
    );
    assert_eq!(
        engine.sent.borrow()[2].0,
        "http://127.0.0.1:9/apply-template"
    );
}

#[test]
fn an_unreachable_engine_is_a_network_failure_for_the_renderer() {
    let registry = registry();
    let engine = Engine {
        reachable: false,
        sent: RefCell::new(Vec::new()),
    };
    let allowed = |_: &str| true;
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let gateway = Gateway {
        registry: &registry,
        http: &engine,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    assert!(
        gateway
            .handle(&request(
                "POST",
                "draggy-ai://chat",
                None,
                "{\"model\":\"m\"}"
            ))
            .is_err()
    );
}

#[test]
fn refuses_a_foreign_origin_and_answers_only_its_own_endpoint() {
    let registry = registry();
    let engine = Engine {
        reachable: true,
        sent: RefCell::new(Vec::new()),
    };
    let allowed = |origin: &str| origin == "app://draggy";
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let gateway = Gateway {
        registry: &registry,
        http: &engine,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let refused = gateway.handle(&request(
        "POST",
        "draggy-ai://chat",
        Some("https://evil.example"),
        "{}",
    ));
    assert_eq!(refused.map(|r| r.status), Ok(403));
    let preflight = gateway.handle(&request(
        "OPTIONS",
        "draggy-ai://chat",
        Some("app://draggy"),
        "",
    ));
    assert_eq!(
        preflight.map(|r| (
            r.status,
            r.headers.get("access-control-allow-origin").cloned()
        )),
        Ok((204, Some("app://draggy".to_owned())))
    );
    let other = gateway.handle(&request(
        "POST",
        "draggy-ai://models",
        Some("app://draggy"),
        "{}",
    ));
    assert_eq!(other.map(|r| r.status), Ok(404));
    assert!(engine.sent.borrow().is_empty());
    assert_eq!(Method::Post.as_str(), "POST");
}

/// A body that hands out its chunks one at a time, and records each pull and any cancel.
struct Chunked {
    chunks: VecDeque<Vec<u8>>,
    pulls: Rc<Cell<u32>>,
    cancelled: Rc<Cell<bool>>,
}

impl ByteStream for Chunked {
    fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        self.pulls.set(self.pulls.get() + 1);
        Ok(self.chunks.pop_front())
    }

    fn cancel(&mut self) {
        self.cancelled.set(true);
        self.chunks.clear();
    }
}

/// The network as a streaming client: every request opens a body with the same chunks, and is recorded.
struct Streamed {
    status: u16,
    chunks: Vec<Vec<u8>>,
    sent: RefCell<Vec<HttpRequest>>,
    pulls: Rc<Cell<u32>>,
    cancelled: Rc<Cell<bool>>,
}

impl Streamed {
    fn new(status: u16, chunks: &[&str]) -> Self {
        Self {
            status,
            chunks: chunks.iter().map(|c| c.as_bytes().to_vec()).collect(),
            sent: RefCell::new(Vec::new()),
            pulls: Rc::new(Cell::new(0)),
            cancelled: Rc::new(Cell::new(false)),
        }
    }
}

impl HttpClient for Streamed {
    fn send(&self, _request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        Err(TransportError {
            message: "not buffered".to_owned(),
            cause_message: None,
            code: None,
        })
    }

    fn open(
        &self,
        request: &HttpRequest,
    ) -> Result<(HttpHead, Box<dyn ByteStream>), TransportError> {
        self.sent.borrow_mut().push(request.clone());
        let head = HttpHead {
            status: self.status,
            headers: BTreeMap::from([("content-type".to_owned(), "text/event-stream".to_owned())]),
        };
        let body = Chunked {
            chunks: self.chunks.clone().into(),
            pulls: Rc::clone(&self.pulls),
            cancelled: Rc::clone(&self.cancelled),
        };
        Ok((head, Box::new(body)))
    }
}

/// A reader that takes `accept` chunks and then goes away, as a renderer does when it stops reading.
struct Reader {
    accept: usize,
    head: Option<u16>,
    chunks: Vec<String>,
}

impl ReplySink for Reader {
    fn head(&mut self, status: u16, _headers: &BTreeMap<String, String>) {
        self.head = Some(status);
    }

    fn chunk(&mut self, bytes: &[u8]) -> bool {
        self.chunks
            .push(String::from_utf8_lossy(bytes).into_owned());
        self.chunks.len() < self.accept
    }
}

/// An account runtime that streams deltas, and stops at once when its reader has gone.
struct Turn {
    deltas: usize,
    sent: Cell<usize>,
}

impl AccountRuntime for Turn {
    fn stream(
        &self,
        _call: &AccountCall<'_>,
        sink: &mut dyn AccountSink,
    ) -> Result<(), Box<AccountFailure>> {
        for index in 0..self.deltas {
            if sink.cancelled() {
                break;
            }
            self.sent.set(self.sent.get() + 1);
            sink.delta(Delta {
                content: Some(format!("part {index}")),
                ..Delta::default()
            });
        }
        Ok(())
    }
}

/// Adds one enabled instance of a catalog type and returns its registry and id.
fn enabled(provider_type: &str) -> (Registry<Kv, Vault>, String) {
    enabled_at(provider_type, None)
}

fn enabled_at(provider_type: &str, base_url: Option<&str>) -> (Registry<Kv, Vault>, String) {
    let mut registry = Registry::new(Kv::default(), Vault::default(), Catalog::bundled());
    let added = registry
        .add(AddArgs {
            provider_type: provider_type.to_owned(),
            base_url: base_url.map(str::to_owned),
            label: None,
            headers: None,
        })
        .expect("the catalog type adds");
    if added.needs_key {
        registry
            .set_key(&added.id, "test-key")
            .expect("the key is kept");
    }
    registry
        .update(
            &added.id,
            Patch {
                enabled: Some(true),
                ..Patch::default()
            },
        )
        .expect("the instance enables");
    (registry, added.id)
}

fn ollama_line(text: &str) -> String {
    format!("{{\"message\":{{\"content\":\"{text}\"}},\"done\":false}}\n")
}

#[test]
fn the_engine_is_read_chunk_by_chunk_and_stopped_when_the_reader_goes() {
    let registry = registry();
    let net = Streamed::new(200, &["data: 1\n\n", "data: 2\n\n", "data: 3\n\n"]);
    let allowed = |_: &str| true;
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let gateway = Gateway {
        registry: &registry,
        http: &net,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let mut reader = Reader {
        accept: 2,
        head: None,
        chunks: Vec::new(),
    };
    let served = gateway.serve(
        &request(
            "POST",
            "draggy-ai://chat",
            None,
            "{\"model\":\"m.gguf\",\"stream\":true}",
        ),
        &mut reader,
    );
    assert_eq!(served, Ok(()));
    assert_eq!(reader.head, Some(200));
    assert_eq!(reader.chunks, vec!["data: 1\n\n", "data: 2\n\n"]);
    assert!(net.cancelled.get(), "the engine's request is aborted");
    assert_eq!(net.pulls.get(), 2, "the third chunk is never read");
}

#[test]
fn the_engine_gets_the_content_type_the_renderer_sent() {
    let registry = registry();
    let net = Streamed::new(200, &["{}"]);
    let allowed = |_: &str| true;
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let gateway = Gateway {
        registry: &registry,
        http: &net,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let mut sent = request("POST", "draggy-ai://chat", None, "{\"model\":\"m\"}");
    sent.content_type = Some("text/plain;charset=UTF-8".to_owned());
    assert!(gateway.handle(&sent).is_ok());
    assert_eq!(
        net.sent.borrow()[0]
            .headers
            .get("content-type")
            .map(String::as_str),
        Some("text/plain;charset=UTF-8")
    );
}

#[test]
fn a_remote_stream_is_written_as_it_arrives_and_stops_the_provider_when_the_reader_goes() {
    let (registry, id) = enabled("ollama");
    let net = Streamed::new(
        200,
        &[
            &ollama_line("Hi"),
            &ollama_line(" there"),
            &ollama_line("!"),
        ],
    );
    let allowed = |_: &str| true;
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let gateway = Gateway {
        registry: &registry,
        http: &net,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let mut reader = Reader {
        accept: 2,
        head: None,
        chunks: Vec::new(),
    };
    let body = format!("{{\"model\":\"@{id}/m\",\"stream\":true}}");
    let served = gateway.serve(
        &request("POST", "draggy-ai://chat", None, &body),
        &mut reader,
    );
    assert_eq!(served, Ok(()));
    assert_eq!(reader.head, Some(200));
    assert_eq!(reader.chunks.len(), 2, "two frames reached the reader");
    assert!(reader.chunks[0].contains("Hi"));
    assert!(net.cancelled.get(), "the provider's request is aborted");
    assert_eq!(
        net.pulls.get(),
        2,
        "the provider's last chunk is never read"
    );
}

/// Answers each request with the next scripted status, Retry-After and body, and counts the requests sent.
#[derive(Default)]
struct Replies {
    queue: RefCell<VecDeque<(u16, String)>>,
    sent: Cell<u32>,
}

impl HttpClient for Replies {
    fn send(&self, _request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        Err(TransportError {
            message: "not buffered".to_owned(),
            cause_message: None,
            code: None,
        })
    }

    fn open(
        &self,
        _request: &HttpRequest,
    ) -> Result<(HttpHead, Box<dyn ByteStream>), TransportError> {
        self.sent.set(self.sent.get() + 1);
        let (status, body) = self
            .queue
            .borrow_mut()
            .pop_front()
            .unwrap_or((200, String::new()));
        let mut headers =
            BTreeMap::from([("content-type".to_owned(), "text/event-stream".to_owned())]);
        if status == 429 {
            headers.insert("retry-after".to_owned(), "0".to_owned());
        }
        let body = Chunked {
            chunks: VecDeque::from([body.into_bytes()]),
            pulls: Rc::new(Cell::new(0)),
            cancelled: Rc::new(Cell::new(false)),
        };
        Ok((HttpHead { status, headers }, Box::new(body)))
    }
}

/// Records each wait and reports the reader gone during it, as a renderer that stops reading does.
#[derive(Default)]
struct LeavesOnWait {
    waits: Cell<u32>,
}

impl Sleeper for LeavesOnWait {
    fn wait(&self, _ms: u64) -> bool {
        self.waits.set(self.waits.get() + 1);
        false
    }
}

const RATE_LIMITED: &str = "{\"error\":{\"message\":\"Rate limit reached\"}}";

#[test]
fn a_retry_is_not_sent_when_the_reader_goes_during_its_wait() {
    let (registry, id) = enabled("ollama");
    let net = Replies::default();
    net.queue
        .borrow_mut()
        .extend([(429, RATE_LIMITED.to_owned()), (200, ollama_line("Hi"))]);
    let sleeper = LeavesOnWait::default();
    let allowed = |_: &str| true;
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let gateway = Gateway {
        registry: &registry,
        http: &net,
        sleeper: &sleeper,
        accounts: &[],
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let mut reader = Reader {
        accept: usize::MAX,
        head: None,
        chunks: Vec::new(),
    };
    let body = format!("{{\"model\":\"@{id}/m\",\"stream\":true}}");
    let served = gateway.serve(
        &request("POST", "draggy-ai://chat", None, &body),
        &mut reader,
    );
    assert_eq!(served, Ok(()));
    assert_eq!(sleeper.waits.get(), 1, "the retry waited once");
    assert_eq!(
        net.sent.get(),
        1,
        "the retry is not sent after the reader went"
    );
    assert_eq!(reader.chunks.len(), 1, "only the retry frame was written");
    assert!(reader.chunks[0].contains("retry"));
    assert!(!reader.chunks[0].contains("Hi"));
}

#[test]
fn a_retry_is_not_waited_for_when_the_reader_goes_at_its_frame() {
    let (registry, id) = enabled("ollama");
    let net = Replies::default();
    net.queue
        .borrow_mut()
        .extend([(429, RATE_LIMITED.to_owned()), (200, ollama_line("Hi"))]);
    let sleeper = LeavesOnWait::default();
    let allowed = |_: &str| true;
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let gateway = Gateway {
        registry: &registry,
        http: &net,
        sleeper: &sleeper,
        accounts: &[],
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let mut reader = Reader {
        accept: 0,
        head: None,
        chunks: Vec::new(),
    };
    let body = format!("{{\"model\":\"@{id}/m\",\"stream\":true}}");
    let served = gateway.serve(
        &request("POST", "draggy-ai://chat", None, &body),
        &mut reader,
    );
    assert_eq!(served, Ok(()));
    assert_eq!(sleeper.waits.get(), 0, "no wait once the reader has gone");
    assert_eq!(net.sent.get(), 1, "no second request");
}

#[test]
fn an_account_runtime_stops_its_turn_when_the_reader_goes() {
    let (registry, id) = enabled("chatgpt");
    let turn = Turn {
        deltas: 3,
        sent: Cell::new(0),
    };
    let runtimes: [(&str, &dyn AccountRuntime); 1] = [("codex", &turn)];
    let allowed = |_: &str| true;
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let net = Streamed::new(200, &[]);
    let gateway = Gateway {
        registry: &registry,
        http: &net,
        sleeper: &Immediate,
        accounts: &runtimes,
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let mut reader = Reader {
        accept: 1,
        head: None,
        chunks: Vec::new(),
    };
    let body = format!("{{\"model\":\"@{id}/gpt\",\"stream\":true}}");
    assert_eq!(
        gateway.serve(
            &request("POST", "draggy-ai://chat", None, &body),
            &mut reader
        ),
        Ok(())
    );
    assert_eq!(
        turn.sent.get(),
        1,
        "the runtime stops after the reader leaves"
    );
    assert!(
        net.sent.borrow().is_empty(),
        "an account never reaches the network"
    );
}

#[test]
fn a_collected_account_tool_call_drops_its_index() {
    let (registry, id) = enabled("chatgpt");
    struct Calls;
    impl AccountRuntime for Calls {
        fn stream(
            &self,
            _call: &AccountCall<'_>,
            sink: &mut dyn AccountSink,
        ) -> Result<(), Box<AccountFailure>> {
            sink.delta(Delta {
                tool_calls: vec![json!({
                    "index": 0,
                    "id": "call-1",
                    "type": "function",
                    "function": { "name": "read", "arguments": "{}" }
                })],
                ..Delta::default()
            });
            sink.finish(FinishReason::ToolCalls, Usage::default());
            Ok(())
        }
    }
    let runtimes: [(&str, &dyn AccountRuntime); 1] = [("codex", &Calls)];
    let allowed = |_: &str| true;
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let net = Streamed::new(200, &[]);
    let gateway = Gateway {
        registry: &registry,
        http: &net,
        sleeper: &Immediate,
        accounts: &runtimes,
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let body = format!("{{\"model\":\"@{id}/gpt\"}}");
    let reply = gateway
        .handle(&request("POST", "draggy-ai://chat", None, &body))
        .expect("the account answers");
    let answer: Value = serde_json::from_str(&reply.body).expect("the answer is JSON");
    let call = &answer["choices"][0]["message"]["tool_calls"][0];
    assert_eq!(call["id"], "call-1");
    assert_eq!(call["type"], "function");
    assert!(call.get("index").is_none(), "the reference drops the index");
}

#[test]
fn a_chat_address_with_a_port_is_not_the_chat_endpoint() {
    let registry = registry();
    let net = Streamed::new(200, &[]);
    let allowed = |_: &str| true;
    let engine_port = || 9_u16;
    let clock = || 0_u64;
    let gateway = Gateway {
        registry: &registry,
        http: &net,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &allowed,
        engine_port: &engine_port,
        clock: &clock,
        learned: RefCell::default(),
    };
    let reply = gateway.handle(&request("POST", "draggy-ai://chat:8080/", None, "{}"));
    assert_eq!(reply.map(|r| r.status), Ok(404));
    assert!(net.sent.borrow().is_empty());
}

/// A server that keeps its connection open and never sends a byte. It records how long each request would wait.
#[derive(Default)]
struct Silent(RefCell<Vec<Option<u64>>>);

impl HttpClient for Silent {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.0.borrow_mut().push(request.silence_ms);
        Err(TransportError::silent(request.silence_ms.unwrap_or(0)))
    }
}

/// Sends one streaming message to `model` and returns the reply, with how long each request would have waited.
fn ask_a_silent_server(
    registry: &Registry<Kv, Vault>,
    model: &str,
) -> (Result<GatewayReply, TransportError>, Vec<Option<u64>>) {
    let server = Silent::default();
    let gateway = Gateway {
        registry,
        http: &server,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &|_| true,
        engine_port: &|| 9,
        clock: &|| 0,
        learned: RefCell::default(),
    };
    let body = json!({ "model": model, "stream": true, "messages": [] }).to_string();
    let reply = gateway.handle(&request("POST", "draggy-ai://chat", None, &body));
    (reply, server.0.into_inner())
}

#[test]
fn a_silent_provider_ends_the_reply_with_an_error_the_chat_can_show() {
    let (registry, id) = enabled("ollama");
    let (reply, waits) = ask_a_silent_server(&registry, &format!("@{id}/qwen"));
    let body = reply.expect("a reply").body;
    assert!(body.contains("\"kind\":\"provider-silent\""), "{body}");
    assert!(body.ends_with("data: [DONE]\n\n"), "{body}");
    assert_eq!(waits.len(), 1, "a long wait is not repeated by itself");
}

#[test]
fn a_users_own_server_may_stay_silent_for_longer_than_a_cloud_service() {
    let own_server = Some("http://192.168.1.20:8000/v1");
    for (provider_type, base_url, limit) in [
        ("openai", None, CLOUD_SILENCE_MS),
        ("ollama", None, OWN_SERVER_SILENCE_MS),
        ("custom", own_server, OWN_SERVER_SILENCE_MS),
    ] {
        let (registry, id) = enabled_at(provider_type, base_url);
        let (_, waits) = ask_a_silent_server(&registry, &format!("@{id}/m"));
        assert_eq!(waits, [Some(limit)], "{provider_type}");
    }
}

#[test]
fn the_built_in_engine_may_stay_silent_for_as_long_as_it_needs() {
    let (_, waits) = ask_a_silent_server(&registry(), "m.gguf");
    assert_eq!(waits, [None]);
}

/// vLLM serving a model with a Mistral tokenizer, which refuses every template switch and any level but its own.
#[derive(Default)]
struct MistralTokenizer {
    sent: RefCell<Vec<Value>>,
}

impl HttpClient for MistralTokenizer {
    fn send(&self, _request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        Err(TransportError {
            message: "not buffered".to_owned(),
            cause_message: None,
            code: None,
        })
    }

    fn open(
        &self,
        request: &HttpRequest,
    ) -> Result<(HttpHead, Box<dyn ByteStream>), TransportError> {
        let body: Value =
            serde_json::from_str(request.body.as_deref().unwrap_or("")).unwrap_or_default();
        let level = body.get("reasoning_effort").and_then(Value::as_str);
        let refusal = if body.get("chat_template_kwargs").is_some() {
            Some("chat_template is not supported for Mistral tokenizers.")
        } else if level.is_some_and(|level| !["low", "high", "max"].contains(&level)) {
            Some("reasoning_effort should be one of ['low', 'high', 'max']")
        } else {
            None
        };
        self.sent.borrow_mut().push(body);
        let (status, text) = match refusal {
            Some(message) => (400, json!({ "message": message, "code": 400 }).to_string()),
            None => (200, SPOKEN.to_owned()),
        };
        let body = Chunked {
            chunks: VecDeque::from([text.into_bytes()]),
            pulls: Rc::default(),
            cancelled: Rc::default(),
        };
        let headers = BTreeMap::new();
        Ok((HttpHead { status, headers }, Box::new(body)))
    }
}

const SPOKEN: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"Paris.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

/// The answer to a call's request for `model`, sent at `now`, and what it taught.
fn talk(
    registry: &Registry<Kv, Vault>,
    net: &impl HttpClient,
    model: &str,
    now: u64,
) -> (String, Vec<Learned>) {
    let switch = json!({ "chat_template_kwargs": { "enable_thinking": false } });
    ask(registry, net, model, now, switch)
}

fn ask(
    registry: &Registry<Kv, Vault>,
    net: &impl HttpClient,
    model: &str,
    now: u64,
    thinking: Value,
) -> (String, Vec<Learned>) {
    let mut body = json!({
        "model": model, "stream": true, "max_tokens": 4096,
        "messages": [{ "role": "user", "content": "The capital of France?" }],
    });
    for (field, value) in thinking.as_object().into_iter().flatten() {
        body[field] = value.clone();
    }
    let gateway = Gateway {
        registry,
        http: net,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &|_| true,
        engine_port: &|| 9,
        clock: &|| now,
        learned: RefCell::default(),
    };
    let reply = gateway
        .handle(&request(
            "POST",
            "draggy-ai://chat",
            None,
            &body.to_string(),
        ))
        .expect("the gateway answers");
    (reply.body, gateway.learned.into_inner())
}

#[test]
fn a_server_that_refuses_the_thinking_switch_is_asked_once_more_without_it() {
    let (mut registry, id) = enabled("vllm");
    let model = format!("@{id}/mistral-5-nano");
    let net = MistralTokenizer::default();

    let (reply, learned) = talk(&registry, &net, &model, 0);
    assert!(reply.contains("Paris."), "{reply}");
    assert!(!reply.contains("error"), "{reply}");
    assert_eq!(net.sent.borrow().len(), 2);
    assert_eq!(net.sent.borrow()[1]["max_tokens"], 4096);

    registry.learn(learned, 0);
    let (reply, learned) = talk(&registry, &net, &model, 1000);
    assert!(reply.contains("Paris."), "{reply}");
    assert_eq!(net.sent.borrow().len(), 3, "the refusal is remembered");
    assert_eq!(learned, []);

    let other = format!("@{id}/other");
    talk(&registry, &net, &other, 1000);
    assert_eq!(net.sent.borrow().len(), 5, "for that model only");
    let on = json!({ "chat_template_kwargs": { "enable_thinking": true } });
    ask(&registry, &net, &model, 1000, on);
    assert_eq!(net.sent.borrow().len(), 7, "for that wish only");
    talk(&registry, &net, &model, 25 * 60 * 60 * 1000);
    assert_eq!(net.sent.borrow().len(), 9, "and for a day");
}

#[test]
fn a_request_for_one_try_is_not_worded_anew_after_a_refusal() {
    let (registry, id) = enabled("vllm");
    let net = MistralTokenizer::default();
    let once = json!({ "draggy_once": true, "chat_template_kwargs": { "enable_thinking": false } });
    let (reply, learned) = ask(&registry, &net, &format!("@{id}/mistral-5-nano"), 0, once);
    assert!(reply.contains("error"), "{reply}");
    assert_eq!((net.sent.borrow().len(), learned.len()), (1, 0));
}

#[test]
fn a_server_draggy_does_not_know_gets_no_thinking_switch() {
    let (registry, id) = enabled_at("custom", Some("https://models.example/v1"));
    let net = MistralTokenizer::default();
    let (reply, learned) = talk(&registry, &net, &format!("@{id}/mistral-5-nano"), 0);
    assert!(reply.contains("Paris."), "{reply}");
    assert_eq!((net.sent.borrow().len(), learned.len()), (1, 0));
}

#[test]
fn a_refusal_that_is_not_about_a_field_is_not_asked_again() {
    for (status, body) in [
        (
            400,
            "{\"message\":\"This model's maximum context length is 4096 tokens.\"}",
        ),
        (
            400,
            "{\"message\":\"API key not valid. Please pass a valid API key.\"}",
        ),
        (
            400,
            "{\"message\":\"Your prompt was flagged as potentially violating our usage policy.\"}",
        ),
        (401, "{}"),
        (404, "{}"),
    ] {
        let (registry, id) = enabled("vllm");
        let net = Replies::default();
        net.queue.borrow_mut().push_back((status, body.to_owned()));
        let (reply, learned) = talk(&registry, &net, &format!("@{id}/m"), 0);
        assert!(reply.contains("error"), "{reply}");
        assert_eq!((net.sent.get(), learned.len()), (1, 0), "{status}");
    }
}

#[test]
fn a_request_refused_for_something_else_teaches_nothing() {
    let (registry, id) = enabled("vllm");
    let net = Replies::default();
    let refusal = || (400, "{\"message\":\"bad request\"}".to_owned());
    net.queue.borrow_mut().extend([refusal(), refusal()]);
    let (reply, learned) = talk(&registry, &net, &format!("@{id}/m"), 0);
    assert!(reply.contains("error"), "{reply}");
    assert_eq!((net.sent.get(), learned.len()), (2, 0));
}

/// The replies in order, and the bodies they answered.
struct Scripted {
    queue: RefCell<VecDeque<(u16, String)>>,
    sent: RefCell<Vec<Value>>,
}

impl Scripted {
    fn new(replies: &[(u16, &str)]) -> Self {
        Self {
            queue: RefCell::new(replies.iter().map(|(s, b)| (*s, (*b).to_owned())).collect()),
            sent: RefCell::default(),
        }
    }
}

impl HttpClient for Scripted {
    fn send(&self, _request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        Err(TransportError {
            message: "not buffered".to_owned(),
            cause_message: None,
            code: None,
        })
    }

    fn open(
        &self,
        request: &HttpRequest,
    ) -> Result<(HttpHead, Box<dyn ByteStream>), TransportError> {
        let body = request.body.as_deref().unwrap_or("");
        self.sent
            .borrow_mut()
            .push(serde_json::from_str(body).unwrap_or_default());
        let (status, body) = self.queue.borrow_mut().pop_front().unwrap_or_default();
        let body = Chunked {
            chunks: VecDeque::from([body.into_bytes()]),
            pulls: Rc::default(),
            cancelled: Rc::default(),
        };
        let headers = BTreeMap::new();
        Ok((HttpHead { status, headers }, Box::new(body)))
    }
}

/// How the registry now describes the one model a custom server lists.
fn described(registry: &mut Registry<Kv, Vault>, id: &str, now: u64) -> crate::models::ModelInfo {
    struct Listing;
    impl HttpClient for Listing {
        fn send(&self, _request: &HttpRequest) -> Result<HttpResponse, TransportError> {
            Ok(HttpResponse {
                status: 200,
                headers: BTreeMap::new(),
                body: "{\"data\":[{\"id\":\"mistral-5-nano\"}]}".to_owned(),
            })
        }
    }
    crate::models::ModelLister::new(Listing)
        .list(registry, id, false, now)
        .expect("the server lists its model")
        .remove(0)
}

const REASONED: &str = "data: {\"choices\":[{\"delta\":{\"reasoning\":\"Capital\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"Paris.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

#[test]
fn a_custom_servers_model_is_known_to_think_once_its_reasoning_arrives() {
    let (mut registry, id) = enabled_at("custom", Some("https://models.example/v1"));
    assert_eq!(
        described(&mut registry, &id, 0).unknown,
        ["vision", "thinking"]
    );

    let net = Scripted::new(&[(200, REASONED), (200, REASONED)]);
    let model = format!("@{id}/mistral-5-nano");
    let (reply, learned) = ask(&registry, &net, &model, 0, json!({}));
    assert!(
        reply.contains("\"reasoning_content\":\"Capital\""),
        "{reply}"
    );
    assert_eq!(
        net.sent.borrow()[0].as_object().map(|body| body.len()),
        Some(5)
    );
    assert_eq!(learned.len(), 1);

    registry.learn(learned, 0);
    let model_info = described(&mut registry, &id, 0);
    assert!(model_info.capabilities.contains(&"thinking".to_owned()));
    let (_, learned) = ask(&registry, &net, &model, 0, json!({}));
    assert_eq!(learned, [], "there is nothing new in the second answer");
}

#[test]
fn a_level_the_server_refuses_teaches_which_ones_it_takes() {
    let (mut registry, id) = enabled_at("custom", Some("https://models.example/v1"));
    let model = format!("@{id}/mistral-5-nano");
    let refusal = r#"{"message":"reasoning_effort \"medium\" is not supported by the chat template, supported levels: low, high, max"}"#;
    let net = Scripted::new(&[(400, refusal), (200, SPOKEN), (200, SPOKEN)]);

    let medium = json!({ "think": true, "thinking_level": "medium" });
    let (reply, learned) = ask(&registry, &net, &model, 0, medium);
    assert!(reply.contains("Paris."), "{reply}");
    assert_eq!(net.sent.borrow()[0]["reasoning_effort"], "medium");
    assert_eq!(net.sent.borrow()[1].get("reasoning_effort"), None);

    registry.learn(learned, 0);
    let efforts = described(&mut registry, &id, 0).efforts;
    assert_eq!(
        efforts,
        Some(["low", "high", "max"].map(str::to_owned).to_vec())
    );
    let high = json!({ "think": true, "thinking_level": "high" });
    ask(&registry, &net, &model, 0, high);
    assert_eq!(net.sent.borrow()[2]["reasoning_effort"], "high");
}

const PAIR_REFUSED: &str = r#"{"error":{"message":"Function tools with reasoning_effort are not supported for gpt-6.1-sol in /v1/chat/completions. To use function tools, use /v1/responses or set reasoning_effort to 'none'."}}"#;

/// A request's extra fields: these, and one tool.
fn with_tool(mut fields: Value) -> Value {
    fields["tools"] = json!([{ "type": "function", "function": { "name": "read_file" } }]);
    fields
}

#[test]
fn a_server_of_ones_own_that_refuses_tools_still_answers_and_the_model_is_known_for_it() {
    let vllm = r#"{"message":"\"auto\" tool choice requires --enable-auto-tool-choice and --tool-call-parser to be set"}"#;
    let llama = r#"{"error":{"message":"tools param requires --jinja flag"}}"#;
    for (status, refusal) in [(400, vllm), (500, llama)] {
        let (mut registry, id) = enabled_at("custom", Some("https://models.example/v1"));
        let net = Scripted::new(&[(status, refusal), (200, SPOKEN)]);
        let high = with_tool(json!({ "think": true, "thinking_level": "high" }));
        let (reply, learned) = ask(&registry, &net, &format!("@{id}/mistral-5-nano"), 0, high);
        assert!(reply.contains("Paris."), "{reply}");
        assert_eq!(net.sent.borrow()[1].get("tools"), None);
        assert_eq!(net.sent.borrow()[1]["reasoning_effort"], "high");

        registry.learn(learned, 5);
        let mut told = |now| {
            let info = described(&mut registry, &id, now);
            (
                info.capabilities.contains(&"tools".to_owned()),
                info.tools_refused_at,
            )
        };
        assert_eq!(told(1000), (false, Some(5)));
        assert_eq!(told(25 * 60 * 60 * 1000), (true, None), "for a day only");
    }
}

#[test]
fn a_cloud_that_refuses_tools_says_so_instead_of_answering_without_them() {
    let (registry, id) = enabled("groq");
    let refusal = r#"{"error":{"message":"`tool calling` is not supported with this model"}}"#;
    let net = Scripted::new(&[(400, refusal), (200, SPOKEN)]);
    let (reply, learned) = ask(
        &registry,
        &net,
        &format!("@{id}/m"),
        0,
        with_tool(json!({})),
    );
    assert!(reply.contains("provider-tools-unsupported"), "{reply}");
    assert_eq!((net.sent.borrow().len(), learned.len()), (1, 0));
}

#[test]
fn only_thoughts_nobody_asked_for_teach_that_a_model_thinks_on_auto() {
    let (mut registry, id) = enabled_at("custom", Some("https://models.example/v1"));
    let model = format!("@{id}/mistral-5-nano");
    let net = Scripted::new(&[(200, REASONED), (200, REASONED)]);
    for (fields, thinks_unasked) in [
        (json!({ "think": true, "thinking_level": "high" }), false),
        (json!({}), true),
    ] {
        let (_, learned) = ask(&registry, &net, &model, 0, fields);
        registry.learn(learned, 0);
        let info = described(&mut registry, &id, 0);
        assert!(info.capabilities.contains(&"thinking".to_owned()));
        assert_eq!(info.thinks_unasked, thinks_unasked);
    }
}

#[test]
fn refusing_to_switch_thinking_off_does_not_teach_that_it_can_be() {
    let (mut registry, id) = enabled_at("custom", Some("https://models.example/v1"));
    let model = format!("@{id}/mistral-5-nano");
    let refusal = r#"{"message":"'none' is not supported, use low, high or max"}"#;
    let net = Scripted::new(&[(400, refusal), (200, SPOKEN)]);

    let off = json!({ "think": false, "thinking_level": "off" });
    let (_, learned) = ask(&registry, &net, &model, 0, off);
    assert_eq!(net.sent.borrow()[0]["reasoning_effort"], "none");
    registry.learn(learned, 0);
    let mut efforts = |now| described(&mut registry, &id, now).efforts;
    let named = ["low", "high", "max"].map(str::to_owned).to_vec();
    assert_eq!(efforts(1000), Some(named));
    assert_eq!(efforts(25 * 60 * 60 * 1000), None, "for a day only");
}

#[test]
fn an_openai_model_that_lacks_a_level_goes_on_thinking_with_tools() {
    let list = "Supported values are: 'none', 'low', 'medium', and 'high'.";
    for refusal in [
        format!(
            "Unsupported value: 'reasoning_effort' does not support 'xhigh' with this model. {list}"
        ),
        format!("With tools, 'reasoning_effort' does not support 'xhigh' on this model. {list}"),
    ] {
        let (mut registry, id) = enabled("openai");
        let model = format!("@{id}/gpt-6.1-sol");
        let refusal = json!({ "error": { "message": refusal } }).to_string();
        let with_tools = |level: &str| with_tool(json!({ "think": true, "thinking_level": level }));
        let net = Scripted::new(&[(400, refusal.as_str()), (200, SPOKEN), (200, SPOKEN)]);

        let (reply, learned) = ask(&registry, &net, &model, 0, with_tools("xhigh"));
        assert!(reply.contains("Paris."), "{reply}");
        assert_eq!(net.sent.borrow()[0]["reasoning_effort"], "xhigh");
        assert_eq!(net.sent.borrow()[1].get("reasoning_effort"), None);

        registry.learn(learned, 0);
        ask(&registry, &net, &model, 1000, with_tools("high"));
        assert_eq!(net.sent.borrow()[2]["reasoning_effort"], "high");
    }
}

#[test]
fn an_openai_model_that_takes_tools_only_without_thinking_is_told_to_stop_from_then_on() {
    let (mut registry, id) = enabled("openai");
    let model = format!("@{id}/gpt-6.1-sol");
    let tools = with_tool(json!({}));
    let net = Scripted::new(&[
        (400, PAIR_REFUSED),
        (200, SPOKEN),
        (200, SPOKEN),
        (200, SPOKEN),
    ]);

    let (reply, learned) = ask(&registry, &net, &model, 0, tools.clone());
    assert!(reply.contains("Paris."), "{reply}");
    assert_eq!(net.sent.borrow()[0].get("reasoning_effort"), None);
    assert_eq!(net.sent.borrow()[1]["reasoning_effort"], "none");
    assert!(net.sent.borrow()[1].get("tools").is_some());

    registry.learn(learned, 0);
    ask(&registry, &net, &model, 1000, tools);
    assert_eq!(net.sent.borrow()[2]["reasoning_effort"], "none");
    ask(&registry, &net, &model, 1000, json!({}));
    assert_eq!(net.sent.borrow()[3].get("reasoning_effort"), None);
}

const TOOLS_ELSEWHERE: &str = r#"{"error":{"message":"Function tools with reasoning_effort are not supported for gpt-6.1-sol in /v1/chat/completions. To use function tools, use /v1/responses."}}"#;

/// What an OpenAI model that gives these replies answers to a request with tools, and the levels it was asked with.
fn offer_tools(replies: &[(u16, &str)], thinking: Value) -> (String, Vec<Learned>, Vec<Value>) {
    let (registry, id) = enabled("openai");
    let net = Scripted::new(replies);
    let mut body =
        json!({ "tools": [{ "type": "function", "function": { "name": "read_file" } }] });
    for (field, value) in thinking.as_object().into_iter().flatten() {
        body[field] = value.clone();
    }
    let (reply, learned) = ask(&registry, &net, &format!("@{id}/gpt-6.1-sol"), 0, body);
    let sent = net.sent.borrow();
    assert!(sent.iter().all(|body| body.get("tools").is_some()));
    let levels = sent.iter().map(|body| body["reasoning_effort"].clone());
    (reply, learned, levels.collect())
}

#[test]
fn a_model_that_takes_neither_tools_nor_off_is_reported_as_refusing_the_tools() {
    let no_off = r#"{"error":{"message":"Unsupported value: 'reasoning_effort' does not support 'none' with this model. Supported values are: 'low', 'medium', 'high', and 'xhigh'."}}"#;
    let replies = [(400, TOOLS_ELSEWHERE), (400, no_off)];

    let (reply, learned, levels) = offer_tools(&replies, json!({}));
    assert!(reply.contains("provider-tools-unsupported"), "{reply}");
    assert!(reply.contains("/v1/responses"), "{reply}");
    assert!(!reply.contains("Unsupported value"), "{reply}");
    assert_eq!(levels, [Value::Null, json!("none")]);
    assert!(learned.is_empty());
}

#[test]
fn a_model_that_refuses_tools_with_thinking_off_too_does_not_lose_them_unsaid() {
    let replies = [
        (400, TOOLS_ELSEWHERE),
        (400, TOOLS_ELSEWHERE),
        (200, SPOKEN),
    ];
    let off = json!({ "think": false, "thinking_level": "off" });
    for (thinking, asked) in [(json!({}), 2), (off, 1)] {
        let (reply, learned, levels) = offer_tools(&replies, thinking);
        assert!(reply.contains("provider-tools-unsupported"), "{reply}");
        assert_eq!(levels.len(), asked);
        assert!(learned.is_empty());
    }
}

#[test]
fn another_problem_found_after_switching_thinking_off_is_the_one_reported() {
    let schema = r#"{"error":{"message":"Invalid schema for function 'read_file'"}}"#;
    let replies = [(400, TOOLS_ELSEWHERE), (400, schema)];
    let (reply, ..) = offer_tools(&replies, json!({}));
    assert!(reply.contains("Invalid schema"), "{reply}");
}

#[test]
fn a_model_documented_to_take_tools_only_without_thinking_is_told_to_stop_at_once() {
    let (registry, id) = enabled("openai");
    let model = format!("@{id}/gpt-5.5");
    for asked in [
        json!({}),
        json!({ "think": true, "thinking_level": "high" }),
    ] {
        let net = Scripted::new(&[(200, SPOKEN), (200, SPOKEN)]);
        let (reply, learned) = ask(&registry, &net, &model, 0, with_tool(asked.clone()));
        assert!(reply.contains("Paris."), "{reply}");
        assert_eq!(net.sent.borrow()[0]["reasoning_effort"], "none");
        assert_eq!(learned, [], "nothing had to be found out");

        ask(&registry, &net, &model, 0, asked.clone());
        let level = asked.get("thinking_level");
        assert_eq!(net.sent.borrow()[1].get("reasoning_effort"), level);
    }
}

#[test]
fn a_model_that_will_not_show_its_thoughts_is_asked_without_them() {
    let (mut registry, id) = enabled("gemini");
    let model = format!("@{id}/gemini-4-neon");
    let refusal = r#"{"error":{"code":400,"message":"Thinking is not enabled for this model","status":"INVALID_ARGUMENT"}}"#;
    let answer = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Paris.\"}]},\"finishReason\":\"STOP\"}]}\n\n";
    let net = Scripted::new(&[(400, refusal), (200, answer), (200, answer)]);
    let shows = |at: usize| {
        net.sent.borrow()[at]
            .pointer("/generationConfig/thinkingConfig/includeThoughts")
            .is_some()
    };

    let (reply, learned) = ask(&registry, &net, &model, 0, json!({}));
    assert!(reply.contains("Paris."), "{reply}");
    assert_eq!((shows(0), shows(1)), (true, false));
    registry.learn(learned, 0);
    ask(&registry, &net, &model, 1000, json!({}));
    assert!(!shows(2));
}

#[test]
fn a_picked_level_is_never_given_up_for_the_tools() {
    let (mut registry, id) = enabled("openai");
    let model = format!("@{id}/gpt-6.1-sol");
    let high = || with_tool(json!({ "think": true, "thinking_level": "high" }));
    // The model may have been seen on Auto before, where thinking is switched off for the tools.
    for seen_on_auto in [false, true] {
        if seen_on_auto {
            let net = Scripted::new(&[(400, PAIR_REFUSED), (200, SPOKEN)]);
            let (_, learned) = ask(&registry, &net, &model, 0, with_tool(json!({})));
            registry.learn(learned, 0);
        }
        let net = Scripted::new(&[(400, PAIR_REFUSED), (200, SPOKEN)]);
        let (reply, learned) = ask(&registry, &net, &model, 1000, high());
        assert!(reply.contains("provider-tools-or-thinking"), "{reply}");
        assert!(reply.contains("Function tools with"), "{reply}");
        assert_eq!(net.sent.borrow()[0]["reasoning_effort"], "high");
        assert_eq!((net.sent.borrow().len(), learned.len()), (1, 0));
    }

    let no_xhigh = r#"{"error":{"message":"'reasoning_effort' does not support 'xhigh'. Supported values are: 'low' and 'high'."}}"#;
    let net = Scripted::new(&[(400, no_xhigh), (400, PAIR_REFUSED), (200, SPOKEN)]);
    let xhigh = with_tool(json!({ "think": true, "thinking_level": "xhigh" }));
    let (reply, _) = ask(&registry, &net, &model, 1000, xhigh);
    assert!(reply.contains("provider-tools-or-thinking"), "{reply}");
    assert_eq!(net.sent.borrow().len(), 2, "nor once the level is left out");
}

#[test]
fn switching_thinking_off_in_vain_does_not_teach_that_the_tools_needed_it() {
    let (mut registry, id) = enabled("openai");
    let model = format!("@{id}/gpt-6.1-sol");
    let no_none = r#"{"error":{"message":"'reasoning_effort' does not support 'none'. Supported values are: 'low' and 'high'."}}"#;
    let net = Scripted::new(&[(400, PAIR_REFUSED), (400, no_none), (200, SPOKEN)]);

    let (reply, learned) = ask(
        &registry,
        &net,
        &model,
        0,
        with_tool(json!({ "think": false })),
    );
    assert!(reply.contains("Paris."), "{reply}");
    assert_eq!(net.sent.borrow()[1]["reasoning_effort"], "none");
    registry.learn(learned, 0);
    let facts = registry.facts_of("https://api.openai.com/v1", "gpt-6.1-sol");
    assert!(!facts.tools_stop_thinking(0));
}

#[test]
fn an_openai_model_gets_max_only_once_it_has_named_it() {
    let (mut registry, id) = enabled("openai");
    let model = format!("@{id}/gpt-6.1-sol");
    let named = r#"{"error":{"message":"'reasoning_effort' does not support 'medium'. Supported values are: 'low', 'high' and 'max'."}}"#;
    let net = Scripted::new(&[(200, SPOKEN), (400, named), (200, SPOKEN), (200, SPOKEN)]);
    let at = |level: &str| json!({ "think": true, "thinking_level": level });

    ask(&registry, &net, &model, 0, at("max"));
    assert_eq!(net.sent.borrow()[0]["reasoning_effort"], "high");
    let (_, learned) = ask(&registry, &net, &model, 0, at("medium"));
    registry.learn(learned, 0);
    ask(&registry, &net, &model, 0, at("max"));
    assert_eq!(net.sent.borrow()[3]["reasoning_effort"], "max");
}

#[test]
fn an_answer_that_does_not_stream_teaches_that_the_model_thinks_too() {
    let (registry, id) = enabled_at("custom", Some("https://models.example/v1"));
    let answer = r#"{"choices":[{"message":{"content":"Paris.","reasoning_content":"Capital"},"finish_reason":"stop"}]}"#;
    let net = Scripted::new(&[(200, answer)]);
    let whole = json!({ "stream": false });
    let (_, learned) = ask(&registry, &net, &format!("@{id}/m"), 0, whole);
    let lessons: Vec<Lesson> = learned.into_iter().map(|learned| learned.lesson).collect();
    assert_eq!(lessons, [Lesson::ThinksUnasked]);
}

#[test]
fn thoughts_are_still_shown_once_a_level_is_refused() {
    let (registry, id) = enabled("gemini");
    let refusal = r#"{"error":{"code":400,"message":"Thinking level HIGH is not supported for this model."}}"#;
    let net = Scripted::new(&[(400, refusal), (200, "")]);
    let high = json!({ "think": true, "thinking_level": "high" });
    ask(&registry, &net, &format!("@{id}/gemini-3-flash"), 0, high);
    let sent = net.sent.borrow();
    let config = |at: usize| {
        sent[at]
            .pointer("/generationConfig/thinkingConfig")
            .cloned()
    };
    assert_eq!(
        config(0),
        Some(json!({ "thinkingLevel": "high", "includeThoughts": true }))
    );
    assert_eq!(config(1), Some(json!({ "includeThoughts": true })));
}

#[test]
fn only_a_refusal_that_names_thinking_is_remembered_and_only_until_the_level_is_picked_again() {
    let (mut registry, id) = enabled_at("custom", Some("https://models.example/v1"));
    let url = "https://models.example/v1";
    let model = format!("@{id}/m");
    let high = || json!({ "think": true, "thinking_level": "high" });
    let sent_level =
        |net: &Scripted, at: usize| net.sent.borrow()[at].get("reasoning_effort").cloned();

    let passing = r#"{"message":"unexpected error, please try again"}"#;
    let net = Scripted::new(&[(400, passing), (200, SPOKEN)]);
    let (reply, learned) = ask(&registry, &net, &model, 0, high());
    assert!(reply.contains("Paris."), "{reply}");
    assert_eq!(learned, [], "an error that passes says nothing about High");

    for refusal in [
        r#"{"message":"Unknown field: reasoning_effort"}"#,
        r#"{"message":"'high' is not a valid value"}"#,
        r#"{"detail":[{"loc":["body","reasoning_effort"],"msg":"Extra inputs are not permitted"}]}"#,
    ] {
        let net = Scripted::new(&[(400, refusal), (200, SPOKEN), (200, SPOKEN), (200, SPOKEN)]);
        let (_, learned) = ask(&registry, &net, &model, 0, high());
        registry.learn(learned, 0);
        ask(&registry, &net, &model, 1000, high());
        assert_eq!(sent_level(&net, 2), None, "{refusal}");

        registry.level_picked(url, "m", "high");
        ask(&registry, &net, &model, 2000, high());
        assert_eq!(sent_level(&net, 3), Some(json!("high")), "{refusal}");
    }
}

#[test]
fn only_words_that_are_levels_are_read_as_levels() {
    // "high" is a level of its own here, so "max" read out of either name would make a list of two.
    assert!(levels_named("max_tokens is too high: 99999", "low").is_empty());
    assert!(levels_named("too high for max-model-len", "low").is_empty());
    assert!(levels_named("Use max. Only max works.", "low").is_empty());
    assert_eq!(
        levels_named("use 'low', 'high' or 'max'; 'high' is best", "medium"),
        ["low", "high", "max"]
    );
}

/// The engine without an ffmpeg. It refuses a chat with a picture it cannot read, and one with a broken PNG.
struct PictureEngine {
    refusal: (u16, &'static str),
    sent: RefCell<Vec<Value>>,
}

impl HttpClient for PictureEngine {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let body = request.body.as_deref().unwrap_or_default();
        self.sent
            .borrow_mut()
            .push(serde_json::from_str(body).expect("a request"));
        let refused = ["AAAAHGZ0eXBoZWlj", "UklGR", "iVBORbroken"]
            .iter()
            .any(|data| body.contains(data));
        let (status, body) = if refused {
            self.refusal
        } else {
            (200, "a kite")
        };
        Ok(HttpResponse {
            status,
            headers: BTreeMap::new(),
            body: body.to_owned(),
        })
    }
}

const HEIC: &str = "AAAAHGZ0eXBoZWlj";
const NOT_LOADED: (u16, &str) = (400, "Failed to load image or audio file");

fn picture(data: &str) -> Value {
    json!({ "type": "image_url", "image_url": { "url": format!("data:image/any;base64,{data}") } })
}

/// What the page gets for a later question in a chat that began with these pictures, and each request the engine got.
fn later_question(pictures: &[Value], refusal: (u16, &'static str)) -> (GatewayReply, Vec<Value>) {
    let engine = PictureEngine {
        refusal,
        sent: RefCell::default(),
    };
    let mut parts = vec![json!({ "type": "text", "text": "What is this?" })];
    parts.extend_from_slice(pictures);
    let body = json!({ "model": "m.gguf", "messages": [
        { "role": "user", "content": parts },
        { "role": "assistant", "content": "A kite." },
        { "role": "user", "content": "And the weather?" },
    ] });
    let gateway = Gateway {
        registry: &registry(),
        http: &engine,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &|_: &str| true,
        engine_port: &|| 9_u16,
        clock: &|| 0_u64,
        learned: RefCell::default(),
    };
    let reply = gateway
        .handle(&request(
            "POST",
            "draggy-ai://chat",
            None,
            &body.to_string(),
        ))
        .expect("the engine answers");
    (reply, engine.sent.take())
}

#[test]
fn a_chat_goes_on_without_a_picture_the_engine_cannot_read() {
    let pictures = [picture("iVBORw0K"), picture(HEIC)];
    // Which status the refusal has depends on the engine's build.
    for refusal in [NOT_LOADED, (500, NOT_LOADED.1)] {
        let (reply, sent) = later_question(&pictures, refusal);
        assert_eq!((reply.status, reply.body.as_str()), (200, "a kite"));
        let [first, second] = sent.as_slice() else {
            panic!("sent {} times", sent.len());
        };
        let mut expected = first.clone();
        let note = &second["messages"][0]["content"][2];
        assert_eq!(note["type"], "text");
        expected["messages"][0]["content"][2] = note.clone();
        assert_eq!(second, &expected, "only the unread picture is replaced");
    }
}

#[test]
fn an_old_webp_reaches_the_engine_as_a_png_beside_a_note_for_the_rest() {
    let webp = picture("UklGRh4AAABXRUJQVlA4TBIAAAAvBcAAAA8Q87//8x8OehDR/wA=");
    let (reply, sent) = later_question(std::slice::from_ref(&webp), NOT_LOADED);
    assert_eq!((reply.status, sent.len()), (200, 1));
    let (reply, sent) = later_question(&[webp, picture(HEIC)], NOT_LOADED);
    assert_eq!((reply.status, sent.len()), (200, 2));
    let parts = &sent[1]["messages"][0]["content"];
    let png = parts[1]["image_url"]["url"].as_str().expect("a picture");
    assert!(png.starts_with("data:image/png;base64,iVBOR"));
    assert_eq!(parts[2]["type"], "text");
}

#[test]
fn any_other_refusal_reaches_the_page_as_it_came() {
    let too_long = (400, "the request exceeds the available context size");
    let broken = [picture("iVBORbroken")];
    for (pictures, refusal) in [([picture(HEIC)], too_long), (broken, NOT_LOADED)] {
        let (reply, sent) = later_question(&pictures, refusal);
        assert_eq!((reply.status, reply.body.as_str()), refusal);
        assert_eq!(sent.len(), 1);
    }
}

/// What the app does between two passes of a turn: the thinking and its state go back beside the reply.
fn passed_back(message: &Value) -> Value {
    json!({
        "messages": [
            { "role": "user", "content": "The capital of France?" },
            {
                "role": "assistant", "content": message["content"],
                "thinking": message["reasoning_content"], "provider_state": message["provider_state"],
            },
            { "role": "user", "content": "And of Spain?" },
        ],
    })
}

#[test]
fn thinking_goes_back_under_the_name_it_came_in_and_only_to_the_model_that_wrote_it() {
    let (registry, id) = enabled_at("custom", Some("https://models.example/v1"));
    let model = format!("@{id}/mistral-5-nano");
    let whole = r#"{"choices":[{"message":{"content":"Paris.","reasoning":"Capital"},"finish_reason":"stop"}]}"#;
    let net = Scripted::new(&[
        (200, REASONED),
        (200, SPOKEN),
        (200, whole),
        (200, SPOKEN),
        (200, SPOKEN),
    ]);

    let (streamed, _) = ask(&registry, &net, &model, 0, json!({}));
    let state = streamed
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|data| serde_json::from_str::<Value>(data).ok())
        .find_map(|event| event.get("provider_state").cloned())
        .expect("the stream says how the thinking came");
    let message =
        json!({ "content": "Paris.", "reasoning_content": "Capital", "provider_state": state });
    ask(&registry, &net, &model, 0, passed_back(&message));
    assert_eq!(net.sent.borrow()[1]["messages"][1]["reasoning"], "Capital");

    let (whole, _) = ask(&registry, &net, &model, 0, json!({ "stream": false }));
    let whole: Value = serde_json::from_str(&whole).expect("a whole answer is JSON");
    let mut message = whole["choices"][0]["message"].clone();
    message["provider_state"] = whole["provider_state"].clone();
    ask(&registry, &net, &model, 0, passed_back(&message));
    assert_eq!(net.sent.borrow()[3]["messages"][1]["reasoning"], "Capital");

    let other = format!("@{id}/another-model");
    ask(&registry, &net, &other, 0, passed_back(&message));
    let told = net.sent.borrow()[4]["messages"][1].clone();
    assert_eq!(told, json!({ "role": "assistant", "content": "Paris." }));
}

/// The pictures a cloud provider gets for a question under one with this picture, as the parts of its own request.
fn sent_to(provider: &str, model: &str, picture: &Value) -> Value {
    let (registry, id) = enabled(provider);
    let net = MistralTokenizer::default();
    let gateway = Gateway {
        registry: &registry,
        http: &net,
        sleeper: &Immediate,
        accounts: &[],
        allowed_origin: &|_| true,
        engine_port: &|| 9,
        clock: &|| 0,
        learned: RefCell::default(),
    };
    let body = json!({ "model": format!("@{id}/{model}"), "stream": true, "messages": [
        { "role": "user", "content": [picture] },
        { "role": "assistant", "content": "A kite." },
        { "role": "user", "content": "And the weather?" },
    ] });
    let ask = request("POST", "draggy-ai://chat", None, &body.to_string());
    gateway.handle(&ask).expect("the gateway answers");
    net.sent.borrow()[0]["messages"][0]["content"][0].clone()
}

#[test]
fn an_old_picture_over_the_providers_limit_no_longer_ends_the_chat() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(8001, 40)
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("a picture");
    let long = picture(&STANDARD.encode(png.into_inner()));

    let sent = sent_to("anthropic", "claude-opus-5-6", &long);
    let data = sent["source"]["data"].as_str().expect("a picture");
    let bytes = STANDARD.decode(data).expect("base64");
    let small = image::load_from_memory(&bytes).expect("a whole picture");
    assert_eq!((small.width(), small.height()), (8000, 39));
    assert_eq!(sent["source"]["media_type"], "image/png");

    // Groq names no longest side, so it gets the picture untouched.
    assert_eq!(sent_to("groq", "llama", &long), long);
}
