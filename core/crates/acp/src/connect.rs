//! Which model a session talks to: the provider the flags or `acp.json` name, with a key from the environment or the
//! app's saved keys, else the running Draggy app's local API. Everything is read; only `--setup` writes.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use draggy_providers::adapters::common::Connection;
use draggy_providers::catalog::{Catalog, CatalogEntry};
use draggy_providers::registry::{Instance, Keystore, KvStore, Registry, Unread, active_owner};
use draggy_storage::secrets::{ReadOnlyError, SavedKeys, open_saved_keys};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Options;
use crate::model::{Target, chain, key_variable};

/// The provider name that means the running app, in `--provider` and in `acp.json`.
pub(crate) const APP: &str = "app";
/// The file `draggy acp --setup` writes in the app's data folder.
pub(crate) const CONFIG_FILE: &str = "acp.json";
/// How the app's local API is named in the model profile and in errors.
const APP_PROVIDER: &str = "draggy-app";
/// The app's API server settings and the keystore owner of its key, as `ipc/api_server.rs` saves them.
const API_SETTINGS: &str = "apiServer";
const API_KEY_OWNER: &str = "__draggy_api_server";
const DEFAULT_PORT: u16 = 11500;
/// The app lists its own agent as a model, and a request for it bypasses the tools an editor's agent needs.
const AGENT_MODEL: &str = "draggy-agent";
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

const NO_MODEL: &str = "No model. Pass --model <id> or set DRAGGY_MODEL.";
const NOT_RUNNING: &str = "The Draggy app is not running. Start Draggy with Settings > API turned on, or pass --provider <id> and --model <id>.";
const API_OFF: &str = "The Draggy app is running, but its local API is turned off. Open Draggy, go to Settings > API, and turn on \"Serve an OpenAI-compatible API on this computer\". Or pass --provider <id> and --model <id> to use a provider directly.";
const KEY_REJECTED: &str = "The running Draggy app rejected the saved local API key. Restart the API in Draggy Settings > API or check the keystore.";
const NO_APP_MODEL: &str = "No model is available in the running Draggy app. Download or select a model in Draggy, or pass --model <id>.";

/// Why no model could be reached: something `draggy acp --setup` can fix, or a mistake in the flags or files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    AuthRequired(String),
    Usage(String),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuthRequired(message) | Self::Usage(message) => formatter.write_str(message),
        }
    }
}

fn auth(message: impl Into<String>) -> ConnectError {
    ConnectError::AuthRequired(message.into())
}

fn usage(message: impl Into<String>) -> ConnectError {
    ConnectError::Usage(message.into())
}

/// What a session sends its requests to, and the names it goes by.
pub struct Connected {
    pub target: Target,
    pub model: String,
    /// The provider as the model profile names it, `@<provider>/<model>`.
    pub provider: String,
    /// The variable that may hold the key, kept from commands on this computer.
    pub key_variable: String,
    /// What the editor's model picker offers: the chosen model first, then the others this provider is known for.
    pub models: Vec<String>,
}

/// What the choice reads besides the flags. Tests put their own data folder, keystore, process check and API in.
pub struct Sources<'a> {
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// The app's data folder, or `None` when it cannot be found.
    pub data: Option<&'a Path>,
    /// Opens the saved keys. Called only when a key is needed and the environment has none.
    pub keys: &'a dyn Fn() -> Result<SavedKeys, ReadOnlyError>,
    pub alive: &'a dyn Fn(u32) -> bool,
    /// Lists the models at a base URL with a key.
    pub models: &'a dyn Fn(&str, &str) -> Listing,
}

/// What `GET /models` on the app's local API said.
#[derive(Debug, Clone, PartialEq)]
pub enum Listing {
    Models(Vec<Listed>),
    /// 401 or 403: the key was refused.
    Rejected,
    /// Nothing listens there.
    Unreachable,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub id: String,
    pub owned_by: String,
}

/// `<data>/acp.json`, which `draggy acp --setup` writes and every session reads.
#[derive(Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

/// The app's data folder, where the saved keys, its settings and `acp.json` live.
pub(crate) fn data_dir() -> Option<PathBuf> {
    draggy_tools::app_data::data_dir(std::env::var_os("APPDATA")).ok()
}

/// `connect` with this process's environment, the app's data folder and the real API probe.
pub(crate) fn connect_default(options: &Options) -> Result<Connected, ConnectError> {
    let env = |name: &str| std::env::var(name).ok();
    let data = data_dir();
    let keys = || {
        data.as_deref()
            .map_or(Err(ReadOnlyError::Missing(PathBuf::new())), open_saved_keys)
    };
    connect(
        options,
        &Catalog::bundled(),
        &Sources {
            env: &env,
            data: data.as_deref(),
            keys: &keys,
            alive: &draggy_tools::spawn::pid_alive,
            models: &list_models,
        },
    )
}

/// Picks the provider and the model: the flags, then `acp.json`, then the running app.
pub fn connect(
    options: &Options,
    catalog: &Catalog,
    sources: &Sources<'_>,
) -> Result<Connected, ConnectError> {
    let model = options
        .model
        .clone()
        .or_else(|| non_empty((sources.env)("DRAGGY_MODEL")));
    let base_url = options.base_url.as_deref();
    if let Some(provider) = options.provider.as_deref() {
        if provider == APP {
            return app(base_url, model, sources);
        }
        let model = model.ok_or_else(|| usage(NO_MODEL))?;
        return direct(provider, base_url, model, catalog, sources);
    }
    let saved = saved_config(sources.data)?;
    match saved
        .provider
        .as_deref()
        .filter(|provider| *provider != APP)
    {
        Some(provider) => {
            let base_url = base_url.or(saved.base_url.as_deref());
            let model = model.or(saved.model).ok_or_else(|| usage(NO_MODEL))?;
            direct(provider, base_url, model, catalog, sources)
        }
        None => app(base_url, model.or(saved.model), sources),
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn saved_config(data: Option<&Path>) -> Result<SavedConfig, ConnectError> {
    let Some(path) = data.map(|data| data.join(CONFIG_FILE)) else {
        return Ok(SavedConfig::default());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|error| usage(format!("{} is not valid: {error}", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(SavedConfig::default()),
        Err(error) => Err(usage(format!("Could not read {}: {error}", path.display()))),
    }
}

/// Whether draggy acp can talk to this catalog provider: an API protocol, not an app sign-in.
pub(crate) fn reachable(entry: &CatalogEntry) -> bool {
    matches!(
        entry.protocol.as_str(),
        "openai" | "anthropic" | "gemini" | "ollama"
    )
}

/// The keystore owner a session reads this provider's key from first, so `--setup` saves it there.
pub(crate) fn key_owner(data: Option<&Path>, catalog: &Catalog, provider: &str) -> String {
    let registry = Registry::new(AppSettings(data), HeldKeys(None), catalog.clone());
    find_instance(&registry, provider).map_or_else(
        || format!("provider:{provider}"),
        |instance| active_owner(&instance),
    )
}

/// The app's settings store, read only: a write goes nowhere.
struct AppSettings<'a>(Option<&'a Path>);

impl KvStore for AppSettings<'_> {
    fn get(&self, key: &str) -> Result<Option<String>, Unread> {
        self.0.map_or(Ok(None), |data| {
            draggy_storage::try_read_value(data, key).map_err(|_| Unread)
        })
    }

    fn set(&mut self, _key: &str, _value: &str) -> bool {
        false
    }
}

/// The saved keys, read only, or none at all while the environment holds the key.
struct HeldKeys<'a>(Option<&'a SavedKeys>);

impl Keystore for HeldKeys<'_> {
    fn available(&self) -> bool {
        self.0.is_some()
    }

    fn get(&self, owner: &str) -> Option<String> {
        self.0?.field(owner, "apiKey").filter(|key| !key.is_empty())
    }

    fn set(&mut self, _owner: &str, _key: Option<&str>) -> bool {
        false
    }

    /// Setup never removes a key.
    fn remove(&mut self, _owner: &str) -> bool {
        false
    }
}

/// The app's provider with this id, else the first of this type, switched-on ones first.
fn find_instance(
    registry: &Registry<AppSettings<'_>, HeldKeys<'_>>,
    provider: &str,
) -> Option<Instance> {
    if let Some(instance) = registry.get(provider) {
        return Some(instance);
    }
    let views = registry.list().ok()?;
    let of_type = || views.iter().filter(|view| view.provider_type == provider);
    let view = of_type()
        .find(|view| view.enabled)
        .or_else(|| of_type().next())?;
    registry.get(&view.id)
}

/// A provider from the catalog or one added in the app, with the key from the environment or the saved keys.
fn direct(
    provider: &str,
    base_url: Option<&str>,
    model: String,
    catalog: &Catalog,
    sources: &Sources<'_>,
) -> Result<Connected, ConnectError> {
    let registry = Registry::new(AppSettings(sources.data), HeldKeys(None), catalog.clone());
    let instance = find_instance(&registry, provider);
    let kind = instance
        .as_ref()
        .map_or(provider, |instance| instance.provider_type.as_str());
    let entry: &CatalogEntry = catalog
        .find(kind)
        .ok_or_else(|| usage(format!("Unknown provider `{provider}`.")))?;
    if !reachable(entry) {
        return Err(usage(format!(
            "`{}` signs in through the app, which draggy acp cannot do. Use a provider with an API key.",
            entry.id
        )));
    }
    let base_url = match (base_url, &instance) {
        (Some(url), _) => url.to_owned(),
        (None, Some(instance)) => registry.base_url_of(instance),
        (None, None) => entry.base_url.clone(),
    };
    if base_url.is_empty() {
        return Err(usage(format!(
            "`{}` has no default address. Pass --base-url.",
            entry.id
        )));
    }
    let variable = key_variable(&entry.id);
    let from_env =
        non_empty((sources.env)("DRAGGY_API_KEY")).or_else(|| non_empty((sources.env)(&variable)));
    let api_key = match from_env {
        Some(key) => key,
        None if entry.auth == "none" => String::new(),
        None => saved_key(
            provider,
            instance.as_ref(),
            entry,
            &variable,
            catalog,
            sources,
        )
        .map_err(ConnectError::AuthRequired)?,
    };
    let label = instance
        .as_ref()
        .map_or_else(|| entry.id.clone(), |instance| instance.id.clone());
    let pinned = instance
        .as_ref()
        .map(|instance| instance.pinned_models.clone())
        .unwrap_or_default();
    let models = model_list(
        &model,
        pinned.into_iter().chain(entry.default_models.clone()),
    );
    Ok(Connected {
        target: Target {
            protocol: entry.protocol.clone(),
            connection: Connection {
                instance_id: Some(label.clone()),
                base_url,
                api_key,
                routing: instance
                    .as_ref()
                    .and_then(|instance| Some(instance.routing.as_ref()?.in_force())),
                headers: instance
                    .and_then(|instance| instance.headers)
                    .unwrap_or_default(),
                entry: Some(entry.clone()),
            },
        },
        model,
        provider: label,
        key_variable: variable,
        models,
    })
}

/// The key the app saved for this provider: its chosen slot, then any other, as the app picks it.
fn saved_key(
    provider: &str,
    instance: Option<&Instance>,
    entry: &CatalogEntry,
    variable: &str,
    catalog: &Catalog,
    sources: &Sources<'_>,
) -> Result<String, String> {
    let needs_key = entry.key_optional != Some(true);
    let missing = format!(
        "No API key for `{}`. Set DRAGGY_API_KEY or {variable}, or save one in the Draggy app.",
        entry.id
    );
    let keys = match (sources.keys)() {
        Ok(keys) => keys,
        Err(_) if !needs_key => return Ok(String::new()),
        Err(ReadOnlyError::Missing(_)) => return Err(missing),
        Err(error) => {
            return Err(format!(
                "No API key for `{}`. Set DRAGGY_API_KEY or {variable} (could not read saved keys: {error}).",
                entry.id
            ));
        }
    };
    let key = match instance {
        Some(instance) => Registry::new(
            AppSettings(sources.data),
            HeldKeys(Some(&keys)),
            catalog.clone(),
        )
        .connection_for(&instance.id)
        .map(|connection| connection.api_key)
        .unwrap_or_default(),
        None => keys
            .field(&format!("provider:{provider}"), "apiKey")
            .unwrap_or_default(),
    };
    if key.is_empty() && needs_key {
        return Err(missing);
    }
    Ok(key)
}

/// The app's API server settings as it saves them, with its defaults for what is missing.
pub(crate) struct ApiServer {
    pub enabled: bool,
    port: u16,
    default_model: Option<String>,
}

pub(crate) fn api_server(data: &Path) -> ApiServer {
    let value = draggy_storage::read_value(data, API_SETTINGS)
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null);
    ApiServer {
        enabled: value["enabled"].as_bool().unwrap_or(false),
        port: value["port"]
            .as_u64()
            .filter(|port| (1024..=65535).contains(port))
            .map_or(DEFAULT_PORT, |port| port as u16),
        default_model: non_empty(value["defaultModel"].as_str().map(str::to_owned)),
    }
}

/// Whether the desktop app runs now: its log marker says it has not ended, and its process is there.
fn app_running(data: &Path, alive: &dyn Fn(u32) -> bool) -> bool {
    let marker = std::fs::read_to_string(data.join("logs").join("session.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null);
    let pid = marker["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid > 0);
    marker["clean"] == Value::Bool(false) && pid.is_some_and(alive)
}

/// The running app's local API, with its saved key and a model it lists.
fn app(
    base_url: Option<&str>,
    model: Option<String>,
    sources: &Sources<'_>,
) -> Result<Connected, ConnectError> {
    if base_url.is_some() {
        return Err(usage("--base-url needs --provider <id>."));
    }
    let Some(data) = sources.data else {
        return Err(auth(NOT_RUNNING));
    };
    let server = api_server(data);
    if !server.enabled {
        return Err(auth(if app_running(data, sources.alive) {
            API_OFF
        } else {
            NOT_RUNNING
        }));
    }
    let base_url = format!("http://127.0.0.1:{}/v1", server.port);
    let key = (sources.keys)().map(|keys| {
        keys.field(API_KEY_OWNER, "apiKey")
            .filter(|key| !key.is_empty())
    });
    let presented = key.as_ref().ok().cloned().flatten().unwrap_or_default();
    let listed = match (sources.models)(&base_url, &presented) {
        Listing::Models(listed) => listed,
        Listing::Rejected => {
            return Err(auth(match key {
                Ok(Some(_)) => KEY_REJECTED.to_owned(),
                Ok(None) | Err(ReadOnlyError::Missing(_)) => "The running Draggy app's local API needs its key, but none is saved. Restart the API in Draggy Settings > API, or pass --provider <id> and --model <id>.".to_owned(),
                Err(error) => format!("The running Draggy app's local API needs its key, but the saved keys could not be read: {error}. Check the keystore, or pass --provider <id> and --model <id>."),
            }));
        }
        Listing::Failed(why) => {
            return Err(usage(format!(
                "The Draggy app's local API at {base_url} could not list its models: {why}"
            )));
        }
        // A setting left on by an app that is gone, or one still starting its server.
        Listing::Unreachable if app_running(data, sources.alive) => {
            return Err(auth(format!(
                "The Draggy app is running, but its local API did not answer at {base_url}. Check Settings > API in Draggy, or pass --provider <id> and --model <id>."
            )));
        }
        Listing::Unreachable => return Err(auth(NOT_RUNNING)),
    };
    let model = model
        .or(server.default_model)
        .or_else(|| first_model(&listed))
        .ok_or_else(|| auth(NO_APP_MODEL))?;
    let others = listed
        .into_iter()
        .filter(|listed| listed.id != AGENT_MODEL)
        .map(|listed| listed.id);
    let models = model_list(&model, others);
    Ok(Connected {
        target: Target {
            protocol: "openai".to_owned(),
            connection: Connection {
                instance_id: Some(APP_PROVIDER.to_owned()),
                base_url,
                api_key: presented,
                headers: BTreeMap::new(),
                entry: None,
                routing: None,
            },
        },
        model,
        provider: APP_PROVIDER.to_owned(),
        key_variable: key_variable(APP_PROVIDER),
        models,
    })
}

/// `active` first, then each of `others` once, without blanks.
fn model_list(active: &str, others: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut models = vec![active.to_owned()];
    for model in others {
        if !model.is_empty() && !models.contains(&model) {
            models.push(model);
        }
    }
    models
}

/// A local model first, else any other the app lists, never its own agent.
fn first_model(listed: &[Listed]) -> Option<String> {
    let usable = || {
        listed
            .iter()
            .filter(|model| !model.id.is_empty() && model.id != AGENT_MODEL)
    };
    usable()
        .find(|model| model.owned_by == "local")
        .or_else(|| usable().next())
        .map(|model| model.id.clone())
}

/// `GET <base_url>/models` with the key, past any proxy, since the app listens on this computer only.
pub fn list_models(base_url: &str, key: &str) -> Listing {
    let client = match reqwest::blocking::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .no_proxy()
        .build()
    {
        Ok(client) => client,
        Err(error) => return Listing::Failed(chain(&error)),
    };
    let mut request = client.get(format!("{base_url}/models"));
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let response = match request.send() {
        Ok(response) => response,
        // Windows loopback TCP connect retries SYN for ~2s, so a closed port can trip PROBE_TIMEOUT before ECONNREFUSED.
        Err(error) if error.is_connect() || error.is_timeout() => return Listing::Unreachable,
        Err(error) => return Listing::Failed(chain(&error)),
    };
    let status = response.status().as_u16();
    if matches!(status, 401 | 403) {
        return Listing::Rejected;
    }
    if status != 200 {
        return Listing::Failed(format!("HTTP {status}"));
    }
    let body = match response.text() {
        Ok(body) => body,
        Err(error) => return Listing::Failed(chain(&error)),
    };
    let Some(data) = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| value["data"].as_array().cloned())
    else {
        return Listing::Failed("the reply is not a model list".to_owned());
    };
    Listing::Models(
        data.iter()
            .filter_map(|model| {
                Some(Listed {
                    id: model["id"].as_str()?.to_owned(),
                    owned_by: model["owned_by"].as_str().unwrap_or_default().to_owned(),
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests;
