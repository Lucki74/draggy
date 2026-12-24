//! The loop's `ModelClient` over the in-process chat gateway: the same `Serve` the renderer's `draggy-ai://chat`
//! requests reach, without the loopback hop. Keys stay in the gateway, and the request carries the page origin, so
//! the gateway's checks hold as they do for the window. Bodies and stream decoding follow
//! `app/src/agent/agentLoop.ts` and `app/src/ai/llamaStream.ts`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::Duration;

use draggy_agent::agent_loop::{
    ChatRequest, ChunkStream, FinalCounts, ModelChunk, ModelClient, ProviderState, RepairRequest,
    Retry, StreamingCall, ToolCall, ToolCallDelta, TurnError, WireMessage, is_remote,
};
use draggy_agent::context_fit::read_overflow;
use draggy_agent::engine_errors::gateway_failure;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::TextLookup;
use draggy_providers::gateway::{GatewayRequest, ReplySink};
use draggy_providers::http::TransportError;
use draggy_providers::types::TokenUsage;
use serde_json::{Map, Value, json};

use super::host::AppText;

use crate::chat_gateway::{EnginePort, Serve};

const CHAT_URL: &str = "draggy-ai://chat";
/// How often a wait on the gateway looks for a stop.
pub const STREAM_POLL: Duration = Duration::from_millis(50);
/// Frames the gateway may run ahead of the loop.
const QUEUE: usize = 32;
const UNREACHABLE: &str = "Draggy could not reach its model engine. It may have stopped, so send the message again to start it.";

/// Magic prefixes of base64 image data, for the type llama-server wants in a data URL.
const IMAGE_SIGNATURES: [(&str, &str); 5] = [
    ("/9j/", "image/jpeg"),
    ("iVBOR", "image/png"),
    ("R0lGOD", "image/gif"),
    ("UklGR", "image/webp"),
    ("Qk", "image/bmp"),
];

/// The model, reached through the chat gateway in this process.
pub struct GatewayModelClient {
    pub serve: Serve,
    pub port: EnginePort,
    pub cancel: CancelSignal,
    /// Sampling settings sent in `options` beside the window, such as `temperature`.
    pub sampling: Map<String, Value>,
    pub errors: ErrorText,
}

/// How a failure in the stream is told: in the user's words, linking to the docs' error page in their language.
#[derive(Debug, Clone, Default)]
pub struct ErrorText {
    pub text: AppText,
    pub page: String,
}

impl ModelClient for GatewayModelClient {
    fn stream(&mut self, request: ChatRequest) -> Result<ChunkStream, TurnError> {
        let body = chat_body(&request, &self.sampling);
        let Some(mut reply) = self.send(body.to_string()) else {
            return Ok(Box::new(std::iter::empty()));
        };
        let Some(status) = reply.status(&self.cancel) else {
            return Ok(Box::new(std::iter::empty()));
        };
        if status != 200 {
            let text = reply.rest(&self.cancel).map_err(transport_failure)?;
            return Err(refusal(status, &text, request.grammar.is_some()));
        }
        Ok(Box::new(Chunks {
            reply,
            utf8: Utf8Stream::default(),
            decoder: SseDecoder {
                errors: self.errors.clone(),
                ..SseDecoder::default()
            },
            ready: VecDeque::new(),
            finished: false,
            cancel: self.cancel.clone(),
        }))
    }

    fn repair(&mut self, request: RepairRequest) -> Option<String> {
        let mut body = json!({
            "model": engine_model_name(&request.model),
            "stream": false,
            "max_tokens": 500,
            "response_format": {
                "type": "json_schema",
                "json_schema": { "name": "tool_call", "schema": request.schema },
            },
            "messages": request.messages.iter().map(wire_json).collect::<Vec<_>>(),
        });
        if !is_remote(&request.model) {
            body["cache_prompt"] = json!(true);
        }
        let mut reply = self.send(body.to_string())?;
        if reply.status(&self.cancel)? != 200 {
            return None;
        }
        let text = reply.rest(&self.cancel).ok()?;
        let parsed: Value = serde_json::from_str(&text).ok()?;
        Some(
            parsed["choices"][0]["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
    }
}

impl GatewayModelClient {
    fn send(&self, body: String) -> Option<Reply> {
        post(&self.serve, &self.port, &self.cancel, CHAT_URL, body)
    }
}

/// Posts `body` to a `draggy-ai://` route of the gateway, which answers on its own thread. `None` when the turn was
/// stopped before it could start.
pub(crate) fn post(
    serve: &Serve,
    port: &EnginePort,
    cancel: &CancelSignal,
    url: &str,
    body: String,
) -> Option<Reply> {
    if cancel.is_aborted() {
        return None;
    }
    let (aux, body) = crate::chat_gateway::aux_request(body);
    let route = tauri::async_runtime::block_on(port(aux));
    let request = GatewayRequest {
        method: "POST".to_owned(),
        url: url.to_owned(),
        origin: Some(crate::PAGE_ORIGIN.to_owned()),
        request_id: None,
        content_type: Some("application/json".to_owned()),
        body,
    };
    let (frames, receiver) = mpsc::sync_channel(QUEUE);
    let gone = Arc::new(AtomicBool::new(false));
    let serve = Arc::clone(serve);
    let left = Arc::clone(&gone);
    // A thread that cannot start drops the sender, which reads as an engine that could not be reached.
    let _ = std::thread::Builder::new()
        .name("agent-model".to_owned())
        .spawn(move || {
            let check: crate::ipc::providers::adapters::Gone =
                Arc::new(move || left.load(Ordering::SeqCst));
            let mut sink = FrameSink(frames.clone());
            let ended = match route.error {
                Some(message) => Err(TransportError {
                    message,
                    cause_message: None,
                    code: None,
                }),
                None => serve(&request, route.port, &mut sink, &check),
            };
            drop(route.hold);
            let _ = frames.send(Frame::End(ended));
        });
    Some(Reply::new(receiver, gone))
}

/// What the gateway's thread hands over.
enum Frame {
    Head(u16),
    Bytes(Vec<u8>),
    End(Result<(), TransportError>),
}

struct FrameSink(SyncSender<Frame>);

impl ReplySink for FrameSink {
    fn head(&mut self, status: u16, _headers: &BTreeMap<String, String>) {
        let _ = self.0.send(Frame::Head(status));
    }

    fn chunk(&mut self, bytes: &[u8]) -> bool {
        self.0.send(Frame::Bytes(bytes.to_vec())).is_ok()
    }
}

/// One answer coming from the gateway. Dropping it tells the gateway the reader has gone.
pub(crate) struct Reply {
    frames: Receiver<Frame>,
    gone: Arc<AtomicBool>,
    /// A frame read ahead of its turn, when the gateway failed before it answered.
    early: Option<Frame>,
}

impl Reply {
    fn new(frames: Receiver<Frame>, gone: Arc<AtomicBool>) -> Self {
        Self {
            frames,
            gone,
            early: None,
        }
    }

    /// The next frame, or `None` once the turn is stopped.
    fn next(&mut self, cancel: &CancelSignal) -> Option<Frame> {
        if let Some(frame) = self.early.take() {
            return Some(frame);
        }
        while !cancel.is_aborted() {
            match self.frames.recv_timeout(STREAM_POLL) {
                Ok(frame) => return Some(frame),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Some(Frame::End(Ok(()))),
            }
        }
        None
    }

    /// The status of the answer. A gateway that fails before it answers reads as a status of 0 with the failure kept
    /// for `rest`.
    pub(crate) fn status(&mut self, cancel: &CancelSignal) -> Option<u16> {
        match self.next(cancel)? {
            Frame::Head(status) => Some(status),
            other => {
                self.early = Some(other);
                Some(0)
            }
        }
    }

    /// The rest of the body as text.
    pub(crate) fn rest(&mut self, cancel: &CancelSignal) -> Result<String, TransportError> {
        let mut bytes = Vec::new();
        loop {
            match self.next(cancel) {
                Some(Frame::Bytes(more)) => bytes.extend(more),
                Some(Frame::Head(_)) => {}
                Some(Frame::End(Err(error))) => return Err(error),
                Some(Frame::End(Ok(()))) | None => {
                    return Ok(String::from_utf8_lossy(&bytes).into_owned());
                }
            }
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.gone.store(true, Ordering::SeqCst);
    }
}

fn transport_failure(error: TransportError) -> TurnError {
    TurnError::Model(format!("{UNREACHABLE} ({})", error.message))
}

/// A refused request as the loop reads it: an overflow, a refused grammar, or a failure to show.
fn refusal(status: u16, body: &str, had_grammar: bool) -> TurnError {
    let message = failure_text(status, body);
    if let Some(count) = read_overflow(body) {
        return TurnError::ContextOverflow {
            message,
            prompt_tokens: (count > 0).then_some(count),
            memory: false,
        };
    }
    if status == 400 && had_grammar {
        return TurnError::GrammarRefused(message);
    }
    TurnError::Model(message)
}

/// A failed answer's words: the gateway's error with its kind, llama-server's message, or the body itself. The status
/// and kind stay in the text, which is what sorts a failure into one worth retrying.
fn failure_text(status: u16, body: &str) -> String {
    let error = serde_json::from_str::<Value>(body)
        .ok()
        .map(|parsed| parsed["error"].clone())
        .unwrap_or(Value::Null);
    let said = error_words(&error).unwrap_or_else(|| body.trim().to_owned());
    match status {
        0 => format!("{UNREACHABLE} {said}").trim().to_owned(),
        _ if said.is_empty() => format!("The model failed (HTTP {status})."),
        _ => format!("{said} (HTTP {status})"),
    }
}

/// The words of an `error` field, a string or the gateway's `{ kind, message, providerMessage }`.
fn error_words(error: &Value) -> Option<String> {
    if let Some(text) = error.as_str() {
        return Some(text.to_owned());
    }
    let words = ["providerMessage", "message"]
        .iter()
        .find_map(|key| error[*key].as_str().filter(|text| !text.is_empty()))
        .unwrap_or_default();
    let kind = error["kind"].as_str().unwrap_or_default();
    match (words.is_empty(), kind.is_empty()) {
        (true, true) => None,
        (false, true) => Some(words.to_owned()),
        (true, false) => Some(kind.to_owned()),
        (false, false) => Some(format!("{words} ({kind})")),
    }
}

/// `ggufModelName`: the engine knows a local model by its file, without the `gguf:` prefix.
pub fn engine_model_name(model: &str) -> &str {
    match model.get(..5) {
        Some(prefix) if prefix.eq_ignore_ascii_case("gguf:") => &model[5..],
        _ => model,
    }
}

/// The chat body `agentLoop.ts` sends for one pass.
pub fn chat_body(request: &ChatRequest, sampling: &Map<String, Value>) -> Value {
    let remote = is_remote(&request.model);
    let mut options = Map::new();
    options.insert("num_ctx".to_owned(), json!(request.num_ctx));
    options.insert("num_predict".to_owned(), json!(-1));
    options.extend(sampling.clone());
    let mut body = json!({
        "model": engine_model_name(&request.model),
        "stream": true,
        "stream_options": { "include_usage": true },
        "options": options,
        "messages": request.messages.iter().map(llama_message).collect::<Vec<_>>(),
    });
    if !remote {
        body["cache_prompt"] = json!(true);
        body["return_progress"] = json!(true);
    }
    if let Some(think) = request.think {
        body["think"] = json!(think);
        body["chat_template_kwargs"] = json!({ "enable_thinking": think });
        if remote && let Some(level) = &request.thinking_level {
            body["thinking_level"] = json!(level);
        }
    }
    if let Some(tools) = &request.tools {
        body["tools"] = json!(tools);
        if !remote {
            body["parallel_tool_calls"] = json!(true);
        }
    }
    if let Some(grammar) = &request.grammar {
        body["grammar"] = json!(grammar);
    }
    body
}

/// A wire message as the renderer keeps it.
fn wire_json(message: &WireMessage) -> Value {
    let mut out = Map::new();
    out.insert("role".to_owned(), json!(message.role));
    out.insert("content".to_owned(), json!(message.content));
    if let Some(thinking) = &message.thinking {
        out.insert("thinking".to_owned(), json!(thinking));
    }
    if !message.images.is_empty() {
        out.insert("images".to_owned(), json!(message.images));
    }
    if !message.tool_calls.is_empty() {
        let calls: Vec<Value> = message
            .tool_calls
            .iter()
            .map(|call| {
                let mut shaped = Map::new();
                if let Some(id) = &call.id {
                    shaped.insert("id".to_owned(), json!(id));
                }
                shaped.insert(
                    "function".to_owned(),
                    json!({ "name": call.name, "arguments": call.arguments }),
                );
                Value::Object(shaped)
            })
            .collect();
        out.insert("tool_calls".to_owned(), Value::Array(calls));
    }
    if let Some(id) = &message.tool_call_id {
        out.insert("tool_call_id".to_owned(), json!(id));
    }
    if let Some(name) = &message.tool_name {
        out.insert("tool_name".to_owned(), json!(name));
    }
    if let Some(state) = &message.provider_state {
        out.insert("provider_state".to_owned(), state.clone());
    }
    if let Some(reference) = &message.draggy_ref {
        out.insert("draggy_ref".to_owned(), json!(reference));
    }
    Value::Object(out)
}

/// `toLlamaMessages`: a type on every replayed call, reasoning under both names, a space for a bare assistant turn,
/// and images as `image_url` parts of the content.
pub fn llama_message(message: &WireMessage) -> Value {
    let mut out = wire_json(message);
    let bare = message.role == "assistant"
        && message.tool_calls.is_empty()
        && message.content.trim().is_empty();
    if bare {
        out["content"] = json!(" ");
    }
    if let Some(thinking) = message.thinking.as_ref().filter(|text| !text.is_empty()) {
        out["reasoning_content"] = json!(thinking);
    }
    if let Some(calls) = out.get_mut("tool_calls").and_then(Value::as_array_mut) {
        for call in calls {
            let mut typed = Map::new();
            typed.insert("type".to_owned(), json!("function"));
            typed.extend(call.as_object().cloned().unwrap_or_default());
            *call = Value::Object(typed);
        }
    }
    if let Some(object) = out.as_object_mut() {
        object.remove("images");
    }
    if !message.images.is_empty() {
        let mut parts = vec![json!({ "type": "text", "text": message.content })];
        parts.extend(
            message.images.iter().map(
                |data| json!({ "type": "image_url", "image_url": { "url": image_url(data) } }),
            ),
        );
        out["content"] = Value::Array(parts);
    }
    out
}

fn image_url(base64: &str) -> String {
    let kind = IMAGE_SIGNATURES
        .iter()
        .find(|(prefix, _)| base64.starts_with(prefix))
        .map_or("image/png", |(_, kind)| kind);
    format!("data:{kind};base64,{base64}")
}

/// Incremental UTF-8 decoder: holds an incomplete multi-byte character across network chunks
/// so non-ASCII text split at a chunk boundary never turns into replacement characters.
#[derive(Default)]
struct Utf8Stream {
    carry: Vec<u8>,
}

impl Utf8Stream {
    fn push(&mut self, bytes: &[u8]) -> String {
        self.carry.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.carry) {
                Ok(valid) => {
                    out.push_str(valid);
                    self.carry.clear();
                    break;
                }
                Err(error) => {
                    let up_to = error.valid_up_to();
                    if up_to > 0 {
                        out.push_str(&String::from_utf8_lossy(&self.carry[..up_to]));
                        self.carry.drain(..up_to);
                    }
                    match error.error_len() {
                        Some(invalid_len) => {
                            out.push('\u{FFFD}');
                            self.carry.drain(..invalid_len);
                        }
                        None => break,
                    }
                }
            }
        }
        out
    }

    fn finish(&mut self) -> String {
        if self.carry.is_empty() {
            return String::new();
        }
        let rest = std::mem::take(&mut self.carry);
        String::from_utf8_lossy(&rest).into_owned()
    }
}

/// The loop's chunks, read from the gateway's stream as it arrives.
struct Chunks {
    reply: Reply,
    utf8: Utf8Stream,
    decoder: SseDecoder,
    ready: VecDeque<Result<ModelChunk, TurnError>>,
    finished: bool,
    cancel: CancelSignal,
}

impl Iterator for Chunks {
    type Item = Result<ModelChunk, TurnError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(chunk) = self.ready.pop_front() {
                return Some(chunk);
            }
            if self.finished {
                return None;
            }
            match self.reply.next(&self.cancel) {
                None => return None,
                Some(Frame::Head(_)) => {}
                Some(Frame::Bytes(bytes)) => {
                    let text = self.utf8.push(&bytes);
                    if !text.is_empty() {
                        self.ready
                            .extend(self.decoder.push(&text).into_iter().map(Ok));
                        self.finished = self.decoder.finished;
                    }
                }
                Some(Frame::End(ended)) => {
                    self.finished = true;
                    let tail = self.utf8.finish();
                    if !tail.is_empty() {
                        self.ready
                            .extend(self.decoder.push(&tail).into_iter().map(Ok));
                    }
                    self.ready.extend(self.decoder.close().into_iter().map(Ok));
                    if let Err(error) = ended {
                        self.ready.push_back(Err(transport_failure(error)));
                    } else if !self.decoder.said_done {
                        // Every reply ends with a finish or `[DONE]`; one that closes first lost its engine.
                        self.ready
                            .push_back(Err(TurnError::Model(UNREACHABLE.to_owned())));
                    }
                }
            }
        }
    }
}

/// A tool call whose arguments are still arriving, by index.
#[derive(Debug, Default)]
struct Partial {
    id: String,
    name: String,
    args: String,
}

/// `sseToLlamaChunks`: server-sent events in llama-server's shape, read into the loop's chunks.
#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: String,
    pending: BTreeMap<u64, Partial>,
    last_usage: Option<Value>,
    last_timings: Option<Value>,
    said_done: bool,
    said_metrics: bool,
    /// `[DONE]` arrived; nothing after it is read.
    pub finished: bool,
    pub errors: ErrorText,
}

impl SseDecoder {
    /// Reads more of the stream and returns the chunks it completes.
    pub fn push(&mut self, text: &str) -> Vec<ModelChunk> {
        self.buffer.push_str(text);
        self.buffer = normalize_line_ends(&self.buffer);
        let mut chunks = Vec::new();
        while !self.finished
            && let Some(at) = self.buffer.find("\n\n")
        {
            let event: String = self.buffer.drain(..at + 2).collect();
            chunks.extend(self.event(&event[..at]));
        }
        chunks
    }

    /// The stream closed: a last event without its blank line still counts.
    pub fn close(&mut self) -> Vec<ModelChunk> {
        if self.finished || self.buffer.trim().is_empty() {
            return Vec::new();
        }
        let rest = format!("{}\n\n", self.buffer.replace('\r', "\n"));
        self.buffer.clear();
        self.push(&rest)
    }

    fn event(&mut self, raw: &str) -> Vec<ModelChunk> {
        let data: Vec<&str> = raw
            .split('\n')
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim_start)
            .collect();
        if data.is_empty() {
            return Vec::new();
        }
        let data = data.join("\n");
        if data == "[DONE]" {
            return self.done();
        }
        let Ok(payload) = serde_json::from_str::<Value>(&data) else {
            if !data.is_empty() {
                let chars = data.chars().count();
                tracing::warn!(target: "agent.model", chars, "skipped a broken piece of a reply");
            }
            return Vec::new();
        };
        let gateway = ["draggy_retry", "error", "provider_state"]
            .iter()
            .any(|key| payload.get(*key).is_some_and(|value| !value.is_null()));
        if gateway {
            return vec![gateway_chunk(&payload, &self.errors)];
        }
        if let Ok(progress) = serde_json::from_value(payload["prompt_progress"].clone()) {
            return vec![ModelChunk {
                prompt_progress: Some(progress),
                ..ModelChunk::default()
            }];
        }
        vec![self.delta(&payload)]
    }

    fn done(&mut self) -> Vec<ModelChunk> {
        self.finished = true;
        let mut chunks = Vec::new();
        let remaining = self.drain_calls();
        if !remaining.is_empty() {
            chunks.push(ModelChunk {
                tool_calls: remaining,
                ..ModelChunk::default()
            });
        }
        if !self.said_done || !self.said_metrics {
            self.said_done = true;
            let usage = self.last_usage.clone().unwrap_or(Value::Null);
            let timings = self.last_timings.clone().unwrap_or(Value::Null);
            let mut counts = counts(&usage, &timings);
            counts.done_reason = None;
            chunks.push(ModelChunk {
                done: Some(counts),
                ..ModelChunk::default()
            });
        }
        chunks
    }

    fn delta(&mut self, payload: &Value) -> ModelChunk {
        if !payload["usage"].is_null() {
            self.last_usage = Some(payload["usage"].clone());
        }
        if !payload["timings"].is_null() {
            self.last_timings = Some(payload["timings"].clone());
        }
        let choice = &payload["choices"][0];
        let delta = &choice["delta"];
        let deltas = delta["tool_calls"].as_array().cloned().unwrap_or_default();
        for call in &deltas {
            let index = call["index"].as_u64().unwrap_or(0);
            let id = call["id"].as_str().unwrap_or_default();
            let name = call["function"]["name"].as_str().unwrap_or_default();
            let args = call["function"]["arguments"].as_str().unwrap_or_default();
            let entry = self.pending.entry(index).or_default();
            if !id.is_empty() {
                entry.id = id.to_owned();
            }
            if !name.is_empty() {
                entry.name = name.to_owned();
            }
            entry.args.push_str(args);
        }
        let finish = choice["finish_reason"]
            .as_str()
            .filter(|reason| !reason.is_empty());
        let ready = if finish == Some("tool_calls") {
            self.drain_calls()
        } else {
            Vec::new()
        };
        let usage = self.last_usage.clone().unwrap_or(Value::Null);
        let timings = self.last_timings.clone().unwrap_or(Value::Null);
        let has_metrics = !counts_missing(&usage, &timings);
        let content = delta["content"].as_str().unwrap_or_default();
        let thinking = delta["reasoning_content"]
            .as_str()
            .or_else(|| delta["reasoning"].as_str())
            .unwrap_or_default();
        let is_done = finish.is_some()
            || (has_metrics
                && (self.said_done
                    || choice.is_null()
                    || (content.is_empty() && thinking.is_empty())));
        if is_done {
            self.said_done = true;
            self.said_metrics |= has_metrics;
        }
        let streaming_calls = (!self.pending.is_empty()).then(|| {
            self.pending
                .values()
                .map(|call| StreamingCall {
                    id: (!call.id.is_empty()).then(|| call.id.clone()),
                    name: call.name.clone(),
                    args_string: call.args.clone(),
                })
                .collect()
        });
        ModelChunk {
            content: content.to_owned(),
            thinking: thinking.to_owned(),
            tool_calls: ready,
            streaming_calls,
            tool_call_deltas: deltas
                .iter()
                .map(|call| ToolCallDelta {
                    id: call["id"].as_str().map(str::to_owned),
                    name: call["function"]["name"].as_str().map(str::to_owned),
                    arguments: call["function"]["arguments"].as_str().map(str::to_owned),
                })
                .collect(),
            done: is_done.then(|| {
                let mut counts = counts(&usage, &timings);
                counts.done_reason = Some(finish.unwrap_or("stop").to_owned());
                counts
            }),
            ..ModelChunk::default()
        }
    }

    /// The calls whose arguments are complete, each handed over once.
    fn drain_calls(&mut self) -> Vec<ToolCall> {
        std::mem::take(&mut self.pending)
            .into_values()
            .filter(|call| !call.name.is_empty())
            .map(|call| ToolCall {
                id: (!call.id.is_empty()).then_some(call.id),
                name: call.name,
                arguments: serde_json::from_str::<Value>(&call.args)
                    .ok()
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({})),
            })
            .collect()
    }
}

/// SSE allows CRLF and CR line ends. A CR at the very end may be half of a CRLF, so it waits for the next chunk.
fn normalize_line_ends(text: &str) -> String {
    let joined = text.replace("\r\n", "\n");
    let (body, tail) = match joined.strip_suffix('\r') {
        Some(body) => (body, "\r"),
        None => (joined.as_str(), ""),
    };
    format!("{}{tail}", body.replace('\r', "\n"))
}

/// A gateway event. Its error reads as the window's loop shows it, which is also the text the quiet retry sorts.
fn gateway_chunk(payload: &Value, errors: &ErrorText) -> ModelChunk {
    let retry = &payload["draggy_retry"];
    ModelChunk {
        retry: retry.is_object().then(|| Retry {
            attempt: retry["attempt"].as_u64().unwrap_or(1) as u32,
            of: retry["of"].as_u64().unwrap_or(1) as u32,
            retry_after_ms: retry["retryAfterMs"].as_f64().unwrap_or(0.0),
        }),
        error: gateway_failure(
            &payload["error"],
            &|key| errors.text.text(key),
            &errors.page,
        ),
        provider_state: serde_json::from_value::<ProviderState>(payload["provider_state"].clone())
            .ok(),
        ..ModelChunk::default()
    }
}

fn counts_missing(usage: &Value, timings: &Value) -> bool {
    usage["prompt_tokens"].is_null()
        && timings["prompt_n"].is_null()
        && usage["completion_tokens"].is_null()
        && timings["predicted_n"].is_null()
}

/// The final counts from the usage and timings seen so far. Durations go to nanoseconds, as the engine sends them.
fn counts(usage: &Value, timings: &Value) -> FinalCounts {
    let number = |value: &Value| value.as_f64();
    let prompt_ms = number(&timings["prompt_ms"]);
    let predicted_ms = number(&timings["predicted_ms"]);
    FinalCounts {
        done_reason: None,
        prompt_eval_count: number(&usage["prompt_tokens"])
            .or_else(|| number(&timings["prompt_n"]))
            .unwrap_or(0.0),
        eval_count: number(&usage["completion_tokens"])
            .or_else(|| number(&timings["predicted_n"]))
            .unwrap_or(0.0),
        prompt_eval_duration_ns: prompt_ms.unwrap_or(0.0) * 1e6,
        eval_duration_ns: predicted_ms.unwrap_or(0.0) * 1e6,
        load_duration_ns: 0.0,
        total_duration_ns: (prompt_ms.unwrap_or(0.0) + predicted_ms.unwrap_or(0.0)) * 1e6,
        usage: serde_json::from_value::<TokenUsage>(usage["draggy_usage"].clone()).ok(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use draggy_agent::agent_loop::{DraggyRef, PromptProgress};
    use draggy_agent::tool_channel::ToolDefinition;

    use super::*;
    use crate::agent::tests::{Answer, Gateway, frame, no_port, text_delta};

    fn client(gateway: &Gateway) -> GatewayModelClient {
        GatewayModelClient {
            serve: gateway.serve(),
            port: no_port(),
            cancel: CancelSignal::new(),
            sampling: Map::new(),
            errors: ErrorText::default(),
        }
    }

    fn request(model: &str, messages: Vec<WireMessage>) -> ChatRequest {
        ChatRequest {
            model: model.to_owned(),
            num_ctx: 8192,
            messages,
            tools: None,
            think: None,
            thinking_level: None,
            grammar: None,
        }
    }

    #[test]
    fn a_request_is_shaped_as_the_renderer_sends_it() {
        let messages = vec![
            WireMessage {
                images: vec!["iVBORw0".to_owned()],
                draggy_ref: Some(DraggyRef {
                    id: "u1".to_owned(),
                    hash: "h".to_owned(),
                }),
                ..WireMessage::text("user", "Look")
            },
            WireMessage {
                thinking: Some("hmm".to_owned()),
                tool_calls: vec![ToolCall {
                    id: Some("c1".to_owned()),
                    name: "read_file".to_owned(),
                    arguments: json!({"path": "a"}),
                }],
                ..WireMessage::text("assistant", "")
            },
            WireMessage {
                tool_call_id: Some("c1".to_owned()),
                tool_name: Some("read_file".to_owned()),
                ..WireMessage::text("tool", "contents")
            },
            WireMessage::text("assistant", "  "),
        ];
        let mut local = request("gguf:qwen.gguf", messages);
        local.think = Some(true);
        local.grammar = Some("root ::= x".to_owned());
        local.tools = Some(Vec::<ToolDefinition>::new());
        let sampling = Map::from_iter([("temperature".to_owned(), json!(0.2))]);
        let body = chat_body(&local, &sampling);
        assert_eq!(
            body,
            json!({
                "model": "qwen.gguf",
                "stream": true,
                "stream_options": {"include_usage": true},
                "options": {"num_ctx": 8192, "num_predict": -1, "temperature": 0.2},
                "messages": [
                    {"role": "user", "content": [
                        {"type": "text", "text": "Look"},
                        {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0"}}],
                     "draggy_ref": {"id": "u1", "hash": "h"}},
                    {"role": "assistant", "content": "", "thinking": "hmm",
                     "tool_calls": [{"type": "function", "id": "c1",
                        "function": {"name": "read_file", "arguments": {"path": "a"}}}],
                     "reasoning_content": "hmm"},
                    {"role": "tool", "content": "contents", "tool_call_id": "c1", "tool_name": "read_file"},
                    {"role": "assistant", "content": " "},
                ],
                "cache_prompt": true,
                "return_progress": true,
                "think": true,
                "chat_template_kwargs": {"enable_thinking": true},
                "tools": [],
                "parallel_tool_calls": true,
                "grammar": "root ::= x",
            })
        );
        let mut remote = request("@openai/gpt", Vec::new());
        remote.think = Some(false);
        remote.thinking_level = Some("low".to_owned());
        let body = chat_body(&remote, &Map::new());
        assert_eq!(body["model"], "@openai/gpt");
        assert_eq!(body["thinking_level"], "low");
        assert!(body.get("cache_prompt").is_none() && body.get("tools").is_none());
        assert!(body.get("return_progress").is_none());
    }

    #[test]
    fn the_engines_prompt_progress_is_a_chunk_of_its_own() {
        let recorded = frame(&json!({
            "choices": [{"finish_reason": null, "index": 0, "delta": {"role": "assistant", "content": null}}],
            "prompt_progress": {"total": 5944, "cache": 4440, "processed": 4952, "time_ms": 3735},
        }));
        let chunks = SseDecoder::default().push(&recorded);
        assert_eq!(
            chunks,
            [ModelChunk {
                prompt_progress: Some(PromptProgress {
                    total: 5944,
                    cache: 4440,
                    processed: 4952,
                    time_ms: 3735,
                }),
                ..ModelChunk::default()
            }]
        );
    }

    #[test]
    fn events_split_anywhere_read_the_same() {
        let stream = [
            frame(&json!({"choices": [{"index": 0, "delta": {"reasoning_content": "Let me "}}]})),
            frame(&json!({"choices": [{"index": 0, "delta": {"reasoning": "think."}}]})),
            text_delta("Hé"),
            frame(&json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                {"index": 0, "id": "c1", "function": {"name": "read_file", "arguments": "{\"pa"}}]}}]})),
            frame(&json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                {"index": 0, "function": {"arguments": "th\": \"x\"}"}}]}}]})),
            frame(&json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}],
                "timings": {"prompt_n": 10, "prompt_ms": 5.0, "predicted_n": 4, "predicted_ms": 20.0}})),
            "data: [DONE]\n\n".to_owned(),
        ]
        .concat()
        .replace("\n\n", "\r\n\r\n");
        // Five characters at a time splits frames, lines and the CR LF pairs between them.
        let characters: Vec<char> = stream.chars().collect();
        let pieces: Vec<String> = characters
            .chunks(5)
            .map(|piece| piece.iter().collect())
            .collect();
        let mut chunks = Vec::new();
        let mut decoder = SseDecoder::default();
        for piece in &pieces {
            chunks.extend(decoder.push(piece));
        }
        chunks.extend(decoder.close());
        let thinking: String = chunks.iter().map(|chunk| chunk.thinking.as_str()).collect();
        let content: String = chunks.iter().map(|chunk| chunk.content.as_str()).collect();
        assert_eq!(
            (thinking.as_str(), content.as_str()),
            ("Let me think.", "Hé")
        );
        let calls: Vec<&ToolCall> = chunks.iter().flat_map(|chunk| &chunk.tool_calls).collect();
        assert_eq!(
            calls,
            [&ToolCall {
                id: Some("c1".to_owned()),
                name: "read_file".to_owned(),
                arguments: json!({"path": "x"}),
            }]
        );
        let streaming = chunks
            .iter()
            .filter_map(|chunk| chunk.streaming_calls.as_ref())
            .next_back()
            .expect("partial calls");
        assert_eq!(streaming[0].args_string, "{\"path\": \"x\"}");
        let done: Vec<&FinalCounts> = chunks
            .iter()
            .filter_map(|chunk| chunk.done.as_ref())
            .collect();
        assert_eq!(
            done.len(),
            1,
            "one finish, and [DONE] adds none after the metrics"
        );
        assert_eq!(done[0].done_reason.as_deref(), Some("tool_calls"));
        assert_eq!((done[0].prompt_eval_count, done[0].eval_count), (10.0, 4.0));
        assert_eq!(done[0].total_duration_ns, 25.0e6);
    }

    #[test]
    fn gateway_events_carry_retries_state_and_failures() {
        let words = [
            ("providerRateLimited", "{provider} is limiting requests."),
            ("providerFallbackName", "The provider"),
            ("engineUnknownProblem", "The engine reported: {text}"),
            ("engineErrorLink", "More"),
        ];
        let mut decoder = SseDecoder {
            errors: ErrorText {
                text: AppText(Arc::new(
                    words
                        .iter()
                        .map(|(key, said)| ((*key).to_owned(), (*said).to_owned()))
                        .collect(),
                )),
                page: "https://docs.draggy.org/fr/error".to_owned(),
            },
            ..SseDecoder::default()
        };
        let chunks = decoder.push(
            &[
                frame(&json!({"draggy_retry": {"attempt": 1, "of": 3, "retryAfterMs": 2000}})),
                frame(&json!({"provider_state": {"instanceId": "openai", "state": {"id": "r1"}}})),
                frame(&json!({"error": {"kind": "provider-rate-limited", "message": "Slow down"}})),
                frame(&json!({"error": "plain words"})),
            ]
            .concat(),
        );
        assert_eq!(
            chunks[0].retry,
            Some(Retry {
                attempt: 1,
                of: 3,
                retry_after_ms: 2000.0
            })
        );
        assert_eq!(
            chunks[1].provider_state,
            Some(ProviderState {
                instance_id: "openai".to_owned(),
                state: json!({"id": "r1"})
            })
        );
        // As the window's loop tells them: the user's words and the docs' entry, in the user's language.
        assert_eq!(
            chunks[2].error.as_deref(),
            Some(
                "The provider is limiting requests. [More](https://docs.draggy.org/fr/error#provider-rate-limited)"
            )
        );
        assert_eq!(
            chunks[3].error.as_deref(),
            Some(
                "The engine reported: plain words [More](https://docs.draggy.org/fr/error#unknown-engine-error)"
            )
        );
    }

    #[test]
    fn a_stream_that_closes_without_finishing_lost_its_engine() {
        let gateway = Gateway::new(vec![Answer::Stream(vec![text_delta("Half")])]);
        let chunks: Vec<_> = client(&gateway)
            .stream(request("gguf:m.gguf", Vec::new()))
            .expect("stream")
            .collect();
        assert_eq!(
            chunks[0].as_ref().map(|chunk| chunk.content.as_str()),
            Ok("Half")
        );
        assert_eq!(chunks[1], Err(TurnError::Model(UNREACHABLE.to_owned())));
    }

    #[test]
    fn a_refusal_reads_as_an_overflow_a_refused_grammar_or_a_failure() {
        let overflow = json!({"error": {"code": 400, "message": "the request exceeds the available context size, try increasing it",
            "type": "exceed_context_size_error", "n_prompt_tokens": 9000, "n_ctx": 8192}})
        .to_string();
        let gateway = Gateway::new(vec![
            Answer::Refuse(400, overflow),
            Answer::Refuse(
                400,
                json!({"error": {"message": "failed to parse grammar"}}).to_string(),
            ),
            Answer::Refuse(
                400,
                json!({"error": {"message": "bad request"}}).to_string(),
            ),
        ]);
        let mut model = client(&gateway);
        let mut with_grammar = request("gguf:m.gguf", Vec::new());
        with_grammar.grammar = Some("root ::= x".to_owned());
        let Err(TurnError::ContextOverflow {
            prompt_tokens,
            memory,
            message,
        }) = model.stream(with_grammar.clone())
        else {
            panic!("an overflow");
        };
        assert_eq!((prompt_tokens, memory), (Some(9000), false));
        assert!(message.contains("context size"), "{message}");
        assert!(matches!(
            model.stream(with_grammar),
            Err(TurnError::GrammarRefused(message)) if message == "failed to parse grammar (HTTP 400)"
        ));
        assert!(matches!(
            model.stream(request("gguf:m.gguf", Vec::new())),
            Err(TurnError::Model(message)) if message == "bad request (HTTP 400)"
        ));
    }

    #[test]
    fn a_repair_asks_for_the_schema_without_streaming() {
        let answer =
            json!({"choices": [{"message": {"content": "{\"name\": \"read_file\"}"}}]}).to_string();
        let gateway = Gateway::new(vec![Answer::Stream(vec![answer])]);
        let repaired = client(&gateway).repair(RepairRequest {
            model: "gguf:m.gguf".to_owned(),
            schema: json!({"type": "object"}),
            messages: vec![WireMessage::text("user", "fix it")],
        });
        assert_eq!(repaired.as_deref(), Some("{\"name\": \"read_file\"}"));
        let sent = &gateway.bodies()[0];
        assert_eq!(sent["stream"], false);
        assert_eq!(sent["response_format"]["json_schema"]["name"], "tool_call");
        assert_eq!(
            sent["messages"],
            json!([{"role": "user", "content": "fix it"}])
        );
        let broken = Gateway::new(vec![Answer::Refuse(500, String::new())]);
        assert_eq!(
            client(&broken).repair(RepairRequest {
                model: "gguf:m.gguf".to_owned(),
                schema: json!({}),
                messages: Vec::new(),
            }),
            None
        );
    }

    #[test]
    fn stopping_mid_stream_ends_the_read_and_the_request() {
        let gateway = Gateway::new(vec![Answer::Hang(vec![text_delta("Hel")])]);
        let mut model = client(&gateway);
        let cancel = model.cancel.clone();
        let mut chunks = model.stream(request("@p/m", Vec::new())).expect("stream");
        assert_eq!(
            chunks.next().map(|chunk| chunk.map(|chunk| chunk.content)),
            Some(Ok("Hel".to_owned()))
        );
        let stopped = Instant::now();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            cancel.abort();
        });
        assert!(chunks.next().is_none());
        assert!(
            stopped.elapsed() < Duration::from_secs(2),
            "{:?}",
            stopped.elapsed()
        );
        drop(chunks);
        stopper.join().expect("stopper");
        let waited = Instant::now();
        while gateway
            .left
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_none()
        {
            assert!(
                waited.elapsed() < Duration::from_secs(2),
                "the gateway never saw the reader go"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn utf8_character_split_across_chunks_decodes_cleanly() {
        let sse = format!("{}{}", text_delta("café 🚀"), "data: [DONE]\n\n");
        let raw = sse.as_bytes();
        let accent = raw
            .windows(2)
            .position(|pair| pair == "é".as_bytes())
            .expect("accent byte");
        let rocket = raw
            .windows(4)
            .position(|quad| quad == "🚀".as_bytes())
            .expect("rocket byte");
        let (sender, receiver) = std::sync::mpsc::sync_channel(8);
        sender
            .send(Frame::Bytes(raw[..accent + 1].to_vec()))
            .expect("part 1");
        sender
            .send(Frame::Bytes(raw[accent + 1..rocket + 2].to_vec()))
            .expect("part 2");
        sender
            .send(Frame::Bytes(raw[rocket + 2..].to_vec()))
            .expect("part 3");
        sender.send(Frame::End(Ok(()))).expect("end");
        let chunks = Chunks {
            reply: Reply::new(receiver, Arc::new(AtomicBool::new(false))),
            utf8: Utf8Stream::default(),
            decoder: SseDecoder::default(),
            ready: VecDeque::new(),
            finished: false,
            cancel: CancelSignal::new(),
        };
        let text: String = chunks
            .map(|chunk| chunk.expect("ok chunk").content)
            .collect();
        assert_eq!(text, "café 🚀");
    }
}
