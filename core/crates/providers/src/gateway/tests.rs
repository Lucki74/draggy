use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use super::*;
use crate::catalog::Catalog;
use crate::http::{ByteStream, HttpHead, HttpResponse, Method};
use crate::registry::{AddArgs, Patch};

#[derive(Default)]
struct Kv(HashMap<String, String>);

impl KvStore for Kv {
    fn get(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set(&mut self, key: &str, value: &str) {
        self.0.insert(key.to_owned(), value.to_owned());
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
    fn remove(&mut self, owner: &str) {
        self.0.remove(owner);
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
fn a_server_draggy_does_not_know_gets_no_thinking_switch() {
    let (registry, id) = enabled_at("custom", Some("https://models.example/v1"));
    let net = MistralTokenizer::default();
    let (reply, learned) = talk(&registry, &net, &format!("@{id}/mistral-5-nano"), 0);
    assert!(reply.contains("Paris."), "{reply}");
    assert_eq!((net.sent.borrow().len(), learned.len()), (1, 0));
}

#[test]
fn a_refusal_that_is_not_about_a_field_is_not_asked_again() {
    let too_long = "{\"message\":\"This model's maximum context length is 4096 tokens.\"}";
    for (status, body) in [(400, too_long), (401, "{}"), (404, "{}")] {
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
