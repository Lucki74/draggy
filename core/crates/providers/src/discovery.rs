//! Finds model servers on this computer: its own addresses only, GET only, no key ever sent, and never Draggy's own
//! ports, where its engine would pass for llama.cpp and its API server for an OpenAI-compatible one.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use tracing::info;
use url::Url;

use crate::adapters::openai;
use crate::catalog::{Catalog, CatalogEntry};
use crate::http::{ByteStream, HttpClient, HttpRequest, Method, TransportError};
use crate::js::truthy;
use crate::listening::{Listener, hosts_of, may_ask};

/// How long a usual port may take to list its models. A server can be reading a large model folder first.
const USUAL_LISTING_MS: u64 = 5_000;
/// The same for any other listening port, where most that stay silent do not speak HTTP.
const LISTING_MS: u64 = 2_000;
/// How long each question about a server's kind may take, once it has had its time to list.
const SIGNATURE_MS: u64 = 1_000;
/// The `code` of a `TransportError` when nothing accepted the connection.
pub const REFUSED: &str = "refused";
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
/// How many ports are asked at once. One that hangs costs its whole wait, so they must overlap.
const WORKERS: usize = 64;
/// The catalog entry a listing on a port the catalog does not know is named after.
const GENERIC: &str = "openai-compatible";
/// The type that takes any address. The local types take loopback only.
const CUSTOM: &str = "custom";

/// A server found on this computer. `guessed` means it only answered a model listing, or asked for a key there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    #[serde(rename = "type")]
    pub server_type: String,
    pub name: String,
    pub port: u16,
    pub base_url: String,
    pub guessed: bool,
    /// It refused a request for want of a key. The scan has none to send.
    pub needs_key: bool,
}

/// A port to ask and the addresses it answers at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub port: u16,
    pub hosts: Vec<IpAddr>,
    /// A port model servers are known to use, which gets a longer wait and is named when it stays silent.
    pub usual: bool,
}

/// What a scan learned: the servers, how many ports were open, and the usual ones that never answered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Scan {
    pub servers: Vec<Server>,
    pub open: usize,
    pub silent: Vec<u16>,
}

/// How far a scan has got: ports checked out of the total, and servers found so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub checked: usize,
    pub total: usize,
    pub found: usize,
}

/// What one request learned.
enum Probe {
    /// Nothing accepted the connection.
    Refused,
    /// The connection was accepted and the time ran out.
    Silent,
    /// The connection broke, or what came back was not HTTP.
    Broken,
    Answer(Answer),
}

/// An answer's status, whether it asks for a key, and the JSON and text of a 2xx one.
struct Answer {
    status: u16,
    asks_for_key: bool,
    json: Option<Value>,
    text: String,
}

/// What a port said when asked for its models.
enum Listing {
    /// It listed them under this prefix.
    Open(&'static str),
    /// It wants a key before it lists them under this prefix.
    Locked(&'static str),
    /// It answered, but with no list. `maybe_tls` when a TLS server would have reacted this way to plain HTTP.
    None {
        maybe_tls: bool,
    },
    Refused,
    Silent,
}

/// What asking one port at one address came to.
enum Found {
    Server(Server),
    Nothing,
    Silent,
    Closed,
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

/// The address of an entry's server on a given host and port: its own path, no trailing slash.
fn moved_to(base_url: &str, host: IpAddr, port: u16) -> Option<String> {
    let mut url = Url::parse(base_url).ok()?;
    url.set_ip_host(host).ok()?;
    url.set_port(Some(port)).ok()?;
    Some(url.as_str().trim_end_matches('/').to_owned())
}

/// A list Draggy could read models from: OpenAI's `data` with ids, or `models` with ids or names. An `object` other
/// than `list` is something else, and one odd entry among real models does not hide the rest.
fn is_model_list(json: Option<&Value>) -> bool {
    let Some(json) = json else {
        return false;
    };
    let kind = json.get("object").filter(|object| !object.is_null());
    if kind.is_some_and(|object| object != "list") {
        return false;
    }
    match json.get("data").filter(|data| !data.is_null()) {
        Some(data) => data.as_array().is_some_and(|items| {
            items.is_empty()
                || items
                    .iter()
                    .any(|item| item.get("id").is_some_and(Value::is_string))
        }),
        None => !openai::parse_models(json).is_empty(),
    }
}

/// Whether a refusal asks for an API key, as model servers do, and not for a password or an account.
fn asks_for_key(status: u16, scheme: Option<&str>, text: &str) -> bool {
    if status != 401 && status != 403 {
        return false;
    }
    if let Some(scheme) = scheme {
        return scheme
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("bearer");
    }
    let Ok(Value::Object(answer)) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let text = text.to_ascii_lowercase();
    answer.contains_key("error")
        || ["api key", "api_key", "api-key", "apikey", "authenticated"]
            .iter()
            .any(|words| text.contains(words))
}

/// The ports model servers usually use: every local server's own in the catalog, then the common ones.
fn usual_ports(catalog: &Catalog) -> Vec<u16> {
    let mut seen = HashSet::new();
    catalog
        .entries()
        .iter()
        .filter(|entry| entry.kind == "local")
        .filter_map(|entry| entry.discovery.as_ref().map(|discovery| discovery.port))
        .chain(COMMON_PORTS)
        .filter(|port| seen.insert(*port))
        .collect()
}

/// What a scan asks: the usual ports first, listed as listening or not, since a virtual machine's may be missing from
/// the table, then every other listening port. `own` ports are left out, and the dev port in development.
pub fn targets(
    catalog: &Catalog,
    listeners: &[Listener],
    own: &[u16],
    is_dev: bool,
) -> Vec<Target> {
    let is_own = |port: &u16| own.contains(port) || (is_dev && *port == DEV_PORT);
    let usual = usual_ports(catalog);
    let mut others: Vec<u16> = listeners
        .iter()
        .map(|listener| listener.port)
        .filter(|port| may_ask(*port) && !usual.contains(port))
        .collect();
    others.sort_unstable();
    others.dedup();
    let usual = usual.into_iter().map(|port| (port, true));
    let others = others.into_iter().map(|port| (port, false));
    usual
        .chain(others)
        .filter(|(port, _)| !is_own(port))
        .filter_map(|(port, usual)| {
            let mut hosts = hosts_of(listeners, port);
            if hosts.is_empty() && usual {
                hosts.push(IpAddr::V4(Ipv4Addr::LOCALHOST));
            }
            (!hosts.is_empty()).then_some(Target { port, hosts, usual })
        })
        .collect()
}

/// Asks this computer's ports through an HTTP client, with the short waits discovery uses.
pub struct Discovery<H: HttpClient> {
    http: H,
}

impl<H: HttpClient> Discovery<H> {
    pub fn new(http: H) -> Self {
        Self { http }
    }

    /// Asks every target, side by side, and keeps their order. `progress` hears after each port.
    pub fn scan(
        &self,
        catalog: &Catalog,
        targets: &[Target],
        progress: impl Fn(Progress) + Sync,
    ) -> Scan
    where
        H: Sync,
    {
        let total = targets.len();
        let next = AtomicUsize::new(0);
        let start = Progress {
            checked: 0,
            total,
            found: 0,
        };
        let answers: Vec<Option<Found>> = targets.iter().map(|_| None).collect();
        let results = Mutex::new((answers, start));
        thread::scope(|scope| {
            for _ in 0..WORKERS.min(total) {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(target) = targets.get(index) else {
                            break;
                        };
                        let found = self.identify(catalog, target);
                        // Reported under the lock, so the counts reach `progress` in order.
                        let mut guard = results.lock().unwrap_or_else(PoisonError::into_inner);
                        let (answers, state) = &mut *guard;
                        state.checked += 1;
                        state.found += usize::from(matches!(found, Found::Server(_)));
                        answers[index] = Some(found);
                        progress(*state);
                    }
                });
            }
        });
        let (answers, _) = results.into_inner().unwrap_or_else(PoisonError::into_inner);
        let mut scan = Scan::default();
        for (target, found) in targets.iter().zip(answers.into_iter().flatten()) {
            scan.open += usize::from(!matches!(found, Found::Closed));
            match found {
                Found::Server(server) => scan.servers.push(server),
                Found::Silent if target.usual => scan.silent.push(target.port),
                _ => {}
            }
        }
        let types: Vec<&str> = scan
            .servers
            .iter()
            .map(|server| server.server_type.as_str())
            .collect();
        info!(target: "providers.discovery", ports = total, open = scan.open, silent = ?scan.silent, found = types.len(), ?types, "scan done");
        scan
    }

    fn probe(&self, url: String, timeout_ms: u64) -> Probe {
        let request = HttpRequest {
            method: Method::Get,
            url,
            headers: Default::default(),
            body: None,
            timeout_ms: Some(timeout_ms),
            silence_ms: None,
        };
        let failed = |error: TransportError| match error.code.as_deref() {
            Some(REFUSED) => Probe::Refused,
            _ if error.is_silent() => Probe::Silent,
            _ => Probe::Broken,
        };
        let (head, mut body) = match self.http.open(&request) {
            Ok(answer) => answer,
            Err(error) => return failed(error),
        };
        // Any other answer's body says nothing the scan uses.
        if !head.ok() && !matches!(head.status, 401 | 403) {
            body.cancel();
            return Probe::Answer(Answer {
                status: head.status,
                asks_for_key: false,
                json: None,
                text: String::new(),
            });
        }
        let text = match read_capped(body.as_mut()) {
            Ok(text) => text,
            Err(error) => return failed(error),
        };
        if head.ok() {
            return Probe::Answer(Answer {
                status: head.status,
                asks_for_key: false,
                json: serde_json::from_str(&text).ok(),
                text,
            });
        }
        let scheme = head.headers.get("www-authenticate").map(String::as_str);
        Probe::Answer(Answer {
            status: head.status,
            asks_for_key: asks_for_key(head.status, scheme, &text),
            json: None,
            text: String::new(),
        })
    }

    /// Most servers list at `/v1/models`, a few at `/models`, and the address keeps that prefix.
    fn listing(&self, origin: &str, wait_ms: u64) -> Listing {
        let mut maybe_tls = false;
        for prefix in ["/v1", ""] {
            match self.probe(format!("{origin}{prefix}/models"), wait_ms) {
                Probe::Refused => return Listing::Refused,
                Probe::Silent => return Listing::Silent,
                Probe::Broken => maybe_tls = true,
                Probe::Answer(answer) if is_model_list(answer.json.as_ref()) => {
                    return Listing::Open(prefix);
                }
                Probe::Answer(answer) if answer.asks_for_key => return Listing::Locked(prefix),
                Probe::Answer(answer) => maybe_tls |= answer.status == 400,
            }
        }
        Listing::None { maybe_tls }
    }

    /// Asks one port at each of its addresses until one turns out to be a server.
    fn identify(&self, catalog: &Catalog, target: &Target) -> Found {
        let mut outcome = Found::Closed;
        for host in &target.hosts {
            match self.identify_at(catalog, target, *host) {
                Found::Server(server) => return Found::Server(server),
                Found::Closed => {}
                Found::Nothing if matches!(outcome, Found::Silent) => {}
                other => outcome = other,
            }
        }
        outcome
    }

    fn identify_at(&self, catalog: &Catalog, target: &Target, host: IpAddr) -> Found {
        let port = target.port;
        let wait_ms = if target.usual {
            USUAL_LISTING_MS
        } else {
            LISTING_MS
        };
        let origin = format!("http://{}:{port}", in_url(host));
        let listing = self.listing(&origin, wait_ms);
        if matches!(listing, Listing::Refused) {
            return Found::Closed;
        }
        let mut needs_key = matches!(listing, Listing::Locked(_));
        // The listing comes first, so a server that stalls on a question about its kind is still found by its models.
        if let Some(mut server) = self.named(catalog, port, host, &origin, &mut needs_key) {
            server.needs_key = needs_key;
            return Found::Server(server);
        }
        let guess = |origin: &str, prefix: &str, needs_key: bool| {
            guessed(catalog, port, host, format!("{origin}{prefix}"), needs_key)
                .map_or(Found::Nothing, Found::Server)
        };
        match listing {
            Listing::Open(prefix) | Listing::Locked(prefix) => guess(&origin, prefix, needs_key),
            Listing::None { maybe_tls: true } => {
                // Certificates are checked, as every later request does, and `localhost` is the name most of them carry.
                let named = is_loopback(host).then(|| "localhost".to_owned());
                for name in named.into_iter().chain([in_url(host)]) {
                    let origin = format!("https://{name}:{port}");
                    match self.listing(&origin, wait_ms) {
                        Listing::Open(prefix) => return guess(&origin, prefix, needs_key),
                        Listing::Locked(prefix) => return guess(&origin, prefix, true),
                        _ => {}
                    }
                }
                Found::Nothing
            }
            Listing::Silent => Found::Silent,
            Listing::None { .. } | Listing::Refused => Found::Nothing,
        }
    }

    /// The server a signature names. Only the catalog's own ports are asked for one: a catch-all server elsewhere passes
    /// loose signatures such as LM Studio's bare `data` array.
    fn named(
        &self,
        catalog: &Catalog,
        port: u16,
        host: IpAddr,
        origin: &str,
        needs_key: &mut bool,
    ) -> Option<Server> {
        let known = locals(catalog).any(|entry| {
            entry
                .discovery
                .as_ref()
                .is_some_and(|usual| usual.port == port)
        });
        if !known || !is_loopback(host) {
            return None;
        }
        for (server_type, path, check) in SIGNATURES {
            let answer = match self.probe(format!("{origin}{path}"), SIGNATURE_MS) {
                Probe::Refused | Probe::Silent => return None,
                Probe::Broken => continue,
                Probe::Answer(answer) => answer,
            };
            *needs_key |= answer.asks_for_key;
            if passes(check, answer.json.as_ref(), &answer.text) {
                let entry = locals(catalog).find(|entry| entry.id == server_type)?;
                return Some(Server {
                    server_type: entry.id.clone(),
                    name: entry.name.clone(),
                    port,
                    base_url: moved_to(&entry.base_url, host, port)?,
                    guessed: false,
                    needs_key: false,
                });
            }
        }
        None
    }
}

fn locals(catalog: &Catalog) -> impl Iterator<Item = &CatalogEntry> {
    catalog
        .entries()
        .iter()
        .filter(|entry| entry.kind == "local")
}

/// A server with only a listing to go on: named after the catalog's usual server on this port, else a generic one. At
/// an address the local types do not take, it is a custom provider under the generic name.
fn guessed(
    catalog: &Catalog,
    port: u16,
    host: IpAddr,
    base_url: String,
    needs_key: bool,
) -> Option<Server> {
    let generic = locals(catalog).find(|entry| entry.id == GENERIC)?;
    let usual = locals(catalog).find(|entry| {
        entry
            .discovery
            .as_ref()
            .is_some_and(|usual| usual.port == port && usual.probe == "/v1/models")
    });
    let (server_type, name) = if is_loopback(host) {
        let entry = usual.unwrap_or(generic);
        (entry.id.clone(), entry.name.clone())
    } else {
        (CUSTOM.to_owned(), generic.name.clone())
    };
    Some(Server {
        server_type,
        name,
        port,
        base_url,
        guessed: true,
        needs_key,
    })
}

/// The two loopback addresses a local provider may have.
fn is_loopback(host: IpAddr) -> bool {
    host == Ipv4Addr::LOCALHOST || host == Ipv6Addr::LOCALHOST
}

fn in_url(host: IpAddr) -> String {
    match host {
        IpAddr::V4(address) => address.to_string(),
        IpAddr::V6(address) => format!("[{address}]"),
    }
}

/// A body as text. One that would pass `MAX_BODY_BYTES` is aborted and read as empty, so the next question still runs.
fn read_capped(body: &mut dyn ByteStream) -> Result<String, TransportError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next_chunk()? {
        if bytes.len() + chunk.len() > MAX_BODY_BYTES {
            body.cancel();
            return Ok(String::new());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
