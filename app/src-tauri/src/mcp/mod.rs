//! The MCP host: the server table, the sign-in browser and the keystore that holds the secrets. Port of mcp.cjs.

pub mod config;
pub mod npm;
pub mod redirect;

use std::path::{Path, PathBuf};
use std::sync::Arc;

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
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

use crate::ipc::web::keys::with_store;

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

/// The last known server states. Readers take this instead of the server lock, so a long call never blocks them.
#[derive(Default)]
pub struct Snapshot(std::sync::Mutex<Vec<ServerState>>);

impl Snapshot {
    pub fn read(&self) -> Vec<ServerState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn replace(&self, states: Vec<ServerState>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = states;
    }
}

/// The server table and the sign-in flow. Mutations go through one lock; calls run on a link handle outside it.
pub struct Host {
    app: AppHandle,
    user_data: PathBuf,
    http: ReqwestHttp,
    ports: Ports,
    log: Arc<dyn Log>,
    servers: Arc<tokio::sync::Mutex<Servers<ReqwestHttp, StdioLauncher>>>,
    snapshot: Arc<Snapshot>,
}

impl Host {
    pub fn new(app: AppHandle, diag: Arc<Diagnostics>, user_data: &Path) -> Result<Self, String> {
        let http = ReqwestHttp::new()?;
        let log: Arc<dyn Log> = Arc::new(DiagLog(diag));
        let resource_dir = app.path().resource_dir().ok();
        let ports = Ports {
            vault: Arc::new(KeystoreVault { app: app.clone() }),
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
        let servers = Arc::new(tokio::sync::Mutex::new(servers));
        let snapshot = Arc::new(Snapshot::default());
        // A server that dies leaves the list, and one can change its tools at any time. What is offered follows.
        let (table, shown, events) = (Arc::clone(&servers), Arc::clone(&snapshot), app.clone());
        tauri::async_runtime::spawn(async move {
            loop {
                changes.notified().await;
                let states = table.lock().await.list();
                shown.replace(states.clone());
                crate::ipc::emit(&events, "mcp-state", json!({ "servers": states }));
            }
        });
        Ok(Self {
            app,
            user_data: user_data.to_path_buf(),
            http,
            ports,
            log,
            servers,
            snapshot,
        })
    }

    /// The servers that are up, from the snapshot. Does not wait for a call in progress.
    pub async fn list(&self) -> Vec<ServerState> {
        self.snapshot.read()
    }

    pub async fn start(&self, id: &str, config: &ServerConfig) -> ServerState {
        let mut servers = self.servers.lock().await;
        let state = servers.start(id, config).await;
        self.snapshot.replace(servers.list());
        state
    }

    pub async fn stop(&self, id: &str) -> bool {
        let mut servers = self.servers.lock().await;
        let stopped = servers.stop(id).await;
        self.snapshot.replace(servers.list());
        stopped
    }

    /// Stops a server and starts it again, so a new sign-in takes effect.
    pub async fn restart(&self, id: &str, config: &ServerConfig) -> ServerState {
        let mut servers = self.servers.lock().await;
        let state = servers.restart(id, config).await;
        self.snapshot.replace(servers.list());
        state
    }

    /// Forgets the sign-in, stops the server, and reports whether it was running.
    pub async fn sign_out(&self, id: &str) -> bool {
        self.ports.vault.remove(&signin::vault_key(id));
        let mut servers = self.servers.lock().await;
        let stopped = servers.sign_out(id).await;
        self.snapshot.replace(servers.list());
        stopped
    }

    pub async fn call_tool(
        &self,
        server: &str,
        tool: &str,
        args: Value,
        options: &CallOptions,
    ) -> CallOutcome {
        let link = self.servers.lock().await.link(server);
        let outcome = match link {
            Some(link) => link.call_tool(tool, args, options).await,
            None => {
                self.servers
                    .lock()
                    .await
                    .call_tool(server, tool, args, options)
                    .await
            }
        };
        self.snapshot.replace(self.servers.lock().await.list());
        outcome
    }

    pub async fn stop_all(&self) {
        let mut servers = self.servers.lock().await;
        servers.stop_all().await;
        self.snapshot.replace(Vec::new());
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
    with_store(app, |store| store.replace(owner, fields).is_ok()).unwrap_or(false)
}

/// Forgets every field of an owner.
pub fn forget_owner(app: &AppHandle, owner: &str) {
    let _ = with_store(app, |store| store.delete(owner));
}

/// The vault the MCP clients keep sign-in records in: the keystore when it is open, else nothing kept.
struct KeystoreVault {
    app: AppHandle,
}

impl Vault for KeystoreVault {
    fn get(&self, key: &str) -> Option<Value> {
        with_store(&self.app, |store| store.fields(key))
            .filter(|fields| !fields.is_empty())
            .map(Value::Object)
    }

    fn set(&self, key: &str, value: Value) {
        if let Value::Object(fields) = value {
            let _ = with_store(&self.app, |store| store.replace(key, &fields));
        }
    }

    fn remove(&self, key: &str) {
        forget_owner(&self.app, key);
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

    #[test]
    fn snapshot_returns_last_replaced_states() {
        let snapshot = Snapshot::default();
        assert!(snapshot.read().is_empty());
        snapshot.replace(vec![ServerState {
            id: "fs".to_owned(),
            status: "running",
            error: None,
            tools: Vec::new(),
        }]);
        let read = snapshot.read();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].id, "fs");
        snapshot.replace(Vec::new());
        assert!(snapshot.read().is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_runs_the_node_in_the_resource_folder() {
        let resources = tempfile::tempdir().expect("tempdir");
        let bin = resources.path().join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        std::fs::write(bin.join("node"), "").expect("node");
        assert_eq!(node_path(Some(resources.path())), bin.join("node"));
    }
}
