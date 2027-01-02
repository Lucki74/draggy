//! The gateway every model request goes through. A provider's model is routed to its adapter, its request is sent
//! to that instance's own address, and its answer comes back in llama-server's shape. A runtime-backed account has
//! no address, so its answer comes from the account runtime. The built-in engine is passed through, less the pictures it refuses.
//! Answers are written to a `ReplySink` as they are made, so a stream reaches the renderer chunk by chunk and a
//! reader that goes away stops the upstream request.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use tracing::{debug, warn};
use url::Url;

use crate::adapters::anthropic;
use crate::adapters::common::{Stream, think_of};
use crate::adapters::gemini;
use crate::adapters::ollama;
use crate::adapters::openai;
use crate::errors::{from_network, from_response_text, is_retryable};
use crate::facts::{Learned, Lesson, ModelFacts, blames_thinking, levels_named};
use crate::http::{
    ByteStream, HttpClient, HttpHead, HttpRequest, Method, TransportError, Whole, read_text,
};
use crate::js::truthy;
use crate::registry::{InstanceConnection, Keystore, KvStore, Registry};
use crate::sse::{Delta, SseWriter, completion};
use crate::types::{
    ChatRequest, Completion, ErrorKind, FinishReason, ProviderError, ProviderState, StreamEvent,
    Usage,
};

pub const ENGINE_PATH: &str = "/v1/chat/completions";

/// The engine route that answers legacy text completions.
pub const COMPLETIONS_PATH: &str = "/v1/completions";

/// The engine routes that count tokens: the chat template is applied first, then the text is tokenized.
pub const TOKENIZE_PATH: &str = "/tokenize";
pub const TEMPLATE_PATH: &str = "/apply-template";
const MAX_RETRIES: u64 = 2;
// A provider asking for a longer wait than this has a turn fail now rather than sit silent for minutes.
const MAX_WAIT_MS: f64 = 60_000.0;
/// How long a cloud service may send nothing. A reasoning model can think for minutes without a word, so this is the ten
/// minutes OpenAI's and Anthropic's own clients wait. Any byte starts it again, a keep-alive line included.
const CLOUD_SILENCE_MS: u64 = 10 * 60_000;
/// The same for a local server or one added as Custom. On the user's own hardware, a long conversation can take most of
/// an hour to read before the first word.
const OWN_SERVER_SILENCE_MS: u64 = 60 * 60_000;
// Bodies are re-streamed, so the upstream's framing headers no longer describe what is sent.
const DROPPED_HEADERS: [&str; 5] = [
    "content-length",
    "content-encoding",
    "transfer-encoding",
    "connection",
    "keep-alive",
];
const REFUSED_ORIGIN: &str = "This origin may not use the gateway.";
const NOT_CONFIGURED: &str = "That address is not a configured provider's.";

/// Waits between retries. The shell sleeps; tests record the waits. False when the reader went away during the wait.
pub trait Sleeper {
    fn wait(&self, ms: u64) -> bool;
}

/// One request the gateway received from the renderer, as the handler reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GatewayRequest {
    pub method: String,
    pub url: String,
    pub origin: Option<String>,
    pub request_id: Option<String>,
    /// The Content-Type the renderer sent; the engine is given it back as it came.
    pub content_type: Option<String>,
    pub body: String,
}

/// What the gateway answers: a status, the headers the renderer reads, and the body as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayReply {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// Where a reply goes as it is made: its status and headers first, then its body a chunk at a time.
pub trait ReplySink {
    fn head(&mut self, status: u16, headers: &BTreeMap<String, String>);
    /// Takes one chunk. Returns false once the reader has gone, which tells the gateway to stop the upstream.
    fn chunk(&mut self, bytes: &[u8]) -> bool;
}

/// A reply collected whole, for a caller that does not stream.
#[derive(Default)]
struct ReplyBuffer {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl ReplySink for ReplyBuffer {
    fn head(&mut self, status: u16, headers: &BTreeMap<String, String>) {
        self.status = status;
        self.headers = headers.clone();
    }

    fn chunk(&mut self, bytes: &[u8]) -> bool {
        self.body.extend_from_slice(bytes);
        true
    }
}

/// Writes a reply that is known whole: its head, then its body as one chunk.
fn send_reply(sink: &mut dyn ReplySink, reply: GatewayReply) {
    sink.head(reply.status, &reply.headers);
    sink.chunk(reply.body.as_bytes());
}

/// The call an account runtime gets: the renderer's body, the instance it is for, and the model it names.
pub struct AccountCall<'a> {
    pub body: &'a Value,
    pub connection: &'a InstanceConnection,
    pub model_id: &'a str,
}

/// Where an account runtime writes what it says, in the same terms the adapters use.
pub trait AccountSink {
    fn delta(&mut self, delta: Delta);
    fn finish(&mut self, reason: FinishReason, usage: Usage);
    fn provider_state(&mut self, state: &ProviderState);
    /// The model began a block of its answer, which may stream nothing visible (hidden thinking, a tool call).
    fn started(&mut self) {}
    /// True once the reader has gone; a runtime checks it between its steps and stops, as the reference's signal does.
    fn cancelled(&self) -> bool {
        false
    }
}

/// A failure an account runtime names: the provider's failure, and the reset time when the runtime gave one.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountFailure {
    pub failure: ProviderError,
    pub resets_at: Option<Value>,
}

impl From<ProviderError> for AccountFailure {
    fn from(failure: ProviderError) -> Self {
        Self {
            failure,
            resets_at: None,
        }
    }
}

/// An account's runtime: it streams into the sink and returns Err with the failure it ends on.
pub trait AccountRuntime {
    fn stream(
        &self,
        call: &AccountCall<'_>,
        sink: &mut dyn AccountSink,
    ) -> Result<(), Box<AccountFailure>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Adapter {
    OpenAi,
    Ollama,
    Anthropic,
    Gemini,
}

/// How long this instance may stay silent. "custom" is listed as a cloud type, but its address is the user's own.
fn silence_limit(connection: &InstanceConnection) -> u64 {
    let entry = connection.entry.as_ref();
    if entry.is_some_and(|entry| entry.kind == "cloud" && entry.id != "custom") {
        CLOUD_SILENCE_MS
    } else {
        OWN_SERVER_SILENCE_MS
    }
}

fn adapter_of(protocol: &str) -> Option<Adapter> {
    match protocol {
        "openai" => Some(Adapter::OpenAi),
        "ollama" => Some(Adapter::Ollama),
        "anthropic" => Some(Adapter::Anthropic),
        "gemini" => Some(Adapter::Gemini),
        _ => None,
    }
}

/// The model a request names; empty when the body is not JSON, which the engine then answers itself.
pub fn requested_model(text: &str) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|body| body.get("model").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default()
}

/// `@instance/model`, split at the first slash: model ids such as OpenRouter's carry slashes of their own.
pub fn parse_ref(model: &str) -> Option<(&str, &str)> {
    let slash = model.find('/')?;
    (slash > 1).then(|| (&model[1..slash], &model[slash + 1..]))
}

fn cors_headers(origin: &str) -> BTreeMap<String, String> {
    let allow = if origin.is_empty() { "*" } else { origin };
    BTreeMap::from([
        ("access-control-allow-origin".to_owned(), allow.to_owned()),
        (
            "access-control-allow-methods".to_owned(),
            "POST, OPTIONS".to_owned(),
        ),
        (
            "access-control-allow-headers".to_owned(),
            "content-type, x-request-id".to_owned(),
        ),
        ("vary".to_owned(), "Origin".to_owned()),
    ])
}

fn json_headers(extra: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut headers = extra.clone();
    headers.insert("content-type".to_owned(), "application/json".to_owned());
    headers
}

/// The headers of a stream: the CORS ones, plus the event-stream type that no caching may alter.
fn stream_headers(cors: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut headers = cors.clone();
    headers.insert("content-type".to_owned(), "text/event-stream".to_owned());
    headers.insert("cache-control".to_owned(), "no-cache".to_owned());
    headers
}

fn error_reply(status: u16, message: &str, headers: &BTreeMap<String, String>) -> GatewayReply {
    let body = json!({ "error": { "kind": "provider-unknown-error", "message": message } });
    GatewayReply {
        status,
        headers: json_headers(headers),
        body: serde_json::to_string(&body).unwrap_or_default(),
    }
}

/// A failure with the provider's label, as the renderer reads it.
fn named(failure: &ProviderError, label: &str) -> Value {
    let mut value = serde_json::to_value(failure).unwrap_or(Value::Null);
    if let Some(object) = value.as_object_mut() {
        object.insert("provider".to_owned(), json!(label));
    }
    value
}

/// An account's failure with its label and, when the runtime gave one, the time its limit resets.
fn named_account(failure: &AccountFailure, label: &str) -> Value {
    let mut value = named(&failure.failure, label);
    if let (Some(object), Some(resets_at)) = (value.as_object_mut(), &failure.resets_at) {
        object.insert("resetsAt".to_owned(), resets_at.clone());
    }
    value
}

fn frame(payload: &Value) -> String {
    format!(
        "data: {}\n\n",
        serde_json::to_string(payload).unwrap_or_default()
    )
}

/// The SSE answer, written through the shared writer and handed to the sink frame by frame. A failure names its
/// provider, which the writer's own frame does not, so that one frame is replaced once the writer has recorded the
/// failure's kind.
struct SseAnswer<'a, C: FnMut() -> u64> {
    writer: SseWriter<C>,
    sink: &'a mut dyn ReplySink,
    reader_gone: bool,
    reasoned: bool,
}

impl<'a, C: FnMut() -> u64> SseAnswer<'a, C> {
    fn new(clock: C, sink: &'a mut dyn ReplySink) -> Self {
        Self {
            writer: SseWriter::new(clock),
            sink,
            reader_gone: false,
            reasoned: false,
        }
    }

    fn flush(&mut self) {
        for frame in self.writer.take_frames() {
            self.write(&frame);
        }
    }

    fn write(&mut self, text: &str) {
        if self.reader_gone {
            return;
        }
        if !self.sink.chunk(text.as_bytes()) {
            // The reader has gone: nothing more is written, and the upstream is told to stop.
            self.abort();
        }
    }

    fn reader_gone(&self) -> bool {
        self.reader_gone
    }

    /// The reader went away between frames: nothing more is written, not even the closing frames.
    fn abort(&mut self) {
        self.reader_gone = true;
        self.writer.stop("abort");
    }

    fn error(&mut self, failure: &ProviderError, label: &str) {
        self.error_named(failure, named(failure, label));
    }

    fn error_named(&mut self, failure: &ProviderError, named: Value) {
        if self.writer.is_closed() {
            return;
        }
        self.writer.error(failure);
        let _bare = self.writer.take_frames();
        self.write(&frame(&json!({ "error": named })));
    }

    fn retry(&mut self, attempt: u64, wait_ms: f64) {
        self.writer
            .retry(attempt, MAX_RETRIES, Some(wait_ms as u64));
        self.flush();
    }

    fn done(&mut self) {
        self.writer.done();
        self.flush();
    }
}

impl<C: FnMut() -> u64> AccountSink for SseAnswer<'_, C> {
    fn delta(&mut self, delta: Delta) {
        self.reasoned |= delta.reasoning.is_some();
        self.writer.delta(delta);
        self.flush();
    }

    fn finish(&mut self, reason: FinishReason, usage: Usage) {
        self.writer.finish(Some(reason), usage);
        self.flush();
    }

    fn provider_state(&mut self, state: &ProviderState) {
        self.writer.provider_state(state);
        self.flush();
    }

    fn started(&mut self) {
        self.writer.mark_started();
    }

    fn cancelled(&self) -> bool {
        self.reader_gone
    }
}

/// An account's answer collected into one completion, for a request that did not ask to stream.
#[derive(Default)]
struct Collected {
    content: String,
    reasoning: String,
    tool_calls: Vec<Value>,
    finish: Option<FinishReason>,
    usage: Usage,
    provider_state: Option<ProviderState>,
}

impl AccountSink for Collected {
    fn delta(&mut self, delta: Delta) {
        self.content
            .push_str(delta.content.as_deref().unwrap_or(""));
        self.reasoning
            .push_str(delta.reasoning.as_deref().unwrap_or(""));
        // Each call is rebuilt as the reference rebuilds it: its id, its type and its function, and no index.
        for call in delta.tool_calls {
            let mut value = Map::new();
            if let Some(id) = call.get("id") {
                value.insert("id".to_owned(), id.clone());
            }
            value.insert("type".to_owned(), json!("function"));
            if let Some(function) = call.get("function") {
                value.insert("function".to_owned(), function.clone());
            }
            self.tool_calls.push(Value::Object(value));
        }
    }

    fn finish(&mut self, reason: FinishReason, usage: Usage) {
        self.finish = Some(reason);
        self.usage = usage;
    }

    fn provider_state(&mut self, state: &ProviderState) {
        self.provider_state = Some(state.clone());
    }
}

impl Collected {
    fn completion(&self) -> Value {
        let mut out = completion(
            &self.content,
            &self.reasoning,
            &self.tool_calls,
            self.finish.unwrap_or(FinishReason::Stop),
            self.usage,
        );
        if let Some(state) = &self.provider_state {
            out["provider_state"] = json!(state);
        }
        out
    }
}

/// How a request ended without an answer: a failure to name, or the reader gone while the retry rule was waiting.
enum Stopped {
    Failed(ProviderError),
    ReaderGone,
}

/// The gateway, over the registry, the network and the account runtimes it may reach.
pub struct Gateway<'a, K: KvStore, S: Keystore, H: HttpClient> {
    pub registry: &'a Registry<K, S>,
    pub http: &'a H,
    pub sleeper: &'a dyn Sleeper,
    pub accounts: &'a [(&'a str, &'a dyn AccountRuntime)],
    pub allowed_origin: &'a dyn Fn(&str) -> bool,
    pub engine_port: &'a dyn Fn() -> u16,
    pub clock: &'a dyn Fn() -> u64,
    /// What the answers taught, for the caller to store once a request is over.
    pub learned: RefCell<Vec<Learned>>,
}

/// What a provider is asked, and how that becomes a request, so a refused part can be left out and asked again.
struct Upstream<'a> {
    chat: ChatRequest,
    build: &'a dyn Fn(&ChatRequest) -> HttpRequest,
    base_url: &'a str,
    model: &'a str,
    /// What is known of the model already, so the same is not learned again from every answer.
    facts: ModelFacts,
    /// OpenAI's chat endpoint, where newer models take tools only with thinking off.
    may_need_off_for_tools: bool,
    /// A server the user runs. A cloud can refuse tools over one bad schema, and a reply without them would hide that.
    own_server: bool,
    /// The user picked a level to think at, so it is never switched off for them.
    picked: bool,
    /// How often a request that failed is sent again. None at all also means no second wording of it.
    retries: u64,
}

/// What a request says about thinking: the level, the switch alone, or else the wish to see it, which only some
/// adapters put in words. None when it says nothing.
fn wish_of(chat: &ChatRequest) -> Option<String> {
    let switch = |on: bool| format!("switch {}", if on { "on" } else { "off" });
    chat.thinking_level
        .clone()
        .or_else(|| think_of(chat).map(switch))
        .or_else(|| (!chat.hide_thoughts).then(|| "see".to_owned()))
}

/// The request without its wish. Without a level the thoughts are still shown, unless they were what was refused or
/// thinking was not wanted.
fn without_wish(chat: &ChatRequest) -> ChatRequest {
    ChatRequest {
        hide_thoughts: think_of(chat) != Some(true),
        think: None,
        thinking_level: None,
        chat_template_kwargs: None,
        ..chat.clone()
    }
}

fn without_tools(chat: &ChatRequest) -> ChatRequest {
    ChatRequest {
        tools: Vec::new(),
        ..chat.clone()
    }
}

fn switched_off(chat: &ChatRequest) -> ChatRequest {
    ChatRequest {
        think: Some(false),
        thinking_level: Some("off".to_owned()),
        ..chat.clone()
    }
}

/// The level a request carries, in the provider's own word for it.
fn level_sent(request: &HttpRequest) -> Option<String> {
    let body: Value = serde_json::from_str(request.body.as_deref()?).ok()?;
    [
        "/reasoning_effort",
        "/reasoning/effort",
        "/output_config/effort",
        "/generationConfig/thinkingConfig/thinkingLevel",
        "/think",
    ]
    .iter()
    .find_map(|path| body.pointer(path)?.as_str().map(str::to_owned))
}

/// The levels a refusal names instead of the one sent, or none when it names no list.
fn levels_in(refusal: &ProviderError, sent: Option<&str>) -> Vec<String> {
    let words = refusal.provider_message.as_deref().unwrap_or_default();
    sent.map_or_else(Vec::new, |sent| levels_named(words, sent))
}

/// Whether the model refuses tools together with thinking, and not one of the two alone.
fn blames_the_pair(chat: &ChatRequest, refusal: &ProviderError, sent: Option<&str>) -> bool {
    let words = refusal
        .provider_message
        .as_deref()
        .unwrap_or_default()
        .to_lowercase();
    !chat.tools.is_empty()
        && sent != Some("none")
        && matches!(refusal.status, Some(400 | 422))
        // One that lists the levels a model takes is about the level, whatever else it names.
        && levels_in(refusal, sent).is_empty()
        && ["reasoning", "tool"].iter().all(|word| words.contains(word))
}

/// The request without its wish about thinking, where the refusal can be about that. What it teaches is kept only when
/// the refusal says so: any other error can be gone by the second try.
fn without_refused_wish(
    chat: &ChatRequest,
    refusal: &ProviderError,
    sent: Option<&str>,
) -> Option<(ChatRequest, Vec<Lesson>)> {
    let wish = wish_of(chat).filter(|_| may_refuse_a_field(refusal))?;
    let words = refusal.provider_message.as_deref().unwrap_or_default();
    let mut lessons = Vec::new();
    if blames_thinking(words, sent) {
        lessons.push(Lesson::RefusesThinking(wish));
    }
    let levels = levels_in(refusal, sent);
    if !levels.is_empty() {
        lessons.push(Lesson::TakesLevels(levels));
    }
    Some((without_wish(chat), lessons))
}

fn blames_the_level(refusal: &ProviderError) -> bool {
    let words = refusal.provider_message.as_deref().unwrap_or_default();
    ["reasoning", "none"]
        .iter()
        .any(|word| words.to_lowercase().contains(word))
}

/// Whether a refusal can be about a field the server does not take, and not about the conversation or the account.
fn may_refuse_a_field(failure: &ProviderError) -> bool {
    matches!(failure.status, Some(400 | 422))
        && !matches!(
            failure.kind,
            ErrorKind::ContextTooLong
                | ErrorKind::ToolsUnsupported
                | ErrorKind::InvalidKey
                | ErrorKind::Refused
                | ErrorKind::NoCredit
                | ErrorKind::RegionUnavailable
                | ErrorKind::RateLimited
        )
}

impl<K: KvStore, S: Keystore, H: HttpClient> Gateway<'_, K, S, H> {
    /// Answers one request into the sink. An `Err` is a network failure the renderer sees as its fetch failing; when
    /// it comes after the head, the reply is cut off there.
    pub fn serve(
        &self,
        request: &GatewayRequest,
        sink: &mut dyn ReplySink,
    ) -> Result<(), TransportError> {
        let origin = request
            .origin
            .as_deref()
            .filter(|origin| !origin.is_empty());
        if let Some(origin) = origin
            && !(self.allowed_origin)(origin)
        {
            warn!(target: "providers.gateway", "refused an origin");
            send_reply(sink, error_reply(403, REFUSED_ORIGIN, &BTreeMap::new()));
            return Ok(());
        }
        let cors = cors_headers(origin.unwrap_or(""));
        if request.method == "OPTIONS" {
            send_reply(
                sink,
                GatewayReply {
                    status: 204,
                    headers: cors,
                    body: String::new(),
                },
            );
            return Ok(());
        }
        // The reference compares the URL's host, which keeps a port, so `chat:8080` is not the chat endpoint.
        let host = Url::parse(&request.url)
            .ok()
            .filter(|url| url.port().is_none())
            .and_then(|url| url.host_str().map(str::to_owned));
        let engine_path = match host.as_deref() {
            Some("chat") => Some(ENGINE_PATH),
            Some("completions") => Some(COMPLETIONS_PATH),
            Some("tokenize") => Some(TOKENIZE_PATH),
            Some("apply-template") => Some(TEMPLATE_PATH),
            _ => None,
        };
        let Some(path) = engine_path.filter(|_| request.method == "POST") else {
            send_reply(sink, error_reply(404, "Unknown gateway endpoint.", &cors));
            return Ok(());
        };
        let local_only = path != ENGINE_PATH;

        let cid = request.request_id.as_deref().filter(|id| !id.is_empty());
        let model = requested_model(&request.body);
        // A remote reference never reaches the engine, whether or not its provider exists.
        if local_only && model.starts_with('@') {
            send_reply(
                sink,
                error_reply(400, "This route needs a local model.", &cors),
            );
            return Ok(());
        }
        if model.starts_with('@') {
            self.route_remote(&model, &request.body, &cors, cid, sink);
            return Ok(());
        }
        self.passthrough(request, &cors, cid, path, sink)
            .inspect_err(|_| {
                warn!(target: "providers.gateway", "engine unreachable");
            })
    }

    /// Answers one request and returns the whole reply, for a caller that does not stream.
    pub fn handle(&self, request: &GatewayRequest) -> Result<GatewayReply, TransportError> {
        let mut buffer = ReplyBuffer::default();
        self.serve(request, &mut buffer)?;
        Ok(GatewayReply {
            status: buffer.status,
            headers: buffer.headers,
            body: String::from_utf8_lossy(&buffer.body).into_owned(),
        })
    }

    /// The built-in engine's answer, as it came: status, headers less the framing ones, and the body chunk by chunk.
    /// A reader that goes away cancels the engine's request.
    fn passthrough(
        &self,
        request: &GatewayRequest,
        cors: &BTreeMap<String, String>,
        cid: Option<&str>,
        path: &str,
        sink: &mut dyn ReplySink,
    ) -> Result<(), TransportError> {
        let url = format!("http://127.0.0.1:{}{path}", (self.engine_port)());
        let mut headers = BTreeMap::from([(
            "content-type".to_owned(),
            request
                .content_type
                .clone()
                .unwrap_or_else(|| "application/json".to_owned()),
        )]);
        if let Some(cid) = cid {
            headers.insert("x-request-id".to_owned(), cid.to_owned());
        }
        let mut asked = HttpRequest {
            method: Method::Post,
            url,
            headers,
            body: pictures::webp_as_png(&request.body).or_else(|| Some(request.body.clone())),
            timeout_ms: None,
            // The built-in engine runs under Draggy's watch, and a large model may need hours for a long prompt.
            silence_ms: None,
        };
        let (mut head, mut body) = self.http.open(&asked)?;
        // A chat sends its old pictures every time, so one the engine cannot read would end it for good.
        if !head.ok() {
            let error = read_text(body.as_mut())?;
            let readable = error
                .contains(pictures::REFUSAL)
                .then(|| pictures::without_unreadable(asked.body.as_deref()?))
                .flatten();
            if readable.is_some() {
                warn!(target: "providers.gateway", "engine refused a picture, asked again without it");
                asked.body = readable;
                (head, body) = self.http.open(&asked)?;
            } else {
                body = Box::new(Whole::from(error));
            }
        }
        let mut out: BTreeMap<String, String> = head
            .headers
            .iter()
            .filter(|(key, _)| !DROPPED_HEADERS.contains(&key.to_ascii_lowercase().as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        out.extend(cors.iter().map(|(key, value)| (key.clone(), value.clone())));
        sink.head(head.status, &out);
        while let Some(chunk) = body.next_chunk()? {
            if !sink.chunk(&chunk) {
                body.cancel();
                break;
            }
        }
        Ok(())
    }

    fn route_remote(
        &self,
        model: &str,
        text: &str,
        cors: &BTreeMap<String, String>,
        cid: Option<&str>,
        sink: &mut dyn ReplySink,
    ) {
        let parsed = parse_ref(model);
        let connection =
            parsed.and_then(|(instance_id, _)| self.registry.connection_for(instance_id));
        let not_set_up = |sink: &mut dyn ReplySink| {
            send_reply(
                sink,
                error_reply(
                    404,
                    &format!("No enabled provider is set up for {model}."),
                    cors,
                ),
            );
        };
        let (Some(connection), Some((_, model_id))) = (connection, parsed) else {
            return not_set_up(sink);
        };
        if !connection.instance.enabled || model_id.is_empty() {
            return not_set_up(sink);
        }
        let protocol = connection
            .entry
            .as_ref()
            .map(|entry| entry.protocol.as_str())
            .filter(|protocol| !protocol.is_empty())
            .unwrap_or("openai")
            .to_owned();
        let is_account = connection
            .entry
            .as_ref()
            .is_some_and(|entry| entry.kind == "account");
        let account = if is_account {
            self.accounts
                .iter()
                .find(|(name, _)| *name == protocol)
                .map(|(_, runtime)| *runtime)
        } else {
            None
        };
        let adapter = if account.is_some() {
            None
        } else {
            adapter_of(&protocol)
        };
        if account.is_none() && adapter.is_none() {
            return send_reply(
                sink,
                error_reply(404, &format!("No adapter for {model}."), cors),
            );
        }
        let Ok(mut body) = serde_json::from_str::<Value>(text) else {
            return send_reply(sink, error_reply(400, "The request is not JSON.", cors));
        };
        if let Some(entry) = &connection.entry {
            picture_limits::fit(&mut body, text.len(), &entry.id, model_id);
        }
        let label = connection.instance.label.clone();
        if let Some(runtime) = account {
            return self.route_account(runtime, &body, &connection, model_id, cors, &label, sink);
        }
        let Some(adapter) = adapter else {
            return send_reply(
                sink,
                error_reply(404, &format!("No adapter for {model}."), cors),
            );
        };
        // Rust-only: the reference hands any parsed object to the adapter; a body the typed request cannot read is refused.
        let Ok(chat) = serde_json::from_value::<ChatRequest>(body.clone()) else {
            return send_reply(sink, error_reply(400, "The request is not JSON.", cors));
        };
        let connection_view = connection.adapter();
        let build = |chat: &ChatRequest| HttpRequest {
            silence_ms: Some(silence_limit(&connection)),
            ..match adapter {
                Adapter::OpenAi => openai::build_request(chat, &connection_view, model_id),
                Adapter::Ollama => ollama::build_request(chat, &connection_view, model_id),
                Adapter::Anthropic => anthropic::build_request(chat, &connection_view, model_id),
                Adapter::Gemini => gemini::build_request(chat, &connection_view, model_id),
            }
        };
        let request = build(&chat);
        let allowed = self
            .registry
            .enabled_base_urls()
            .iter()
            .any(|base| request.url == *base || request.url.starts_with(&format!("{base}/")));
        if !allowed {
            return send_reply(sink, error_reply(403, NOT_CONFIGURED, cors));
        }
        debug!(target: "providers.gateway", provider = %connection.instance.id, protocol = %protocol, stream = truthy(body.get("stream")), "routing to provider");
        let instance_id = connection.instance.id.clone();
        let facts = self.registry.facts_of(&connection.base_url, model_id);
        let now = (self.clock)();
        let picked = think_of(&chat) == Some(true);
        let mut chat = ChatRequest {
            levels_named: facts.levels(now).unwrap_or_default(),
            ..chat
        };
        if !picked && !chat.tools.is_empty() && facts.tools_stop_thinking(now) {
            chat = switched_off(&chat);
        }
        let refused = wish_of(&chat).is_some_and(|wish| facts.refuses_thinking(&wish, now));
        let upstream = Upstream {
            chat: if refused { without_wish(&chat) } else { chat },
            build: &build,
            base_url: &connection.base_url,
            model: model_id,
            may_need_off_for_tools: connection
                .entry
                .as_ref()
                .and_then(|entry| entry.quirks.as_ref()?.get("reasoningEffort"))
                .is_some_and(|quirk| truthy(Some(quirk))),
            own_server: connection
                .entry
                .as_ref()
                .is_none_or(|entry| entry.kind == "local" || entry.id == "custom"),
            picked,
            facts,
            // A small request nobody waits for is not worth a second try, least of all at a limit.
            retries: if truthy(body.get("draggy_once")) {
                0
            } else {
                MAX_RETRIES
            },
        };
        if truthy(body.get("stream")) {
            return self.stream_answer(adapter, &instance_id, &upstream, cid, cors, &label, sink);
        }
        self.answer_once(adapter, &instance_id, &upstream, cid, cors, &label, sink);
    }

    /// The answer to a request. A server that refuses a wish about thinking, or tools, is asked once more without it,
    /// and only an answer to that blames it. A picked level is not given up for the tools: the user hears of it instead.
    fn fetch(
        &self,
        upstream: &Upstream<'_>,
        cid: Option<&str>,
        mut on_retry: impl FnMut(u64, f64) -> bool,
    ) -> Result<(HttpHead, Box<dyn ByteStream>), Stopped> {
        let mut chat = Cow::Borrowed(&upstream.chat);
        let mut request = (upstream.build)(&chat);
        let mut lessons = Vec::new();
        let mut asked = Vec::new();
        let mut refused_tools = None;
        loop {
            let refusal =
                match self.fetch_with_retries(&request, upstream.retries, cid, &mut on_retry) {
                    Ok(answer) => {
                        self.learn(upstream, lessons);
                        return Ok(answer);
                    }
                    Err(Stopped::Failed(refusal)) => refusal,
                    gone => return gone,
                };
            if upstream.retries == 0 {
                return Err(Stopped::Failed(refusal));
            }
            // Switching thinking off for the tools did not help, so that is not what was wrong.
            lessons.retain(|lesson| *lesson != Lesson::ToolsStopThinking);
            let sent = level_sent(&request);
            let leaner = if upstream.may_need_off_for_tools
                && blames_the_pair(&chat, &refusal, sent.as_deref())
            {
                if upstream.picked {
                    return Err(Stopped::Failed(ProviderError {
                        kind: ErrorKind::ToolsOrThinking,
                        ..refusal
                    }));
                }
                Some((switched_off(&chat), vec![Lesson::ToolsStopThinking]))
            } else if upstream.own_server
                && refusal.kind == ErrorKind::ToolsUnsupported
                && !chat.tools.is_empty()
            {
                Some((without_tools(&chat), vec![Lesson::RefusesTools]))
            } else {
                without_refused_wish(&chat, &refusal, sent.as_deref())
            };
            asked.push(request.body);
            let retry = leaner
                .map(|(next, taught)| ((upstream.build)(&next), next, taught))
                .filter(|(retry, ..)| !asked.contains(&retry.body));
            let Some((retry, next, taught)) = retry else {
                // Off was our idea, so a refusal of it would tell the user nothing about their request.
                let told = refused_tools.filter(|_| blames_the_level(&refusal));
                return Err(Stopped::Failed(told.unwrap_or(refusal)));
            };
            warn!(target: "providers.gateway", model = %upstream.model, status = refusal.status, lessons = ?taught, "refused, asking once more without that part");
            if taught.contains(&Lesson::ToolsStopThinking) {
                refused_tools = Some(refusal);
            }
            lessons.extend(taught);
            chat = Cow::Owned(next);
            request = retry;
        }
    }

    fn learn_from_thoughts(&self, upstream: &Upstream<'_>) {
        let unasked = upstream.chat.thinking_level.is_none() && think_of(&upstream.chat).is_none();
        if unasked && !upstream.facts.thinks_unasked {
            self.learn(upstream, vec![Lesson::ThinksUnasked]);
        } else if !upstream.facts.thinks {
            self.learn(upstream, vec![Lesson::Thinks]);
        }
    }

    fn learn(&self, upstream: &Upstream<'_>, lessons: Vec<Lesson>) {
        self.learned
            .borrow_mut()
            .extend(lessons.into_iter().map(|lesson| Learned {
                base_url: upstream.base_url.to_owned(),
                model: upstream.model.to_owned(),
                lesson,
            }));
    }

    /// One upstream request with the retry rule; `on_retry` sees each wait before it starts. Returns the answer's
    /// head with its body still to read, or the failure once the rule gives up.
    fn fetch_with_retries(
        &self,
        request: &HttpRequest,
        retries: u64,
        cid: Option<&str>,
        mut on_retry: impl FnMut(u64, f64) -> bool,
    ) -> Result<(HttpHead, Box<dyn ByteStream>), Stopped> {
        let mut attempt = 0u64;
        loop {
            // Our id travels upstream so a provider that echoes it back can be matched; the adapter's own headers win.
            let mut headers = BTreeMap::new();
            if let Some(cid) = cid {
                headers.insert("x-request-id".to_owned(), cid.to_owned());
            }
            headers.extend(request.headers.clone());
            let attempt_request = HttpRequest {
                headers,
                ..request.clone()
            };
            let (head, mut body) = match self.http.open(&attempt_request) {
                Ok(opened) => opened,
                Err(error) => {
                    warn!(target: "providers.gateway", attempt, "provider unreachable");
                    return Err(Stopped::Failed(from_network(&error)));
                }
            };
            if head.ok() {
                debug!(target: "providers.gateway", attempt, status = head.status, "provider responded");
                return Ok((head, body));
            }
            // A refusal's text is read whole, since the failure is named from it; a body that cannot be read leaves it empty.
            let text = read_text(&mut *body).unwrap_or_default();
            let failure = from_response_text(head.status, &text, &head.headers, (self.clock)());
            warn!(target: "providers.gateway", status = head.status, attempt, kind = ?failure.kind, "provider refused");
            let wait_ms = match failure.retry_after {
                Some(seconds) => seconds * 1000.0,
                None => 1000.0 * 2f64.powi(i32::try_from(attempt).unwrap_or(i32::MAX)),
            };
            if attempt >= retries || !is_retryable(&failure) || wait_ms > MAX_WAIT_MS {
                return Err(Stopped::Failed(failure));
            }
            // A reader gone before the retry, or during its wait, gets no second request, as the reference's aborted signal.
            if !on_retry(attempt + 1, wait_ms) || !self.sleeper.wait(wait_ms as u64) {
                return Err(Stopped::ReaderGone);
            }
            attempt += 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn stream_answer(
        &self,
        adapter: Adapter,
        instance_id: &str,
        upstream: &Upstream<'_>,
        cid: Option<&str>,
        cors: &BTreeMap<String, String>,
        label: &str,
        sink: &mut dyn ReplySink,
    ) {
        sink.head(200, &stream_headers(cors));
        let clock = self.clock;
        let mut out = SseAnswer::new(clock, sink);
        let fetched = self.fetch(upstream, cid, |attempt, wait_ms| {
            out.retry(attempt, wait_ms);
            !out.reader_gone()
        });
        let (_, mut body) = match fetched {
            Ok(opened) => opened,
            Err(Stopped::Failed(failure)) => {
                out.error(&failure, label);
                out.done();
                return;
            }
            Err(Stopped::ReaderGone) => {
                out.abort();
                return;
            }
        };
        let mut stream = adapter_stream(adapter, instance_id, upstream.model);
        let failure = pump(&mut *body, &mut *stream, &mut out);
        if out.reasoned {
            self.learn_from_thoughts(upstream);
        }
        if let Some(failure) = failure {
            out.error(&failure, label);
        }
        out.done();
    }

    #[allow(clippy::too_many_arguments)]
    fn answer_once(
        &self,
        adapter: Adapter,
        instance_id: &str,
        upstream: &Upstream<'_>,
        cid: Option<&str>,
        cors: &BTreeMap<String, String>,
        label: &str,
        sink: &mut dyn ReplySink,
    ) {
        let fetched = self.fetch(upstream, cid, |_, _| true);
        let (_, mut body) = match fetched {
            Ok(opened) => opened,
            Err(Stopped::Failed(failure)) => {
                return send_reply(sink, failed_once(&failure, label, cors));
            }
            // A whole reply has no reader to lose, so only a sleeper can report this; nothing is written.
            Err(Stopped::ReaderGone) => return,
        };
        let text = match read_text(&mut *body) {
            Ok(text) => text,
            Err(error) => {
                return send_reply(sink, failed_once(&from_network(&error), label, cors));
            }
        };
        let json: Value = match serde_json::from_str(&text) {
            Ok(json) => json,
            Err(error) => {
                return send_reply(
                    sink,
                    failed_once(
                        &from_network(&TransportError {
                            message: error.to_string(),
                            cause_message: None,
                            code: None,
                        }),
                        label,
                        cors,
                    ),
                );
            }
        };
        let answer = match adapter {
            Adapter::OpenAi => openai::translate_json(&json, Some(instance_id), upstream.model),
            Adapter::Ollama => Ok(ollama::translate_json(&json)),
            Adapter::Anthropic => anthropic::translate_json(&json, Some(instance_id)),
            Adapter::Gemini => gemini::translate_json(&json, Some(instance_id)),
        };
        match answer {
            Ok(answer) => {
                if !answer.reasoning.is_empty() {
                    self.learn_from_thoughts(upstream);
                }
                let mut out = completion_value(&answer);
                if let Some(state) = answer.provider_state {
                    out["provider_state"] = json!(state);
                }
                send_reply(
                    sink,
                    GatewayReply {
                        status: 200,
                        headers: json_headers(cors),
                        body: out.to_string(),
                    },
                );
            }
            Err(failure) => send_reply(sink, failed_once(&failure, label, cors)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn route_account(
        &self,
        runtime: &dyn AccountRuntime,
        body: &Value,
        connection: &InstanceConnection,
        model_id: &str,
        cors: &BTreeMap<String, String>,
        label: &str,
        sink: &mut dyn ReplySink,
    ) {
        let call = AccountCall {
            body,
            connection,
            model_id,
        };
        if truthy(body.get("stream")) {
            sink.head(200, &stream_headers(cors));
            let mut out = SseAnswer::new(self.clock, sink);
            if let Err(failure) = runtime.stream(&call, &mut out) {
                out.error_named(&failure.failure, named_account(&failure, label));
            }
            out.done();
            return;
        }
        let mut collected = Collected::default();
        match runtime.stream(&call, &mut collected) {
            Ok(()) => send_reply(
                sink,
                GatewayReply {
                    status: 200,
                    headers: json_headers(cors),
                    body: collected.completion().to_string(),
                },
            ),
            Err(failure) => {
                let body = json!({ "error": named_account(&failure, label) });
                send_reply(
                    sink,
                    GatewayReply {
                        status: 502,
                        headers: json_headers(cors),
                        body: body.to_string(),
                    },
                );
            }
        }
    }
}

/// Reads the upstream body into the answer until it ends, fails or the reader goes. Returns the failure it ended on.
fn pump<C: FnMut() -> u64>(
    body: &mut dyn ByteStream,
    stream: &mut dyn StreamDriver,
    out: &mut SseAnswer<'_, C>,
) -> Option<ProviderError> {
    loop {
        let (events, ended) = match body.next_chunk() {
            Ok(Some(chunk)) => (stream.push(&chunk), false),
            Ok(None) => (stream.finish(), true),
            Err(error) => return Some(from_network(&error)),
        };
        for event in events {
            if let Some(failure) = write_event(out, event) {
                return Some(failure);
            }
        }
        if out.reader_gone() {
            body.cancel();
            return None;
        }
        if ended {
            return None;
        }
    }
}

/// Writes one decoded event as llama-server's stream carries it. An upstream failure is returned instead.
fn write_event<C: FnMut() -> u64>(
    out: &mut SseAnswer<'_, C>,
    event: StreamEvent,
) -> Option<ProviderError> {
    match event {
        StreamEvent::TextDelta { text } => out.delta(Delta {
            content: Some(text),
            ..Delta::default()
        }),
        StreamEvent::ReasoningDelta { text } => out.delta(Delta {
            reasoning: Some(text),
            ..Delta::default()
        }),
        StreamEvent::ToolCallDelta {
            index,
            id,
            name,
            arguments,
        } => {
            let mut function = Map::new();
            if let Some(name) = name {
                function.insert("name".to_owned(), json!(name));
            }
            function.insert("arguments".to_owned(), json!(arguments));
            let mut call = Map::new();
            call.insert("index".to_owned(), json!(index));
            if let Some(id) = id {
                call.insert("id".to_owned(), json!(id));
            }
            call.insert("type".to_owned(), json!("function"));
            call.insert("function".to_owned(), Value::Object(function));
            out.delta(Delta {
                tool_calls: vec![Value::Object(call)],
                ..Delta::default()
            });
        }
        StreamEvent::ProviderState { state } => out.provider_state(&state),
        StreamEvent::Finish { reason, usage } => out.finish(reason, usage),
        StreamEvent::Error { error } => return Some(error),
    }
    None
}

fn adapter_stream(adapter: Adapter, instance_id: &str, model_id: &str) -> Box<dyn StreamDriver> {
    match adapter {
        Adapter::OpenAi => Box::new(Driver(openai::stream(Some(instance_id), model_id))),
        Adapter::Ollama => Box::new(Driver(ollama::stream())),
        Adapter::Anthropic => Box::new(Driver(anthropic::stream(Some(instance_id)))),
        Adapter::Gemini => Box::new(Driver(gemini::stream(Some(instance_id)))),
    }
}

/// The part of a stream the gateway drives, whichever adapter's decoder sits behind it.
trait StreamDriver {
    fn push(&mut self, bytes: &[u8]) -> Vec<StreamEvent>;
    fn finish(&mut self) -> Vec<StreamEvent>;
}

struct Driver<D: crate::adapters::common::Decoder>(Stream<D>);

impl<D: crate::adapters::common::Decoder> StreamDriver for Driver<D> {
    fn push(&mut self, bytes: &[u8]) -> Vec<StreamEvent> {
        self.0.push(bytes)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        self.0.finish()
    }
}

fn failed_once(
    failure: &ProviderError,
    label: &str,
    cors: &BTreeMap<String, String>,
) -> GatewayReply {
    let status = match failure.status {
        Some(status) if status >= 400 => status,
        _ => 502,
    };
    GatewayReply {
        status,
        headers: json_headers(cors),
        body: json!({ "error": named(failure, label) }).to_string(),
    }
}

/// A complete answer in llama-server's shape, as the adapters' completions are written.
fn completion_value(answer: &Completion) -> Value {
    let calls: Vec<Value> = answer
        .tool_calls
        .iter()
        .map(|call| {
            let mut function = Map::new();
            function.insert("name".to_owned(), json!(call.name));
            function.insert("arguments".to_owned(), json!(call.arguments));
            let mut value = Map::new();
            if let Some(id) = &call.id {
                value.insert("id".to_owned(), json!(id));
            }
            value.insert("type".to_owned(), json!("function"));
            value.insert("function".to_owned(), Value::Object(function));
            Value::Object(value)
        })
        .collect();
    completion(
        &answer.content,
        &answer.reasoning,
        &calls,
        answer.finish,
        answer.usage,
    )
}

mod picture_limits;
mod pictures;
#[cfg(test)]
mod tests;
