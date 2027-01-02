//! The agent's own headless Chrome for Testing on macOS and Linux: the process, its tabs, and the
//! request guard that keeps every page off this machine and its network. The user's pane stays native.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use draggy_tools::spawn::{kill_tree, pid_alive, spawn_hidden_server};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Child;
use tokio::sync::{broadcast, oneshot, watch};

use super::cdp::Cdp;
use super::cdp_ws::{WsConnection, WsSession};
use super::chrome_install::{install_root, installed_binary, profile_dir};
use super::chrome_sandbox;
use super::dialogs::{self, DialogState};
use super::guard::{HostCheck, guard_requests, landed_private};
use super::pages;
use super::pane::Tabs;
use super::session_state::AgentSession;
use super::trace::{self, Trace};

const PID_FILE: &str = "agent-chrome.pid";
const STARTUP_WAIT: Duration = Duration::from_secs(15);
const ATTACH_WAIT: Duration = Duration::from_secs(5);
const ATTACH_POLL: Duration = Duration::from_millis(50);
const CLOSE_WAIT: Duration = Duration::from_secs(2);
const EXIT_WAIT: Duration = Duration::from_secs(3);
/// The browser quits after this long without an agent step, as the command sandbox does.
const IDLE: Duration = Duration::from_secs(5 * 60);
const REAP_EVERY: Duration = Duration::from_secs(30);
const STDERR_KEEP: usize = 2048;
const SCOPE: &str = "browser.chrome";

fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The flags the agent's Chrome starts with. Its sandbox stays on and DevTools answers loopback only.
pub fn launch_args(profile: &Path) -> Vec<OsString> {
    let mut user_data = OsString::from("--user-data-dir=");
    user_data.push(profile);
    let mut args: Vec<OsString> = [
        "--headless=new",
        "--remote-debugging-address=127.0.0.1",
        "--remote-debugging-port=0",
        "--window-size=1280,800",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-sync",
        "--metrics-recording-only",
        "--disable-default-apps",
        "--mute-audio",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    args.insert(3, user_data);
    if cfg!(target_os = "macos") {
        args.push("--use-mock-keychain".into());
        args.push("--password-store=basic".into());
    }
    if cfg!(target_os = "linux") {
        args.push("--disable-dev-shm-usage".into());
    }
    args.push("about:blank".into());
    args
}

/// Closes a page if a short-TTL DNS rebinding answer ever connects Chrome to a private or loopback IP.
fn guard_responses(page: WsSession, conn: Arc<WsConnection>, target_id: String) {
    let mut responses = page.subscribe("Network.responseReceived");
    tokio::spawn(async move {
        loop {
            match responses.recv().await {
                Ok(params) if landed_private(&params) => {
                    tracing::warn!(target: SCOPE, "closing target after response from private IP");
                    conn.forget_session(&page.session_id);
                    let _ = conn
                        .call_browser("Target.closeTarget", json!({ "targetId": target_id }))
                        .await;
                    break;
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(target: SCOPE, skipped, "network response events lagged");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// One page the agent can see and drive.
#[derive(Clone)]
struct Tab {
    target_id: String,
    page: WsSession,
    dialogs: Arc<DialogState>,
    trace: Arc<Mutex<Trace>>,
}

struct Running {
    pid: u32,
    child: Option<Child>,
    conn: Arc<WsConnection>,
    tabs: Tabs<Tab>,
}

#[derive(Serialize, Deserialize)]
struct PidRecord {
    pid: u32,
    binary: String,
    profile: String,
}

pub struct ChromeSession {
    data_dir: PathBuf,
    /// Held while the browser starts or stops, so two steps never start two browsers.
    launching: tokio::sync::Mutex<()>,
    running: Mutex<Option<Running>>,
    last_used: Mutex<Instant>,
    agent: watch::Receiver<AgentSession>,
    hosts: Arc<HostCheck>,
}

impl ChromeSession {
    /// `agent` is the agent's browsing as the pane shows it.
    pub fn new(data_dir: &Path, agent: watch::Receiver<AgentSession>) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            launching: tokio::sync::Mutex::new(()),
            running: Mutex::new(None),
            last_used: Mutex::new(Instant::now()),
            agent,
            hosts: Arc::new(HostCheck::default()),
        }
    }

    fn touch(&self) {
        *lock(&self.last_used) = Instant::now();
    }

    fn front(&self) -> Option<Tab> {
        let tab = lock(&self.running)
            .as_ref()
            .filter(|running| running.conn.is_alive())
            .and_then(|running| running.tabs.current().cloned());
        if tab.is_some() {
            self.touch();
        }
        tab
    }

    /// The front tab's page, once the agent has opened one.
    pub fn page(&self) -> Option<WsSession> {
        self.front().map(|tab| tab.page)
    }

    pub fn dialogs(&self) -> Option<Arc<DialogState>> {
        self.front().map(|tab| tab.dialogs)
    }

    pub fn trace(&self) -> Option<Arc<Mutex<Trace>>> {
        self.front().map(|tab| tab.trace)
    }

    fn connection(&self) -> Option<Arc<WsConnection>> {
        lock(&self.running)
            .as_ref()
            .filter(|running| running.conn.is_alive())
            .map(|running| running.conn.clone())
    }

    /// The front page, starting the browser and opening a first tab when needed.
    pub async fn ensure_active_tab(self: &Arc<Self>) -> Result<WsSession, Value> {
        self.touch();
        if let Some(page) = self.page() {
            return Ok(page);
        }
        let conn = self.start().await?;
        if let Some(page) = self
            .wait_for(|tabs| tabs.current().map(|tab| tab.page.clone()))
            .await
        {
            return Ok(page);
        }
        self.open_tab(&conn).await
    }

    /// Opens a new tab in front, up to the pane's eight.
    pub async fn new_tab(self: &Arc<Self>) -> Result<WsSession, Value> {
        self.touch();
        let conn = self.start().await?;
        let full = lock(&self.running)
            .as_ref()
            .is_some_and(|running| running.tabs.views().len() >= super::pane::MAX_TABS);
        if full {
            return Err(pages::failure("tab_limit", None));
        }
        self.open_tab(&conn).await
    }

    async fn open_tab(&self, conn: &Arc<WsConnection>) -> Result<WsSession, Value> {
        let created = conn
            .call_browser("Target.createTarget", json!({ "url": "about:blank" }))
            .await
            .map_err(|error| pages::failure("pane_unavailable", Some(&error.0)))?;
        let target_id = created["targetId"].as_str().unwrap_or_default().to_owned();
        let found = self
            .wait_for(|tabs| {
                let at = tabs
                    .views()
                    .iter()
                    .position(|tab| tab.target_id == target_id)?;
                tabs.select(at).then(|| tabs.views()[at].page.clone())
            })
            .await;
        found.ok_or_else(|| pages::failure("tab_limit", None))
    }

    /// Polls the tabs until `pick` finds what it needs, for a tab that attaches a moment later.
    async fn wait_for<T>(&self, mut pick: impl FnMut(&mut Tabs<Tab>) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + ATTACH_WAIT;
        loop {
            let found = lock(&self.running)
                .as_mut()
                .and_then(|running| pick(&mut running.tabs));
            if found.is_some() || Instant::now() >= deadline {
                return found;
            }
            tokio::time::sleep(ATTACH_POLL).await;
        }
    }

    pub async fn list_tabs(&self) -> Vec<Value> {
        let (conn, tabs, front) = {
            let running = lock(&self.running);
            let Some(running) = running.as_ref() else {
                return Vec::new();
            };
            (
                running.conn.clone(),
                running.tabs.views().to_vec(),
                running.tabs.front(),
            )
        };
        let mut rows = Vec::with_capacity(tabs.len());
        for (index, tab) in tabs.iter().enumerate() {
            let info = conn
                .call_browser("Target.getTargetInfo", json!({ "targetId": tab.target_id }))
                .await
                .unwrap_or(Value::Null);
            let info = &info["targetInfo"];
            rows.push(json!({
                "index": index,
                "active": index == front,
                "title": info["title"].as_str().unwrap_or_default(),
                "url": info["url"].as_str().unwrap_or_default(),
            }));
        }
        rows
    }

    pub fn select_tab(&self, index: usize) -> bool {
        self.touch();
        lock(&self.running)
            .as_mut()
            .is_some_and(|running| running.tabs.select(index))
    }

    /// Closes a tab. The last one stays, as in the pane.
    pub async fn close_tab(&self, index: usize) -> bool {
        self.touch();
        let closed = lock(&self.running).as_mut().and_then(|running| {
            let tab = running.tabs.close(index)?;
            Some((running.conn.clone(), tab))
        });
        let Some((conn, tab)) = closed else {
            return false;
        };
        conn.forget_session(&tab.page.session_id);
        let _ = conn
            .call_browser("Target.closeTarget", json!({ "targetId": tab.target_id }))
            .await;
        true
    }

    /// The live connection, starting Chrome first when none runs.
    async fn start(self: &Arc<Self>) -> Result<Arc<WsConnection>, Value> {
        let _launch = self.launching.lock().await;
        if let Some(conn) = self.connection() {
            return Ok(conn);
        }
        let dead = lock(&self.running).take();
        if let Some(dead) = dead {
            stop(dead, &self.data_dir).await;
        }
        let binary = installed_binary(&self.data_dir)
            .ok_or_else(|| pages::failure("driver_not_installed", None))?;
        let conn = self.launch(&binary).await?;
        self.start_reaper(&conn);
        Ok(conn)
    }

    async fn launch(self: &Arc<Self>, binary: &Path) -> Result<Arc<WsConnection>, Value> {
        let profile = profile_dir(&self.data_dir);
        private_dir(&profile).map_err(|error| unavailable(&error.to_string()))?;
        let mut child = spawn_hidden_server(binary, &launch_args(&profile), |_| {})
            .map_err(|error| unavailable(&format!("Chrome did not start: {error}")))?;
        let pid = child
            .id()
            .ok_or_else(|| unavailable("Chrome stopped as soon as it started."))?;
        let record = PidRecord {
            pid,
            binary: binary.to_string_lossy().into_owned(),
            profile: profile.to_string_lossy().into_owned(),
        };
        if let Ok(text) = serde_json::to_vec(&record) {
            let _ = fs::write(pid_file(&self.data_dir), text);
        }
        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(drain(stdout));
        }
        let endpoint = match child.stderr.take() {
            Some(stderr) => {
                match tokio::time::timeout(STARTUP_WAIT, devtools_endpoint(stderr)).await {
                    Ok(Ok(endpoint)) => Ok(endpoint),
                    Ok(Err(head)) => Err(startup_failure(&head)),
                    Err(_) => Err(unavailable(
                        "Chrome did not open its DevTools port in time.",
                    )),
                }
            }
            None => Err(unavailable("Chrome's output could not be read.")),
        };
        let ready = match endpoint {
            Ok(endpoint) => self
                .connect(&endpoint)
                .await
                .map_err(|message| unavailable(&message)),
            Err(failure) => Err(failure),
        };
        let conn = match ready {
            Ok(conn) => conn,
            Err(failure) => {
                tracing::warn!(target: SCOPE, "agent browser did not start");
                kill_tree(pid, false).await;
                let _ = fs::remove_file(pid_file(&self.data_dir));
                return Err(failure);
            }
        };
        *lock(&self.running) = Some(Running {
            pid,
            child: Some(child),
            conn: conn.clone(),
            tabs: Tabs::default(),
        });
        // Every page, popups included, attaches paused, so its guard is on before its first request.
        let attach = conn
            .call_browser(
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
            )
            .await;
        if let Err(error) = attach {
            let started = lock(&self.running).take();
            if let Some(running) = started {
                stop(running, &self.data_dir).await;
            }
            return Err(unavailable(&error.0));
        }
        tracing::info!(target: SCOPE, "agent browser started");
        Ok(conn)
    }

    async fn connect(self: &Arc<Self>, endpoint: &str) -> Result<Arc<WsConnection>, String> {
        let conn = WsConnection::connect(endpoint)
            .await
            .map_err(|error| error.0)?;
        follow_targets(Arc::downgrade(self), conn.clone());
        for (method, params) in [
            ("Browser.setDownloadBehavior", json!({ "behavior": "deny" })),
            ("Target.setDiscoverTargets", json!({ "discover": true })),
        ] {
            conn.call_browser(method, params)
                .await
                .map_err(|error| error.0)?;
        }
        Ok(conn)
    }

    /// Adds an attached page as a tab in front, or closes it when eight are open.
    fn adopt(&self, conn: &Arc<WsConnection>, tab: Tab) -> bool {
        let mut running = lock(&self.running);
        let Some(running) = running
            .as_mut()
            .filter(|running| Arc::ptr_eq(&running.conn, conn))
        else {
            return false;
        };
        running.tabs.open(tab).is_ok()
    }

    /// Drops a page that went away by itself, such as one that called `window.close()`.
    fn drop_target(&self, conn: &Arc<WsConnection>, session_id: &str) {
        let mut running = lock(&self.running);
        let Some(running) = running
            .as_mut()
            .filter(|running| Arc::ptr_eq(&running.conn, conn))
        else {
            return;
        };
        let at = running
            .tabs
            .views()
            .iter()
            .position(|tab| tab.page.session_id == session_id);
        if let Some(at) = at {
            if running.tabs.views().len() == 1 {
                running.tabs = Tabs::default();
            } else {
                running.tabs.close(at);
            }
        }
        conn.forget_session(session_id);
    }

    /// Whether the browser may quit. While the person holds it no step comes, so that time does not count.
    fn is_idle(&self) -> bool {
        if self.agent.borrow().held_by_person() {
            self.touch();
        }
        lock(&self.last_used).elapsed() >= IDLE
    }

    fn start_reaper(self: &Arc<Self>, conn: &Arc<WsConnection>) {
        let session = Arc::downgrade(self);
        let conn = Arc::downgrade(conn);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(REAP_EVERY).await;
                let (Some(session), Some(conn)) = (session.upgrade(), conn.upgrade()) else {
                    break;
                };
                if session
                    .connection()
                    .is_none_or(|live| !Arc::ptr_eq(&live, &conn))
                {
                    break;
                }
                if session.is_idle() {
                    tracing::info!(target: SCOPE, "agent browser idle, stopping");
                    session.shutdown().await;
                    break;
                }
            }
        });
    }

    /// Closes the browser, then makes sure the process and its helpers are gone.
    pub async fn shutdown(&self) {
        let _launch = self.launching.lock().await;
        let Some(running) = lock(&self.running).take() else {
            return;
        };
        stop(running, &self.data_dir).await;
    }
}

async fn stop(mut running: Running, data_dir: &Path) {
    let _ = tokio::time::timeout(
        CLOSE_WAIT,
        running.conn.call_browser("Browser.close", json!({})),
    )
    .await;
    let mut exited = false;
    if let Some(child) = running.child.as_mut() {
        exited = matches!(
            tokio::time::timeout(EXIT_WAIT, child.wait()).await,
            Ok(Ok(_))
        );
    }
    kill_tree(running.pid, exited).await;
    let _ = fs::remove_file(pid_file(data_dir));
}

/// Attaches every page the browser makes, popups too, and forgets the ones that go.
fn follow_targets(session: Weak<ChromeSession>, conn: Arc<WsConnection>) {
    let mut attached = conn.subscribe_browser("Target.attachedToTarget");
    let mut detached = conn.subscribe_browser("Target.detachedFromTarget");
    tokio::spawn(async move {
        loop {
            tokio::select! {
                event = attached.recv() => match event {
                    Ok(params) => {
                        let Some(owner) = session.upgrade() else { break };
                        let conn = conn.clone();
                        tokio::spawn(async move { attach_page(&owner, &conn, &params).await });
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                event = detached.recv() => match event {
                    Ok(params) => {
                        let Some(owner) = session.upgrade() else { break };
                        if let Some(session_id) = params["sessionId"].as_str() {
                            owner.drop_target(&conn, session_id);
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
    });
}

/// Guards a newly attached top-level target and resumes it. A page whose guard fails is closed.
async fn attach_page(owner: &ChromeSession, conn: &Arc<WsConnection>, params: &Value) {
    let Some(session_id) = params["sessionId"].as_str() else {
        return;
    };
    let info = &params["targetInfo"];
    let target_id = info["targetId"].as_str().unwrap_or_default().to_owned();
    let page = WsSession {
        conn: conn.clone(),
        session_id: session_id.to_owned(),
    };
    let guarded = guard_target(&page, &owner.hosts).await;
    if info["type"].as_str() != Some("page") {
        if guarded {
            let _ = page
                .call("Runtime.runIfWaitingForDebugger", json!({}))
                .await;
        } else {
            tracing::warn!(target: SCOPE, "refusing to resume unguarded non-page target");
            conn.forget_session(session_id);
            if !target_id.is_empty() {
                let _ = conn
                    .call_browser("Target.closeTarget", json!({ "targetId": target_id }))
                    .await;
            }
        }
        return;
    }
    let tab = Tab {
        target_id: target_id.clone(),
        page: page.clone(),
        dialogs: dialogs::watch(Arc::new(page.clone())),
        trace: Arc::new(Mutex::new(Trace::default())),
    };
    trace::pump(Arc::new(page.clone()), tab.trace.clone());
    guard_responses(page.clone(), conn.clone(), target_id.clone());
    for domain in ["Page", "Runtime", "Network", "DOM", "Accessibility"] {
        let _ = page.call(&format!("{domain}.enable"), json!({})).await;
    }
    if !guarded || !owner.adopt(conn, tab) {
        conn.forget_session(session_id);
        let _ = conn
            .call_browser("Target.closeTarget", json!({ "targetId": target_id }))
            .await;
        return;
    }
    let _ = page
        .call("Runtime.runIfWaitingForDebugger", json!({}))
        .await;
}

/// Turns the request guard on for a target and for the frames and workers it starts later.
async fn guard_target(page: &WsSession, hosts: &Arc<HostCheck>) -> bool {
    guard_requests(Arc::new(page.clone()), hosts.clone());
    follow_children(page.clone(), hosts.clone());
    let fetch = page
        .call(
            "Fetch.enable",
            json!({ "patterns": [{ "urlPattern": "*", "requestStage": "Request" }] }),
        )
        .await;
    let _ = page
        .call(
            "Target.setAutoAttach",
            json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
        )
        .await;
    fetch.is_ok()
}

/// Out-of-process frames and workers attach to their page's session; each gets the guard, then runs.
fn follow_children(parent: WsSession, hosts: Arc<HostCheck>) {
    let mut attached = parent.subscribe("Target.attachedToTarget");
    tokio::spawn(async move {
        loop {
            match attached.recv().await {
                Ok(params) => {
                    let Some(session_id) = params["sessionId"].as_str() else {
                        continue;
                    };
                    let child = WsSession {
                        conn: parent.conn.clone(),
                        session_id: session_id.to_owned(),
                    };
                    let child_target = params["targetInfo"]["targetId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let hosts = hosts.clone();
                    tokio::spawn(async move {
                        if guard_target(&child, &hosts).await {
                            let _ = child
                                .call("Runtime.runIfWaitingForDebugger", json!({}))
                                .await;
                        } else {
                            tracing::warn!(target: SCOPE, "refusing to resume unguarded child target");
                            child.conn.forget_session(&child.session_id);
                            if !child_target.is_empty() {
                                let _ = child
                                    .conn
                                    .call_browser(
                                        "Target.closeTarget",
                                        json!({ "targetId": child_target }),
                                    )
                                    .await;
                            }
                        }
                    });
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(target: SCOPE, skipped, "child target attach events lagged");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// Reads Chrome's stderr to its DevTools address, keeping the first lines in case it exits instead.
/// The rest is read and dropped, so Chrome never blocks on a full pipe.
async fn devtools_endpoint(
    stderr: impl AsyncRead + Unpin + Send + 'static,
) -> Result<String, String> {
    let (found, answer) = oneshot::channel();
    tokio::spawn(async move {
        let listening =
            Regex::new(r"DevTools listening on (ws://127\.0\.0\.1:\d+/devtools/browser/\S+)").ok();
        let mut lines = BufReader::new(stderr).lines();
        let mut head = String::new();
        let mut found = Some(found);
        while let Ok(Some(line)) = lines.next_line().await {
            if found.is_none() {
                continue;
            }
            let endpoint = listening
                .as_ref()
                .and_then(|pattern| pattern.captures(&line))
                .and_then(|captures| captures.get(1))
                .map(|capture| capture.as_str().to_owned());
            if let Some(endpoint) = endpoint {
                if let Some(found) = found.take() {
                    let _ = found.send(Ok(endpoint));
                }
            } else if head.len() < STDERR_KEEP {
                head.push_str(&line);
                head.push('\n');
            }
        }
        if let Some(found) = found {
            head.truncate(floor_char_boundary(&head, STDERR_KEEP));
            let _ = found.send(Err(head));
        }
    });
    answer
        .await
        .unwrap_or_else(|_| Err("Chrome's output closed".to_owned()))
}

fn floor_char_boundary(text: &str, limit: usize) -> usize {
    let mut cut = limit.min(text.len());
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    cut
}

async fn drain(stream: impl AsyncRead + Unpin) {
    let mut lines = BufReader::new(stream).lines();
    while let Ok(Some(_)) = lines.next_line().await {}
}

fn unavailable(message: &str) -> Value {
    pages::failure("pane_unavailable", Some(message))
}

/// Why Chrome quit before it was ready. A sandbox that cannot start has its own code, which turns the browser off.
fn startup_failure(head: &str) -> Value {
    if chrome_sandbox::is_sandbox_failure(head) {
        tracing::warn!(target: SCOPE, "Chrome could not start its sandbox: {}", first_line(head));
        return pages::failure("sandbox_blocked", None);
    }
    unavailable(&explain_exit(head))
}

fn first_line(head: &str) -> String {
    head.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .chars()
        .take(400)
        .collect()
}

/// Chrome's own words when it quit before it was ready, led by what the user can do about it.
fn explain_exit(head: &str) -> String {
    let first = first_line(head);
    if head.contains("error while loading shared libraries") {
        format!("Chrome for Testing needs a system library that is missing. Chrome said: {first}")
    } else {
        format!("Chrome for Testing stopped before it was ready. Chrome said: {first}")
    }
}

fn pid_file(data_dir: &Path) -> PathBuf {
    data_dir.join("browser").join(PID_FILE)
}

#[cfg(unix)]
fn private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)
}

/// Whether a running process is the agent's Chrome from this data folder, read from its command line.
fn is_our_chrome(command_line: &str, record: &PidRecord, data_dir: &Path) -> bool {
    let inside = Path::new(&record.binary).starts_with(install_root(data_dir))
        && Path::new(&record.profile) == profile_dir(data_dir);
    inside
        && command_line.contains(&record.binary)
        && command_line.contains(&format!("--user-data-dir={}", record.profile))
}

#[cfg(target_os = "linux")]
async fn command_line(pid: u32) -> Option<String> {
    let raw = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(String::from_utf8_lossy(&raw).replace('\0', " "))
}

#[cfg(target_os = "macos")]
async fn command_line(pid: u32) -> Option<String> {
    let pid = pid.to_string();
    let args = ["-ww", "-o", "command=", "-p", pid.as_str()];
    let out = draggy_tools::spawn::exec_hidden("/bin/ps", &args, |_| {})
        .await
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
async fn command_line(_pid: u32) -> Option<String> {
    None
}

/// Ends an agent Chrome a crashed run left behind, after checking the process is still ours.
pub async fn sweep_stale_process(data_dir: &Path) {
    let file = pid_file(data_dir);
    let Ok(raw) = fs::read(&file) else {
        return;
    };
    let _ = fs::remove_file(&file);
    let Ok(record) = serde_json::from_slice::<PidRecord>(&raw) else {
        return;
    };
    if !pid_alive(record.pid) {
        return;
    }
    let ours = command_line(record.pid)
        .await
        .is_some_and(|line| is_our_chrome(&line, &record, data_dir));
    if ours {
        tracing::info!(target: SCOPE, "stale agent browser stopped");
        kill_tree(record.pid, false).await;
    }
}

#[cfg(test)]
mod tests {
    use super::super::session_state::{HandoffInfo, HandoffKind};
    use super::*;

    #[test]
    fn chrome_starts_sandboxed_on_loopback_with_its_own_profile() {
        let args: Vec<String> = launch_args(Path::new("/data/browser/agent-profile"))
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        for flag in [
            "--headless=new",
            "--remote-debugging-address=127.0.0.1",
            "--remote-debugging-port=0",
            "--user-data-dir=/data/browser/agent-profile",
            "--disable-background-networking",
        ] {
            assert!(args.iter().any(|arg| arg == flag), "{flag}");
        }
        for flag in [
            "--no-sandbox",
            "--remote-allow-origins",
            "--disable-web-security",
        ] {
            assert!(!args.iter().any(|arg| arg.starts_with(flag)), "{flag}");
        }
        assert_eq!(
            args.iter().any(|arg| arg == "--use-mock-keychain"),
            cfg!(target_os = "macos")
        );
        assert_eq!(
            args.iter().any(|arg| arg == "--disable-dev-shm-usage"),
            cfg!(target_os = "linux")
        );
    }

    #[test]
    fn startup_failures_name_the_sandbox_or_the_library() {
        let sandbox = startup_failure(
            "[1:1:FATAL:zygote_host_impl_linux.cc(145)] No usable sandbox! If you are running on Ubuntu 23.10+\n",
        );
        assert_eq!(sandbox["error"]["code"], "sandbox_blocked");
        let library = explain_exit(
            "chrome: error while loading shared libraries: libnss3.so: cannot open shared object file\n",
        );
        assert!(library.contains("system library"));
        assert!(library.contains("libnss3.so"));
        assert!(explain_exit("").contains("stopped before it was ready"));
    }

    #[tokio::test]
    async fn the_devtools_address_is_read_from_stderr() {
        let text =
            "noise\nDevTools listening on ws://127.0.0.1:41234/devtools/browser/0a-b\nmore\n";
        let endpoint = devtools_endpoint(std::io::Cursor::new(text.as_bytes().to_vec())).await;
        assert_eq!(
            endpoint,
            Ok("ws://127.0.0.1:41234/devtools/browser/0a-b".to_owned())
        );
        let remote = "DevTools listening on ws://0.0.0.0:41234/devtools/browser/x\n";
        let endpoint = devtools_endpoint(std::io::Cursor::new(remote.as_bytes().to_vec())).await;
        assert!(endpoint.is_err());
    }

    #[tokio::test]
    async fn an_early_exit_keeps_only_the_head_of_stderr() {
        let text = "x".repeat(STDERR_KEEP * 3) + "\n";
        let head = devtools_endpoint(std::io::Cursor::new(text.into_bytes()))
            .await
            .unwrap_err();
        assert!(head.len() <= STDERR_KEEP);
    }

    #[test]
    fn only_our_own_chrome_is_swept() {
        let data_dir = Path::new("/data");
        let binary = install_root(data_dir).join("1/chrome-linux64/chrome");
        let profile = profile_dir(data_dir);
        let record = PidRecord {
            pid: 42,
            binary: binary.to_string_lossy().into_owned(),
            profile: profile.to_string_lossy().into_owned(),
        };
        let line = format!(
            "{} --headless=new --user-data-dir={} about:blank",
            record.binary, record.profile
        );
        assert!(is_our_chrome(&line, &record, data_dir));
        assert!(!is_our_chrome("/usr/bin/vim notes.txt", &record, data_dir));
        let foreign = PidRecord {
            binary: "/usr/bin/google-chrome".to_owned(),
            ..record
        };
        let line = format!("/usr/bin/google-chrome --user-data-dir={}", foreign.profile);
        assert!(!is_our_chrome(&line, &foreign, data_dir));
    }

    #[test]
    fn the_browser_stays_while_the_person_has_it_or_is_asked_to() {
        type Change = fn(&mut AgentSession) -> bool;
        let held: [(&str, Change); 3] = [
            ("paused", AgentSession::pause),
            ("taken over", AgentSession::take_over),
            ("asked to sign in", |agent| {
                agent.needs_user(HandoffInfo {
                    kind: HandoffKind::Login,
                    host: "example.com".to_owned(),
                })
            }),
        ];
        let long_ago = Instant::now().checked_sub(IDLE * 3).unwrap();
        for (name, hold) in held {
            let (agent, watched) = watch::channel(AgentSession::new(true));
            let session = ChromeSession::new(Path::new("/data"), watched);
            agent.send_modify(|agent| {
                agent.begin_step("reading", None);
            });
            *lock(&session.last_used) = long_ago;
            assert!(session.is_idle(), "nobody holds it before it is {name}");
            agent.send_if_modified(hold);
            assert!(!session.is_idle(), "{name}");
            agent.send_if_modified(AgentSession::resume);
            assert!(
                !session.is_idle(),
                "the idle time starts over after it was {name}"
            );
            *lock(&session.last_used) = long_ago;
            assert!(session.is_idle(), "left alone after it was {name}");
        }
    }

    #[tokio::test]
    async fn without_an_install_the_agent_hears_it_is_not_set_up() {
        let dir = tempfile::tempdir().unwrap();
        let (_agent, watched) = watch::channel(AgentSession::new(true));
        let session = Arc::new(ChromeSession::new(dir.path(), watched));
        let failed = session.ensure_active_tab().await.err().unwrap();
        assert_eq!(failed["error"]["code"], "driver_not_installed");
        assert!(session.page().is_none());
        assert!(session.list_tabs().await.is_empty());
        assert!(!session.select_tab(0));
        session.shutdown().await;
    }

    #[tokio::test]
    async fn a_stale_record_for_another_process_is_only_deleted() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("browser")).unwrap();
        let record = PidRecord {
            pid: draggy_tools::spawn::current_pid(),
            binary: "/usr/bin/true".to_owned(),
            profile: "/tmp/elsewhere".to_owned(),
        };
        fs::write(pid_file(dir.path()), serde_json::to_vec(&record).unwrap()).unwrap();
        sweep_stale_process(dir.path()).await;
        assert!(!pid_file(dir.path()).exists());
    }
}
