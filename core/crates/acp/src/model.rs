//! The `ModelClient` of a headless run: the loop's request goes to a catalog provider over HTTP, and the
//! provider's stream comes back as the loop's chunks, with each delta also written to the event log.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use draggy_agent::agent_loop::{
    ChatRequest, ChunkStream, FinalCounts, ModelChunk, ModelClient, ProviderState, RepairRequest,
    ToolCall, ToolCallDelta, TurnError, WireMessage,
};
use draggy_agent::compaction::{
    SummaryMessage, SummaryReply, read_summary_reply, summary_request_body,
};
use draggy_agent::fold::NoReply;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent::tool_channel::read_arguments;
use draggy_providers::adapters::common::{Connection, Stream};
use draggy_providers::adapters::{anthropic, gemini, ollama, openai};
use draggy_providers::errors::from_response_text;
use draggy_providers::http::{HttpRequest, Method};
use draggy_providers::types::{
    self, ChatMessage, Content, ContentPart, ErrorKind, FinishReason, FunctionSpec, ImageUrl,
    ProviderError, StreamEvent, ToolCallFunction, ToolSpec,
};
use serde_json::json;

use crate::host::STOP_POLL;
use crate::stream::{Event, Sink};

/// Where requests go: the catalog entry's protocol, address and key.
#[derive(Clone)]
pub struct Target {
    pub protocol: String,
    pub connection: Connection,
}

impl Target {
    fn provider(&self) -> &str {
        self.connection.instance_id.as_deref().unwrap_or_default()
    }
}

/// The environment variable that holds a provider's key, such as `OPENAI_API_KEY` or `OLLAMA_CLOUD_API_KEY`.
pub fn key_variable(provider: &str) -> String {
    let name: String = provider
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("{name}_API_KEY")
}

/// The sampling flags a run sends with every request.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sampling {
    pub max_tokens: Option<i64>,
    pub temperature: Option<f64>,
}

/// The HTTP client of a run. Its own timeout is the run's limit; the run's deadline stops it sooner.
pub fn client(limit: Duration, no_proxy: bool) -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15).min(limit))
        .timeout(limit);
    if no_proxy {
        builder = builder.no_proxy();
    }
    if let Ok(config) = draggy_web::tls::platform_config() {
        builder = builder.use_preconfigured_tls(config);
    }
    builder
        .build()
        .map_err(|error| format!("Could not start the HTTP client: {}", chain(&error)))
}

/// One provider model, reached over HTTP.
pub struct HttpModel {
    pub target: Target,
    pub model: String,
    pub sampling: Sampling,
    pub client: reqwest::blocking::Client,
    pub cancel: CancelSignal,
    pub sink: Rc<Sink>,
    /// The provider's own error, when the latest request ended in one. The loop only hears its text.
    pub refusal: Refusal,
}

pub type Refusal = Rc<RefCell<Option<ProviderError>>>;

impl HttpModel {
    /// Asks for a fold's notes and reads the whole reply. A server that refuses the thinking switch is asked once more
    /// without it, as the app's gateway asks.
    pub fn summarize(
        &self,
        messages: &[SummaryMessage],
        reply_tokens: u64,
    ) -> Result<SummaryReply, NoReply> {
        let body = summary_request_body(&self.model, messages, reply_tokens);
        let asked: types::ChatRequest =
            serde_json::from_value(body).map_err(|error| NoReply::Failed(error.to_string()))?;
        let asked = types::ChatRequest {
            stream: true,
            ..asked
        };
        let plain = types::ChatRequest {
            think: None,
            chat_template_kwargs: None,
            ..asked.clone()
        };
        let reply = self.read_notes(&asked)?;
        let about_a_field = |error: &ProviderError| {
            !matches!(error.kind, ErrorKind::ContextTooLong | ErrorKind::Refused)
        };
        if reply == SummaryReply::Failed
            && self.refusal.borrow().as_ref().is_some_and(about_a_field)
            && self.http(&asked).body != self.http(&plain).body
        {
            return self.read_notes(&plain);
        }
        Ok(reply)
    }

    fn http(&self, body: &types::ChatRequest) -> HttpRequest {
        http_request(&self.target, &self.model, body)
    }

    /// One summary request. Only a refusal of the request itself is worth asking again in another shape.
    fn read_notes(&self, request: &types::ChatRequest) -> Result<SummaryReply, NoReply> {
        let mut content = String::new();
        let mut thinking = String::new();
        let mut failed = None;
        for item in self.send(request) {
            match item {
                Ok(chunk) => {
                    content += &chunk.content;
                    thinking += &chunk.thinking;
                    failed = failed.or(chunk.error);
                }
                Err(error) => failed = Some(error.to_string()),
            }
        }
        if self.cancel.is_aborted() {
            return Err(NoReply::Stopped);
        }
        match failed {
            Some(_) if self.refusal.borrow().as_ref().is_some_and(refuses_request) => {
                Ok(SummaryReply::Failed)
            }
            Some(error) => Err(NoReply::Failed(error)),
            None => {
                let message = json!({"content": content, "reasoning_content": thinking});
                let body = json!({"choices": [{"message": message}]});
                Ok(read_summary_reply(true, &body.to_string()))
            }
        }
    }

    fn send(&self, body: &types::ChatRequest) -> Chunks {
        self.refusal.take();
        let http = self.http(body);
        let (sender, pieces) = mpsc::channel();
        let client = self.client.clone();
        let base_url = self.target.connection.base_url.clone();
        std::thread::spawn(move || fetch(&client, &http, &base_url, &sender));
        self.sink.start_pass();
        Chunks {
            pieces,
            decoding: Decoding::new(&self.target.protocol, self.target.provider(), &self.model),
            calls: BTreeMap::new(),
            ready: VecDeque::new(),
            done: false,
            cancel: self.cancel.clone(),
            sink: Rc::clone(&self.sink),
            provider: self.target.provider().to_owned(),
            refusal: Rc::clone(&self.refusal),
        }
    }
}

/// Whether the provider refused what was in the request, and not the key, the account or the load.
pub fn refuses_request(error: &ProviderError) -> bool {
    matches!(error.kind, ErrorKind::ContextTooLong | ErrorKind::Refused)
        || matches!(error.status, Some(400 | 413 | 415 | 422))
}

impl ModelClient for HttpModel {
    fn stream(&mut self, request: ChatRequest) -> Result<ChunkStream, TurnError> {
        Ok(Box::new(
            self.send(&provider_request(&request, self.sampling)),
        ))
    }

    /// Repairs are for text-mode calls on the built-in engine; a provider's model calls tools natively.
    fn repair(&mut self, _request: RepairRequest) -> Option<String> {
        None
    }
}

/// The loop's request in the adapters' shape.
fn provider_request(request: &ChatRequest, sampling: Sampling) -> types::ChatRequest {
    types::ChatRequest {
        messages: request.messages.iter().map(chat_message).collect(),
        tools: request
            .tools
            .iter()
            .flatten()
            .map(|tool| ToolSpec {
                kind: Some(tool.kind.clone()),
                function: Some(FunctionSpec {
                    name: Some(tool.function.name.clone()),
                    description: Some(tool.function.description.clone()),
                    parameters: Some(tool.function.parameters.clone()),
                }),
            })
            .collect(),
        stream: true,
        max_tokens: sampling.max_tokens,
        temperature: sampling.temperature,
        think: request.think,
        thinking_level: request.thinking_level.clone(),
        ..types::ChatRequest::default()
    }
}

fn chat_message(message: &WireMessage) -> ChatMessage {
    let content = if message.images.is_empty() {
        Content::Text(message.content.clone())
    } else {
        let text = ContentPart::Text {
            text: message.content.clone(),
        };
        let images = message.images.iter().map(|data| ContentPart::ImageUrl {
            image_url: ImageUrl {
                url: image_url(data),
            },
        });
        Content::Parts([text].into_iter().chain(images).collect())
    };
    ChatMessage {
        role: message.role.clone(),
        content: Some(content),
        tool_calls: message
            .tool_calls
            .iter()
            .map(|call| types::ToolCall {
                id: call.id.clone(),
                function: ToolCallFunction {
                    name: Some(call.name.clone()),
                    arguments: call.arguments.clone(),
                },
            })
            .collect(),
        tool_call_id: message.tool_call_id.clone(),
        tool_name: message.tool_name.clone(),
        thinking: message.thinking.clone(),
        provider_state: message
            .provider_state
            .clone()
            .and_then(|state| serde_json::from_value(state).ok()),
    }
}

/// The data URL for bare base64 image data, typed from its first bytes as `llamaStream.ts` types it.
fn image_url(base64: &str) -> String {
    const SIGNATURES: [(&str, &str); 5] = [
        ("/9j/", "image/jpeg"),
        ("iVBOR", "image/png"),
        ("R0lGOD", "image/gif"),
        ("UklGR", "image/webp"),
        ("Qk", "image/bmp"),
    ];
    let kind = SIGNATURES
        .iter()
        .find(|(prefix, _)| base64.starts_with(prefix))
        .map_or("image/png", |(_, kind)| kind);
    format!("data:{kind};base64,{base64}")
}

/// The HTTP request for one generation, in the provider's protocol.
fn http_request(target: &Target, model: &str, request: &types::ChatRequest) -> HttpRequest {
    let conn = &target.connection;
    match target.protocol.as_str() {
        "anthropic" => anthropic::build_request(request, conn, model),
        "gemini" => gemini::build_request(request, conn, model),
        "ollama" => ollama::build_request(request, conn, model),
        _ => openai::build_request(request, conn, model),
    }
}

/// What the network thread hands the stream: body bytes, or the failure that ends it. The end is a hang-up.
enum Piece {
    Bytes(Vec<u8>),
    Refused(ProviderError),
    Failed(String),
}

/// Sends one request and forwards its body. Runs on its own thread; a stopped reader ends it at the next send.
fn fetch(
    client: &reqwest::blocking::Client,
    request: &HttpRequest,
    base_url: &str,
    sender: &Sender<Piece>,
) {
    let mut call = match request.method {
        Method::Get => client.get(&request.url),
        Method::Post => client.post(&request.url),
    };
    for (name, value) in &request.headers {
        call = call.header(name, value);
    }
    if let Some(body) = request.body.clone() {
        call = call.body(body);
    }
    let mut response = match call.send() {
        Ok(response) => response,
        Err(error) => {
            let _ = sender.send(Piece::Failed(format!(
                "Could not reach {base_url}: {}",
                chain(&error)
            )));
            return;
        }
    };
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
            })
            .collect();
        let mut text = String::new();
        let _ = response.read_to_string(&mut text);
        let error = from_response_text(status, &text, &headers, now_ms());
        let _ = sender.send(Piece::Refused(error));
        return;
    }
    let mut buffer = [0u8; 8192];
    loop {
        match response.read(&mut buffer) {
            Ok(0) => return,
            Ok(read) => {
                if sender.send(Piece::Bytes(buffer[..read].to_vec())).is_err() {
                    return;
                }
            }
            Err(error) => {
                let _ = sender.send(Piece::Failed(format!(
                    "The connection broke mid-answer: {}",
                    chain(&error)
                )));
                return;
            }
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// The protocol decoders, behind one type.
enum Decoding {
    OpenAi(Stream<openai::OpenAiDecoder>),
    Anthropic(Stream<anthropic::AnthropicDecoder>),
    Gemini(Stream<gemini::GeminiDecoder>),
    Ollama(Stream<ollama::OllamaDecoder>),
}

impl Decoding {
    fn new(protocol: &str, instance: &str, model: &str) -> Self {
        match protocol {
            "anthropic" => Self::Anthropic(anthropic::stream(Some(instance))),
            "gemini" => Self::Gemini(gemini::stream(Some(instance))),
            "ollama" => Self::Ollama(ollama::stream()),
            _ => Self::OpenAi(openai::stream(Some(instance), model)),
        }
    }

    fn push(&mut self, bytes: &[u8]) -> Vec<StreamEvent> {
        match self {
            Self::OpenAi(s) => s.push(bytes),
            Self::Anthropic(s) => s.push(bytes),
            Self::Gemini(s) => s.push(bytes),
            Self::Ollama(s) => s.push(bytes),
        }
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        match self {
            Self::OpenAi(s) => s.finish(),
            Self::Anthropic(s) => s.finish(),
            Self::Gemini(s) => s.finish(),
            Self::Ollama(s) => s.finish(),
        }
    }
}

/// A tool call being assembled from its deltas: id, name and argument text.
#[derive(Debug, Default)]
struct PendingCall {
    id: Option<String>,
    name: String,
    arguments: String,
}

impl PendingCall {
    /// Arguments that are not JSON stay a string, so the tool says what is wrong instead of acting on a guess.
    fn into_call(self) -> ToolCall {
        ToolCall {
            id: self.id,
            name: self.name,
            arguments: read_arguments(&self.arguments),
        }
    }
}

/// The loop's view of one stream. It ends early when the run is stopped, without waiting for the network.
struct Chunks {
    pieces: Receiver<Piece>,
    decoding: Decoding,
    calls: BTreeMap<u32, PendingCall>,
    ready: VecDeque<Result<ModelChunk, TurnError>>,
    done: bool,
    cancel: CancelSignal,
    sink: Rc<Sink>,
    provider: String,
    refusal: Refusal,
}

impl Iterator for Chunks {
    type Item = Result<ModelChunk, TurnError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(item) = self.ready.pop_front() {
                return Some(item);
            }
            if self.done || self.cancel.is_aborted() {
                return None;
            }
            match self.pieces.recv_timeout(STOP_POLL) {
                Ok(Piece::Bytes(bytes)) => {
                    let events = self.decoding.push(&bytes);
                    self.take(events);
                }
                Ok(Piece::Refused(error)) => {
                    self.done = true;
                    let text = error_text(&error, &self.provider);
                    self.refusal.replace(Some(error));
                    return Some(Err(TurnError::Model(text)));
                }
                Ok(Piece::Failed(message)) => {
                    self.done = true;
                    return Some(Err(TurnError::Model(message)));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    let events = self.decoding.finish();
                    self.take(events);
                    self.done = true;
                }
            }
        }
    }
}

impl Chunks {
    /// Turns the decoder's events into chunks, and logs each delta as it comes.
    fn take(&mut self, events: Vec<StreamEvent>) {
        for event in events {
            let chunk = match event {
                StreamEvent::TextDelta { text } => {
                    self.sink.emit(&Event::MessageDelta { text: text.clone() });
                    ModelChunk {
                        content: text,
                        ..ModelChunk::default()
                    }
                }
                StreamEvent::ReasoningDelta { text } => {
                    self.sink
                        .emit(&Event::ReasoningDelta { text: text.clone() });
                    ModelChunk {
                        thinking: text,
                        ..ModelChunk::default()
                    }
                }
                StreamEvent::ToolCallDelta {
                    index,
                    id,
                    name,
                    arguments,
                } => {
                    let call = self.calls.entry(index).or_default();
                    if id.is_some() {
                        call.id.clone_from(&id);
                    }
                    // Some servers repeat the whole name in every chunk, so it replaces rather than appends, as in llamaStream.ts.
                    if let Some(name) = name.as_ref().filter(|name| !name.is_empty()) {
                        call.name.clone_from(name);
                    }
                    call.arguments.push_str(&arguments);
                    ModelChunk {
                        tool_call_deltas: vec![ToolCallDelta {
                            id,
                            name,
                            arguments: Some(arguments),
                        }],
                        ..ModelChunk::default()
                    }
                }
                StreamEvent::ProviderState { state } => ModelChunk {
                    provider_state: Some(ProviderState {
                        instance_id: state.instance_id,
                        state: state.state,
                    }),
                    ..ModelChunk::default()
                },
                StreamEvent::Finish { reason, usage } => {
                    self.sink.end_pass(reason);
                    let calls = std::mem::take(&mut self.calls);
                    ModelChunk {
                        tool_calls: calls.into_values().map(PendingCall::into_call).collect(),
                        done: Some(FinalCounts {
                            done_reason: Some(finish_name(reason).to_owned()),
                            prompt_eval_count: usage.prompt_tokens as f64,
                            eval_count: usage.output_tokens as f64,
                            usage: usage.tokens,
                            ..FinalCounts::default()
                        }),
                        ..ModelChunk::default()
                    }
                }
                StreamEvent::Error { error } => {
                    self.done = true;
                    let text = error_text(&error, &self.provider);
                    self.refusal.replace(Some(error));
                    ModelChunk {
                        error: Some(text),
                        ..ModelChunk::default()
                    }
                }
            };
            self.ready.push_back(Ok(chunk));
        }
    }
}

fn finish_name(reason: FinishReason) -> &'static str {
    match reason {
        FinishReason::Stop => "stop",
        FinishReason::Length => "length",
        FinishReason::ToolCalls => "tool_calls",
    }
}

/// A provider failure as the user reads it. A rejected key names the provider, and leaves out the provider's text,
/// which can echo part of the key.
pub fn error_text(error: &ProviderError, provider: &str) -> String {
    if error.status == Some(401) || error.kind == ErrorKind::InvalidKey {
        return format!("Invalid API key for {provider}.");
    }
    match error.status {
        Some(status) => format!("{provider} answered HTTP {status}: {error}"),
        None => error.to_string(),
    }
}

/// An error and every cause under it, joined, so "error sending request" says why.
pub fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let line = cause.to_string();
        if !text.contains(&line) {
            text.push_str(": ");
            text.push_str(&line);
        }
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use draggy_providers::catalog::Catalog;
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn the_request_carries_the_conversation_and_the_tools() {
        let catalog = Catalog::bundled();
        let target = Target {
            protocol: "openai".to_owned(),
            connection: Connection {
                instance_id: Some("openai".to_owned()),
                base_url: "https://api.openai.com/v1".to_owned(),
                api_key: "k".to_owned(),
                headers: BTreeMap::new(),
                entry: catalog.find("openai").cloned(),
                routing: None,
            },
        };
        let request = ChatRequest {
            model: "@openai/gpt-x".to_owned(),
            num_ctx: 0,
            messages: vec![
                WireMessage::text("system", "be brief"),
                WireMessage::text("user", "hi"),
            ],
            tools: Some(Vec::new()),
            think: None,
            thinking_level: None,
            thinking_budget: None,
            grammar: None,
        };
        let sampling = Sampling {
            max_tokens: Some(64),
            temperature: None,
        };
        let http = http_request(&target, "gpt-x", &provider_request(&request, sampling));
        assert!(http.url.starts_with("https://api.openai.com/v1"));
        assert_eq!(
            http.headers.get("Authorization").map(String::as_str),
            Some("Bearer k")
        );
        let body: Value = serde_json::from_str(http.body.as_deref().unwrap()).unwrap();
        assert_eq!(body["model"], "gpt-x");
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["content"], "be brief");
        assert_eq!(body["messages"][1]["content"], "hi");
    }

    #[test]
    fn images_go_to_every_protocol_as_typed_data() {
        let mut look = WireMessage::text("user", "what is this");
        look.images = vec!["/9j/4AAQ".to_owned()];
        let request = ChatRequest {
            model: "@p/m".to_owned(),
            num_ctx: 0,
            messages: vec![look],
            tools: None,
            think: None,
            thinking_level: None,
            thinking_budget: None,
            grammar: None,
        };
        let request = provider_request(&request, Sampling::default());
        for (protocol, image, expected, mime_pointer) in [
            (
                "openai",
                "/messages/0/content/1/image_url/url",
                "data:image/jpeg;base64,/9j/4AAQ",
                None,
            ),
            (
                "anthropic",
                "/messages/0/content/1/source/data",
                "/9j/4AAQ",
                Some("/messages/0/content/1/source/media_type"),
            ),
            (
                "gemini",
                "/contents/0/parts/1/inlineData/data",
                "/9j/4AAQ",
                Some("/contents/0/parts/1/inlineData/mimeType"),
            ),
            ("ollama", "/messages/0/images/0", "/9j/4AAQ", None),
        ] {
            let target = Target {
                protocol: protocol.to_owned(),
                connection: Connection {
                    instance_id: Some(protocol.to_owned()),
                    base_url: "http://127.0.0.1:9/v1".to_owned(),
                    api_key: "k".to_owned(),
                    headers: BTreeMap::new(),
                    entry: None,
                    routing: None,
                },
            };
            let http = http_request(&target, "m", &request);
            let body: Value = serde_json::from_str(http.body.as_deref().unwrap()).unwrap();
            let sent = body
                .pointer(image)
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(sent, expected, "{protocol}: {body}");
            if let Some(pointer) = mime_pointer {
                assert_eq!(
                    body.pointer(pointer).and_then(Value::as_str),
                    Some("image/jpeg"),
                    "{protocol}: {body}"
                );
            }
        }
        assert_eq!(image_url("iVBORw0"), "data:image/png;base64,iVBORw0");
    }

    #[test]
    fn a_rejected_key_names_the_provider_and_hides_the_reply() {
        let error = from_response_text(
            401,
            r#"{"error":{"message":"Incorrect API key provided: sk-abc"}}"#,
            &BTreeMap::new(),
            0,
        );
        assert_eq!(error_text(&error, "openai"), "Invalid API key for openai.");
    }

    #[test]
    fn an_error_prints_its_causes() {
        let inner = std::io::Error::other("connection refused");
        let outer = std::io::Error::new(std::io::ErrorKind::NotConnected, inner);
        assert_eq!(chain(&outer), "connection refused");
        #[derive(Debug)]
        struct Wrap(std::io::Error);
        impl std::fmt::Display for Wrap {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("error sending request")
            }
        }
        impl std::error::Error for Wrap {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let wrapped = Wrap(std::io::Error::other("connection refused"));
        assert_eq!(chain(&wrapped), "error sending request: connection refused");
    }

    #[test]
    fn a_call_with_broken_arguments_keeps_the_text() {
        let call = PendingCall {
            id: Some("c".to_owned()),
            name: "read_file".to_owned(),
            arguments: "{\"path\":".to_owned(),
        };
        assert_eq!(
            call.into_call().arguments,
            Value::String("{\"path\":".to_owned())
        );
        let empty = PendingCall::default().into_call();
        assert_eq!(empty.arguments, json!({}));
    }
}
