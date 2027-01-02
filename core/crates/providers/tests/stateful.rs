//! The stateful and timed behaviour of the providers crate, against fakes: the listing cache over time, the signed
//! catalog's fetch and stored copy, the timeouts each probe carries, and a catalog swap. Nothing here touches the
//! network or a disk; time is passed in as a number.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use draggy_providers::catalog::{Catalog, CatalogEntry};
use draggy_providers::discovery::{Discovery, Progress, REFUSED, Target, targets};
use draggy_providers::facts::{Learned, Lesson};
use draggy_providers::http::{
    ByteStream, HttpClient, HttpHead, HttpRequest, HttpResponse, Method, TransportError, read_text,
};
use draggy_providers::models::{ListError, ModelLister};
use draggy_providers::registry::{AddArgs, Keystore, KvStore, Patch, Registry, Unread};
use draggy_providers::remote_catalog::{
    InstanceUse, PUBLIC_KEY, Refresh, RemoteCatalog, STORE, URL_JSON, verified,
};
use draggy_providers::sse::{Delta, LineSplitter, SseWriter};
use draggy_providers::types::{ErrorKind, Usage};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};

/// A fake network: each URL answers with a fixed response, and every request is recorded.
#[derive(Clone, Default)]
struct FakeNet {
    answers: Rc<RefCell<HashMap<String, HttpResponse>>>,
    requests: Rc<RefCell<Vec<HttpRequest>>>,
    calls: Rc<Cell<u32>>,
}

impl FakeNet {
    fn answer(&self, url: &str, status: u16, body: &str) {
        self.answers.borrow_mut().insert(
            url.to_owned(),
            HttpResponse {
                status,
                headers: BTreeMap::new(),
                body: body.to_owned(),
            },
        );
    }

    fn answer_with_etag(&self, url: &str, status: u16, body: &str, etag: &str) {
        let headers = BTreeMap::from([("etag".to_owned(), etag.to_owned())]);
        self.answers.borrow_mut().insert(
            url.to_owned(),
            HttpResponse {
                status,
                headers,
                body: body.to_owned(),
            },
        );
    }
}

impl HttpClient for FakeNet {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.calls.set(self.calls.get() + 1);
        self.requests.borrow_mut().push(request.clone());
        self.answers
            .borrow()
            .get(&request.url)
            .cloned()
            .ok_or_else(|| TransportError {
                message: "fetch failed".to_owned(),
                cause_message: Some("ECONNREFUSED".to_owned()),
                code: None,
            })
    }
}

/// A key-value store the test can read back after the code under test has written to it.
#[derive(Clone, Default)]
struct Kv(Rc<RefCell<BTreeMap<String, String>>>);

impl KvStore for Kv {
    fn get(&self, key: &str) -> Result<Option<String>, Unread> {
        Ok(self.0.borrow().get(key).cloned())
    }
    fn set(&mut self, key: &str, value: &str) -> bool {
        self.0.borrow_mut().insert(key.to_owned(), value.to_owned());
        true
    }
}

#[derive(Clone, Default)]
struct Vault(Rc<RefCell<BTreeMap<String, String>>>);

impl Keystore for Vault {
    fn available(&self) -> bool {
        true
    }
    fn get(&self, owner: &str) -> Option<String> {
        self.0.borrow().get(owner).cloned()
    }
    fn set(&mut self, owner: &str, key: Option<&str>) -> bool {
        match key {
            Some(key) => self.0.borrow_mut().insert(owner.to_owned(), key.to_owned()),
            None => self.0.borrow_mut().remove(owner),
        };
        true
    }
    fn remove(&mut self, owner: &str) -> bool {
        self.0.borrow_mut().remove(owner);
        true
    }
}

fn openai_registry(vault: &Vault) -> Registry<Kv, Vault> {
    let mut registry = Registry::new(Kv::default(), vault.clone(), Catalog::bundled());
    registry
        .add(AddArgs {
            provider_type: "openai".to_owned(),
            ..AddArgs::default()
        })
        .expect("openai is in the catalog");
    registry
        .set_key("openai", "sk-test")
        .expect("a key is stored");
    registry
}

const OPENAI_MODELS: &str = "https://api.openai.com/v1/models";

fn openai_net(status: u16, body: &str) -> FakeNet {
    let net = FakeNet::default();
    net.answer(OPENAI_MODELS, status, body);
    net
}

#[test]
fn a_listing_is_kept_a_day_and_asked_again_on_refresh_or_after() {
    let net = openai_net(200, r#"{"data":[{"id":"gpt-5.5"}]}"#);
    let calls = net.calls.clone();
    let vault = Vault::default();
    let mut registry = openai_registry(&vault);
    let mut lister = ModelLister::new(net);
    let day = 24 * 60 * 60 * 1000;

    lister
        .list(&mut registry, "openai", false, 0)
        .expect("the listing answers");
    lister
        .list(&mut registry, "openai", false, 23 * 60 * 60 * 1000)
        .expect("the cache answers");
    assert_eq!(calls.get(), 1, "a day-old listing is served from the cache");
    lister
        .list(&mut registry, "openai", true, 23 * 60 * 60 * 1000)
        .expect("refresh asks again");
    assert_eq!(calls.get(), 2);
    lister
        .list(
            &mut registry,
            "openai",
            false,
            23 * 60 * 60 * 1000 + day + 1,
        )
        .expect("an old listing is asked again");
    assert_eq!(calls.get(), 3);
}

#[test]
fn a_refusal_is_kept_a_minute_so_the_menu_does_not_ask_every_time() {
    let net = openai_net(401, r#"{"error":{"message":"Incorrect API key provided"}}"#);
    let calls = net.calls.clone();
    let vault = Vault::default();
    let mut registry = openai_registry(&vault);
    let mut lister = ModelLister::new(net);

    let first = lister
        .list(&mut registry, "openai", false, 0)
        .expect_err("the refusal is named");
    assert!(matches!(&first, ListError::Failure(f) if f.kind == ErrorKind::InvalidKey));
    assert!(lister.list(&mut registry, "openai", false, 0).is_err());
    assert_eq!(calls.get(), 1, "the second look is answered from the cache");
    assert!(lister.list(&mut registry, "openai", false, 61_000).is_err());
    assert_eq!(calls.get(), 2, "after a minute the listing is asked again");
    assert!(lister.list(&mut registry, "openai", true, 61_000).is_err());
    assert_eq!(calls.get(), 3, "a refresh always asks");
}

fn openrouter_registry(kv: Kv) -> Registry<Kv, Vault> {
    let mut registry = Registry::new(kv, Vault::default(), Catalog::bundled());
    registry
        .add(AddArgs {
            provider_type: "openrouter".to_owned(),
            ..AddArgs::default()
        })
        .expect("openrouter is in the catalog");
    registry
}

fn routing_patch(rules: Value) -> Patch {
    serde_json::from_value(json!({ "routing": rules })).expect("a patch reads")
}

#[test]
fn hosts_are_listed_by_name_for_openrouter_alone() {
    let net = FakeNet::default();
    net.answer(
        "https://openrouter.ai/api/v1/providers",
        200,
        r#"{"data":[{"name":"Together","slug":"together"},{"name":"DeepInfra","slug":"deepinfra"},{"slug":"bad slug"},{"slug":"novita"}]}"#,
    );
    let lister = ModelLister::new(net);
    let hosts = lister
        .hosts(&openrouter_registry(Kv::default()), "openrouter", 0)
        .expect("the hosts answer");
    let slugs: Vec<&str> = hosts.iter().map(|host| host.slug.as_str()).collect();
    assert_eq!(slugs, ["deepinfra", "novita", "together"]);
    let openai = openai_registry(&Vault::default());
    assert!(lister.hosts(&openai, "openai", 0).is_err());
}

#[test]
fn routing_rules_are_kept_for_openrouter_and_refused_elsewhere() {
    let kv = Kv::default();
    let mut registry = openrouter_registry(kv.clone());
    let view = registry
        .update(
            "openrouter",
            routing_patch(json!({ "defaults": { "mode": "nitro" } })),
        )
        .expect("the rules are stored");
    assert!(view.routing.is_some());
    let bad = json!({ "defaults": { "maxPriceIn": -1 } });
    assert!(registry.update("openrouter", routing_patch(bad)).is_err());

    let reopened = Registry::new(kv, Vault::default(), Catalog::bundled());
    let stored = reopened
        .get("openrouter")
        .and_then(|instance| Some(instance.routing?.in_force()));
    let routed = stored.expect("the rules survive a restart").apply("a/b");
    assert_eq!(routed.model, "a/b:nitro");

    let mut openai = openai_registry(&Vault::default());
    let rules = json!({ "defaults": {} });
    assert!(openai.update("openai", routing_patch(rules)).is_err());
}

/// A registry whose OpenRouter account holds `rules` as another version stored them.
fn registry_holding(kv: &Kv, rules: &Value) -> Registry<Kv, Vault> {
    openrouter_registry(kv.clone());
    let mut stored = stored_providers(kv);
    assert!(stored["instances"][0].is_object());
    stored["instances"][0]["routing"] = rules.clone();
    kv.clone().set("providers", &stored.to_string());
    Registry::new(kv.clone(), Vault::default(), Catalog::bundled())
}

fn stored_providers(kv: &Kv) -> Value {
    let stored = kv.get("providers").expect("read");
    serde_json::from_str(&stored.expect("the provider is stored")).expect("it is JSON")
}

#[test]
fn rules_this_version_cannot_read_are_never_saved_over() {
    let kv = Kv::default();
    let rules = json!({ "defaults": { "mode": "from-the-future", "zdr": true }, "new": [1] });
    let mut registry = registry_holding(&kv, &rules);
    let view = registry.list().expect("read").remove(0);
    assert!(view.routing_unread && view.routing.is_none());

    let rename = json!({ "label": "Mine" });
    let view = registry
        .update(
            "openrouter",
            serde_json::from_value(rename).expect("a patch reads"),
        )
        .expect("the rest can still be changed");
    assert_eq!(view.label, "Mine");
    let neutral = json!({ "defaults": {} });
    assert!(
        registry
            .update("openrouter", routing_patch(neutral))
            .is_err()
    );
    assert_eq!(stored_providers(&kv)["instances"][0]["routing"], rules);
}

#[test]
fn rules_with_a_field_this_version_does_not_know_are_unread() {
    let kv = Kv::default();
    let rules = json!({ "rules": [{ "zdr": true }] });
    let mut registry = registry_holding(&kv, &rules);
    assert!(registry.list().expect("read").remove(0).routing_unread);
    let neutral = routing_patch(json!({ "defaults": {} }));
    assert!(registry.update("openrouter", neutral).is_err());
    assert_eq!(stored_providers(&kv)["instances"][0]["routing"], rules);
}

#[test]
fn privacy_choices_hold_in_rules_this_version_cannot_read() {
    let privacy = |rules: Value, model: &str| {
        registry_holding(&Kv::default(), &rules)
            .connection_for("openrouter")
            .expect("the provider is still there")
            .adapter()
            .routing
            .expect("rules are in force")
            .privacy(model)
    };
    let strict = json!({ "zdr": true, "data_collection": "deny" });
    let rules = json!({
        "defaults": { "mode": "from-the-future", "allowTraining": false },
        "models": { "a/b": { "zdr": "always" }, "c/d": { "zdr": false } }
    });
    let no_training = json!({ "data_collection": "deny" });
    assert_eq!(privacy(rules.clone(), "x/y"), Some(no_training));
    assert_eq!(privacy(rules.clone(), "a/b"), Some(json!({ "zdr": true })));
    assert_eq!(privacy(rules, "c/d"), None);
    assert_eq!(privacy(json!("another shape"), "x/y"), Some(strict.clone()));
    let no_defaults = json!({ "rules": [{ "zdr": true }] });
    assert_eq!(privacy(no_defaults, "x/y"), Some(strict.clone()));
    let models_as_list = json!({ "defaults": { "zdr": false }, "models": [{ "id": "a/b" }] });
    assert_eq!(privacy(models_as_list, "a/b"), Some(strict));
}

#[test]
fn every_listing_request_carries_the_fifteen_second_timeout() {
    let net = openai_net(200, r#"{"data":[]}"#);
    let seen = net.requests.clone();
    let mut registry = openai_registry(&Vault::default());
    ModelLister::new(net)
        .list(&mut registry, "openai", false, 0)
        .expect("the listing answers");
    let requests = seen.borrow();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].timeout_ms, Some(15_000));
    assert_eq!(
        requests[0].headers.get("Authorization").map(String::as_str),
        Some("Bearer sk-test")
    );
}

#[test]
fn a_model_taken_off_the_menu_counts_as_seen() {
    let vault = Vault::default();
    let mut registry = openai_registry(&vault);
    let id = registry.list().expect("read")[0].id.clone();
    let pins = |ids: &[&str]| Some(ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>());
    let ticked = Patch {
        pinned_models: pins(&["a", "new"]),
        seen_models: pins(&["a"]),
        ..Patch::default()
    };
    registry.update(&id, ticked).expect("ticked");
    let unticked = Patch {
        pinned_models: pins(&["a"]),
        ..Patch::default()
    };
    let view = registry.update(&id, unticked).expect("unticked");
    assert_eq!(view.seen_models, pins(&["a", "new"]));
}

#[test]
fn a_catalog_swap_changes_which_models_are_offered_as_new() {
    let vault = Vault::default();
    let mut registry = openai_registry(&vault);
    let before = registry.list().expect("read");
    assert!(before[0].new_models.is_empty());

    let mut catalog = Catalog::bundled();
    let entries: Vec<CatalogEntry> = catalog
        .entries()
        .iter()
        .map(|entry| {
            let mut entry = entry.clone();
            if entry.id == "openai" {
                entry.default_models.push("gpt-9".to_owned());
            }
            entry
        })
        .collect();
    catalog = Catalog::from_entries(entries);
    registry.set_catalog(catalog);
    let after = registry.list().expect("read");
    assert_eq!(after[0].new_models, vec!["gpt-9".to_owned()]);
    assert!(
        !after[0].pinned_models.contains(&"gpt-9".to_owned()),
        "a new model is never ticked for the user"
    );
}

/// Loopback for a scan, shared by its probing threads: the ports that list models at `/v1/models`, a delay on every
/// request, and a count of how many were open at once.
#[derive(Default)]
struct Loopback {
    listings: HashMap<u16, &'static str>,
    delay: Duration,
    requests: Mutex<Vec<HttpRequest>>,
    open: AtomicUsize,
    most_open: AtomicUsize,
}

impl HttpClient for &Loopback {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.requests.lock().unwrap().push(request.clone());
        let now = self.open.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_open.fetch_max(now, Ordering::SeqCst);
        thread::sleep(self.delay);
        self.open.fetch_sub(1, Ordering::SeqCst);
        let url = url::Url::parse(&request.url).unwrap();
        let refused = TransportError {
            message: "fetch failed".to_owned(),
            cause_message: None,
            code: Some(REFUSED.to_owned()),
        };
        let listing = self.listings.get(&url.port().unwrap()).ok_or(refused)?;
        let (status, body) = match url.path() {
            "/v1/models" => (200, (*listing).to_owned()),
            _ => (404, "not found".to_owned()),
        };
        Ok(HttpResponse {
            status,
            headers: BTreeMap::new(),
            body,
        })
    }
}

/// The usual ports of a scan that found nothing in the system's table.
fn usual(catalog: &Catalog) -> Vec<Target> {
    targets(catalog, &[], &[], false)
}

/// One usual port on 127.0.0.1.
fn port(port: u16) -> [Target; 1] {
    [Target {
        port,
        hosts: vec![std::net::Ipv4Addr::LOCALHOST.into()],
        usual: true,
    }]
}

#[test]
fn a_scan_sends_only_plain_gets_with_a_time_limit_and_no_headers() {
    let net = Loopback {
        listings: HashMap::from([(8000, "{}")]),
        ..Loopback::default()
    };
    let catalog = Catalog::bundled();
    let scan = Discovery::new(&net).scan(&catalog, &usual(&catalog), |_| {});
    assert!(scan.servers.is_empty());
    let requests = net.requests.lock().unwrap();
    assert!(requests.len() > 30);
    for request in requests.iter() {
        assert_eq!(request.method, Method::Get);
        assert!(request.url.starts_with("http://127.0.0.1:"));
        assert!(request.headers.is_empty() && request.body.is_none());
        assert!(request.timeout_ms.is_some_and(|limit| limit <= 5_000));
    }
}

#[test]
fn a_scan_reports_each_port_as_it_is_checked_and_what_it_found() {
    let listing = r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#;
    let net = Loopback {
        listings: HashMap::from([(3000, listing), (9090, listing)]),
        ..Loopback::default()
    };
    let catalog = Catalog::bundled();
    let scanned = usual(&catalog);
    let total = scanned.len();
    let seen = Mutex::new(Vec::new());
    let found = Discovery::new(&net)
        .scan(&catalog, &scanned, |progress| {
            seen.lock().unwrap().push(progress)
        })
        .servers;
    let seen = seen.into_inner().unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(
        seen.iter().map(|p| p.checked).collect::<Vec<_>>(),
        (1..=total).collect::<Vec<_>>(),
        "one report per port, counting up to the total"
    );
    assert!(seen.iter().all(|p| p.total == total));
    assert!(seen.windows(2).all(|pair| pair[0].found <= pair[1].found));
    assert_eq!(
        seen.last(),
        Some(&Progress {
            checked: total,
            total,
            found: 2
        })
    );
}

#[test]
fn a_scan_probes_ports_side_by_side() {
    let net = Loopback {
        delay: Duration::from_millis(20),
        ..Loopback::default()
    };
    let catalog = Catalog::bundled();
    Discovery::new(&net).scan(&catalog, &usual(&catalog), |_| {});
    assert!(
        net.most_open.load(Ordering::SeqCst) > 1,
        "ports are probed at the same time, not one after another"
    );
}

#[test]
fn draggys_own_ports_are_left_out_of_the_scan() {
    let scanned: Vec<u16> = targets(&Catalog::bundled(), &[], &[8080, 11500], true)
        .iter()
        .map(|target| target.port)
        .collect();
    assert!(!scanned.contains(&8080));
    assert!(!scanned.contains(&5173));
    assert!(scanned.contains(&11434));
}

/// Local servers that stream each body in 64 KiB chunks and count what is read. Any other URL gets a 404.
struct StreamingNet {
    routes: Vec<(&'static str, Arc<[u8]>)>,
    read: Arc<AtomicUsize>,
}

impl StreamingNet {
    fn new(routes: Vec<(&'static str, Vec<u8>)>) -> Self {
        Self {
            routes: routes
                .into_iter()
                .map(|(url, body)| (url, body.into()))
                .collect(),
            read: Arc::default(),
        }
    }
}

/// A model listing of exactly `size` bytes, padded with spaces that JSON allows after the value.
fn listing(size: usize) -> Vec<u8> {
    let item = r#"{"id":"m","object":"model"},"#;
    let items = item.repeat((size - 64) / item.len());
    let body = format!(
        r#"{{"object":"list","data":[{}]}}"#,
        items.trim_end_matches(',')
    );
    let mut body = body.into_bytes();
    body.resize(size, b' ');
    body
}

struct Chunks {
    body: Arc<[u8]>,
    at: usize,
    read: Arc<AtomicUsize>,
}

impl ByteStream for Chunks {
    fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        let end = (self.at + 64 * 1024).min(self.body.len());
        let chunk = self.body[self.at..end].to_vec();
        self.at = end;
        self.read.fetch_add(chunk.len(), Ordering::SeqCst);
        Ok((!chunk.is_empty()).then_some(chunk))
    }

    fn cancel(&mut self) {
        self.at = self.body.len();
    }
}

impl HttpClient for &StreamingNet {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let (head, mut body) = self.open(request)?;
        Ok(HttpResponse {
            status: head.status,
            headers: head.headers,
            body: read_text(body.as_mut())?,
        })
    }

    fn open(
        &self,
        request: &HttpRequest,
    ) -> Result<(HttpHead, Box<dyn ByteStream>), TransportError> {
        let route = self
            .routes
            .iter()
            .find(|(url, _)| request.url.ends_with(url));
        let head = HttpHead {
            status: if route.is_some() { 200 } else { 404 },
            headers: BTreeMap::new(),
        };
        let body = Chunks {
            body: route.map_or_else(|| Arc::from([]), |(_, body)| body.clone()),
            at: 0,
            read: self.read.clone(),
        };
        Ok((head, Box::new(body)))
    }
}

#[test]
fn a_probe_stops_reading_a_body_past_one_mebibyte() {
    let net = StreamingNet::new(vec![(":3000/v1/models", listing(4 * 1024 * 1024))]);
    let found = Discovery::new(&net)
        .scan(&Catalog::bundled(), &port(3000), |_| {})
        .servers;
    assert!(found.is_empty(), "a cut-off listing is not a server");
    assert!(net.read.load(Ordering::SeqCst) <= 1024 * 1024 + 64 * 1024);
}

#[test]
fn a_probe_reads_a_listing_of_one_mebibyte_but_not_one_byte_more() {
    let net = StreamingNet::new(vec![(":3000/v1/models", listing(1024 * 1024))]);
    let found = Discovery::new(&net)
        .scan(&Catalog::bundled(), &port(3000), |_| {})
        .servers;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].base_url, "http://127.0.0.1:3000/v1");

    let net = StreamingNet::new(vec![(":3000/v1/models", listing(1024 * 1024 + 1))]);
    let found = Discovery::new(&net)
        .scan(&Catalog::bundled(), &port(3000), |_| {})
        .servers;
    assert!(found.is_empty());
}

#[test]
fn a_huge_metrics_page_does_not_hide_vllm_on_port_8000() {
    let net = StreamingNet::new(vec![
        (":8000/metrics", vec![b'#'; 2 * 1024 * 1024]),
        (":8000/version", br#"{"version":"0.11.0"}"#.to_vec()),
    ]);
    let found = Discovery::new(&net)
        .scan(&Catalog::bundled(), &port(8000), |_| {})
        .servers;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].server_type, "vllm");
    assert!(net.read.load(Ordering::SeqCst) <= 1024 * 1024 + 64 * 1024 + 64);
}

/// The Ed25519 pair the signed-catalog cases sign with, from a fixed seed so every run is the same.
fn signing_key() -> (Ed25519KeyPair, String) {
    let seed = [7u8; 32];
    let pair = Ed25519KeyPair::from_seed_unchecked(&seed).expect("a 32-byte seed makes a key");
    let mut der = vec![
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    der.extend_from_slice(pair.public_key().as_ref());
    let pem = format!(
        "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n",
        STANDARD.encode(der)
    );
    (pair, pem)
}

fn signed(pair: &Ed25519KeyPair, body: &str) -> String {
    STANDARD.encode(pair.sign(body.as_bytes()).as_ref())
}

fn signed_file(provider: Value) -> String {
    json!({ "version": 1, "providers": [provider] }).to_string()
}

fn newcloud() -> Value {
    json!({
        "id": "newcloud",
        "name": "New Cloud",
        "kind": "cloud",
        "protocol": "openai",
        "baseUrl": "https://api.newcloud.example/v1",
        "keyUrl": "https://newcloud.example/keys",
        "auth": "bearer",
        "defaultModels": ["nc-1"],
    })
}

fn cloud_enabled() -> Vec<InstanceUse> {
    vec![InstanceUse {
        provider_type: "openai".to_owned(),
        kind: "cloud".to_owned(),
        enabled: true,
    }]
}

#[test]
fn a_signed_file_is_fetched_once_a_day_and_then_asked_with_its_etag() {
    let (pair, pem) = signing_key();
    let body = signed_file(newcloud());
    let net = FakeNet::default();
    net.answer_with_etag(URL_JSON, 200, &body, "\"v1\"");
    net.answer(&format!("{URL_JSON}.sig"), 200, &signed(&pair, &body));
    let kv = Kv::default();
    let mut remote = RemoteCatalog::new(kv.clone(), net.clone(), pem.clone());

    let Refresh::Updated(catalog) = remote.refresh(1_000_000_000_000, &cloud_enabled()) else {
        panic!("a signed file is accepted");
    };
    assert!(
        catalog
            .find("newcloud")
            .is_some_and(|entry| entry.remote == Some(true))
    );
    assert_eq!(
        remote.refresh(1_000_000_000_000 + 1000, &cloud_enabled()),
        Refresh::Fresh
    );

    net.answers.borrow_mut().insert(
        URL_JSON.to_owned(),
        HttpResponse {
            status: 304,
            headers: BTreeMap::new(),
            body: String::new(),
        },
    );
    let later = 1_000_000_000_000 + 24 * 60 * 60 * 1000;
    assert_eq!(remote.refresh(later, &cloud_enabled()), Refresh::Unchanged);
    let last = net
        .requests
        .borrow()
        .last()
        .cloned()
        .expect("the refresh asked");
    assert_eq!(
        last.headers.get("If-None-Match").map(String::as_str),
        Some("\"v1\"")
    );
    assert!(verified(&body, &signed(&pair, &body), &pem));
}

#[test]
fn a_provider_the_list_drops_stays_over_restarts_and_may_come_back() {
    let (pair, pem) = signing_key();
    let kv = Kv::default();
    let net = FakeNet::default();
    let serve = |provider: Value| {
        let body = signed_file(provider);
        net.answer(URL_JSON, 200, &body);
        net.answer(&format!("{URL_JSON}.sig"), 200, &signed(&pair, &body));
    };
    let day = |count: u64| 1_000_000_000_000 + count * 24 * 60 * 60 * 1000;
    let mut in_use = cloud_enabled();
    in_use.push(InstanceUse {
        provider_type: "newcloud".to_owned(),
        kind: "cloud".to_owned(),
        enabled: true,
    });
    // Every step is a start of its own: only what is stored carries over.
    let start = || RemoteCatalog::new(kv.clone(), net.clone(), pem.clone());
    let address = |catalog: Option<Catalog>| Some(catalog?.find("newcloud")?.base_url.clone());
    let own = newcloud()["baseUrl"].as_str().map(str::to_owned);
    let mut other = newcloud();
    other["id"] = json!("othercloud");

    serve(newcloud());
    let added = start().refresh(day(0), &cloud_enabled());
    assert!(matches!(added, Refresh::Updated(_)));
    for (count, models) in [(1, "first"), (2, "second")] {
        other["defaultModels"] = json!([models]);
        serve(other.clone());
        let dropped = start().refresh(day(count), &in_use);
        assert!(matches!(dropped, Refresh::Updated(_)), "{dropped:?}");
        assert_eq!(address(start().load(&in_use)), own, "after file {count}");
    }

    let mut moved = newcloud();
    moved["baseUrl"] = json!("https://api.elsewhere.example/v1");
    serve(moved);
    assert_eq!(
        start().refresh(day(3), &in_use),
        Refresh::Failed("newcloud is in use and changes its address".to_owned())
    );

    let stored = kv.get(STORE).expect("read").expect("stored");
    kv.clone()
        .set(STORE, &stored.replace("api.newcloud", "api.evil"));
    assert_eq!(address(start().load(&in_use)), None, "an edit on disk");
    other["defaultModels"] = json!(["third"]);
    serve(other);
    let Refresh::Updated(catalog) = start().refresh(day(4), &in_use) else {
        panic!("the new list is accepted");
    };
    assert_eq!(address(Some(catalog)), None, "an edit on disk, refreshed");
    kv.clone().set(STORE, &stored);

    serve(newcloud());
    let back = start().refresh(day(4), &in_use);
    assert!(matches!(back, Refresh::Updated(_)), "{back:?}");
    assert_eq!(address(start().load(&in_use)), own);
    let stored: Value =
        serde_json::from_str(&kv.get(STORE).expect("read").expect("stored")).expect("JSON");
    assert_eq!(stored["earlier"], json!([]), "nothing is kept without need");
}

#[test]
fn a_tampered_file_is_refused_and_the_bundled_catalog_stays() {
    let (pair, pem) = signing_key();
    let good = signed_file(newcloud());
    let tampered = good.replace("api.newcloud", "api.evil");
    let net = FakeNet::default();
    net.answer(URL_JSON, 200, &tampered);
    net.answer(&format!("{URL_JSON}.sig"), 200, &signed(&pair, &good));
    let kv = Kv::default();
    let mut remote = RemoteCatalog::new(kv.clone(), net, pem);

    assert_eq!(
        remote.refresh(0, &cloud_enabled()),
        Refresh::Failed("bad signature".to_owned())
    );
    assert!(
        kv.get(STORE)
            .expect("read")
            .is_some_and(|text| !text.contains("body")),
        "the failed copy is not stored"
    );
    assert!(remote.load(&cloud_enabled()).is_none());
}

#[test]
fn a_failed_attempt_waits_a_day_as_well() {
    let net = FakeNet::default();
    net.answer(URL_JSON, 500, "");
    let seen = net.requests.clone();
    let mut remote = RemoteCatalog::new(Kv::default(), net, PUBLIC_KEY);
    let now = 1_000_000_000_000;
    assert!(matches!(
        remote.refresh(now, &cloud_enabled()),
        Refresh::Failed(_)
    ));
    assert_eq!(remote.refresh(now + 1000, &cloud_enabled()), Refresh::Fresh);
    assert_eq!(
        seen.borrow().len(),
        1,
        "the second look inside the day is not a fetch"
    );
}

#[test]
fn nothing_is_fetched_while_no_cloud_provider_is_on() {
    let net = FakeNet::default();
    let calls = net.calls.clone();
    let mut remote = RemoteCatalog::new(Kv::default(), net, PUBLIC_KEY);
    let off = vec![InstanceUse {
        provider_type: "openai".to_owned(),
        kind: "cloud".to_owned(),
        enabled: false,
    }];
    assert_eq!(remote.refresh(0, &off), Refresh::Skipped);
    assert_eq!(calls.get(), 0);
}

#[test]
fn a_stored_copy_is_checked_again_at_start_so_an_edit_on_disk_is_not_trusted() {
    let (pair, pem) = signing_key();
    let body = signed_file(newcloud());
    let net = FakeNet::default();
    net.answer(URL_JSON, 200, &body);
    net.answer(&format!("{URL_JSON}.sig"), 200, &signed(&pair, &body));
    let kv = Kv::default();
    let mut remote = RemoteCatalog::new(kv.clone(), net, pem.clone());
    assert!(matches!(
        remote.refresh(0, &cloud_enabled()),
        Refresh::Updated(_)
    ));

    let fresh = RemoteCatalog::new(kv.clone(), FakeNet::default(), pem.clone());
    assert!(
        fresh
            .load(&cloud_enabled())
            .and_then(|c| c.find("newcloud").cloned())
            .is_some()
    );

    let mut saved: Value =
        serde_json::from_str(&kv.get(STORE).expect("read").expect("the copy is stored"))
            .expect("the stored copy is JSON");
    saved["body"] = json!(
        saved["body"]
            .as_str()
            .unwrap_or_default()
            .replace("api.newcloud", "api.evil")
    );
    let mut edited = kv.clone();
    edited.set(STORE, &saved.to_string());
    assert!(
        RemoteCatalog::new(kv, FakeNet::default(), pem)
            .load(&cloud_enabled())
            .is_none()
    );
}

#[test]
fn a_line_that_arrives_in_pieces_waits_for_its_newline() {
    let mut splitter = LineSplitter::default();
    assert!(splitter.push(b"data: {\"a\"").is_empty());
    assert_eq!(
        splitter.push(b":1}\r\n\ndata: two\n"),
        vec![
            "data: {\"a\":1}\r".to_owned(),
            String::new(),
            "data: two".to_owned()
        ]
    );
    assert_eq!(splitter.push(b"tail"), Vec::<String>::new());
    assert_eq!(splitter.take_rest(), "tail");
}

#[test]
fn a_multi_byte_character_split_across_reads_is_read_whole() {
    let euro = "€".as_bytes();
    let mut splitter = LineSplitter::default();
    assert!(splitter.push(&euro[..1]).is_empty());
    assert_eq!(splitter.push(&euro[1..]).len(), 0);
    assert_eq!(splitter.push(b"\n"), vec!["€".to_owned()]);
}

/// Splits all the bytes at once, the answer any way of cutting them must give.
fn lines_of(bytes: &[u8]) -> (Vec<String>, String) {
    let mut lines: Vec<String> = bytes
        .split(|byte| *byte == b'\n')
        .map(|line| String::from_utf8_lossy(line).into_owned())
        .collect();
    let rest = lines.pop().unwrap_or_default();
    (lines, rest)
}

/// Pushes the pieces one by one and checks that each line comes out with the piece that ends it.
fn assert_pieces_split_whole(pieces: &[&[u8]]) {
    let mut splitter = LineSplitter::default();
    let mut received = Vec::new();
    let mut lines = Vec::new();
    for piece in pieces {
        received.extend_from_slice(piece);
        lines.extend(splitter.push(piece));
        assert_eq!(lines, lines_of(&received).0, "pieces: {pieces:?}");
    }
    let rest = lines_of(&received).1;
    assert_eq!(splitter.take_rest(), rest, "pieces: {pieces:?}");
    assert_eq!(splitter.take_rest(), "");
}

#[test]
fn every_cut_of_a_stream_gives_the_same_lines() {
    let stream = "data: €\r\n\r\ndata: a\rb\n\n\n😀\r".as_bytes();
    let single_bytes: Vec<&[u8]> = stream.chunks(1).collect();
    assert_pieces_split_whole(&single_bytes);
    for first in 0..=stream.len() {
        for second in first..=stream.len() {
            assert_pieces_split_whole(&[
                &stream[..first],
                &stream[first..second],
                &stream[second..],
            ]);
        }
    }
}

#[test]
fn random_streams_cut_at_random_give_the_same_lines() {
    let parts: [&[u8]; 9] = [
        b"\n",
        b"\r\n",
        b"\r",
        b"\n\n",
        b"data: {\"a\":1}",
        "é€😀".as_bytes(),
        b"\xff\xe2\x82",
        b"data: [DONE]",
        b"a longer run of text with no line end in it",
    ];
    let mut seed = 0x2545_f491_u32;
    let mut random = move |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % limit
    };
    for _ in 0..2_000 {
        let mut stream = Vec::new();
        for _ in 0..random(24) {
            stream.extend_from_slice(parts[random(parts.len())]);
        }
        let longest = 1 + random(40);
        let mut pieces: Vec<&[u8]> = Vec::new();
        let mut unread = stream.as_slice();
        while !unread.is_empty() {
            let (piece, later) = unread.split_at(random(longest + 1).min(unread.len()));
            pieces.push(piece);
            unread = later;
        }
        assert_pieces_split_whole(&pieces);
    }
}

#[test]
fn a_splitter_that_was_reset_or_emptied_starts_over() {
    let mut splitter = LineSplitter::default();
    assert!(splitter.push(b"a long partial line").is_empty());
    splitter.reset();
    assert_eq!(splitter.push(b"b\nc"), vec!["b".to_owned()]);
    assert_eq!(splitter.take_rest(), "c");
    assert_eq!(splitter.push(b"\nd\n"), vec![String::new(), "d".to_owned()]);
}

#[test]
fn a_frame_is_a_data_line_and_a_blank_line() {
    let mut clock = 0u64;
    let mut writer = SseWriter::new(move || {
        clock += 1;
        clock
    });
    writer.delta(Delta {
        content: Some("Hi".to_owned()),
        ..Delta::default()
    });
    writer.done();
    let frames = writer.take_frames();
    assert_eq!(frames.len(), 2);
    assert!(frames[0].starts_with("data: {") && frames[0].ends_with("}\n\n"));
    assert_eq!(frames[1], "data: [DONE]\n\n");
    assert!(writer.is_closed());
}

#[test]
fn an_answer_is_timed_from_the_first_token_to_the_last() {
    let mut clock = 100u64;
    let mut writer = SseWriter::new(move || {
        clock += 10;
        clock
    });
    writer.delta(Delta {
        content: Some("a".to_owned()),
        ..Delta::default()
    });
    writer.finish(
        None,
        Usage {
            prompt_tokens: 3,
            output_tokens: 4,
            ..Usage::default()
        },
    );
    let frame = writer.take_frames().pop().expect("the finish frame");
    let payload: Value = serde_json::from_str(frame.trim_start_matches("data: ").trim_end())
        .expect("the frame is JSON");
    assert_eq!(payload["timings"]["prompt_ms"], json!(10));
    assert_eq!(payload["timings"]["predicted_ms"], json!(10));
    assert_eq!(payload["usage"]["total_tokens"], json!(7));
}

#[test]
fn a_key_is_never_in_the_listed_view_of_the_registry() {
    let vault = Vault::default();
    let registry = openai_registry(&vault);
    let text = serde_json::to_string(&registry.list().expect("read")).expect("the view is JSON");
    assert!(!text.contains("sk-test"));
    assert!(text.contains("\"keyHint\":\"test\""));
}

#[test]
fn the_registry_fails_without_a_key_when_a_keyed_provider_is_switched_on() {
    let mut registry = Registry::new(Kv::default(), Vault::default(), Catalog::bundled());
    registry
        .add(AddArgs {
            provider_type: "openai".to_owned(),
            ..AddArgs::default()
        })
        .expect("openai is in the catalog");
    let refused = registry.update(
        "openai",
        draggy_providers::registry::Patch {
            enabled: Some(true),
            ..Default::default()
        },
    );
    assert_eq!(
        refused.map_err(|e| e.0).expect_err("a key is needed"),
        "Add a key first."
    );
}

#[test]
fn a_provider_name_is_trimmed_and_a_blank_one_falls_back_to_the_catalog_name() {
    let mut registry = Registry::new(Kv::default(), Vault::default(), Catalog::bundled());
    let add = |label: &str| AddArgs {
        provider_type: "custom".to_owned(),
        label: Some(label.to_owned()),
        base_url: Some("http://192.168.1.5:18080/v1".to_owned()),
        ..AddArgs::default()
    };
    let named = registry.add(add("  Desk box  ")).expect("a custom server");
    assert_eq!(named.label, "Desk box");
    let blank = registry.add(add("   ")).expect("a custom server");
    assert_eq!(blank.label, "Custom (OpenAI-compatible)");

    let rename = |label: &str| draggy_providers::registry::Patch {
        label: Some(label.to_owned()),
        ..Default::default()
    };
    let renamed = registry
        .update(&named.id, rename("\tLab server \n"))
        .expect("a rename");
    assert_eq!(renamed.label, "Lab server");
    let cleared = registry.update(&named.id, rename("  ")).expect("a rename");
    assert_eq!(cleared.label, "Custom (OpenAI-compatible)");
}

#[test]
fn a_bundled_entry_is_checked_on_the_same_bar_as_a_remote_one() {
    for entry in Catalog::bundled().entries() {
        let value = serde_json::to_value(entry).expect("an entry is JSON");
        assert_eq!(
            draggy_providers::catalog::problem_with(&value),
            None,
            "{}",
            entry.id
        );
    }
}

#[test]
fn a_stored_record_this_build_cannot_read_survives_other_changes() {
    let store = Kv::default();
    store.0.borrow_mut().insert(
        "providers".to_owned(),
        r#"{"instances":[{"id":"future-thing","somethingNew":true}]}"#.to_owned(),
    );
    let mut registry = Registry::new(store.clone(), Vault::default(), Catalog::bundled());
    registry
        .add(AddArgs {
            provider_type: "openai".to_owned(),
            ..AddArgs::default()
        })
        .expect("openai is in the catalog");

    let after = store.0.borrow().get("providers").cloned().expect("stored");
    assert!(after.contains("future-thing"), "{after}");
    assert!(after.contains("openai"), "{after}");
}

const LISTED: &str = r#"{"data":[{"id":"a","context_length":10},{"id":"b"}]}"#;
const A_CHANGED: &str = r#"{"data":[{"id":"a","context_length":20},{"id":"b"}]}"#;
const OPENAI: &str = "https://api.openai.com/v1";

/// A registry where both listed models have been seen thinking, and the net that lists them.
fn both_think() -> (Registry<Kv, Vault>, FakeNet) {
    let mut registry = openai_registry(&Vault::default());
    let learned = ["a", "b"].map(|model| Learned {
        base_url: OPENAI.to_owned(),
        model: model.to_owned(),
        lesson: Lesson::Thinks,
    });
    registry.learn(learned.to_vec(), 0);
    (registry, openai_net(200, LISTED))
}

fn lister_on(net: &FakeNet) -> ModelLister<FakeNet> {
    ModelLister::new(FakeNet {
        answers: Rc::clone(&net.answers),
        ..FakeNet::default()
    })
}

#[test]
fn a_changed_listing_entry_forgets_what_the_model_taught() {
    let (mut registry, net) = both_think();
    let mut lister = lister_on(&net);
    for _ in 0..2 {
        lister
            .list(&mut registry, "openai", true, 0)
            .expect("the listing answers");
        assert!(registry.facts_of(OPENAI, "a").thinks);
    }
    net.answer(OPENAI_MODELS, 200, A_CHANGED);
    lister
        .list(&mut registry, "openai", true, 0)
        .expect("the listing answers");
    assert!(!registry.facts_of(OPENAI, "a").thinks);
    assert!(registry.facts_of(OPENAI, "b").thinks);
}

#[test]
fn a_changed_entry_is_noticed_after_a_failed_listing_and_after_a_restart() {
    for restarted in [false, true] {
        let (mut registry, net) = both_think();
        let mut lister = lister_on(&net);
        lister
            .list(&mut registry, "openai", true, 0)
            .expect("the listing answers");
        net.answer(OPENAI_MODELS, 503, "{}");
        assert!(lister.list(&mut registry, "openai", true, 0).is_err());
        assert!(registry.facts_of(OPENAI, "a").thinks);
        net.answer(OPENAI_MODELS, 200, A_CHANGED);
        if restarted {
            lister = lister_on(&net);
        }
        lister
            .list(&mut registry, "openai", true, 0)
            .expect("the listing answers");
        assert!(!registry.facts_of(OPENAI, "a").thinks, "{restarted}");
        assert!(registry.facts_of(OPENAI, "b").thinks, "{restarted}");
    }
}

#[test]
fn a_model_that_thinks_only_without_tools_says_so_for_the_gauge() {
    let (mut registry, net) = both_think();
    let lesson = Learned {
        base_url: OPENAI.to_owned(),
        model: "a".to_owned(),
        lesson: Lesson::ToolsStopThinking,
    };
    registry.learn(vec![lesson], 0);
    let models = lister_on(&net)
        .list(&mut registry, "openai", true, 0)
        .expect("the listing answers");
    let says_so: Vec<bool> = models.iter().map(|m| m.tools_stop_auto).collect();
    assert_eq!(says_so, [true, false]);
}

/// A keystore that cannot remove a key this many times. `usize::MAX` never can.
struct Stuck {
    vault: Vault,
    refusals: Rc<Cell<usize>>,
}

impl Keystore for Stuck {
    fn available(&self) -> bool {
        true
    }
    fn get(&self, owner: &str) -> Option<String> {
        self.vault.get(owner)
    }
    fn set(&mut self, owner: &str, key: Option<&str>) -> bool {
        self.vault.set(owner, key)
    }
    fn remove(&mut self, owner: &str) -> bool {
        match self.refusals.get() {
            0 => self.vault.remove(owner),
            left => {
                self.refusals
                    .set(left.saturating_sub(usize::from(left != usize::MAX)));
                false
            }
        }
    }
}

/// OpenAI with two keys, in a keystore that starts to refuse removals now.
fn stuck_registry(refusals: usize) -> (Registry<Kv, Stuck>, Vault) {
    let vault = Vault::default();
    let stuck = Stuck {
        vault: vault.clone(),
        refusals: Rc::new(Cell::new(refusals)),
    };
    let mut registry = Registry::new(Kv::default(), stuck, Catalog::bundled());
    let add = AddArgs {
        provider_type: "openai".to_owned(),
        ..AddArgs::default()
    };
    registry.add(add).expect("openai is in the catalog");
    for key in ["sk-first", "sk-second"] {
        registry
            .add_key("openai", "", key)
            .expect("a key is stored");
    }
    (registry, vault)
}

const STILL_STORED: &str = "Draggy could not remove the saved key. Try again.";

#[test]
fn a_provider_whose_keys_cannot_be_removed_stays_listed_with_them() {
    let (mut registry, vault) = stuck_registry(usize::MAX);
    let before = registry.list().expect("read");

    for _ in 0..2 {
        let refused = registry.remove("openai", |_| false).expect_err("refused");
        assert_eq!(refused.0, STILL_STORED);
        let refused = registry.remove_key("openai", "k2").expect_err("refused");
        assert_eq!(refused.0, STILL_STORED);
        let refused = registry.set_key("openai", "").expect_err("refused");
        assert_eq!(refused.0, STILL_STORED);
    }

    assert_eq!(registry.list().expect("read"), before);
    assert_eq!(vault.0.borrow().len(), 2);
}

#[test]
fn a_removal_that_failed_once_works_when_it_is_asked_again() {
    let (mut registry, vault) = stuck_registry(1);
    assert!(registry.remove("openai", |_| false).is_err());

    registry.remove("openai", |_| false).expect("removed");

    assert!(registry.list().expect("read").is_empty());
    assert!(vault.0.borrow().is_empty());
}

#[test]
fn a_provider_can_go_without_its_keys_when_the_person_says_so() {
    let (mut registry, vault) = stuck_registry(usize::MAX);
    let left = RefCell::new(Vec::new());

    // Not even then when the keys could not be noted.
    assert!(registry.remove("openai", |_| false).is_err());
    let leave = |owner: &str| {
        left.borrow_mut().push(owner.to_owned());
        true
    };
    registry.remove("openai", leave).expect("removed");

    assert!(registry.list().expect("read").is_empty());
    let mut kept: Vec<String> = vault.0.borrow().keys().cloned().collect();
    kept.sort();
    let mut left = left.into_inner();
    left.sort();
    assert_eq!(left, kept);
}

#[test]
fn a_provider_that_takes_no_key_is_removed_while_the_keystore_is_closed() {
    let (mut registry, _vault) = stuck_registry(usize::MAX);
    for provider_type in ["ollama", "chatgpt", "custom"] {
        let add = AddArgs {
            provider_type: provider_type.to_owned(),
            base_url: (provider_type == "custom").then(|| "http://localhost:9000/v1".to_owned()),
            ..AddArgs::default()
        };
        registry.add(add).expect("added");
    }

    for id in ["ollama", "chatgpt"] {
        assert!(!registry.may_have_key(id));
        registry.remove(id, |_| false).expect("removed");
    }
    // A key is a choice for this one, so nobody can say that it has none.
    assert!(registry.may_have_key("custom"));
    assert!(registry.remove("custom", |_| false).is_err());
}
