//! The `ModelClient` of a headless run: the loop's request goes to a catalog provider over HTTP, and the
//! provider's stream comes back as the loop's chunks, with each delta also written to the event log.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use draggy_agent::agent_loop::{ChatRequest, ChunkStream, ModelChunk, ModelClient, RepairRequest, TurnError};
use draggy_agent::task_manager::CancelSignal;
use draggy_providers::adapters::common::{Connection, Stream};
use draggy_providers::adapters::{anthropic, gemini, ollama, openai};
use draggy_providers::catalog::{Catalog, CatalogEntry};
use draggy_providers::http::HttpRequest;
use draggy_providers::types::{self, ProviderError, StreamEvent};

use crate::stream::Sink;

/// Where requests go: the catalog entry's protocol, address and key.
pub struct Target {
    pub protocol: String,
    pub connection: Connection,
}

/// The environment variable that holds a provider's key, such as `OPENAI_API_KEY` or `OLLAMA_CLOUD_API_KEY`.
pub fn key_variable(provider: &str) -> String {
    todo!("{provider}")
}

/// Finds the provider, its address and its key. Errors are usage errors, worded for stderr.
pub fn resolve(
    provider: &str,
    base_url: Option<&str>,
    catalog: &Catalog,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Target, String> {
    let _: Option<&CatalogEntry> = catalog.find(provider);
    todo!("{provider} {base_url:?} {:?}", env("x"))
}

/// The sampling flags a run sends with every request.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sampling {
    pub max_tokens: Option<i64>,
    pub temperature: Option<f64>,
}

/// One provider model, reached over HTTP.
pub struct HttpModel {
    target: Target,
    model: String,
    sampling: Sampling,
    cancel: CancelSignal,
    sink: Rc<Sink>,
}

impl HttpModel {
    pub fn new(target: Target, model: String, sampling: Sampling, cancel: CancelSignal, sink: Rc<Sink>) -> Self {
        Self {
            target,
            model,
            sampling,
            cancel,
            sink,
        }
    }
}

impl ModelClient for HttpModel {
    fn stream(&mut self, request: ChatRequest) -> Result<ChunkStream, TurnError> {
        let _ = (&self.target, &self.model, self.sampling, &self.cancel, &self.sink);
        let _ = provider_request;
        todo!("{}", request.model)
    }

    /// Repairs are for text-mode calls on the built-in engine; a provider's model calls tools natively.
    fn repair(&mut self, _request: RepairRequest) -> Option<String> {
        None
    }
}

/// The loop's request in the adapters' shape.
fn provider_request(request: &ChatRequest, sampling: Sampling) -> types::ChatRequest {
    todo!("{} {sampling:?}", request.model)
}

/// The HTTP request for one generation, in the provider's protocol.
fn http_request(target: &Target, model: &str, request: &types::ChatRequest) -> HttpRequest {
    todo!("{} {model} {}", target.protocol, request.stream)
}

/// What the network thread hands the stream: body bytes, or the failure that ends it.
enum Piece {
    Bytes(Vec<u8>),
    Failed(String),
}

/// The protocol decoders, behind one type.
enum Decoding {
    OpenAi(Stream<openai::OpenAiDecoder>),
    Anthropic(Stream<anthropic::AnthropicDecoder>),
    Gemini(Stream<gemini::GeminiDecoder>),
    Ollama(Stream<ollama::OllamaDecoder>),
}

/// A tool call being assembled from its deltas: id, name and argument text.
#[derive(Debug, Default)]
struct PendingCall {
    id: Option<String>,
    name: String,
    arguments: String,
}

/// The loop's view of one stream. It ends early when the run is stopped, without waiting for the network.
struct Chunks {
    pieces: Receiver<Piece>,
    decoding: Decoding,
    calls: BTreeMap<u32, PendingCall>,
    cancel: CancelSignal,
    sink: Rc<Sink>,
    provider: String,
}

impl Iterator for Chunks {
    type Item = Result<ModelChunk, TurnError>;

    fn next(&mut self) -> Option<Self::Item> {
        let _ = (&self.pieces, &self.decoding, &self.calls, &self.cancel, &self.sink, &self.provider);
        let _: Option<(Piece, StreamEvent)> = None;
        todo!()
    }
}

/// A provider failure as the user reads it. A rejected key names the provider, since the CLI may hold several.
pub fn error_text(error: &ProviderError, provider: &str) -> String {
    todo!("{error} {provider}")
}

/// An error and every cause under it, joined, so "error sending request" says why.
pub fn chain(error: &dyn std::error::Error) -> String {
    todo!("{error}")
}
