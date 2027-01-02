//! Runs the golden fixtures in `shared/fixtures/web` against this crate.

use std::collections::HashMap;
use std::fmt::Debug;
use std::future::{Future, ready};
use std::sync::{Arc, Mutex, PoisonError};

use draggy_testkit::{cases, files, load};
use draggy_web::connectivity::Connectivity;
use draggy_web::http::{HttpClient, HttpError, HttpRequest, HttpResponse, Method, decode_page};
use draggy_web::oa_rescue::read_page_with_rescue;
use draggy_web::page::{
    BlockKind, Hop, PageCache, PageSource, RawPage, ReadOutcome, extract_metadata, is_pdf_source,
    is_script_shell, needs_render, page_note, split_pages, visible_text,
};
use draggy_web::policy::{
    Refusals, UrlPolicy, is_private_hostname, permission_granted, refusal_for,
};
use draggy_web::search::{
    CACHE_LIMIT, CACHE_TTL_MS, COOLDOWNS_MS, Clock, DESKTOP_USER_AGENT, FAN_OUT, Outcome,
    PACING_JITTER_MS, PROVIDER_GAP_MS, Provider, ProviderError, RESULT_LIMIT, RRF_K, Search,
    SearchConfig, SearchResult, build_chain, build_request, canonical_url, domain_of,
    failure_log_text, normalise_results, parse_response, unwrap_redirect,
};
use draggy_web::sources;
use draggy_web::sources::SourceKeys;
use serde_json::{Map, Value, json};
use tracing::field::{Field, Visit};
use tracing::span;
use tracing::{Event, Metadata, Subscriber};

/// The virtual clock's start, as the TypeScript runner's.
const START_MS: u64 = 1_000_000;

/// One test per fixture file, so a failure names its file. Each new file must be listed here, or the guard below fails.
macro_rules! fixture_tests {
    ($($test:ident => $file:literal),* $(,)?) => {
        const KNOWN_FILES: &[&str] = &[$($file),*];

        $(
            #[test]
            fn $test() {
                check_file($file);
            }
        )*
    };
}

fixture_tests! {
    connectivity => "connectivity.json",
    connectivity_log => "connectivity-log.json",
    hostnames => "hostnames.json",
    oa_rescue => "oa-rescue.json",
    page_decode => "page-decode.json",
    page_extract => "page-extract.json",
    permissions => "permissions.json",
    policy_counts => "policy-counts.json",
    search_bing => "search-bing.json",
    search_blocked => "search-blocked.json",
    search_brave_html => "search-brave-html.json",
    search_chain => "search-chain.json",
    search_duckduckgo => "search-duckduckgo.json",
    search_duckduckgo_lite => "search-duckduckgo-lite.json",
    search_log => "search-log.json",
    search_mojeek => "search-mojeek.json",
    search_normalise => "search-normalise.json",
    search_query => "search-query.json",
    search_redact => "search-redact.json",
    search_redirect => "search-redirect.json",
    search_run => "search-run.json",
    search_startpage => "search-startpage.json",
    url_canonical => "url-canonical.json",
    urls => "urls.json",
}

/// Paper, wiki and code bodies. They hold raw responses with no `cases`, so the `sources_*` tests below check them.
const SOURCE_FILES: &[&str] = &[
    "sources-arxiv.json",
    "sources-crates.json",
    "sources-crossref.json",
    "sources-github.json",
    "sources-npm.json",
    "sources-openalex.json",
    "sources-pypi.json",
    "sources-wikidata.json",
    "sources-wikipedia-summary.json",
    "sources-wikipedia.json",
];

#[test]
fn every_fixture_file_has_a_runner() {
    // config.json holds the shared numbers, not cases, and is checked by its own test below.
    let unknown: Vec<String> = files("web")
        .into_iter()
        .filter(|file| {
            file != "config.json"
                && !KNOWN_FILES.contains(&file.as_str())
                && !SOURCE_FILES.contains(&file.as_str())
        })
        .collect();
    assert!(unknown.is_empty(), "no Rust runner for {unknown:?}");
}

/// Runs every case of one file and reports all the differences at once, not just the first.
fn check_file(file: &str) {
    let mut failures = Vec::new();
    for case in cases("web", file) {
        let name = case["name"].as_str().unwrap_or_default();
        let actual = run(file, &case["input"]);
        if actual != case["expected"] {
            failures.push(format!(
                "{name}\n  expected {}\n  actual   {actual}",
                case["expected"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{file}: {} case(s) differ\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn run(file: &str, input: &Value) -> Value {
    match file {
        "urls.json" => run_url(input),
        "hostnames.json" => json!(is_private_hostname(&js_text(&input["hostname"]))),
        "search-chain.json" => {
            let chain = build_chain(&config_of(&input["config"]));
            json!(
                chain
                    .iter()
                    .map(|provider| provider.id())
                    .collect::<Vec<_>>()
            )
        }
        "search-query.json" => run_query(input),
        "search-normalise.json" => json!(
            normalise_results(&input["raw"])
                .iter()
                .map(result_json)
                .collect::<Vec<_>>()
        ),
        "search-redirect.json" => json!(unwrap_redirect(&js_text(&input["url"]))),
        "search-redact.json" => run_redact(input),
        "search-run.json" => run_ops(input),
        "search-blocked.json" => run_blocked(input),
        "url-canonical.json" => {
            let url = js_text(&input["url"]);
            json!({ "canonical": canonical_url(&url), "domain": domain_of(&url) })
        }
        "search-log.json" => run_search_log(input),
        "connectivity.json" => run_connectivity(input),
        "connectivity-log.json" => run_connectivity_log(input),
        "page-decode.json" => run_decode(input),
        "page-extract.json" => run_page_extract(input),
        "oa-rescue.json" => run_oa_rescue(input),
        "permissions.json" => run_permission(input),
        "policy-counts.json" => run_policy_ops(input),
        "search-bing.json"
        | "search-brave-html.json"
        | "search-duckduckgo.json"
        | "search-duckduckgo-lite.json"
        | "search-mojeek.json"
        | "search-startpage.json" => run_body(input),
        "sources-arxiv.json"
        | "sources-crates.json"
        | "sources-crossref.json"
        | "sources-github.json"
        | "sources-npm.json"
        | "sources-openalex.json"
        | "sources-pypi.json"
        | "sources-wikidata.json"
        | "sources-wikipedia-summary.json"
        | "sources-wikipedia.json" => run_sources(file, input),
        other => panic!("no Rust runner for {other}"),
    }
}

/// `String(value ?? "")` for the scalar inputs the fixtures use.
fn js_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn str_field(input: &Value, key: &str) -> String {
    input[key].as_str().unwrap_or_default().to_owned()
}

fn provider_named(id: &str) -> Provider {
    Provider::from_id(id).unwrap_or_else(|| panic!("no provider {id}"))
}

fn config_of(config: &Value) -> SearchConfig {
    SearchConfig {
        search_provider: str_field(config, "searchProvider"),
    }
}

fn result_json(result: &SearchResult) -> Value {
    json!({ "title": result.title, "url": result.url, "snippet": result.snippet })
}

fn run_url(input: &Value) -> Value {
    let url = js_text(&input["url"]);
    let allow_private = input["allowPrivate"].as_bool().unwrap_or(false);
    let fetchable = UrlPolicy::new().is_fetchable_url(&url, allow_private);
    let refusal = if fetchable {
        Value::Null
    } else {
        json!(refusal_for(&url))
    };
    json!({ "fetchable": fetchable, "refusal": refusal })
}

/// The refusal counts of a policy, keyed as the CJS `sessionCounts()` keys them.
fn counts_json(counts: Refusals) -> Value {
    json!({
        "empty": counts.empty,
        "control_char": counts.control_char,
        "invalid": counts.invalid,
        "protocol": counts.protocol,
        "no_host": counts.no_host,
        "private_host": counts.private_host,
    })
}

/// An ordered op list through one policy: URL checks, and snapshots of the session's refusal counts.
fn run_policy_ops(input: &Value) -> Value {
    let mut policy = UrlPolicy::new();
    let steps: Vec<Value> = input["ops"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|op| {
            if op["counts"].as_bool() == Some(true) {
                json!({ "counts": counts_json(policy.session_counts()) })
            } else {
                let allow_private = op["allowPrivate"].as_bool().unwrap_or(false);
                let fetchable = policy.is_fetchable_url(&js_text(&op["url"]), allow_private);
                json!({ "fetchable": fetchable })
            }
        })
        .collect();
    json!({ "steps": steps })
}

fn run_query(input: &Value) -> Value {
    let provider = provider_named(input["provider"].as_str().unwrap_or_default());
    let request = build_request(provider, input["query"].as_str().unwrap_or_default());
    // Headers are a list, since a browser sends them in a fixed order.
    let headers: Vec<Value> = request
        .headers
        .iter()
        .map(|(name, value)| json!([name, value]))
        .collect();
    json!({ "url": request.url, "headers": headers })
}

/// The text a failed provider logs, for an error message and a query. The reference logs it from the scraper or fetch.
fn millis(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn run_redact(input: &Value) -> Value {
    json!(failure_log_text(
        &js_text(&input["message"]),
        input["query"].as_str().unwrap_or_default()
    ))
}

/// The bytes of a page, decoded the way the port decodes a scraped body. A value that is not a byte fails the case, as the
/// TypeScript runner throws on it.
fn run_decode(input: &Value) -> Value {
    let bytes: Option<Vec<u8>> = input["bytes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|byte| u8::try_from(byte.as_u64()?).ok())
        .collect();
    match bytes {
        Some(bytes) => json!(decode_page(&bytes, input["contentType"].as_str())),
        None => json!("fixture has a byte outside 0 to 255"),
    }
}

/// A policy permission check: the permission name and the two origin flags the CJS reads.
fn run_permission(input: &Value) -> Value {
    json!(permission_granted(
        input["permission"].as_str().unwrap_or_default(),
        input["fromAppWindow"].as_bool().unwrap_or(false),
        input["fromAppPage"].as_bool().unwrap_or(false),
    ))
}

/// A provider's response body, parsed as the provider would parse it. Errors are reported as the TypeScript runner reports them.
fn run_body(input: &Value) -> Value {
    let provider = provider_named(input["provider"].as_str().unwrap_or_default());
    let query = input["query"].as_str().unwrap_or_default();
    let status = input["status"]
        .as_u64()
        .and_then(|status| u16::try_from(status).ok())
        .unwrap_or(200);
    let request = build_request(provider, query);
    let body = input["body"].as_str().unwrap_or_default();
    match parse_response(provider, &request.url, status, body) {
        Ok(results) => json!({ "results": results.iter().map(result_json).collect::<Vec<_>>() }),
        Err(error) => json!({ "error": error.to_string() }),
    }
}

/// A page or API reply: how many results it gave, or the reason it was a block page.
fn run_blocked(input: &Value) -> Value {
    let provider = provider_named(input["provider"].as_str().unwrap_or_default());
    let status = input["status"]
        .as_u64()
        .and_then(|status| u16::try_from(status).ok())
        .unwrap_or(200);
    let request = build_request(provider, "query");
    let body = input["body"].as_str().unwrap_or_default();
    match parse_response(provider, &request.url, status, body) {
        Ok(results) => json!({ "count": results.len() }),
        Err(ProviderError::Blocked(reason)) => json!({ "blocked": reason }),
        Err(error) => panic!("unexpected failure: {error}"),
    }
}

/// The numbers the Rust side keeps as constants must be the ones the shared JSON records.
#[test]
fn constants_match_the_shared_config() {
    let config = load("web", "config.json");
    assert_eq!(config["providerGapMs"], json!(PROVIDER_GAP_MS));
    assert_eq!(config["pacingJitterMs"], json!(PACING_JITTER_MS));
    assert_eq!(config["fanOut"], json!(FAN_OUT));
    assert_eq!(config["rrfK"], json!(RRF_K));
    assert_eq!(config["cacheTtlMs"], json!(CACHE_TTL_MS));
    assert_eq!(config["cacheLimit"], json!(CACHE_LIMIT));
    assert_eq!(config["resultLimit"], json!(RESULT_LIMIT));
    assert_eq!(config["cooldownsMs"], json!(COOLDOWNS_MS));
    assert_eq!(config["desktopUserAgent"], json!(DESKTOP_USER_AGENT));
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a tokio runtime for the fixtures")
}

/// An ordered op list through one `Search`: one cache, one health table, one pacing history and one virtual clock per
/// case. Every op runs alone, so requests of a wave are recorded in wave order.
fn run_ops(input: &Value) -> Value {
    let web = Web::default();
    let clock = Script::new(START_MS);
    let search = Search::new(web.clone(), clock.clone());
    let runtime = runtime();
    let mut steps = Vec::new();
    for op in input["ops"].as_array().into_iter().flatten() {
        if let Some(at) = op["at"].as_u64() {
            clock.set(at);
        }
        web.replace_responses(&op["responses"]);
        let slept_before = clock.slept();
        let config = config_of(&op["config"]);
        let outcome: Outcome =
            runtime.block_on(search.run(op["query"].as_str().unwrap_or_default(), &config));
        steps.push(json!({
            "results": outcome.results.iter().map(result_json).collect::<Vec<_>>(),
            "provider": outcome.provider_label(),
            "tried": outcome.tried.iter().map(|provider| provider.id()).collect::<Vec<_>>(),
            "status": outcome.status.as_str(),
            "cached": outcome.cached,
            "called": web.take_calls(),
            "waitedMs": clock.slept() - slept_before,
        }));
    }
    json!({ "steps": steps })
}

/// The reply a probe gives for one outcome: a status, a timeout, or a request error.
fn probe_reply(outcome: &Value) -> Result<u16, HttpError> {
    match outcome {
        Value::Number(status) => {
            Ok(u16::try_from(status.as_u64().unwrap_or_default()).unwrap_or_default())
        }
        Value::String(word) if word == "timeout" => Err(HttpError::Timeout),
        _ => Err(HttpError::Failed("ENOTFOUND".to_owned())),
    }
}

fn run_connectivity(input: &Value) -> Value {
    let probe = Probe::new(probe_reply(&input["outcome"]));
    let mut connectivity = Connectivity::new(probe.clone());
    let online = runtime().block_on(connectivity.check());
    json!({ "online": online, "calls": probe.calls() })
}

/// Checks in order through one `Connectivity`, so each check sees the answer before it. The events of each check are kept.
fn run_connectivity_log(input: &Value) -> Value {
    let probe = Probe::new(Ok(200));
    let mut connectivity = Connectivity::new(probe.clone());
    let runtime = runtime();
    let steps: Vec<Value> = input["ops"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|op| {
            probe.set_reply(probe_reply(&op["outcome"]));
            let (online, logs) = capture(|| runtime.block_on(connectivity.check()));
            json!({ "online": online, "logs": logs })
        })
        .collect();
    json!({ "steps": steps })
}

/// An ordered op list through one `Search`, as `run_ops`, with the net events each step logs.
fn run_search_log(input: &Value) -> Value {
    let web = Web::default();
    let clock = Script::new(START_MS);
    let search = Search::new(web.clone(), clock.clone());
    let runtime = runtime();
    let mut steps = Vec::new();
    for op in input["ops"].as_array().into_iter().flatten() {
        if let Some(at) = op["at"].as_u64() {
            clock.set(at);
        }
        web.replace_responses(&op["responses"]);
        let config = config_of(&op["config"]);
        let (outcome, logs) = capture(|| {
            runtime.block_on(search.run(op["query"].as_str().unwrap_or_default(), &config))
        });
        steps.push(json!({
            "status": outcome.status.as_str(),
            "provider": outcome.provider_label(),
            "cached": outcome.cached,
            "called": web.take_calls(),
            "logs": logs,
        }));
    }
    json!({ "steps": steps })
}

/// Runs a body and returns what it logged. The TypeScript runner records the same lines by hooking the logger.
fn capture<T>(body: impl FnOnce() -> T) -> (T, Vec<Value>) {
    // A global subscriber that asks for every callsite keeps a call made on a thread without one from caching "never" for the rest.
    static GLOBAL: std::sync::Once = std::sync::Once::new();
    GLOBAL.call_once(|| {
        tracing::subscriber::set_global_default(Logged::default()).ok();
    });
    let logged = Logged::default();
    let value = tracing::subscriber::with_default(logged.clone(), body);
    (value, logged.take())
}

/// Keeps the `net` events as `{ level, scope, message, data }`, with field names in camelCase as the CJS logs them.
#[derive(Clone, Default)]
struct Logged(Arc<Mutex<Vec<Value>>>);

impl Logged {
    fn take(&self) -> Vec<Value> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Subscriber for Logged {
    fn register_callsite(&self, _: &'static Metadata<'static>) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }

    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().starts_with("net")
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }

    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}

    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let message = fields.0.remove("message").unwrap_or(Value::Null);
        let data: Map<String, Value> = fields
            .0
            .into_iter()
            .map(|(name, value)| (camel_case(&name), value))
            .collect();
        let line = json!({
            "level": event.metadata().level().as_str().to_ascii_lowercase(),
            "scope": event.metadata().target(),
            "message": message,
            "data": data,
        });
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(line);
    }

    fn enter(&self, _: &span::Id) {}

    fn exit(&self, _: &span::Id) {}
}

/// The fields of one event by name. A message arrives through `Debug`; the other values keep their JSON type.
#[derive(Default)]
struct Fields(Map<String, Value>);

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_owned(), json!(value));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.0.insert(field.name().to_owned(), json!(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.0.insert(field.name().to_owned(), json!(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.0.insert(field.name().to_owned(), json!(value));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.0
            .insert(field.name().to_owned(), json!(format!("{value:?}")));
    }
}

/// `duration_ms` becomes `durationMs`, the name the CJS logs.
fn camel_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper = false;
    for ch in name.chars() {
        if ch == '_' {
            upper = true;
        } else if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// The provider that issued a request, found from its URL, as the TypeScript runner routes its canned replies.
fn provider_of(url: &str) -> &'static str {
    const PREFIXES: [(&str, &str); 8] = [
        ("https://html.duckduckgo.com/", "duckduckgo"),
        ("https://lite.duckduckgo.com/", "duckduckgo-lite"),
        ("https://www.startpage.com/", "startpage"),
        ("https://search.brave.com/", "brave-html"),
        ("https://www.ecosia.org/", "ecosia"),
        ("https://search.yahoo.com/", "yahoo"),
        ("https://www.bing.com/", "bing"),
        ("https://www.mojeek.com/", "mojeek"),
    ];
    PREFIXES
        .iter()
        .find(|(prefix, _)| url.starts_with(prefix))
        .map_or("unknown", |(_, id)| id)
}

#[derive(Clone)]
struct Reply {
    body: String,
    status: u16,
    error: Option<String>,
}

#[derive(Default)]
struct WebState {
    replies: HashMap<String, Reply>,
    calls: Vec<String>,
}

/// Canned HTTP. Every request is recorded by the provider it went to, and a provider with no reply fails.
#[derive(Clone, Default)]
struct Web(Arc<Mutex<WebState>>);

impl Web {
    fn state(&self) -> std::sync::MutexGuard<'_, WebState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn replace_responses(&self, responses: &Value) {
        let replies = responses
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, reply)| {
                let status = reply["status"]
                    .as_u64()
                    .and_then(|status| u16::try_from(status).ok())
                    .unwrap_or(200);
                let body = reply["body"].as_str().unwrap_or_default().to_owned();
                let error = reply["error"].as_str().map(str::to_owned);
                (
                    id.clone(),
                    Reply {
                        body,
                        status,
                        error,
                    },
                )
            })
            .collect();
        self.state().replies = replies;
    }

    fn take_calls(&self) -> Vec<String> {
        std::mem::take(&mut self.state().calls)
    }

    fn respond(&self, url: &str) -> Result<HttpResponse, HttpError> {
        let id = provider_of(url);
        let mut state = self.state();
        state.calls.push(id.to_owned());
        let Some(reply) = state.replies.get(id).cloned() else {
            return Err(HttpError::Failed(format!("no canned response for {id}")));
        };
        if let Some(message) = reply.error {
            return Err(HttpError::Failed(message));
        }
        Ok(HttpResponse {
            status: reply.status,
            body: reply.body,
            final_url: url.to_owned(),
        })
    }
}

impl HttpClient for Web {
    fn send(
        &self,
        request: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, HttpError>> + Send {
        ready(self.respond(&request.url))
    }
}

/// A virtual clock. Sleeping moves time on at once and is counted, so tests see the waits without waiting.
#[derive(Clone)]
struct Script(Arc<Mutex<ScriptState>>);

#[derive(Default)]
struct ScriptState {
    now: u64,
    slept: u64,
}

impl Script {
    fn new(now: u64) -> Self {
        Self(Arc::new(Mutex::new(ScriptState { now, slept: 0 })))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, ScriptState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, now: u64) {
        self.state().now = now;
    }

    fn slept(&self) -> u64 {
        self.state().slept
    }
}

impl Clock for Script {
    fn now_ms(&self) -> u64 {
        self.state().now
    }

    fn sleep(&self, ms: u64) -> impl Future<Output = ()> + Send {
        {
            let mut state = self.state();
            state.now += ms;
            state.slept += ms;
        }
        ready(())
    }
}

/// A probe that answers with one status or failure, which a test may change between checks, and records each request with
/// whether it followed redirects.
#[derive(Clone)]
struct Probe {
    reply: Arc<Mutex<Result<u16, HttpError>>>,
    calls: Arc<Mutex<Vec<Value>>>,
}

impl Probe {
    fn new(reply: Result<u16, HttpError>) -> Self {
        Self {
            reply: Arc::new(Mutex::new(reply)),
            calls: Arc::default(),
        }
    }

    fn set_reply(&self, reply: Result<u16, HttpError>) {
        *self.reply.lock().unwrap_or_else(PoisonError::into_inner) = reply;
    }

    fn calls(&self) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl HttpClient for Probe {
    fn send(
        &self,
        request: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, HttpError>> + Send {
        let method = match request.method {
            Method::Get => "GET",
            Method::Head => "HEAD",
        };
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(json!({
                "url": request.url,
                "method": method,
                "followRedirects": request.follow_redirects,
                "timeoutMs": millis(request.timeout),
            }));
        let reply = self
            .reply
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        ready(match reply {
            Ok(status) => Ok(HttpResponse {
                status,
                body: String::new(),
                final_url: request.url,
            }),
            Err(error) => Err(error),
        })
    }
}

/// Parses one sources fixture as its provider does and returns the rows, with absent fields left out.
fn run_sources(file: &str, input: &Value) -> Value {
    let body = if file == "sources-arxiv.json" {
        str_field(input, "xml")
    } else {
        input.to_string()
    };
    match file {
        "sources-arxiv.json" => rows_json(&sources::parse_arxiv(&body)),
        "sources-crossref.json" => rows_json(&sources::parse_crossref(&body).expect(file)),
        "sources-openalex.json" => rows_json(&sources::parse_openalex(&body).expect(file)),
        "sources-wikipedia.json" => rows_json(&sources::parse_wiki_search(&body).expect(file)),
        "sources-wikidata.json" => rows_json(&sources::parse_wikidata(&body).expect(file)),
        "sources-github.json" => rows_json(&sources::parse_github(&body).expect(file)),
        "sources-npm.json" => rows_json(&sources::parse_npm(&body).expect(file)),
        "sources-pypi.json" => rows_json(&sources::parse_pypi(&body).expect(file)),
        "sources-crates.json" => rows_json(&sources::parse_crates(&body).expect(file)),
        "sources-wikipedia-summary.json" => match sources::parse_wiki_summary(&body).expect(file) {
            Some(row) => row_json(&row),
            None => Value::Null,
        },
        other => panic!("no sources runner for {other}"),
    }
}

fn row_json(row: &sources::SourceResult) -> Value {
    let mut out =
        json!({ "title": row.title, "url": row.url, "snippet": row.snippet, "source": row.source });
    if let Some(year) = row.year {
        out["year"] = json!(year);
    }
    if let Some(authors) = &row.authors {
        out["authors"] = json!(authors);
    }
    if let Some(doi) = &row.doi {
        out["doi"] = json!(doi);
    }
    if let Some(pdf) = &row.pdf {
        out["pdf"] = json!(pdf);
    }
    out
}

fn rows_json(rows: &[sources::SourceResult]) -> Value {
    Value::Array(rows.iter().map(row_json).collect())
}

fn source_rows(file: &str) -> Vec<Value> {
    run(file, &load("web", file))
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("{file} did not parse to a list"))
}

/// The JS `reads OpenAlex works` test, on the OpenAlex body.
#[test]
fn sources_openalex_reads_doi_authors_and_abstract() {
    let rows = source_rows("sources-openalex.json");
    assert_eq!(rows[0]["doi"], "10.1038/s41586-021-03819-2");
    assert_eq!(rows[0]["year"], 2021);
    assert_eq!(rows[0]["source"], "openalex");
    assert_eq!(rows[0]["snippet"], "Proteins are essential");
    assert_eq!(
        rows[0]["authors"],
        "John Jumper, Richard Evans, Alexander Pritzel, et al."
    );
    assert_eq!(rows[0]["url"], "https://doi.org/10.1038/s41586-021-03819-2");
    assert!(rows[1].get("doi").is_none());
}

/// The JS `reads the arXiv feed` test, on the Atom body.
#[test]
fn sources_arxiv_reads_the_feed() {
    let rows = source_rows("sources-arxiv.json");
    assert_eq!(
        rows[0]["title"],
        "Highly accurate protein structure prediction with AlphaFold"
    );
    assert_eq!(rows[0]["year"], 2021);
    assert_eq!(rows[0]["doi"], "10.1038/s41586-021-03819-2");
    assert_eq!(
        rows[0]["snippet"],
        "Proteins are essential & hard to predict."
    );
    assert_eq!(rows[1]["url"], "https://arxiv.org/abs/2201.00001v1");
    assert_eq!(rows[1]["pdf"], "https://arxiv.org/pdf/2201.00001v1");
}

/// The JS `reads Crossref items` test: the untitled item is skipped.
#[test]
fn sources_crossref_skips_items_without_a_title() {
    let rows = source_rows("sources-crossref.json");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["year"], 2021);
    assert_eq!(rows[0]["authors"], "John Jumper, DeepMind Team");
    assert_eq!(rows[0]["snippet"], "Proteins are essential.");
}

/// The JS `merges by DOI` test, across the three paper bodies.
#[test]
fn sources_merge_keeps_one_row_per_doi() {
    let openalex = sources::parse_openalex(&load("web", "sources-openalex.json").to_string())
        .expect("openalex");
    let arxiv = sources::parse_arxiv(&str_field(&load("web", "sources-arxiv.json"), "xml"));
    let crossref = sources::parse_crossref(&load("web", "sources-crossref.json").to_string())
        .expect("crossref");
    let merged = sources::merge_papers(&[openalex, arxiv, crossref]);
    let alpha: Vec<_> = merged
        .iter()
        .filter(|row| row.doi.as_deref() == Some("10.1038/s41586-021-03819-2"))
        .collect();
    assert_eq!(alpha.len(), 1);
    assert_eq!(alpha[0].source, "openalex");
    assert!(
        alpha[0]
            .pdf
            .as_deref()
            .unwrap_or_default()
            .contains("nature.com")
    );
}

fn untraced_paper(title: &str, pdf: &str) -> sources::SourceResult {
    sources::SourceResult {
        title: title.to_owned(),
        pdf: Some(pdf.to_owned()),
        ..sources::SourceResult::default()
    }
}

#[test]
fn sources_merge_tells_titles_in_every_script_apart() {
    let titles = [
        "Глубокое обучение в медицине",
        "Климат Арктики",
        "История русского языка",
        "深度学习综述",
        "气候变化研究",
        "การเปลี่ยนแปลงสภาพภูมิอากาศ",
        "???",
        "—",
    ];
    let rows: Vec<_> = titles
        .iter()
        .enumerate()
        .map(|(index, title)| untraced_paper(title, &format!("https://example.org/{index}.pdf")))
        .collect();
    assert_eq!(sources::merge_papers(std::slice::from_ref(&rows)), rows);
}

#[test]
fn sources_merge_finds_the_same_title_again_in_every_script() {
    let first = ["Климат Арктики", "深度学习：综述", "Étude du climat"];
    let again = ["КЛИМАТ АРКТИКИ.", "深度学习 综述", "E\u{301}tude du climat"];
    let rows = |titles: [&str; 3]| titles.map(|title| untraced_paper(title, "")).to_vec();
    let merged = sources::merge_papers(&[rows(first), rows(again)]);
    let titles: Vec<_> = merged.iter().map(|row| row.title.as_str()).collect();
    assert_eq!(titles, first);
}

/// The JS `normalises DOI spellings` test.
#[test]
fn sources_normalise_doi_spellings() {
    assert_eq!(
        sources::normalise_doi("https://doi.org/10.1000/ABC"),
        "10.1000/abc"
    );
    assert_eq!(sources::normalise_doi("doi:10.1000/abc"), "10.1000/abc");
    assert_eq!(sources::normalise_doi("not a doi"), "");
}

/// The JS `reads Wikipedia search, summary and Wikidata` test, plus its `{}` summary case.
#[test]
fn sources_wiki_reads_search_summary_and_wikidata() {
    let rows = source_rows("sources-wikipedia.json");
    assert_eq!(rows[0]["title"], "Alan Turing");
    assert_eq!(
        rows[0]["snippet"],
        "English mathematician & computer scientist"
    );
    assert_eq!(rows[0]["url"], "https://en.wikipedia.org/wiki/Alan_Turing");
    assert_eq!(
        run(
            "sources-wikipedia-summary.json",
            &load("web", "sources-wikipedia-summary.json")
        )["url"],
        "https://en.wikipedia.org/wiki/Alan_Turing"
    );
    assert_eq!(
        run("sources-wikipedia-summary.json", &json!({})),
        Value::Null
    );
    assert_eq!(
        source_rows("sources-wikidata.json"),
        vec![json!({
            "title": "Alan Turing",
            "url": "https://www.wikidata.org/wiki/Q7251",
            "snippet": "English computer scientist (1912-1954)",
            "source": "wikidata",
        })]
    );
}

/// The JS `reads GitHub, npm, PyPI and crates.io` test.
#[test]
fn sources_code_registries_read_names_and_urls() {
    assert_eq!(
        source_rows("sources-github.json")[0]["title"],
        "ggml-org/llama.cpp"
    );
    let npm = source_rows("sources-npm.json");
    assert_eq!(
        npm.iter()
            .map(|row| row["url"].as_str().unwrap_or_default())
            .collect::<Vec<_>>(),
        [
            "https://www.npmjs.com/package/left-pad",
            "https://www.npmjs.com/package/nolinks"
        ]
    );
    assert_eq!(
        source_rows("sources-pypi.json")[0]["title"],
        "requests 2.32.3"
    );
    assert_eq!(run("sources-pypi.json", &json!({})), json!([]));
    assert_eq!(
        source_rows("sources-crates.json")[1]["url"],
        "https://crates.io/crates/serde_json"
    );
}

/// The page-reading helpers, one op per case, as `runPageExtract` in the TypeScript runner does.
fn run_page_extract(input: &Value) -> Value {
    let text = |key: &str| js_text(&input[key]);
    match input["op"].as_str().unwrap_or_default() {
        "metadata" => {
            let meta = extract_metadata(&text("html"), &text("url"));
            json!({
                "title": meta.title,
                "site": meta.site,
                "author": meta.author,
                "published": meta.published,
                "modified": meta.modified,
                "language": meta.language,
                "canonical": meta.canonical,
            })
        }
        "shell" => json!(is_script_shell(&text("html"), &visible_text(&text("html")))),
        "needsRender" => json!(needs_render(
            &text("markdown"),
            &text("html"),
            &visible_text(&text("html"))
        )),
        "pdf" => json!(is_pdf_source(&text("contentType"), &text("url"))),
        "note" => {
            let number = |key: &str, default: usize| {
                input[key]
                    .as_u64()
                    .map_or(default, |n| usize::try_from(n).unwrap_or(default))
            };
            json!(page_note(number("page", 1), number("count", 1)))
        }
        "split" => {
            let size = input["size"]
                .as_u64()
                .map_or(draggy_web::page::PAGE_SIZE, |n| {
                    usize::try_from(n).unwrap_or(0)
                });
            let pages = split_pages(&text("markdown"), size);
            json!({
                "lengths": pages.iter().map(|page| page.chars().count()).collect::<Vec<_>>(),
                "starts": pages.iter().map(|page| page.chars().take(2).collect::<String>()).collect::<Vec<_>>(),
            })
        }
        other => json!(format!("unknown op {other}")),
    }
}

/// Answers page fetches from a fixture's routes and records every address asked, in order.
struct Routes {
    routes: Map<String, Value>,
    asked: Mutex<Vec<String>>,
}

impl PageSource for Routes {
    async fn fetch(&self, url: &str) -> Result<Hop, HttpError> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(url.to_owned());
        let Some(route) = self.routes.get(url) else {
            return Err(HttpError::Failed("ENOTFOUND".to_owned()));
        };
        if let Some(location) = route["redirect"].as_str() {
            return Ok(Hop::Redirect(location.to_owned()));
        }
        Ok(Hop::Page(RawPage {
            status: u16::try_from(route["status"].as_u64().unwrap_or(200)).unwrap_or(200),
            content_type: js_text(&route["contentType"]),
            final_url: url.to_owned(),
            bytes: js_text(&route["body"]).into_bytes(),
            cut: false,
        }))
    }
}

fn rescue_read_json(outcome: ReadOutcome) -> Value {
    let page = match outcome {
        ReadOutcome::Blocked(blocked) => {
            let kind = match blocked.kind {
                BlockKind::Refused => "refused",
                BlockKind::Unreachable => "unreachable",
                BlockKind::HumanVerification => "human-verification",
            };
            return json!({ "blocked": kind });
        }
        ReadOutcome::Page(page) => page,
    };
    let mut out = json!({ "url": page.url, "page": page.page });
    if let Some(rescue) = &page.rescue {
        out["provider"] = json!(rescue.provider);
        out["rescuedUrl"] = json!(rescue.rescued_url);
        out["noteNamesCopy"] = json!(
            page.page_note.contains(&rescue.rescued_url)
                && page.canonical_url == rescue.rescued_url
        );
        if let Some(doi) = &rescue.doi {
            out["doi"] = json!(doi);
        }
    }
    out
}

/// Every read of a case shares one cache, so a later page shows whether the rescue was kept.
fn run_oa_rescue(input: &Value) -> Value {
    let source = Routes {
        routes: input["routes"].as_object().cloned().unwrap_or_default(),
        asked: Mutex::new(Vec::new()),
    };
    let keys = SourceKeys {
        openalex: js_text(&input["openalexKey"]),
        github: String::new(),
    };
    let url = js_text(&input["url"]);
    let pdf = |bytes: &[u8]| Ok(String::from_utf8_lossy(bytes).into_owned());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let mut cache = PageCache::new();
    let reads: Vec<Value> = input["reads"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|page| {
            let outcome = runtime.block_on(read_page_with_rescue(
                &mut cache,
                &source,
                &keys,
                &url,
                page.as_u64(),
                START_MS,
                &pdf,
            ));
            rescue_read_json(outcome)
        })
        .collect();
    let fetched = source
        .asked
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    // The rescue stays keyless: no request may reach Unpaywall or carry an email address.
    for asked in &fetched {
        assert!(
            !asked.contains("unpaywall") && !asked.contains("email="),
            "{asked}"
        );
    }
    json!({ "reads": reads, "fetched": fetched })
}
