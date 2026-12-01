//! The `ModelClient` of a headless run: the loop's request goes to a catalog provider over HTTP, and the
//! provider's stream comes back as the loop's chunks, with each delta also written to the event log.

use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use draggy_agent::agent_loop::{
    ChatRequest, ChunkStream, FinalCounts, ModelChunk, ModelClient, ProviderState, RepairRequest,
    ToolCall, ToolCallDelta, TurnError, WireMessage,
};
use draggy_agent::task_manager::CancelSignal;
use draggy_providers::adapters::common::{Connection, Stream};
use draggy_providers::adapters::{anthropic, gemini, ollama, openai};
use draggy_providers::catalog::{Catalog, CatalogEntry};
use draggy_providers::errors::from_response_text;
use draggy_providers::http::{HttpRequest, Method};
use draggy_providers::types::{
    self, ChatMessage, Content, ErrorKind, FinishReason, FunctionSpec, ProviderError, StreamEvent,
    ToolCallFunction, ToolSpec,
};
use serde_json::{Value, json};

use crate::stream::{Event, Sink};

/// How often a waiting stream looks for a stop, so Ctrl-C and the deadline are not held up by a silent socket.
const STOP_POLL: Duration = Duration::from_millis(50);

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

/// Finds the provider, its address and its key. Errors are usage errors, worded for stderr.
pub fn resolve(
    provider: &str,
    base_url: Option<&str>,
    catalog: &Catalog,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Target, String> {
    let entry: &CatalogEntry = catalog
        .find(provider)
        .ok_or_else(|| format!("Unknown provider `{provider}`."))?;
    if !matches!(
        entry.protocol.as_str(),
        "openai" | "anthropic" | "gemini" | "ollama"
    ) {
        return Err(format!(
            "`{}` signs in through the app, which the CLI cannot do. Use a provider with an API key.",
            entry.id
        ));
    }
    let base_url = base_url.map_or_else(|| entry.base_url.clone(), str::to_owned);
    if base_url.is_empty() {
        return Err(format!(
            "`{}` has no default address. Pass --base-url.",
            entry.id
        ));
    }
    let non_empty =
        |value: Option<String>| value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let api_key = non_empty(env("DRAGGY_API_KEY"))
        .or_else(|| non_empty(env(&key_variable(&entry.id))))
        .unwrap_or_default();
    let needs_key = entry.auth != "none" && entry.key_optional != Some(true);
    if needs_key && api_key.is_empty() {
        return Err(format!(
            "No API key for `{}`. Set DRAGGY_API_KEY or {}.",
            entry.id,
            key_variable(&entry.id)
        ));
    }
    Ok(Target {
        protocol: entry.protocol.clone(),
        connection: Connection {
            instance_id: Some(entry.id.clone()),
            base_url,
            api_key,
            headers: BTreeMap::new(),
            entry: Some(entry.clone()),
        },
    })
}

/// The sampling flags a run sends with every request.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sampling {
    pub max_tokens: Option<i64>,
    pub temperature: Option<f64>,
}

/// The HTTP client of a run. Its own timeout is the run's limit; the run's deadline stops it sooner.
pub fn client(limit: Duration) -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15).min(limit))
        .timeout(limit);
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
}

impl ModelClient for HttpModel {
    fn stream(&mut self, request: ChatRequest) -> Result<ChunkStream, TurnError> {
        let body = provider_request(&request, self.sampling);
        let http = http_request(&self.target, &self.model, &body);
        let (sender, pieces) = mpsc::channel();
        let client = self.client.clone();
        let provider = self.target.provider().to_owned();
        let base_url = self.target.connection.base_url.clone();
        std::thread::spawn(move || fetch(&client, &http, &provider, &base_url, &sender));
        self.sink.start_pass();
        Ok(Box::new(Chunks {
            pieces,
            decoding: Decoding::new(&self.target.protocol, self.target.provider()),
            calls: BTreeMap::new(),
            ready: VecDeque::new(),
            done: false,
            cancel: self.cancel.clone(),
            sink: Rc::clone(&self.sink),
            provider: self.target.provider().to_owned(),
        }))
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
    ChatMessage {
        role: message.role.clone(),
        content: Some(Content::Text(message.content.clone())),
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
    Failed(String),
}

/// Sends one request and forwards its body. Runs on its own thread; a stopped reader ends it at the next send.
fn fetch(
    client: &reqwest::blocking::Client,
    request: &HttpRequest,
    provider: &str,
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
        let _ = sender.send(Piece::Failed(error_text(&error, provider)));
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
    fn new(protocol: &str, instance: &str) -> Self {
        match protocol {
            "anthropic" => Self::Anthropic(anthropic::stream(Some(instance))),
            "gemini" => Self::Gemini(gemini::stream(Some(instance))),
            "ollama" => Self::Ollama(ollama::stream()),
            _ => Self::OpenAi(openai::stream()),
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
        let arguments = if self.arguments.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&self.arguments).unwrap_or(Value::String(self.arguments))
        };
        ToolCall {
            id: self.id,
            name: self.name,
            arguments,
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
                    self.sink.end_pass(reason, &usage);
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
                    ModelChunk {
                        error: Some(error_text(&error, &self.provider)),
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
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn keys_come_from_the_environment() {
        assert_eq!(key_variable("ollama-cloud"), "OLLAMA_CLOUD_API_KEY");
        let catalog = Catalog::bundled();
        let missing = resolve("openai", None, &catalog, &no_env).err().unwrap();
        assert!(missing.contains("OPENAI_API_KEY"));
        let env = |name: &str| (name == "OPENAI_API_KEY").then(|| " sk-test ".to_owned());
        let target = resolve("openai", None, &catalog, &env).ok().unwrap();
        assert_eq!(target.connection.api_key, "sk-test");
        let general = |name: &str| (name == "DRAGGY_API_KEY").then(|| "k".to_owned());
        let target = resolve("openai", None, &catalog, &general).ok().unwrap();
        assert_eq!(target.connection.api_key, "k");
    }

    #[test]
    fn local_providers_need_no_key_and_account_providers_are_refused() {
        let catalog = Catalog::bundled();
        assert!(resolve("ollama", None, &catalog, &no_env).is_ok());
        let account = resolve("claude", None, &catalog, &no_env).err().unwrap();
        assert!(account.contains("signs in through the app"));
        let unknown = resolve("nope", None, &catalog, &no_env).err().unwrap();
        assert!(unknown.contains("Unknown provider"));
        let custom = resolve("custom", None, &catalog, &no_env).err().unwrap();
        assert!(custom.contains("--base-url"));
    }

    #[test]
    fn the_request_carries_the_conversation_and_the_tools() {
        let env = |name: &str| (name == "DRAGGY_API_KEY").then(|| "k".to_owned());
        let target = resolve("openai", None, &Catalog::bundled(), &env)
            .ok()
            .unwrap();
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
