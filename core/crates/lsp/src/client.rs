//! One language server over stdio: JSON-RPC with `Content-Length` frames, the files it has open, and the
//! diagnostics it published for each.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use draggy_tools::spawn::{Child, Stdio};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, oneshot};

use crate::servers::Server;
use crate::{Checked, Diagnostic};

/// How long `initialize` may take before the server counts as broken.
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(20);
/// A server that published once may publish again right after, as tsserver does for syntax then semantics.
const QUIET: Duration = Duration::from_millis(300);
/// The pause before a request the server cancelled is sent again.
const ASK_AGAIN: Duration = Duration::from_millis(100);
/// The command typescript-language-server passes on to tsserver.
const TSSERVER_REQUEST: &str = "typescript.tsserverRequest";

type Writer = Arc<tokio::sync::Mutex<Box<dyn AsyncWrite + Send + Unpin>>>;
type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, String>>>>>;

#[derive(Debug, Clone)]
struct Published {
    at: Instant,
    diagnostics: Vec<Value>,
}

#[derive(Default)]
struct Shared {
    published: Mutex<HashMap<String, Published>>,
    /// Whether a server that reports its state has loaded the project.
    loaded: AtomicBool,
    changed: Notify,
}

struct Open {
    version: i32,
    text: String,
    synced: Instant,
}

/// How a server says what it found. rust-analyzer and typescript-language-server publish nothing when a change leaves
/// the result the same, so they are asked: their silence would read as no answer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Way {
    #[default]
    Published,
    Pulled,
    Tsserver,
}

impl Way {
    fn of(capabilities: &Value) -> Self {
        let commands = capabilities["executeCommandProvider"]["commands"].as_array();
        if capabilities["diagnosticProvider"].is_object() {
            Self::Pulled
        } else if commands.is_some_and(|all| all.iter().any(|one| one == TSSERVER_REQUEST)) {
            Self::Tsserver
        } else {
            Self::Published
        }
    }
}

/// A running language server for one project folder.
pub struct Client {
    server: &'static Server,
    writer: Writer,
    next_id: AtomicI64,
    pending: Pending,
    shared: Arc<Shared>,
    open: Mutex<HashMap<String, Open>>,
    way: Mutex<Way>,
    last_used: Mutex<Instant>,
    child: Mutex<Option<Child>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The key a file goes by whatever way a server spells its URI: percent-decoded, `/` separators, and on Windows
/// without the slash before the drive and in lower case.
pub fn uri_key(uri: &str) -> String {
    let path = uri.strip_prefix("file://").unwrap_or(uri);
    let mut bytes = Vec::with_capacity(path.len());
    let raw = path.as_bytes();
    let mut index = 0;
    while index < raw.len() {
        if raw[index] == b'%'
            && index + 2 < raw.len()
            && let Ok(byte) = u8::from_str_radix(&path[index + 1..index + 3], 16)
        {
            bytes.push(byte);
            index += 3;
            continue;
        }
        bytes.push(raw[index]);
        index += 1;
    }
    let decoded = String::from_utf8_lossy(&bytes).replace('\\', "/");
    if cfg!(windows) {
        decoded.trim_start_matches('/').to_lowercase()
    } else {
        decoded
    }
}

/// The `file://` URI of a path.
pub fn path_uri(path: &Path) -> String {
    url::Url::from_file_path(path)
        .map(String::from)
        .unwrap_or_else(|()| format!("file://{}", path.display()))
}

fn frame(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

/// Reads one framed message, or None at the end of the stream.
async fn read_message<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> Option<Value> {
    loop {
        let mut length = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).await.ok()? == 0 {
                return None;
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse::<usize>().ok();
            }
        }
        let Some(length) = length else { continue };
        let mut body = vec![0; length];
        reader.read_exact(&mut body).await.ok()?;
        if let Ok(message) = serde_json::from_slice(&body) {
            return Some(message);
        }
    }
}

async fn send(writer: &Writer, message: &Value) -> Result<(), String> {
    let mut writer = writer.lock().await;
    writer
        .write_all(&frame(message))
        .await
        .map_err(|error| error.to_string())?;
    writer.flush().await.map_err(|error| error.to_string())
}

/// What the client answers to a request from the server: settings come back empty and the rest is acknowledged.
fn answer(method: &str, params: &Value) -> Value {
    match method {
        "workspace/configuration" => {
            let count = params
                .get("items")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            Value::Array(vec![Value::Null; count])
        }
        _ => Value::Null,
    }
}

/// A tsserver diagnostic as the protocol spells it: tsserver counts lines and columns from one.
fn from_tsserver(raw: &Value) -> Value {
    let from_zero = |value: &Value| value.as_u64().unwrap_or(1).saturating_sub(1);
    let severity = match raw["category"].as_str() {
        Some("warning") => 2,
        Some("suggestion" | "message") => 4,
        _ => 1,
    };
    json!({
        "range": {"start": {
            "line": from_zero(&raw["start"]["line"]),
            "character": from_zero(&raw["start"]["offset"]),
        }},
        "severity": severity,
        "code": raw["code"],
        "source": "typescript",
        "message": raw["text"],
    })
}

/// What the server published for a file since its text last changed.
fn current<'a>(
    open: &HashMap<String, Open>,
    published: &'a HashMap<String, Published>,
    key: &str,
) -> Option<&'a Published> {
    let synced = open.get(key)?.synced;
    published.get(key).filter(|found| found.at >= synced)
}

impl Client {
    /// Starts the server found at `program` for the project folder `root`, hidden, and initializes it.
    pub async fn start(
        server: &'static Server,
        program: &Path,
        root: &Path,
    ) -> Result<Arc<Self>, String> {
        let mut command = draggy_tools::spawn::hidden_command(program, server.args, |command| {
            command.current_dir(root);
            for (name, value) in server.environment() {
                command.env(name, value);
            }
        });
        command.stdin(Stdio::piped()).stderr(Stdio::null());
        let mut child = draggy_tools::spawn::spawn_command(command)
            .map_err(|error| format!("{} did not start: {error}", server.id))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let client = Self::over(server, Box::new(stdin), stdout);
        *lock(&client.child) = Some(child);
        client.initialize(root).await?;
        Ok(client)
    }

    /// A client over any pair of streams, for tests and for `start`.
    pub fn over<R: AsyncRead + Send + Unpin + 'static>(
        server: &'static Server,
        writer: Box<dyn AsyncWrite + Send + Unpin>,
        reader: R,
    ) -> Arc<Self> {
        let client = Arc::new(Self {
            server,
            writer: Arc::new(tokio::sync::Mutex::new(writer)),
            next_id: AtomicI64::new(1),
            pending: Pending::default(),
            shared: Arc::new(Shared::default()),
            open: Mutex::new(HashMap::new()),
            way: Mutex::default(),
            last_used: Mutex::new(Instant::now()),
            child: Mutex::new(None),
        });
        let pending = client.pending.clone();
        let shared = client.shared.clone();
        let writer = client.writer.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(reader);
            while let Some(message) = read_message(&mut reader).await {
                let method = message.get("method").and_then(Value::as_str);
                let id = message.get("id").cloned();
                match (method, id) {
                    (Some("textDocument/publishDiagnostics"), _) => {
                        let params = &message["params"];
                        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
                            continue;
                        };
                        let diagnostics = params
                            .get("diagnostics")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        lock(&shared.published).insert(
                            uri_key(uri),
                            Published {
                                at: Instant::now(),
                                diagnostics,
                            },
                        );
                        shared.changed.notify_waiters();
                    }
                    (Some("experimental/serverStatus"), None) => {
                        let status = &message["params"];
                        let loaded = status["quiescent"] == true && status["health"] != "error";
                        shared.loaded.store(loaded, Ordering::Relaxed);
                        shared.changed.notify_waiters();
                    }
                    (Some(method), Some(id)) => {
                        let result = answer(method, &message["params"]);
                        let _ = send(
                            &writer,
                            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                        )
                        .await;
                    }
                    (None, Some(id)) => {
                        let Some(id) = id.as_i64() else { continue };
                        let Some(reply) = lock(&pending).remove(&id) else {
                            continue;
                        };
                        let outcome = match message.get("error") {
                            Some(error) => Err(error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("error")
                                .to_owned()),
                            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = reply.send(outcome);
                    }
                    _ => {}
                }
            }
            // The server is gone: whoever waits for an answer gets an error rather than the timeout.
            lock(&pending).clear();
            shared.changed.notify_waiters();
        });
        client
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = oneshot::channel();
        lock(&self.pending).insert(id, reply);
        send(
            &self.writer,
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .await?;
        match tokio::time::timeout(timeout, answer).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => Err(format!("{} stopped", self.server.id)),
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err(format!("{} did not answer {method}", self.server.id))
            }
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        send(
            &self.writer,
            &json!({"jsonrpc": "2.0", "method": method, "params": params}),
        )
        .await
    }

    pub async fn initialize(&self, root: &Path) -> Result<(), String> {
        let uri = path_uri(root);
        let name = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let params = json!({
            "processId": draggy_tools::spawn::current_pid(),
            "rootUri": uri,
            "rootPath": root.display().to_string(),
            "workspaceFolders": [{"uri": uri, "name": name}],
            "capabilities": {
                "textDocument": {
                    "synchronization": {"didSave": false, "dynamicRegistration": false},
                    "publishDiagnostics": {"relatedInformation": false, "versionSupport": true},
                    "diagnostic": {"dynamicRegistration": false, "relatedDocumentSupport": false},
                },
                "workspace": {"configuration": true, "workspaceFolders": true},
                "window": {"workDoneProgress": false},
                "experimental": {"serverStatusNotification": true},
            },
            "initializationOptions": self.server.initialization_options(),
        });
        let reply = self
            .request("initialize", params, INITIALIZE_TIMEOUT)
            .await?;
        *lock(&self.way) = Way::of(&reply["capabilities"]);
        self.notify("initialized", json!({})).await
    }

    /// Sends a file's text: `didOpen` the first time, a whole-text `didChange` when it is another text. The same text
    /// is not sent again, so what the server said about it still counts.
    pub async fn sync(&self, path: &Path, text: &str) -> Result<(), String> {
        *lock(&self.last_used) = Instant::now();
        let uri = path_uri(path);
        let version = {
            let mut open = lock(&self.open);
            let version = match open.get(&uri_key(&uri)) {
                Some(entry) if entry.text == text => return Ok(()),
                Some(entry) => entry.version + 1,
                None => 1,
            };
            let entry = Open {
                version,
                text: text.to_owned(),
                synced: Instant::now(),
            };
            open.insert(uri_key(&uri), entry);
            version
        };
        if version == 1 {
            self.notify(
                "textDocument/didOpen",
                json!({"textDocument": {
                    "uri": uri,
                    "languageId": self.server.language_id(path),
                    "version": version,
                    "text": text,
                }}),
            )
            .await
        } else {
            self.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": {"uri": uri, "version": version},
                    "contentChanges": [{"text": text}],
                }),
            )
            .await
        }
    }

    /// What the server finds in each file's current text. A file it gave no answer for by the deadline is unanswered.
    pub async fn diagnostics(&self, paths: &[PathBuf], deadline: Instant) -> Checked {
        let way = *lock(&self.way);
        if way == Way::Published {
            return self.published(paths, deadline).await;
        }
        let mut checked = Checked::default();
        for path in paths {
            let answer = match way {
                Way::Tsserver => self.ask_tsserver(path, deadline).await,
                _ => self.pull(path, deadline).await,
            };
            let Some(found) = answer else {
                checked.unanswered.push(path.clone());
                continue;
            };
            checked.diagnostics.extend(
                found
                    .iter()
                    .filter_map(|raw| Diagnostic::from_lsp(path, self.server.id, raw)),
            );
        }
        checked
    }

    /// Asks with `textDocument/diagnostic`, again while the server cancels it. `cargo check` errors are not in the
    /// answer: rust-analyzer still publishes those, so they are added.
    async fn pull(&self, path: &Path, deadline: Instant) -> Option<Vec<Value>> {
        let uri = path_uri(path);
        loop {
            self.wait_until_loaded(deadline).await?;
            let params = json!({"textDocument": {"uri": uri}});
            let left = deadline.saturating_duration_since(Instant::now());
            let report = self.request("textDocument/diagnostic", params, left).await;
            // While it loads the project rust-analyzer answers with an empty report, which says nothing.
            if let Ok(report) = report
                && self.has_loaded()
            {
                let mut found = report.get("items")?.as_array()?.clone();
                let open = lock(&self.open);
                let published = lock(&self.shared.published);
                if let Some(more) = current(&open, &published, &uri_key(&uri)) {
                    found.extend(more.diagnostics.iter().cloned());
                }
                return Some(found);
            }
            if Instant::now() + ASK_AGAIN >= deadline || self.stopped() {
                return None;
            }
            tokio::time::sleep(ASK_AGAIN).await;
        }
    }

    fn has_loaded(&self) -> bool {
        !self.server.reports_loading() || self.shared.loaded.load(Ordering::Relaxed)
    }

    /// None when the project was not loaded by the deadline.
    async fn wait_until_loaded(&self, deadline: Instant) -> Option<()> {
        loop {
            let changed = self.shared.changed.notified();
            if self.has_loaded() {
                return Some(());
            }
            if self.stopped() {
                return None;
            }
            tokio::time::timeout_at(deadline.into(), changed)
                .await
                .ok()?;
        }
    }

    /// Asks tsserver itself for the syntax and type errors.
    async fn ask_tsserver(&self, path: &Path, deadline: Instant) -> Option<Vec<Value>> {
        let mut found = Vec::new();
        for command in ["syntacticDiagnosticsSync", "semanticDiagnosticsSync"] {
            let params = json!({
                "command": TSSERVER_REQUEST,
                "arguments": [command, {"file": path_uri(path)}],
            });
            let left = deadline.saturating_duration_since(Instant::now());
            let reply = self
                .request("workspace/executeCommand", params, left)
                .await
                .ok()?;
            found.extend(reply.get("body")?.as_array()?.iter().map(from_tsserver));
        }
        Some(found)
    }

    /// Waits until the server published for every file since its text last changed and then went quiet, or until the
    /// deadline. What it published before that is about older text, so that file counts as unanswered.
    async fn published(&self, paths: &[PathBuf], deadline: Instant) -> Checked {
        let keys: Vec<(PathBuf, String)> = paths
            .iter()
            .map(|path| (path.clone(), uri_key(&path_uri(path))))
            .collect();
        loop {
            let changed = self.shared.changed.notified();
            let fresh = {
                let open = lock(&self.open);
                let published = lock(&self.shared.published);
                keys.iter()
                    .all(|(_, key)| current(&open, &published, key).is_some())
            };
            let now = Instant::now();
            if fresh || now >= deadline {
                if fresh {
                    // Wait for a second round, as long as the server keeps publishing.
                    let quiet = (now + QUIET).min(deadline);
                    if tokio::time::timeout_at(quiet.into(), changed).await.is_ok() {
                        continue;
                    }
                }
                break;
            }
            if tokio::time::timeout_at(deadline.into(), changed)
                .await
                .is_err()
            {
                break;
            }
            if self.stopped() {
                break;
            }
        }
        let open = lock(&self.open);
        let published = lock(&self.shared.published);
        let mut checked = Checked::default();
        for (path, key) in keys {
            let Some(found) = current(&open, &published, &key) else {
                checked.unanswered.push(path);
                continue;
            };
            checked.diagnostics.extend(
                found
                    .diagnostics
                    .iter()
                    .filter_map(|raw| Diagnostic::from_lsp(&path, self.server.id, raw)),
            );
        }
        checked
    }

    pub fn idle_for(&self) -> Duration {
        lock(&self.last_used).elapsed()
    }

    /// Whether the server's process has ended.
    pub fn stopped(&self) -> bool {
        lock(&self.child)
            .as_mut()
            .is_some_and(|child| !matches!(child.try_wait(), Ok(None)))
    }

    /// Asks the server to shut down, then ends its process.
    pub async fn stop(&self) {
        let _ = self
            .request("shutdown", Value::Null, Duration::from_secs(2))
            .await;
        let _ = self.notify("exit", Value::Null).await;
        let child = lock(&self.child).take();
        if let Some(mut child) = child
            && tokio::time::timeout(Duration::from_secs(2), child.wait())
                .await
                .is_err()
        {
            let _ = child.start_kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uri_key_ignores_how_the_server_spells_the_path() {
        if cfg!(windows) {
            assert_eq!(
                uri_key("file:///d%3A/My%20Code/a.rs"),
                uri_key("file:///D:/My Code/a.rs")
            );
            assert_eq!(
                uri_key(&path_uri(Path::new(r"D:\My Code\a.rs"))),
                "d:/my code/a.rs"
            );
        } else {
            assert_eq!(
                uri_key("file:///home/me/My%20Code/a.rs"),
                "/home/me/My Code/a.rs"
            );
            assert_eq!(
                uri_key(&path_uri(Path::new("/home/me/My Code/a.rs"))),
                "/home/me/My Code/a.rs"
            );
        }
    }

    #[tokio::test]
    async fn a_frame_reads_back_whole() {
        let message = json!({"jsonrpc": "2.0", "method": "x", "params": {"text": "héllo"}});
        let bytes = [b"Content-Type: x\r\n".to_vec(), frame(&message)].concat();
        let mut reader = BufReader::new(&bytes[..]);
        assert_eq!(read_message(&mut reader).await, Some(message));
        assert_eq!(read_message(&mut reader).await, None);
    }

    #[test]
    fn settings_requests_get_one_empty_answer_per_item() {
        assert_eq!(
            answer("workspace/configuration", &json!({"items": [{}, {}]})),
            json!([null, null])
        );
        assert_eq!(answer("client/registerCapability", &json!({})), Value::Null);
    }
}
