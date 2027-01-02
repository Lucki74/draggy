//! The MCP host: the server table, the sign-in browser and the keystore that holds the secrets. Port of mcp.cjs.

pub mod config;
pub mod npm;
pub mod redirect;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use draggy_diagnostics::Diagnostics;
use draggy_mcp::child_process::StdioLauncher;
use draggy_mcp::definition::ServerConfig;
use draggy_mcp::log::{Level, Log};
use draggy_mcp::ports::{BoxFuture, Ports, SystemClock, Vault};
use draggy_mcp::provision::NpmProvisioner;
use draggy_mcp::registry::{FileCache, Registry};
use draggy_mcp::reqwest_net::ReqwestHttp;
use draggy_mcp::server::{CallOptions, CallOutcome, ServerState, Servers};
use draggy_mcp::signin::{self, Browser, SignInRequest};
use draggy_storage::held::without_waiting;
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

use crate::ipc::web::keys::{self, with_store};

/// The target triple Tauri names staged sidecars after, as in `binaries/node-<triple>`.
pub const SIDECAR_TRIPLE: &str = if cfg!(windows) {
    "x86_64-pc-windows-msvc"
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "aarch64-apple-darwin"
} else if cfg!(target_os = "macos") {
    "x86_64-apple-darwin"
} else {
    "x86_64-unknown-linux-gnu"
};

/// Where a packaged app keeps its sidecars. Tauri places `externalBin` beside the exe; on Linux that is
/// `/usr/bin`, where the distribution's `nodejs` and `ffmpeg` own the same names, so Linux ships them as resources.
pub fn sidecar_dir(resource_dir: Option<&Path>) -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        return resource_dir.map(|dir| dir.join("bin"));
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

/// The sidecar that runs stdio servers and the JavaScript runner. macOS keeps it in `Contents/Resources/node`,
/// since a program in `Contents/MacOS` gets a Dock icon; debug builds fall back to `src-tauri/binaries`.
pub fn node_path(resource_dir: Option<&Path>) -> PathBuf {
    let name = format!("node{}", std::env::consts::EXE_SUFFIX);
    let bundled = sidecar_dir(resource_dir).into_iter().flat_map(|dir| {
        let resources = dir
            .parent()
            .map(|contents| contents.join("Resources").join("node").join(&name));
        cfg!(target_os = "macos")
            .then_some(resources)
            .flatten()
            .into_iter()
            .chain(std::iter::once(dir.join(&name)))
    });
    if let Some(path) = bundled.into_iter().find(|path| path.is_file()) {
        return path;
    }
    if cfg!(debug_assertions) {
        let staged = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("binaries")
            .join(format!(
                "node-{SIDECAR_TRIPLE}{}",
                std::env::consts::EXE_SUFFIX
            ));
        if staged.is_file() {
            return staged;
        }
    }
    PathBuf::from(name)
}

/// The server table and the sign-in flow. A server that is slow to start or to answer holds up only its own calls.
pub struct Host {
    app: AppHandle,
    user_data: PathBuf,
    http: ReqwestHttp,
    ports: Ports,
    vault: Arc<KeystoreVault>,
    log: Arc<dyn Log>,
    servers: Arc<Servers<ReqwestHttp, StdioLauncher>>,
}

impl Host {
    pub fn new(app: AppHandle, diag: Arc<Diagnostics>, user_data: &Path) -> Result<Self, String> {
        let http = ReqwestHttp::new()?;
        let log: Arc<dyn Log> = Arc::new(DiagLog(diag));
        let resource_dir = app.path().resource_dir().ok();
        let vault = Arc::new(KeystoreVault {
            app: app.clone(),
            unsaved: Unsaved::default(),
        });
        let ports = Ports {
            vault: Arc::clone(&vault) as Arc<dyn Vault>,
            sign_outs: Arc::default(),
            provisioner: Arc::new(NpmProvisioner::new(
                Some(user_data.join("mcp-servers")),
                npm::resolve_npm(
                    &node_path(resource_dir.as_deref()),
                    resource_dir.as_deref().map(npm::bundled_cli).as_deref(),
                    &std::env::var_os("PATH").unwrap_or_default(),
                    std::env::current_exe()
                        .ok()
                        .as_deref()
                        .and_then(Path::parent),
                ),
            )),
            clock: Arc::new(SystemClock),
        };
        let servers = Servers::new(
            http.clone(),
            StdioLauncher::new(node_path(resource_dir.as_deref())),
            Arc::clone(&log),
            ports.clone(),
        );
        let changes = servers.changes();
        let servers = Arc::new(servers);
        // A server can crash, start again or change its tools at any time. What is shown and offered follows.
        let (table, events) = (Arc::clone(&servers), app.clone());
        tauri::async_runtime::spawn(async move {
            loop {
                changes.notified().await;
                crate::ipc::emit(&events, "mcp-state", json!({ "servers": table.list() }));
            }
        });
        Ok(Self {
            app,
            user_data: user_data.to_path_buf(),
            http,
            ports,
            vault,
            log,
            servers,
        })
    }

    /// The servers that are up, and those that crashed while running.
    pub async fn list(&self) -> Vec<ServerState> {
        self.servers.list()
    }

    pub async fn start(&self, id: &str, config: &ServerConfig) -> ServerState {
        self.servers.start(id, config).await
    }

    /// Whether a server answers now. One that is not up is started.
    pub async fn reach(&self, id: &str, config: &ServerConfig) -> ServerState {
        self.servers.reach(id, config).await
    }

    /// Starts several servers side by side. What is up is shown and offered after each one.
    pub async fn start_all(&self, servers: &[(String, ServerConfig)]) {
        let show = || {
            crate::ipc::emit(
                &self.app,
                "mcp-state",
                json!({ "servers": self.servers.list() }),
            );
        };
        self.servers.start_all(servers, show).await;
    }

    pub async fn stop(&self, id: &str) -> bool {
        self.servers.stop(id).await
    }

    /// Stops a server and starts it again, so a new sign-in takes effect.
    pub async fn restart(&self, id: &str, config: &ServerConfig) -> ServerState {
        self.servers.restart(id, config).await
    }

    /// Forgets the sign-in and stops the server. False when the sign-in is still stored.
    pub async fn sign_out(&self, id: &str) -> bool {
        self.servers.sign_out(id).await
    }

    /// Forgets everything stored for a server: its secret fields and its sign-in. False when some of it still is.
    /// With `anyway` it is enough to note what is still stored, to forget it later.
    pub fn forget_keys(&self, id: &str, anyway: bool) -> bool {
        let sign_in = signin::vault_key(id);
        let later = |owner: &str| anyway && keys::forget_later(&self.app, owner);
        (keys::forget(&self.app, id) || later(id))
            && (signin::forget_sign_in(&self.ports, id) || later(&sign_in))
    }

    /// Whether the server's sign-in could not be saved, so that it is lost on quitting.
    pub fn sign_in_is_unsaved(&self, id: &str) -> bool {
        self.vault.is_unsaved(&signin::vault_key(id))
    }

    pub async fn call_tool(
        &self,
        server: &str,
        tool: &str,
        args: Value,
        options: &CallOptions,
    ) -> CallOutcome {
        self.servers.call_tool(server, tool, args, options).await
    }

    pub async fn stop_all(&self) {
        self.servers.stop_all().await;
    }

    /// Runs one browser sign-in against a remote server, with its own redirect listener.
    pub async fn sign_in(&self, id: &str, url: &str) -> Result<(), String> {
        let state = redirect::random_token(16)?;
        let pkce = getrandom_bytes(32)?;
        let redirect = redirect::LoopbackRedirect::default();
        let browser = OpenBrowser {
            app: self.app.clone(),
        };
        let request = SignInRequest {
            id,
            url,
            state: &state,
            pkce_random: &pkce,
        };
        signin::sign_in(
            &self.http,
            &self.ports,
            self.log.as_ref(),
            &redirect,
            &browser,
            request,
        )
        .await
    }

    /// The registry's answer in the shape the renderer reads.
    pub async fn search(&self, query: &str) -> Value {
        let registry = Registry::new(self.http.clone(), FileCache::new(&self.user_data));
        let now = crate::engines::now_ms().max(0) as u64;
        let found = registry.search(query, now).await;
        json!({
            "success": found.success,
            "entries": found.entries,
            "cached": found.cached,
            "stale": found.stale,
            "error": found.error,
        })
    }
}

fn getrandom_bytes(count: usize) -> Result<Vec<u8>, String> {
    let mut buffer = vec![0u8; count];
    getrandom::fill(&mut buffer).map_err(|_| "no randomness for the sign-in".to_owned())?;
    Ok(buffer)
}

/// The keystore's fields for one owner. Empty when the keystore is not open.
pub fn owner_fields(app: &AppHandle, owner: &str) -> Map<String, Value> {
    with_store(app, |store| store.fields(owner)).unwrap_or_default()
}

/// Replaces an owner's fields. False when the keystore could not save them.
pub fn replace_owner(app: &AppHandle, owner: &str, fields: &Map<String, Value>) -> bool {
    keys::save_under(app, owner, |store| store.replace(owner, fields).is_ok())
}

/// The vault the MCP clients keep sign-in records in: the keystore, and memory for what it could not save.
struct KeystoreVault {
    app: AppHandle,
    unsaved: Unsaved,
}

impl KeystoreVault {
    /// Whether the record would be lost on quitting. Tries to save it once more first.
    fn is_unsaved(&self, key: &str) -> bool {
        self.unsaved
            .get(key, |fields| self.save_quickly(key, fields));
        self.unsaved.holds(key)
    }

    fn save_quickly(&self, key: &str, fields: &Map<String, Value>) -> bool {
        without_waiting(|| replace_owner(&self.app, key, fields))
    }
}

/// Records that could not be saved. They work until the app quits, and each use tries to save them again.
#[derive(Default)]
struct Unsaved(Mutex<HashMap<String, Map<String, Value>>>);

impl Unsaved {
    fn records(&self) -> MutexGuard<'_, HashMap<String, Map<String, Value>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(
        &self,
        key: &str,
        fields: Map<String, Value>,
        save: impl FnOnce(&Map<String, Value>) -> bool,
    ) -> bool {
        let mut records = self.records();
        let saved = save(&fields);
        if saved {
            records.remove(key);
        } else {
            records.insert(key.to_owned(), fields);
        }
        saved
    }

    fn get(
        &self,
        key: &str,
        save: impl FnOnce(&Map<String, Value>) -> bool,
    ) -> Option<Map<String, Value>> {
        let mut records = self.records();
        let fields = records.get(key)?.clone();
        if save(&fields) {
            records.remove(key);
        }
        Some(fields)
    }

    fn holds(&self, key: &str) -> bool {
        self.records().contains_key(key)
    }

    fn drop_record(&self, key: &str) {
        self.records().remove(key);
    }
}

impl Vault for KeystoreVault {
    fn get(&self, key: &str) -> Option<Value> {
        self.unsaved
            .get(key, |fields| self.save_quickly(key, fields))
            .or_else(|| with_store(&self.app, |store| store.fields(key)))
            .filter(|fields| !fields.is_empty())
            .map(Value::Object)
    }

    fn set(&self, key: &str, value: Value) -> bool {
        let Value::Object(fields) = value else {
            return false;
        };
        self.unsaved
            .set(key, fields, |fields| replace_owner(&self.app, key, fields))
    }

    fn remove(&self, key: &str) -> bool {
        self.unsaved.drop_record(key);
        keys::forget(&self.app, key)
    }
}

/// Sends the log lines of the MCP clients to the diagnostics file.
struct DiagLog(Arc<Diagnostics>);

impl Log for DiagLog {
    fn line(&self, level: Level, scope: &str, message: &str, data: Value) {
        let data = Some(data);
        match level {
            Level::Debug => self.0.debug(scope, message, data),
            Level::Info => self.0.info(scope, message, data),
            Level::Warn => self.0.warn(scope, message, data),
            Level::Error => self.0.error(scope, message, data),
        }
    }
}

/// Opens the sign-in page in the user's default browser.
struct OpenBrowser {
    app: AppHandle,
}

impl Browser for OpenBrowser {
    fn open(&self, url: &str) -> BoxFuture<'_, Result<(), String>> {
        let url = url.to_owned();
        Box::pin(async move {
            self.app
                .opener()
                .open_url(url, None::<String>)
                .map_err(|error| error.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_runs_the_node_in_the_resource_folder() {
        let resources = tempfile::tempdir().expect("tempdir");
        let bin = resources.path().join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        std::fs::write(bin.join("node"), "").expect("node");
        assert_eq!(node_path(Some(resources.path())), bin.join("node"));
    }

    fn record(token: &str) -> Map<String, Value> {
        Map::from_iter([("access_token".to_owned(), json!(token))])
    }

    #[test]
    fn a_sign_in_that_cannot_be_saved_works_until_the_app_quits() {
        let unsaved = Unsaved::default();

        assert!(!unsaved.set("oauth:docs", record("new"), |_| false));

        for _ in 0..2 {
            assert_eq!(unsaved.get("oauth:docs", |_| false), Some(record("new")));
            assert!(unsaved.holds("oauth:docs"));
        }
    }

    #[test]
    fn a_sign_in_whose_save_failed_once_is_saved_by_its_next_use() {
        let unsaved = Unsaved::default();
        assert!(!unsaved.set("oauth:docs", record("new"), |_| false));
        let mut written = None;

        let used = unsaved.get("oauth:docs", |fields| {
            written = Some(fields.clone());
            true
        });

        assert_eq!(used, Some(record("new")));
        assert_eq!(written, Some(record("new")));
        assert!(!unsaved.holds("oauth:docs"));
    }
}
