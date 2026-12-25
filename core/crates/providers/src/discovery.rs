//! Finds local model servers on this computer: loopback only, a short timeout, and never Draggy's own ports, where its
//! engine would pass for llama.cpp and its API server for an OpenAI-compatible one.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use tracing::info;
use url::Url;

use crate::catalog::{Catalog, CatalogEntry};
use crate::http::{ByteStream, HttpClient, HttpRequest, Method};
use crate::js::truthy;

const HOST: &str = "127.0.0.1";
const TIMEOUT_MS: u64 = 400;
/// The most of an answer a probe reads. A local server could stream megabytes within the timeout.
const MAX_BODY_BYTES: usize = 1024 * 1024;
/// The dev server's port, which is never probed while Draggy runs in development.
const DEV_PORT: u16 = 5173;
/// Ports where other local servers and OpenAI-compatible proxies often listen, probed after the catalog's own.
/// None sits in the OS ephemeral ranges, where Draggy's own runtimes get their ports.
const COMMON_PORTS: [u16; 26] = [
    1235, 3000, 3001, 4000, 4001, 5005, 5050, 7000, 7860, 7861, 8001, 8002, 8008, 8010, 8081, 8082,
    8088, 8181, 8188, 8888, 9000, 9001, 9090, 11436, 12345, 30001,
];
/// How many ports are probed at once. A port that hangs costs its timeout once per probe, so they must overlap.
const WORKERS: usize = 16;
/// The catalog entry a listing on a port the catalog does not know is named after.
const GENERIC: &str = "openai-compatible";

/// A server found on this computer. `guessed` means it only answered a model listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    #[serde(rename = "type")]
    pub server_type: String,
    pub name: String,
    pub port: u16,
    pub base_url: String,
    pub guessed: bool,
}

/// How far a scan has got: ports checked out of the total, and servers found so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub checked: usize,
    pub total: usize,
    pub found: usize,
}

/// What a probe learned: the server did not answer at all, or it answered with this JSON and text.
enum Probe {
    Refused,
    Answer { json: Option<Value>, text: String },
}

/// The test a server type's answer must pass.
#[derive(Clone, Copy)]
enum Check {
    OllamaVersion,
    LmStudioData,
    LlamaCppSettings,
    ColibriMetrics,
    ColibriHealth,
    VllmVersion,
    LemonadeData,
}

/// The probe path and the test for each server type. Ports 8000 and 8080 are shared, so a server is named by what it
/// answers, never by where it listens.
const SIGNATURES: [(&str, &str, Check); 7] = [
    ("ollama", "/api/version", Check::OllamaVersion),
    ("lmstudio", "/api/v0/models", Check::LmStudioData),
    ("llamacpp", "/props", Check::LlamaCppSettings),
    // Colibri shares port 8000 with vLLM and Lemonade; its scheduler metrics and health counters are its own.
    ("colibri", "/metrics", Check::ColibriMetrics),
    ("colibri", "/health", Check::ColibriHealth),
    ("vllm", "/version", Check::VllmVersion),
    ("lemonade", "/api/v1/models", Check::LemonadeData),
];

fn passes(check: Check, json: Option<&Value>, text: &str) -> bool {
    match check {
        Check::OllamaVersion | Check::VllmVersion => json
            .and_then(|j| j.get("version"))
            .is_some_and(Value::is_string),
        Check::LmStudioData | Check::LemonadeData => json
            .and_then(|j| j.get("data"))
            .is_some_and(Value::is_array),
        Check::LlamaCppSettings => json.is_some_and(|j| {
            truthy(j.get("default_generation_settings")) || truthy(j.get("total_slots"))
        }),
        Check::ColibriMetrics => colibri_metrics_line(text),
        Check::ColibriHealth => json.is_some_and(|j| {
            // `json.scheduler ?? json`: a server that nests its counters under `scheduler` is read there.
            let scheduler = match j.get("scheduler") {
                None | Some(Value::Null) => j,
                Some(nested) => nested,
            };
            ["active", "queued"]
                .iter()
                .all(|key| scheduler.get(*key).is_some_and(Value::is_number))
        }),
    }
}

fn colibri_metrics_line(text: &str) -> bool {
    static CELL: OnceLock<Option<Regex>> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"(?m)^colibri_scheduler_").ok())
        .as_ref()
        .is_some_and(|re| re.is_match(text))
}

/// The address of an entry's server on a given port: its own address with the port swapped in, no trailing slash.
fn with_port(base_url: &str, port: u16) -> Option<String> {
    let mut url = Url::parse(base_url).ok()?;
    url.set_port(Some(port)).ok()?;
    Some(url.as_str().trim_end_matches('/').to_owned())
}

/// An OpenAI model list: `data` holds objects with a string `id`, and `object`, when given, is `list`. A web page or
/// another JSON answer on the same path is not one.
fn is_model_list(json: Option<&Value>) -> bool {
    let Some(json) = json else {
        return false;
    };
    let items = json.get("data").and_then(Value::as_array);
    json.get("object").is_none_or(|object| object == "list")
        && items.is_some_and(|items| {
            items
                .iter()
                .all(|item| item.get("id").is_some_and(Value::is_string))
        })
}

/// The ports a scan touches: every local server's usual port, then the common ones, minus the excluded ones and the
/// dev port in development.
pub fn ports(catalog: &Catalog, excluded: &[u16], is_dev: bool) -> Vec<u16> {
    let mut own: HashSet<u16> = excluded.iter().copied().collect();
    if is_dev {
        own.insert(DEV_PORT);
    }
    let mut seen = HashSet::new();
    catalog
        .entries()
        .iter()
        .filter(|entry| entry.kind == "local")
        .filter_map(|entry| entry.discovery.as_ref().map(|discovery| discovery.port))
        .chain(COMMON_PORTS)
        .filter(|port| seen.insert(*port))
        .filter(|port| !own.contains(port))
        .collect()
}

/// Probes loopback through an HTTP client, with the short timeout discovery uses.
pub struct Discovery<H: HttpClient> {
    http: H,
}

impl<H: HttpClient> Discovery<H> {
    pub fn new(http: H) -> Self {
        Self { http }
    }

    /// Every server found on `scanned`, in its order. Ports are probed side by side, and `progress` hears after each.
    pub fn scan(
        &self,
        catalog: &Catalog,
        scanned: &[u16],
        progress: impl Fn(Progress) + Sync,
    ) -> Vec<Server>
    where
        H: Sync,
    {
        let total = scanned.len();
        let next = AtomicUsize::new(0);
        let results = Mutex::new((
            vec![None; total],
            Progress {
                checked: 0,
                total,
                found: 0,
            },
        ));
        thread::scope(|scope| {
            for _ in 0..WORKERS.min(total) {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&port) = scanned.get(index) else {
                            break;
                        };
                        let server = self.identify(catalog, port);
                        // Reported under the lock, so the counts reach `progress` in order.
                        let mut guard = results.lock().unwrap_or_else(PoisonError::into_inner);
                        let (servers, state) = &mut *guard;
                        state.checked += 1;
                        state.found += usize::from(server.is_some());
                        servers[index] = server;
                        progress(*state);
                    }
                });
            }
        });
        let (servers, _) = results.into_inner().unwrap_or_else(PoisonError::into_inner);
        let found: Vec<Server> = servers.into_iter().flatten().collect();
        let types: Vec<&str> = found
            .iter()
            .map(|server| server.server_type.as_str())
            .collect();
        info!(target: "providers.discovery", ports = scanned.len(), found = found.len(), ?types, "scan done");
        found
    }

    fn probe(&self, port: u16, path: &str) -> Probe {
        let request = HttpRequest {
            method: Method::Get,
            url: format!("http://{HOST}:{port}{path}"),
            headers: Default::default(),
            body: None,
            timeout_ms: Some(TIMEOUT_MS),
            silence_ms: None,
        };
        match self.http.open(&request) {
            Err(_) => Probe::Refused,
            Ok((head, _)) if !head.ok() => Probe::Answer {
                json: None,
                text: String::new(),
            },
            Ok((_, mut body)) => read_capped(body.as_mut()).map_or(Probe::Refused, answer_of),
        }
    }

    fn identify(&self, catalog: &Catalog, port: u16) -> Option<Server> {
        let entries: Vec<&CatalogEntry> = catalog
            .entries()
            .iter()
            .filter(|entry| entry.kind == "local")
            .collect();
        // A port the catalog does not know gets only the listing probe: a catch-all server there passes loose
        // signatures such as LM Studio's bare `data` array.
        let known = entries
            .iter()
            .any(|entry| entry.discovery.as_ref().is_some_and(|d| d.port == port));
        let signatures = if known { &SIGNATURES[..] } else { &[] };
        for &(server_type, path, check) in signatures {
            let (json, text) = match self.probe(port, path) {
                Probe::Refused => return None,
                Probe::Answer { json, text } => (json, text),
            };
            if !passes(check, json.as_ref(), &text) {
                continue;
            }
            let entry = entries.iter().find(|entry| entry.id == server_type)?;
            return Some(Server {
                server_type: entry.id.clone(),
                name: entry.name.clone(),
                port,
                base_url: with_port(&entry.base_url, port)?,
                guessed: false,
            });
        }
        // Only a listing to go on: most servers list at /v1/models, a few at /models, and the address keeps that prefix.
        for prefix in ["/v1", ""] {
            let json = match self.probe(port, &format!("{prefix}/models")) {
                Probe::Refused => return None,
                Probe::Answer { json, .. } => json,
            };
            if !is_model_list(json.as_ref()) {
                continue;
            }
            // Named after the catalog's usual server on this port, else a generic one, and marked a guess.
            let usual = entries.iter().find(|entry| {
                entry
                    .discovery
                    .as_ref()
                    .is_some_and(|d| d.port == port && d.probe == "/v1/models")
            });
            let entry = usual.or_else(|| entries.iter().find(|entry| entry.id == GENERIC))?;
            return Some(Server {
                server_type: entry.id.clone(),
                name: entry.name.clone(),
                port,
                base_url: format!("http://{HOST}:{port}{prefix}"),
                guessed: true,
            });
        }
        None
    }
}

/// A body as text, or None when reading fails. One that would pass `MAX_BODY_BYTES` is aborted and read as empty,
/// so the next probe on the port still runs.
fn read_capped(body: &mut dyn ByteStream) -> Option<String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next_chunk().ok()? {
        if bytes.len() + chunk.len() > MAX_BODY_BYTES {
            body.cancel();
            return Some(String::new());
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The JSON and the text of a 2xx answer. A body that is not JSON (metrics, an empty body) has no JSON.
fn answer_of(text: String) -> Probe {
    let json = serde_json::from_str::<Value>(&text).ok();
    Probe::Answer { json, text }
}
