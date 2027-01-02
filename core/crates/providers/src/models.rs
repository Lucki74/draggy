//! The models each provider instance offers, and what each can do: the listing's own facts first, then the catalog's
//! patterns, then the user's override, which always wins. Listings are kept for a day, and a refusal for a minute.

use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

use serde::Serialize;
use serde_json::Value;
use tracing::{debug, info, warn};

use crate::adapters::common::{Connection, ListedModel, effort_named};
use crate::adapters::{anthropic, gemini, ollama, openai};
use crate::autopin::{PinPlan, is_noise, plan_pins};
use crate::catalog::{CatalogEntry, capabilities_for, tools_stop_thinking};
use crate::errors::{from_network, from_response_text};
use crate::facts::{FactBook, ModelFacts};
use crate::http::{HttpClient, HttpRequest, HttpResponse, Method, TransportError};
use crate::js::{count_or_none, truthy};
use crate::registry::{InstanceConnection, Keystore, KvStore, ModelOverride, Patch, Registry};
use crate::routing::{self, Host};
use crate::types::{ErrorKind, ProviderError};

pub const FLAGS: [&str; 3] = ["tools", "vision", "thinking"];
const DAY_MS: u64 = 86_400_000;
const FAILURE_MS: u64 = 60_000;
const TIMEOUT_MS: u64 = 15_000;
/// Ollama is asked about this many models at most; the rest stay unknown.
const MAX_SHOWN: usize = 50;

/// A listing that failed: a provider's failure, or a plain message for anything else.
#[derive(Debug, Clone, PartialEq)]
pub enum ListError {
    Failure(ProviderError),
    Other(String),
}

impl std::fmt::Display for ListError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ListError::Failure(failure) => write!(f, "{failure}"),
            ListError::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ListError {}

/// A model as the renderer sees it: its reference, window, capabilities and whether a pin ticks it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub name: Option<String>,
    pub context_length: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub capabilities: Vec<String>,
    /// The flags nobody has stated: neither a listing, nor the catalog, nor the model's own answers, nor the user.
    pub unknown: Vec<String>,
    /// The effort levels the model takes, where they are known.
    pub efforts: Option<Vec<String>>,
    /// The level the endpoint runs at when none is asked for, where its listing names it. For display, never sent.
    pub default_effort: Option<String>,
    /// With tools it answers without thinking unless a level is picked, since its endpoint was seen to refuse the two
    /// together.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tools_stop_auto: bool,
    /// It was seen thinking without being asked to, so on Auto it thinks.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub thinks_unasked: bool,
    /// When its server last refused tools and answered without them, in the last day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools_refused_at: Option<u64>,
    pub cloud: bool,
    pub pinned: bool,
    /// Left unticked by a first look: not a chat model, or a dated snapshot of another listed id.
    pub noise: bool,
    /// The provider takes tools from it only with thinking off, so a turn with tools does not think.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tools_stop_thinking: bool,
    #[serde(rename = "override")]
    pub override_flags: Option<ModelOverride>,
    /// With thinking off, a limit of a few tokens still holds an answer: nothing is thought first and paid for.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub answers_at_once: bool,
}

/// Answers for an account's models, from its own runtime, which the app wires up.
pub trait AccountRuntime: Send {
    fn models(&self, instance_id: &str) -> Result<Vec<ListedModel>, ListError>;
}

/// Where the connection for an instance comes from: the registry, in the app.
pub trait ConnectionSource {
    fn connection_for(&self, instance_id: &str) -> Option<InstanceConnection>;
    /// What every model's own answers have taught.
    fn fact_book(&self) -> FactBook;
    /// Takes a listing's fingerprints by model id, and forgets the facts of each model whose entry has changed.
    fn note_listing(&mut self, base_url: &str, prints: BTreeMap<String, String>);
}

#[derive(Debug, Clone)]
struct Cached {
    stamp: String,
    at: u64,
    listed: Option<Vec<ListedModel>>,
    error: Option<ListError>,
}

/// Lists models per instance over an HTTP client, with the account runtimes it was given. `now` is passed in.
pub struct ModelLister<H: HttpClient> {
    http: H,
    accounts: BTreeMap<String, Box<dyn AccountRuntime>>,
    cache: HashMap<String, Cached>,
}

impl<H: HttpClient> ModelLister<H> {
    pub fn new(http: H) -> Self {
        Self {
            http,
            accounts: BTreeMap::new(),
            cache: HashMap::new(),
        }
    }

    /// Gives an account protocol its runtime.
    pub fn with_account(mut self, protocol: &str, runtime: Box<dyn AccountRuntime>) -> Self {
        self.accounts.insert(protocol.to_owned(), runtime);
        self
    }

    /// Drops the cached listing of one instance, or of every instance.
    pub fn forget(&mut self, instance_id: Option<&str>) {
        match instance_id {
            Some(id) => {
                self.cache.remove(id);
            }
            None => self.cache.clear(),
        }
    }

    /// Keeps what another lister has listed.
    pub fn take_over(&mut self, other: Self) {
        self.cache.extend(other.cache);
    }

    /// A forced listing of an enabled instance, then the auto-pin plan written through the registry. A refusal or a
    /// switched-off instance writes nothing, so the menu keeps what it had.
    pub fn refresh_auto_pins<K: KvStore, S: Keystore>(
        &mut self,
        registry: &mut Registry<K, S>,
        instance_id: &str,
        now: u64,
    ) -> Option<PinPlan> {
        let conn = registry.connection_for(instance_id)?;
        if !conn.instance.enabled {
            return None;
        }
        let listed: Vec<String> = self
            .list(registry, instance_id, true, now)
            .ok()?
            .into_iter()
            .map(|model| model.id)
            .collect();
        let plan = plan_pins(
            conn.entry.as_ref(),
            &listed,
            &conn.instance.pinned_models,
            conn.instance.seen_models.as_deref(),
            conn.is_server(),
        );
        registry
            .update(
                instance_id,
                Patch {
                    pinned_models: Some(plan.pinned_models.clone()),
                    seen_models: Some(plan.seen_models.clone()),
                    ..Patch::default()
                },
            )
            .ok()?;
        Some(plan)
    }

    /// Every model the instance lists, from the cache when it is recent enough unless `refresh` asks again.
    pub fn list<R: ConnectionSource>(
        &mut self,
        registry: &mut R,
        instance_id: &str,
        refresh: bool,
        now: u64,
    ) -> Result<Vec<ModelInfo>, ListError> {
        let conn = registry
            .connection_for(instance_id)
            .ok_or_else(|| ListError::Other(format!("No provider {instance_id}")))?;
        let stamp = format!("{}|{}", conn.base_url, !conn.api_key.is_empty());
        let hit = self.cache.get(instance_id).cloned();
        let fresh = !refresh && hit.as_ref().is_some_and(|hit| hit.stamp == stamp);
        if let Some(hit) = hit.as_ref().filter(|_| fresh)
            && let Some(error) = &hit.error
            && now.saturating_sub(hit.at) < FAILURE_MS
        {
            debug!(target: "providers.models", instance_id, "listing refusal cached");
            return Err(error.clone());
        }
        let cached = hit
            .as_ref()
            .filter(|hit| fresh && now.saturating_sub(hit.at) < DAY_MS)
            .and_then(|hit| hit.listed.clone());
        let listed = match cached {
            Some(listed) => {
                debug!(target: "providers.models", instance_id, models = listed.len(), "listing cache hit");
                listed
            }
            None => {
                debug!(target: "providers.models", instance_id, refresh, "listing cache miss");
                match self.fetch_listing(&conn, now) {
                    Ok(models) => {
                        info!(target: "providers.models", instance_id, models = models.len(), "listing fetched");
                        let prints = models.iter().map(|m| (m.id.clone(), print_of(m)));
                        registry.note_listing(&conn.base_url, prints.collect());
                        self.cache.insert(
                            instance_id.to_owned(),
                            Cached {
                                stamp,
                                at: now,
                                listed: Some(models.clone()),
                                error: None,
                            },
                        );
                        models
                    }
                    Err(error) => {
                        warn!(target: "providers.models", instance_id, "listing failed");
                        self.cache.insert(
                            instance_id.to_owned(),
                            Cached {
                                stamp,
                                at: now,
                                listed: None,
                                error: Some(error.clone()),
                            },
                        );
                        return Err(error);
                    }
                }
            }
        };
        let ids: Vec<String> = listed.iter().map(|model| model.id.clone()).collect();
        let book = registry.fact_book();
        let mut infos: Vec<ModelInfo> = listed
            .iter()
            .map(|model| {
                let facts = book.of(&conn.base_url, &model.id);
                describe(&conn, model, &ids, &facts, now)
            })
            .collect();
        // TS quirk: the reference sorts with localeCompare; comparing lowercase text differs for punctuation such as a colon.
        infos.sort_by(|a, b| {
            a.id.to_lowercase()
                .cmp(&b.id.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(infos)
    }

    fn fetch_listing(
        &self,
        conn: &InstanceConnection,
        now: u64,
    ) -> Result<Vec<ListedModel>, ListError> {
        let adapter = conn.adapter();
        if let Some(entry) = conn.entry.as_ref().filter(|entry| entry.kind == "account") {
            let runtime = self.accounts.get(&entry.protocol).ok_or_else(|| {
                ListError::Failure(ProviderError {
                    kind: ErrorKind::AccountRuntimeUnavailable,
                    status: None,
                    message: Some(format!("{} is not available here.", entry.name)),
                    provider_message: None,
                    retry_after: None,
                })
            })?;
            return runtime.models(&conn.instance.id);
        }
        let protocol = conn.entry.as_ref().map(|entry| entry.protocol.as_str());
        match protocol {
            Some("ollama") => {
                let mut listed =
                    ollama::parse_models(&self.request(ollama::models_request(&adapter), now)?);
                self.show_each(&mut listed, &adapter, now);
                return Ok(listed);
            }
            Some("anthropic") => {
                return Ok(anthropic::parse_models(
                    &self.request(anthropic::models_request(&adapter), now)?,
                ));
            }
            Some("gemini") => {
                return Ok(gemini::parse_models(
                    &self.request(gemini::models_request(&adapter), now)?,
                ));
            }
            _ => {}
        }
        if conn.instance.provider_type == "lmstudio" {
            let origin = conn.base_url.strip_suffix("/v1").unwrap_or(&conn.base_url);
            let list = |path: &str, field: &str| {
                let request = HttpRequest {
                    method: Method::Get,
                    url: format!("{origin}{path}"),
                    headers: conn.headers.clone(),
                    body: None,
                    timeout_ms: None,
                    silence_ms: None,
                };
                let listing = self.request(request, now).ok()?;
                listing.get(field)?.as_array().cloned()
            };
            if let Some(data) = list("/api/v0/models", "data") {
                // Only the newer listing knows about reasoning, and an older LM Studio does not have it.
                let newer = list("/api/v1/models", "models").unwrap_or_default();
                return Ok(data
                    .iter()
                    .filter(|model| model.get("type").and_then(Value::as_str) != Some("embeddings"))
                    .map(|model| lm_studio_model(model, &newer))
                    .collect());
            }
        }
        let listing = self.request(openai::models_request(&adapter), now)?;
        let mut listed = openai::parse_models(&listing);
        // The template is that of the one model being served; a server with several names none here.
        if let [model] = listed.as_mut_slice()
            && openai::tells_its_template(&listing)
            && let Ok(props) = self.request(openai::props_request(&adapter), now)
        {
            openai::read_props(&props, model);
        }
        if conn.instance.provider_type == "ollama-cloud" {
            // Its list only names the models. The rest is one level up, at the same address as on a local Ollama.
            let origin = conn.base_url.strip_suffix("/v1").unwrap_or(&conn.base_url);
            let api = Connection {
                base_url: origin.to_owned(),
                ..adapter
            };
            self.show_each(&mut listed, &api, now);
        }
        Ok(listed)
    }

    /// Asks an Ollama what each model can do, which only `/api/show` says. A model it cannot show stays as it was.
    fn show_each(&self, listed: &mut [ListedModel], api: &Connection, now: u64) {
        let requests = listed
            .iter()
            .take(MAX_SHOWN)
            .map(|model| HttpRequest {
                timeout_ms: Some(TIMEOUT_MS),
                ..ollama::show_request(api, &model.id)
            })
            .collect();
        for (model, answer) in listed.iter_mut().zip(self.http.send_all(requests)) {
            if let Ok(shown) = read_answer(answer, now) {
                let show = ollama::parse_show(&shown);
                model.capabilities = show.capabilities;
                model.efforts = show.efforts;
                model.default_effort = show.default_effort;
                model.context_length = show.context_length;
            }
        }
    }

    /// The hosts an OpenRouter account can name in its routing rules, by name. Asked only when the user opens the list.
    pub fn hosts<R: ConnectionSource>(
        &self,
        registry: &R,
        instance_id: &str,
        now: u64,
    ) -> Result<Vec<Host>, ListError> {
        let conn = registry
            .connection_for(instance_id)
            .filter(|conn| conn.instance.provider_type == routing::PROVIDER)
            .ok_or_else(|| ListError::Other(format!("{instance_id} has no hosts to list")))?;
        let answer = self.request(openai::hosts_request(&conn.adapter()), now)?;
        Ok(routing::parse_hosts(&answer))
    }

    /// One request and its answer.
    fn request(&self, mut request: HttpRequest, now: u64) -> Result<Value, ListError> {
        request.timeout_ms = Some(TIMEOUT_MS);
        read_answer(self.http.send(&request), now)
    }
}

/// An answer parsed as JSON. Anything but a 2xx answer is a provider failure.
fn read_answer(answer: Result<HttpResponse, TransportError>, now: u64) -> Result<Value, ListError> {
    let response = answer.map_err(|error| ListError::Failure(from_network(&error)))?;
    if !response.ok() {
        return Err(ListError::Failure(from_response_text(
            response.status,
            &response.body,
            &response.headers,
            now,
        )));
    }
    serde_json::from_str(&response.body).map_err(|error| ListError::Other(error.to_string()))
}

/// A short stand-in for a listing entry. Another build may hash it differently, which only costs learning again.
fn print_of(model: &ListedModel) -> String {
    let mut hasher = DefaultHasher::new();
    format!("{model:?}").hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

/// A model from LM Studio's own listing, which names tool use and vision, with what the newer one says of its reasoning.
fn lm_studio_model(model: &Value, newer: &[Value]) -> ListedModel {
    let id = model.get("id").and_then(Value::as_str).unwrap_or_default();
    let reasoning = newer
        .iter()
        .find(|entry| entry.get("key").and_then(Value::as_str) == Some(id))
        .and_then(|entry| entry.pointer("/capabilities/reasoning"));
    let options = reasoning
        .and_then(|reasoning| reasoning.get("allowed_options"))
        .and_then(Value::as_array);
    let mut levels: Vec<&str> = options
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let thinks = levels.iter().any(|option| *option != "off");
    // "on" is a switch without levels, so such a model has no list of them.
    let has_levels = levels.iter().any(|option| !["off", "on"].contains(option));
    levels.retain(|option| *option != "on");
    let tags = model.get("capabilities").and_then(Value::as_array);
    let sees = model.get("type").and_then(Value::as_str) == Some("vlm");
    ListedModel {
        id: id.to_owned(),
        thinks: thinks.then_some(true),
        default_effort: reasoning
            .filter(|_| has_levels)
            .and_then(|reasoning| reasoning.get("default"))
            .and_then(effort_named),
        efforts: has_levels.then(|| {
            levels
                .iter()
                .map(|level| if *level == "off" { "none" } else { level })
                .map(str::to_owned)
                .collect()
        }),
        context_length: count_or_none(model.get("max_context_length")),
        supported: tags.map(|tags| {
            tags.iter()
                .filter(|tag| tag.as_str() == Some("tool_use"))
                .map(|_| "tools".to_owned())
                .collect()
        }),
        input_modalities: sees.then(|| vec!["image".to_owned()]),
        ..ListedModel::default()
    }
}

/// The capability flags a listing states, each yes or no. A flag it leaves out stays unknown.
fn listed_flags(model: &ListedModel, entry: Option<&CatalogEntry>) -> BTreeMap<&'static str, bool> {
    let mut flags = BTreeMap::new();
    if let Some(capabilities) = &model.capabilities {
        for flag in FLAGS {
            flags.insert(flag, capabilities.iter().any(|c| c == flag));
        }
    }
    if let Some(supported) = &model.supported {
        let names = |name: &str| supported.iter().any(|p| p == name);
        flags.insert("tools", names("tools"));
        // Only OpenRouter lists reasoning for every model that has it, so only there does its absence mean no.
        let lists_reasoning =
            truthy(entry.and_then(|entry| entry.quirks.as_ref()?.get("reasoningObject")));
        if names("reasoning") || lists_reasoning {
            flags.insert("thinking", names("reasoning"));
        }
    }
    if let Some(modalities) = &model.input_modalities {
        flags.insert("vision", modalities.iter().any(|m| m == "image"));
    }
    if let Some(thinks) = model.thinks {
        flags.insert("thinking", thinks);
    }
    flags
}

/// Whether a model is known to answer without thinking first. Unknown counts as no: a wrong yes costs money for nothing.
fn answers_at_once(entry: Option<&CatalogEntry>, model: &ListedModel) -> bool {
    // An account's own program decides how much it thinks and takes no output limit.
    let Some(entry) = entry.filter(|entry| entry.kind == "cloud") else {
        return false;
    };
    match (entry.protocol.as_str(), entry.id.as_str()) {
        ("anthropic", _) => anthropic::answers_at_once(&model.id),
        ("gemini", _) => gemini::answers_at_once(&model.id),
        // Off is "low" for every newer OpenAI model, which may use up the limit before a word.
        (_, "openai") => ["gpt-3.5", "gpt-4", "chatgpt-4o"]
            .iter()
            .any(|known| model.id.starts_with(known)),
        (_, "openrouter") => model
            .supported
            .as_ref()
            .is_some_and(|supported| !supported.iter().any(|name| name == "reasoning")),
        _ => false,
    }
}

/// One model's description. The catalog's patterns can only say that a model has something, since they name what was
/// known when they were written; its listing, its own answers and at last the user can each say yes or no.
fn describe(
    conn: &InstanceConnection,
    model: &ListedModel,
    listed: &[String],
    facts: &ModelFacts,
    now: u64,
) -> ModelInfo {
    let (instance, entry) = (&conn.instance, conn.entry.as_ref());
    // An account lists aliases such as `opus`; the full name it resolves to is what the patterns know.
    let pattern = capabilities_for(entry, model.resolved.as_deref().unwrap_or(&model.id));
    let mut flags: BTreeMap<&str, bool> = FLAGS
        .iter()
        .filter(|flag| pattern.capabilities.iter().any(|c| c == *flag))
        .map(|flag| (*flag, true))
        .collect();
    flags.extend(listed_flags(model, entry));
    if facts.thinks {
        flags.insert("thinking", true);
    }
    let tools_refused_at = facts.refused_tools_at(now);
    if tools_refused_at.is_some() {
        flags.insert("tools", false);
    }
    let override_flags = instance.model_overrides.get(&model.id).cloned();
    if let Some(over) = &override_flags {
        for (flag, value) in [
            ("tools", over.tools),
            ("vision", over.vision),
            ("thinking", over.thinking),
        ] {
            if let Some(on) = value {
                flags.insert(flag, on);
            }
        }
    }
    let name = model
        .name
        .as_deref()
        .filter(|name| !name.is_empty() && *name != model.id)
        .map(str::to_owned);
    ModelInfo {
        id: model.id.clone(),
        reference: format!("@{}/{}", instance.id, model.id),
        name,
        context_length: model
            .context_length
            .filter(|n| *n > 0)
            .or(pattern.context_length),
        max_output_tokens: pattern.max_output_tokens,
        capabilities: std::iter::once("completion".to_owned())
            .chain(
                FLAGS
                    .iter()
                    .filter(|flag| flags.get(*flag).copied().unwrap_or(false))
                    .map(|flag| (*flag).to_owned()),
            )
            .collect(),
        unknown: FLAGS
            .iter()
            .filter(|flag| !flags.contains_key(*flag))
            .map(|flag| (*flag).to_owned())
            .collect(),
        efforts: model.efforts.clone().or_else(|| facts.levels(now)),
        default_effort: model.default_effort.clone(),
        tools_stop_auto: facts.tools_stop_thinking(now),
        thinks_unasked: facts.thinks_unasked,
        tools_refused_at,
        // Data leaves the machine for a cloud provider, and for a local server's cloud-hosted models.
        cloud: entry.is_none_or(|entry| entry.kind != "local") || model.cloud,
        pinned: instance.pinned_models.contains(&model.id),
        noise: is_noise(entry, &model.id, listed),
        tools_stop_thinking: tools_stop_thinking(entry, &model.id),
        override_flags,
        answers_at_once: answers_at_once(entry, model),
    }
}
