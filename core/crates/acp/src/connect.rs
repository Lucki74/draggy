//! Which model a session talks to: the provider the flags or `acp.json` name, with a key from the environment or the
//! app's saved keys, else the running Draggy app's local API. Everything is read; only `--setup` writes.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use draggy_providers::adapters::common::Connection;
use draggy_providers::catalog::{Catalog, CatalogEntry};
use draggy_providers::registry::{Instance, Keystore, KvStore, Registry, active_owner};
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
    fn get(&self, key: &str) -> Option<String> {
        draggy_storage::read_value(self.0?, key)
    }

    fn set(&mut self, _key: &str, _value: &str) {}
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

    fn remove(&mut self, _owner: &str) {}
}

/// The app's provider with this id, else the first of this type, switched-on ones first.
fn find_instance(
    registry: &Registry<AppSettings<'_>, HeldKeys<'_>>,
    provider: &str,
) -> Option<Instance> {
    if let Some(instance) = registry.get(provider) {
        return Some(instance);
    }
    let views = registry.list();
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
                    .and_then(|instance| instance.routing.clone()),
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
mod tests {
    use std::cell::{Cell, RefCell};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use draggy_storage::secrets::{SecretStore, WindowsVault, key_file, read_saved_keys};
    use serde_json::json;

    use super::*;

    const MACHINE: &str = "test-machine";

    fn options(args: &[&str]) -> Options {
        let args: Vec<String> = ["acp"]
            .iter()
            .chain(args)
            .map(|arg| (*arg).to_owned())
            .collect();
        match crate::parse_args(&args) {
            Ok(crate::Command::Acp(options)) => *options,
            Err(error) => panic!("{error}"),
            Ok(_) => panic!("expected acp"),
        }
    }

    /// A data folder as the app leaves it, written with the app's own storage and keystore.
    struct Data {
        dir: tempfile::TempDir,
    }

    impl Data {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().expect("temp dir"),
            }
        }

        fn path(&self) -> &Path {
            self.dir.path()
        }

        fn value(&self, key: &str, value: &Value) -> &Self {
            draggy_storage::Storage::open(self.path())
                .expect("storage")
                .set_value(key, &value.to_string())
                .expect("saved");
            self
        }

        fn key(&self, owner: &str, key: &str) -> &Self {
            let secret = key_file::load_or_create_for(self.path(), MACHINE).expect("key");
            let mut store = SecretStore::new(self.path(), WindowsVault::new(secret));
            let fields = json!({"apiKey": key})
                .as_object()
                .cloned()
                .unwrap_or_default();
            assert!(store.set(owner, &fields));
            self
        }

        fn file(&self, name: &str, value: &Value) -> &Self {
            let path = self.path().join(name);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            std::fs::write(path, value.to_string()).expect("written");
            self
        }

        fn keys(&self) -> Result<SavedKeys, ReadOnlyError> {
            let secret = key_file::load_for(self.path(), MACHINE)?;
            read_saved_keys(self.path(), WindowsVault::new(secret))
        }
    }

    /// Runs `connect` with this environment and API answer; the app's process is alive when `alive` says so.
    struct Run<'a> {
        env: Vec<(&'a str, &'a str)>,
        listing: Listing,
        alive: bool,
        keys_opened: Cell<u32>,
        asked: RefCell<Vec<(String, String)>>,
    }

    impl<'a> Run<'a> {
        fn new() -> Self {
            Self {
                env: Vec::new(),
                listing: Listing::Unreachable,
                alive: false,
                keys_opened: Cell::new(0),
                asked: RefCell::new(Vec::new()),
            }
        }

        fn env(mut self, name: &'a str, value: &'a str) -> Self {
            self.env.push((name, value));
            self
        }

        fn listing(mut self, listing: Listing) -> Self {
            self.listing = listing;
            self
        }

        fn alive(mut self) -> Self {
            self.alive = true;
            self
        }

        fn connect(&self, data: &Data, args: &[&str]) -> Result<Connected, String> {
            self.choose(data, args).map_err(|error| error.to_string())
        }

        fn refuse(&self, data: &Data, args: &[&str]) -> ConnectError {
            self.choose(data, args).err().expect("refused")
        }

        fn choose(&self, data: &Data, args: &[&str]) -> Result<Connected, ConnectError> {
            let env = |name: &str| {
                self.env
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            };
            let keys = || {
                self.keys_opened.set(self.keys_opened.get() + 1);
                data.keys()
            };
            let alive = |pid: u32| self.alive && pid == 77;
            let models = |base: &str, key: &str| {
                self.asked
                    .borrow_mut()
                    .push((base.to_owned(), key.to_owned()));
                self.listing.clone()
            };
            connect(
                &options(args),
                &Catalog::bundled(),
                &Sources {
                    env: &env,
                    data: Some(data.path()),
                    keys: &keys,
                    alive: &alive,
                    models: &models,
                },
            )
        }
    }

    fn listed(models: &[(&str, &str)]) -> Listing {
        Listing::Models(
            models
                .iter()
                .map(|(id, owner)| Listed {
                    id: (*id).to_owned(),
                    owned_by: (*owner).to_owned(),
                })
                .collect(),
        )
    }

    fn api_on(data: &Data) {
        data.value(API_SETTINGS, &json!({"enabled": true, "port": 4242}))
            .key(API_KEY_OWNER, "local-key");
    }

    fn running(data: &Data) {
        data.file(
            "logs/session.json",
            &json!({"id": "s", "pid": 77, "clean": false}),
        );
    }

    #[test]
    fn the_running_apps_local_api_is_the_default_and_its_agent_model_is_skipped() {
        let data = Data::new();
        api_on(&data);
        let run = Run::new().listing(listed(&[
            ("draggy-agent", "draggy"),
            ("gpt-x", "openai"),
            ("qwen", "local"),
        ]));
        let connected = run.connect(&data, &[]).expect("connected");
        assert_eq!(connected.model, "qwen");
        assert_eq!(connected.models, ["qwen", "gpt-x"]);
        assert_eq!(connected.provider, "draggy-app");
        assert_eq!(connected.target.protocol, "openai");
        let connection = &connected.target.connection;
        assert_eq!(connection.base_url, "http://127.0.0.1:4242/v1");
        assert_eq!(connection.api_key, "local-key");
        assert_eq!(connection.instance_id.as_deref(), Some("draggy-app"));
        assert_eq!(
            *run.asked.borrow(),
            [(
                "http://127.0.0.1:4242/v1".to_owned(),
                "local-key".to_owned()
            )]
        );

        let provider_only =
            Run::new().listing(listed(&[("draggy-agent", "draggy"), ("gpt-x", "openai")]));
        assert_eq!(
            provider_only.connect(&data, &[]).expect("connected").model,
            "gpt-x"
        );
        let agent_only = Run::new().listing(listed(&[("draggy-agent", "draggy")]));
        assert_eq!(
            agent_only.connect(&data, &[]).err().as_deref(),
            Some(NO_APP_MODEL)
        );
    }

    #[test]
    fn the_model_comes_from_the_flag_then_the_environment_then_the_apps_default() {
        let data = Data::new();
        data.value(
            API_SETTINGS,
            &json!({"enabled": true, "port": 4242, "defaultModel": "chosen"}),
        )
        .key(API_KEY_OWNER, "local-key");
        let listing = listed(&[("qwen", "local")]);
        let run = Run::new().listing(listing.clone());
        assert_eq!(run.connect(&data, &[]).expect("connected").model, "chosen");
        let run = Run::new()
            .listing(listing.clone())
            .env("DRAGGY_MODEL", "from-env");
        assert_eq!(
            run.connect(&data, &[]).expect("connected").model,
            "from-env"
        );
        assert_eq!(
            run.connect(&data, &["-m", "flag"])
                .expect("connected")
                .model,
            "flag"
        );
        assert_eq!(
            run.connect(&data, &["-p", "app"]).expect("connected").model,
            "from-env"
        );
    }

    #[test]
    fn a_port_outside_the_user_range_is_the_apps_default() {
        let data = Data::new();
        data.value(API_SETTINGS, &json!({"enabled": true, "port": 80}))
            .key(API_KEY_OWNER, "local-key");
        let run = Run::new().listing(listed(&[("qwen", "local")]));
        let connected = run.connect(&data, &[]).expect("connected");
        assert_eq!(
            connected.target.connection.base_url,
            "http://127.0.0.1:11500/v1"
        );
    }

    #[test]
    fn a_refused_local_key_and_an_unreadable_keystore_say_which() {
        let data = Data::new();
        api_on(&data);
        let rejected = Run::new().listing(Listing::Rejected);
        assert_eq!(
            rejected.connect(&data, &[]).err().as_deref(),
            Some(KEY_REJECTED)
        );

        let no_key = Data::new();
        no_key.value(API_SETTINGS, &json!({"enabled": true, "port": 4242}));
        let error = rejected.connect(&no_key, &[]).err().expect("refused");
        assert!(error.contains("none is saved"), "{error}");
        assert_eq!(
            rejected.asked.borrow().last().map(|(_, key)| key.as_str()),
            Some("")
        );

        let damaged = Data::new();
        api_on(&damaged);
        std::fs::write(damaged.path().join("secrets.bin"), b"damaged").expect("written");
        let error = rejected.connect(&damaged, &[]).err().expect("refused");
        assert!(error.contains("could not be read"), "{error}");
        assert!(!error.contains("local-key"), "{error}");
    }

    #[test]
    fn an_app_that_is_not_listening_is_not_running_unless_its_process_is_there() {
        let data = Data::new();
        api_on(&data);
        let gone = Run::new();
        assert_eq!(gone.connect(&data, &[]).err().as_deref(), Some(NOT_RUNNING));
        running(&data);
        assert_eq!(gone.connect(&data, &[]).err().as_deref(), Some(NOT_RUNNING));
        let error = Run::new()
            .alive()
            .connect(&data, &[])
            .err()
            .expect("refused");
        assert!(
            error.contains("did not answer at http://127.0.0.1:4242/v1"),
            "{error}"
        );

        // Without a key the API is still asked, so an app that is gone reads as gone, not as a keystore fault.
        let keyless = Data::new();
        keyless.value(API_SETTINGS, &json!({"enabled": true, "port": 4242}));
        assert_eq!(
            gone.connect(&keyless, &[]).err().as_deref(),
            Some(NOT_RUNNING)
        );
    }

    #[test]
    fn a_running_app_with_its_api_off_says_where_to_turn_it_on() {
        let data = Data::new();
        let run = Run::new().alive();
        assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(NOT_RUNNING));
        running(&data);
        assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(API_OFF));
        data.value(API_SETTINGS, &json!({"enabled": false, "port": 4242}));
        assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(API_OFF));
        assert!(!API_OFF.contains(['\u{2013}', '\u{2014}']));

        // A marker left by a run that crashed names a process that is gone.
        assert_eq!(
            Run::new().connect(&data, &[]).err().as_deref(),
            Some(NOT_RUNNING)
        );
        data.file(
            "logs/session.json",
            &json!({"id": "s", "pid": 77, "clean": true}),
        );
        assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(NOT_RUNNING));
        data.file(
            "logs/session.json",
            &json!({"id": "s", "pid": 0, "clean": false}),
        );
        assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(NOT_RUNNING));
        assert_eq!(run.keys_opened.get(), 0);
    }

    #[test]
    fn acp_json_names_the_provider_and_the_flags_win_over_it() {
        let data = Data::new();
        data.file(
            "acp.json",
            &json!({"provider": "openai", "model": "gpt-4.1", "baseUrl": "http://proxy.test/v1"}),
        );
        let run = Run::new().env("OPENAI_API_KEY", "sk-env");
        let connected = run.connect(&data, &[]).expect("connected");
        assert_eq!(connected.provider, "openai");
        assert_eq!(connected.model, "gpt-4.1");
        assert_eq!(connected.target.connection.base_url, "http://proxy.test/v1");
        assert_eq!(connected.target.connection.api_key, "sk-env");

        let flags = run
            .connect(
                &data,
                &["-m", "gpt-5", "--base-url", "http://other.test/v1"],
            )
            .expect("connected");
        assert_eq!(flags.model, "gpt-5");
        let catalog = Catalog::bundled();
        let defaults = &catalog.find("openai").expect("openai").default_models;
        assert_eq!(flags.models[0], "gpt-5");
        assert!(defaults.iter().all(|model| flags.models.contains(model)));
        let once: std::collections::HashSet<&String> = flags.models.iter().collect();
        assert_eq!(once.len(), flags.models.len(), "{:?}", flags.models);
        assert_eq!(flags.target.connection.base_url, "http://other.test/v1");
        let provider = run
            .connect(&data, &["-p", "ollama", "-m", "llama3"])
            .expect("connected");
        assert_eq!(provider.provider, "ollama");
        assert_eq!(run.asked.borrow().len(), 0);

        data.file("acp.json", &json!({"provider": "app", "model": "qwen"}));
        api_on(&data);
        let app = Run::new().listing(listed(&[("other", "local")]));
        let connected = app.connect(&data, &[]).expect("connected");
        assert_eq!(connected.provider, "draggy-app");
        assert_eq!(connected.model, "qwen");

        data.file("acp.json", &json!({"provider": "openai"}));
        assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(NO_MODEL));
        std::fs::write(data.path().join("acp.json"), "{").expect("written");
        let error = run.connect(&data, &[]).err().expect("refused");
        assert!(error.contains("acp.json is not valid"), "{error}");
    }

    #[test]
    fn a_key_in_the_environment_leaves_the_saved_keys_unopened() {
        let data = Data::new();
        data.key("provider:openai", "sk-saved");
        std::fs::write(data.path().join("secrets.bin"), b"damaged").expect("written");
        for (name, value) in [("OPENAI_API_KEY", " sk-env "), ("DRAGGY_API_KEY", "sk-env")] {
            let run = Run::new().env(name, value);
            let connected = run
                .connect(&data, &["-p", "openai", "-m", "gpt"])
                .expect("connected");
            assert_eq!(connected.target.connection.api_key, "sk-env");
            assert_eq!(run.keys_opened.get(), 0);
        }
        let run = Run::new().env("OPENAI_API_KEY", " ");
        let error = run
            .connect(&data, &["-p", "openai", "-m", "gpt"])
            .err()
            .expect("refused");
        assert!(error.contains("could not read saved keys"), "{error}");
        assert_eq!(run.keys_opened.get(), 1);
    }

    #[test]
    fn a_saved_key_follows_the_active_slot_then_any_other() {
        let data = Data::new();
        let instance = |active: Option<&str>| {
            let mut instance = json!({
                "id": "openai", "type": "openai", "label": "OpenAI", "enabled": true,
                "extraKeys": [{"id": "k2", "label": "Work"}, {"id": "k3", "label": "Home"}],
            });
            if let Some(active) = active {
                instance["activeKey"] = json!(active);
            }
            json!({"instances": [instance]})
        };
        data.key("provider:openai", "first")
            .key("provider:openai#k2", "second");
        let run = Run::new();
        let key = |active: Option<&str>| {
            data.value("providers", &instance(active));
            run.connect(&data, &["-p", "openai", "-m", "gpt"])
                .expect("connected")
                .target
                .connection
                .api_key
        };
        assert_eq!(key(None), "first");
        assert_eq!(key(Some("default")), "first");
        assert_eq!(key(Some("k2")), "second");
        assert_eq!(key(Some("k3")), "first");
    }

    #[test]
    fn an_added_provider_brings_its_address_and_headers() {
        let data = Data::new();
        data.value(
            "providers",
            &json!({"instances": [
                {"id": "custom-off", "type": "custom", "label": "Off", "enabled": false,
                 "baseUrl": "http://off.test/v1"},
                {"id": "custom-2", "type": "custom", "label": "Team", "enabled": true,
                 "baseUrl": "http://10.0.0.5:8000/v1/", "headers": {"X-Team": "a"}},
            ]}),
        )
        .key("provider:custom-2", "team-key");
        let run = Run::new();
        let by_id = run
            .connect(&data, &["-p", "custom-2", "-m", "m"])
            .expect("connected");
        assert_eq!(by_id.provider, "custom-2");
        let connection = &by_id.target.connection;
        assert_eq!(connection.base_url, "http://10.0.0.5:8000/v1");
        assert_eq!(connection.api_key, "team-key");
        assert_eq!(
            connection.headers.get("X-Team").map(String::as_str),
            Some("a")
        );
        let by_type = run
            .connect(&data, &["-p", "custom", "-m", "m"])
            .expect("connected");
        assert_eq!(by_type.provider, "custom-2");
        let flag = run
            .connect(
                &data,
                &[
                    "-p",
                    "custom-off",
                    "-m",
                    "m",
                    "--base-url",
                    "http://flag.test/v1",
                ],
            )
            .expect("connected");
        assert_eq!(flag.target.connection.base_url, "http://flag.test/v1");
    }

    #[test]
    fn without_an_added_provider_the_key_saved_under_its_name_is_read() {
        let data = Data::new();
        data.key("provider:anthropic", "sk-ant");
        let connected = Run::new()
            .connect(&data, &["-p", "anthropic", "-m", "claude"])
            .expect("connected");
        assert_eq!(connected.target.connection.api_key, "sk-ant");
        assert_eq!(connected.key_variable, "ANTHROPIC_API_KEY");
    }

    #[test]
    fn a_missing_key_names_both_variables_and_the_app() {
        let empty = Data::new();
        let error = Run::new()
            .connect(&empty, &["-p", "openai", "-m", "gpt"])
            .err()
            .expect("refused");
        assert_eq!(
            error,
            "No API key for `openai`. Set DRAGGY_API_KEY or OPENAI_API_KEY, or save one in the Draggy app."
        );
        let other = Data::new();
        other.key("provider:anthropic", "sk-ant");
        let error = Run::new()
            .connect(&other, &["-p", "openai", "-m", "gpt"])
            .err()
            .expect("refused");
        assert!(error.contains("save one in the Draggy app"), "{error}");
    }

    #[test]
    fn local_providers_need_no_key_and_account_providers_are_refused() {
        let data = Data::new();
        std::fs::write(data.path().join("secrets.bin"), b"damaged").expect("written");
        let run = Run::new();
        assert!(run.connect(&data, &["-p", "ollama", "-m", "m"]).is_ok());
        let account = run
            .connect(&data, &["-p", "claude", "-m", "m"])
            .err()
            .expect("refused");
        assert!(account.contains("signs in through the app"), "{account}");
        let unknown = run
            .connect(&data, &["-p", "nope", "-m", "m"])
            .err()
            .expect("refused");
        assert!(unknown.contains("Unknown provider"), "{unknown}");
        let custom = run
            .connect(&data, &["-p", "custom", "-m", "m"])
            .err()
            .expect("refused");
        assert!(custom.contains("--base-url"), "{custom}");
        assert_eq!(
            run.connect(&data, &["-p", "ollama"]).err().as_deref(),
            Some(NO_MODEL)
        );
        let stray = run
            .connect(&data, &["--base-url", "http://x.test/v1"])
            .err()
            .expect("refused");
        assert!(stray.contains("--base-url needs --provider"), "{stray}");
    }

    #[test]
    fn a_missing_data_folder_stays_missing() {
        let root = tempfile::tempdir().expect("temp dir");
        let data = root.path().join("Draggy");
        let env = |_: &str| None;
        let keys = || draggy_storage::secrets::open_saved_keys(&data);
        let alive = |_: u32| true;
        let models = |_: &str, _: &str| Listing::Unreachable;
        let sources = Sources {
            env: &env,
            data: Some(&data),
            keys: &keys,
            alive: &alive,
            models: &models,
        };
        for args in [&[][..], &["-p", "openai", "-m", "gpt"], &["-p", "app"]] {
            assert!(connect(&options(args), &Catalog::bundled(), &sources).is_err());
        }
        assert!(!data.exists());
    }

    fn needs_setup(error: &ConnectError) -> bool {
        matches!(error, ConnectError::AuthRequired(_))
    }

    #[test]
    fn what_setup_can_fix_asks_for_auth_and_mistakes_are_usage_errors() {
        let empty = Data::new();
        let run = Run::new();
        for (data, args) in [(&empty, &[][..]), (&empty, &["-p", "openai", "-m", "gpt"])] {
            let error = run.refuse(data, args);
            assert!(needs_setup(&error), "{args:?}: {error:?}");
        }
        running(&empty);
        assert_eq!(
            Run::new().alive().refuse(&empty, &[]),
            ConnectError::AuthRequired(API_OFF.to_owned())
        );

        let api = Data::new();
        api_on(&api);
        for listing in [
            Listing::Rejected,
            Listing::Unreachable,
            listed(&[("draggy-agent", "draggy")]),
        ] {
            let error = Run::new().listing(listing.clone()).refuse(&api, &[]);
            assert!(needs_setup(&error), "{listing:?}: {error:?}");
        }
        running(&api);
        let error = Run::new().alive().refuse(&api, &[]);
        assert!(needs_setup(&error), "{error:?}");
        let damaged = Data::new();
        std::fs::write(damaged.path().join("secrets.bin"), b"damaged").expect("written");
        let error = run.refuse(&damaged, &["-p", "openai", "-m", "gpt"]);
        assert!(needs_setup(&error), "{error:?}");

        let failed = Run::new().listing(Listing::Failed("HTTP 500".to_owned()));
        assert!(!needs_setup(&failed.refuse(&api, &[])));
        for args in [
            &["-p", "nope", "-m", "m"][..],
            &["-p", "claude", "-m", "m"],
            &["-p", "custom", "-m", "m"],
            &["-p", "ollama"],
            &["--base-url", "http://x.test/v1"],
        ] {
            let error = run.refuse(&empty, args);
            assert!(!needs_setup(&error), "{args:?}: {error:?}");
        }
        std::fs::write(empty.path().join(CONFIG_FILE), "{").expect("written");
        let error = run.refuse(&empty, &[]);
        assert!(!needs_setup(&error), "{error:?}");
        assert!(
            error.to_string().contains("acp.json is not valid"),
            "{error}"
        );
    }

    #[test]
    fn a_key_saved_for_its_owner_is_the_key_the_session_reads() {
        let catalog = Catalog::bundled();
        let data = Data::new();
        assert_eq!(
            key_owner(Some(data.path()), &catalog, "anthropic"),
            "provider:anthropic"
        );
        assert_eq!(key_owner(None, &catalog, "openai"), "provider:openai");
        data.value(
            "providers",
            &json!({"instances": [
                {"id": "openai-2", "type": "openai", "label": "Work", "enabled": true,
                 "activeKey": "k2", "extraKeys": [{"id": "k2", "label": "Work"}]},
                {"id": "custom-3", "type": "custom", "label": "Team", "enabled": true,
                 "baseUrl": "http://10.0.0.5:8000/v1"},
            ]}),
        );
        for (provider, owner) in [
            ("openai", "provider:openai-2#k2"),
            ("custom", "provider:custom-3"),
            ("custom-3", "provider:custom-3"),
            ("anthropic", "provider:anthropic"),
        ] {
            assert_eq!(key_owner(Some(data.path()), &catalog, provider), owner);
            data.key(owner, &format!("sk-{provider}"));
            let model = ["-p", provider, "-m", "m"];
            let connected = Run::new().connect(&data, &model).expect("connected");
            assert_eq!(
                connected.target.connection.api_key,
                format!("sk-{provider}")
            );
        }
    }

    #[test]
    fn the_saved_config_writes_only_what_it_holds() {
        let app = SavedConfig {
            provider: Some(APP.to_owned()),
            ..SavedConfig::default()
        };
        assert_eq!(
            serde_json::to_value(&app).expect("json"),
            json!({"provider": "app"})
        );
        let custom = SavedConfig {
            provider: Some("custom".to_owned()),
            model: Some("m".to_owned()),
            base_url: Some("http://x.test/v1".to_owned()),
        };
        let text = serde_json::to_string(&custom).expect("json");
        assert_eq!(
            text,
            r#"{"provider":"custom","model":"m","baseUrl":"http://x.test/v1"}"#
        );
        assert_eq!(
            serde_json::from_str::<SavedConfig>(&text).expect("read"),
            custom
        );
    }

    /// One HTTP answer on 127.0.0.1, keeping the request's head.
    fn answer_once(status: u16, body: &str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}/v1", listener.local_addr().expect("address"));
        let body = body.to_owned();
        let served = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().expect("accept");
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && socket.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes());
            String::from_utf8_lossy(&head).into_owned()
        });
        (base, served)
    }

    #[test]
    fn the_model_list_is_read_with_the_key() {
        let models = json!({"object": "list", "data": [
            {"id": "qwen", "object": "model", "owned_by": "local"},
            {"id": "draggy-agent", "object": "model", "owned_by": "draggy"},
        ]});
        let (base, served) = answer_once(200, &models.to_string());
        assert_eq!(
            list_models(&base, "local-key"),
            listed(&[("qwen", "local"), ("draggy-agent", "draggy")])
        );
        let head = served.join().expect("served").to_lowercase();
        assert!(head.starts_with("get /v1/models "), "{head}");
        assert!(head.contains("authorization: bearer local-key"), "{head}");

        let (base, _) = answer_once(401, "{}");
        assert_eq!(list_models(&base, "wrong"), Listing::Rejected);
        let (base, _) = answer_once(403, "{}");
        assert_eq!(list_models(&base, "wrong"), Listing::Rejected);
        let (base, _) = answer_once(503, "{}");
        assert_eq!(
            list_models(&base, "k"),
            Listing::Failed("HTTP 503".to_owned())
        );

        let closed = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}/v1", closed.local_addr().expect("address"));
        drop(closed);
        assert_eq!(list_models(&base, "k"), Listing::Unreachable);
    }
}
