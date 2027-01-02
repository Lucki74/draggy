//! The servers Draggy runs: starting each one, calling its tools and stopping it. Processes and HTTP come in through
//! traits, so tests answer with scripts. A call runs on a `LinkHandle`, outside the lock on `Servers`.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use crate::catalogue::{Config as CatalogueConfig, Entry, command_for, missing_requirements};
use crate::definition::{
    Definition, LocalDefinition, RemoteCredentials, ServerConfig, api_key_headers, definition_for,
    direct_definition,
};
use crate::http::{
    PROTOCOL_VERSION, Transport, TransportError, announces_tools, is_event_stream, loggable,
    message_of_line,
};
use crate::js::{stringify, to_js_string, trim, truthy, utf16_len, utf16_prefix};
use crate::lines::LineBuffer;
use crate::log::{Level, Log};
use crate::names::{qualified_name, scope_for};
use crate::net::{Http, NetError, answer_too_large};
use crate::ports::Ports;
use crate::process::{Launcher, Process};
use crate::provision::InstallCommand;
use crate::result::{render_tool_result, widget_uri};
use crate::signin::forget_sign_in;
use crate::stdio::{Conn, Health};

/// How many servers start at the same time when the app opens. Each is a program of its own that loads at once.
const STARTS_AT_ONCE: usize = 4;
/// How long a server may take to answer `initialize` and `tools/list`.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(60_000);

/// How long a remote server that is up may take to show that it still answers.
const REACH_TIMEOUT: Duration = Duration::from_secs(15);

/// How long any single tool call, or widget read, may take.
pub const CALL_TIMEOUT: Duration = Duration::from_millis(120_000);

/// How many pages of tools one server may list, since a server can always name another page.
const MAX_TOOL_PAGES: usize = 100;

/// The pause between two looks at a changed tool list. It doubles up to the second value while nothing is new.
const REFRESH_PAUSE: Duration = Duration::from_secs(1);
const MAX_REFRESH_PAUSE: Duration = Duration::from_secs(60);

/// The pause before a remote server's own stream is opened again. It doubles up to the second value, and starts over
/// after a stream that lasted that long.
const LISTEN_PAUSE: Duration = Duration::from_secs(5);
const MAX_LISTEN_PAUSE: Duration = Duration::from_secs(300);

/// How much markup a widget may be before it is treated as a mistake.
const MAX_WIDGET_CHARS: usize = 256 * 1024;

/// How much of the stderr tail goes into a handshake error.
const DETAIL_CHARS: usize = 400;

/// The client version a stdio server is told about. HTTP servers are told another; both are the reference's.
const STDIO_CLIENT_VERSION: &str = "1.1.6";
const HTTP_CLIENT_VERSION: &str = "2.0.0";

/// How long the client waits on a server: for the handshake, and for any one call. The reference values are the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub handshake: Duration,
    pub call: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            handshake: HANDSHAKE_TIMEOUT,
            call: CALL_TIMEOUT,
        }
    }
}

/// One server as the interface sees it. `ready` runs, `idle` starts again on its next call, and `error` does not work.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ServerState {
    pub id: String,
    pub status: &'static str,
    pub error: Option<String>,
    pub tools: Vec<ToolState>,
}

impl ServerState {
    /// Whether the model may be offered its tools.
    pub fn takes_calls(&self) -> bool {
        matches!(self.status, "ready" | "idle")
    }
}

/// One tool, with the name the model sees it by. A tool with no name leaves the key out, as the reference's JSON does.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Value>,
    pub qualified_name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<Value>,
    pub input_schema: Value,
}

/// Per-call options: the turn the call belongs to, and whether an interface may be read.
#[derive(Debug, Clone, PartialEq)]
pub struct CallOptions {
    pub cid: Option<String>,
    pub widgets: bool,
}

impl Default for CallOptions {
    fn default() -> Self {
        Self {
            cid: None,
            widgets: true,
        }
    }
}

/// The result of one tool call: either the text it answered with, or why it failed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CallOutcome {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<Widget>,
}

/// An interface a tool pointed at, with the markup read from its server.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Widget {
    pub uri: String,
    pub html: String,
}

impl CallOutcome {
    fn failed(error: String) -> Self {
        Self {
            success: false,
            text: None,
            error: Some(error),
            app: None,
        }
    }

    fn answered(text: String, widget: Option<Widget>) -> Self {
        let text = if !text.is_empty() {
            text
        } else if widget.is_some() {
            "(the tool answered with a widget)".to_owned()
        } else {
            "(the tool returned nothing)".to_owned()
        };

        Self {
            success: true,
            text: Some(text),
            error: None,
            app: widget,
        }
    }
}

/// A failure from either transport. `status` is set only when the server answered with an unhappy status.
#[derive(Debug, Clone, PartialEq)]
struct LinkError {
    message: String,
    status: Option<u16>,
    /// The answer was not read to its end. The transport does not know the server's name, so the caller adds it.
    too_large: bool,
}

impl LinkError {
    fn plain(message: String) -> Self {
        Self {
            message,
            status: None,
            too_large: false,
        }
    }

    fn from_transport(error: TransportError) -> Self {
        let status = match &error {
            TransportError::Status { status, .. } => Some(*status),
            _ => None,
        };
        Self {
            message: error.to_string(),
            status,
            too_large: matches!(error, TransportError::Net(NetError::TooLarge)),
        }
    }
}

type RemoteTransport<H> = Transport<H, RemoteCredentials<H>>;

/// The way a running server is talked to. A request changes the HTTP session, so remote calls take turns. A stdio server
/// answers by id, so its calls share the connection.
enum Link<H: Http, P: Process> {
    Http(tokio::sync::Mutex<Box<RemoteTransport<H>>>),
    Stdio(Conn<P>),
    /// A link whose answers the test controls: a request waits until the gate is opened.
    #[cfg(test)]
    Gate(Arc<Notify>),
}

impl<H: Http, P: Process> Link<H, P> {
    /// Waits for a turn on a remote server. A stdio server is ready at once, whoever else is waiting on it.
    async fn open(&self) -> OpenLink<'_, H, P> {
        match self {
            Self::Http(transport) => OpenLink::Http(transport.lock().await),
            Self::Stdio(conn) => OpenLink::Stdio(conn),
            #[cfg(test)]
            Self::Gate(gate) => OpenLink::Gate(gate),
        }
    }

    /// A turn on a remote server that nobody else is talking to right now.
    fn open_idle_remote(&self) -> Option<OpenLink<'_, H, P>> {
        match self {
            Self::Http(transport) => transport.try_lock().ok().map(OpenLink::Http),
            _ => None,
        }
    }
}

/// One caller's use of a link, held for as long as its requests belong together.
enum OpenLink<'a, H: Http, P: Process> {
    Http(tokio::sync::MutexGuard<'a, Box<RemoteTransport<H>>>),
    Stdio(&'a Conn<P>),
    #[cfg(test)]
    Gate(&'a Notify),
}

impl<H: Http + Clone + 'static, P: Process> OpenLink<'_, H, P> {
    fn transport(&self) -> &'static str {
        match self {
            Self::Http(_) => "http",
            Self::Stdio(_) => "stdio",
            #[cfg(test)]
            Self::Gate(_) => "gate",
        }
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, LinkError> {
        match self {
            Self::Http(transport) => transport
                .send(method, Some(params), limit)
                .await
                .map_err(LinkError::from_transport),
            Self::Stdio(conn) => conn
                .request(method, params, limit)
                .await
                .map_err(LinkError::plain),
            #[cfg(test)]
            Self::Gate(gate) => {
                gate.notified().await;
                Ok(json!({"content": [{"type": "text", "text": "done"}]}))
            }
        }
    }

    async fn notify(
        &mut self,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<(), LinkError> {
        match self {
            Self::Http(transport) => transport
                .notify(method, Some(params), limit)
                .await
                .map_err(LinkError::from_transport),
            Self::Stdio(conn) => {
                conn.notify(method, params);
                Ok(())
            }
            #[cfg(test)]
            Self::Gate(_) => Ok(()),
        }
    }

    async fn close(&mut self) {
        match self {
            Self::Http(transport) => transport.close().await,
            Self::Stdio(conn) => conn.stop().await,
            #[cfg(test)]
            Self::Gate(_) => {}
        }
    }
}

/// What a server was started from, kept to start it again after a crash.
struct Launch {
    definition: Definition,
    config: ServerConfig,
}

/// One server in the table. A stdio server that has exited stays here, and the next call to it starts it again.
struct Live<H: Http, P: Process> {
    id: String,
    launch: Arc<Launch>,
    tools: Arc<Mutex<Vec<Value>>>,
    link: Arc<Link<H, P>>,
    /// The process behind a stdio server. A remote server has none and counts as alive.
    health: Option<Health>,
    /// Told when the listed tools may be out of date.
    tools_changed: Arc<Notify>,
    stopped: tokio::sync::watch::Sender<bool>,
}

impl<H: Http, P: Process> Live<H, P> {
    fn alive(&self) -> bool {
        self.health.as_ref().is_none_or(Health::is_live)
    }

    /// The process error that left the server unusable, if there was one.
    fn failure(&self) -> Option<String> {
        self.health.as_ref()?.failure()
    }
}

fn lock_tools(tools: &Mutex<Vec<Value>>) -> MutexGuard<'_, Vec<Value>> {
    tools.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps one server's listed tools as the server has them now, until it stops.
struct ToolWatch<H: Http, P: Process> {
    id: String,
    link: Arc<Link<H, P>>,
    tools: Arc<Mutex<Vec<Value>>>,
    /// Told when the listed tools may be out of date.
    stale: Arc<Notify>,
    stopped: tokio::sync::watch::Receiver<bool>,
    log: Arc<dyn Log>,
    limit: Duration,
    /// Told when the list is a new one, so the owner can report it.
    changed: Arc<Notify>,
    /// Set for a remote server that says it announces changes.
    announcer: Option<H>,
}

impl<H: Http + Clone + 'static, P: Process> ToolWatch<H, P> {
    async fn run(self) {
        let mut stopped = self.stopped.clone();
        tokio::select! {
            // An error means the server table is gone, which ends the watch as a stop does.
            _ = stopped.wait_for(|stop| *stop) => {}
            _ = async { tokio::join!(self.follow(), self.listen()) } => {}
        }
    }

    /// Hears a remote server that announces a change on its own, for as long as it offers a stream for that.
    async fn listen(&self) {
        let Some(http) = &self.announcer else {
            return;
        };
        let mut pause = LISTEN_PAUSE;
        let mut broken = false;
        loop {
            let (request, replies) = match &*self.link {
                Link::Http(transport) => {
                    let transport = transport.lock().await;
                    let request = transport.listen_request(self.limit).await;
                    let replies = transport.replies(&request);
                    (request, replies)
                }
                _ => return,
            };
            let lines = Mutex::new(LineBuffer::default());
            let hear = |text: &str| {
                let complete = lines
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(text);
                for message in complete.iter().filter_map(|line| message_of_line(line)) {
                    if announces_tools(&message) {
                        self.stale.notify_one();
                    }
                    replies.answer(&message);
                }
            };
            let opened = tokio::time::Instant::now();
            match http.listen(request, &hear).await {
                Ok(answer) if answer.ok() => {
                    if !is_event_stream(answer.header("content-type")) {
                        return;
                    }
                    // Whatever changed until the next stream is open goes unheard, so the list is read again.
                    self.stale.notify_one();
                    broken = false;
                }
                // The session or the token can be a new one next time, and a busy server can recover.
                Ok(answer) if !matches!(answer.status, 401 | 404 | 408 | 429 | 500..) => return,
                Ok(_) => {}
                Err(_) => broken = true,
            }
            if opened.elapsed() >= MAX_LISTEN_PAUSE {
                pause = LISTEN_PAUSE;
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(MAX_LISTEN_PAUSE);
            // A server that broke off is often restarting, so the list is read again with each new try, not at once.
            if broken {
                self.stale.notify_one();
            }
        }
    }

    async fn follow(&self) {
        let mut pause = REFRESH_PAUSE;
        loop {
            self.stale.notified().await;
            let listed = list_tools(&mut self.link.open().await, self.limit).await;
            pause = if self.adopt(listed) {
                REFRESH_PAUSE
            } else {
                (pause * 2).min(MAX_REFRESH_PAUSE)
            };
            // A server that announces a change on every look would otherwise be asked without end.
            tokio::time::sleep(pause).await;
        }
    }

    /// Takes over a complete list that differs from the one held. An incomplete one never replaces it.
    fn adopt(&self, listed: Result<Listed, LinkError>) -> bool {
        let reason = match listed {
            Ok(Listed { tools, cut: None }) => {
                let mut held = lock_tools(&self.tools);
                if *held == tools {
                    return false;
                }
                *held = tools;
                self.log.line(
                    Level::Info,
                    &scope_for(&self.id),
                    "tools changed",
                    json!({"server": self.id, "tools": held.len()}),
                );
                self.changed.notify_one();
                return true;
            }
            Ok(Listed {
                cut: Some(reason), ..
            }) => reason,
            Err(error) => error.message,
        };
        self.log.line(
            Level::Warn,
            &scope_for(&self.id),
            "could not refresh tools",
            json!({"server": self.id, "reason": loggable(&reason)}),
        );
        false
    }
}

/// The call path of a running server. It holds only the link, so `Servers` is free while a call is in flight.
pub struct LinkHandle<H: Http, P: Process> {
    id: String,
    link: Arc<Link<H, P>>,
    stopped: tokio::sync::watch::Receiver<bool>,
    log: Arc<dyn Log>,
    limits: Limits,
}

impl<H: Http, P: Process> Clone for LinkHandle<H, P> {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            link: self.link.clone(),
            stopped: self.stopped.clone(),
            log: self.log.clone(),
            limits: self.limits,
        }
    }
}

impl<H: Http + Clone + 'static, P: Process> LinkHandle<H, P> {
    /// Calls a tool and turns its answer into text. A server stopped mid-call answers with an error.
    pub async fn call_tool(&self, tool: &str, args: Value, options: &CallOptions) -> CallOutcome {
        let scope = scope_for(&self.id);
        let mut link = self.link.open().await;
        let transport = link.transport();
        let started = Instant::now();
        self.log.line(
            Level::Info,
            &scope,
            "tool call",
            with_cid(
                json!({"server": self.id, "transport": transport, "toolName": tool, "argHash": arg_hash(&args)}),
                &options.cid,
            ),
        );

        let params =
            json!({"name": tool, "arguments": if truthy(Some(&args)) { args } else { json!({}) }});
        match self.send(&mut link, "tools/call", params).await {
            Ok(result) => {
                let text = render_tool_result(&result);
                let duration_ms = elapsed_ms(started);

                // `isError` means the tool failed, as distinct from the call failing. Both are worth reporting.
                if truthy(result.get("isError")) {
                    self.log.line(
                        Level::Warn,
                        &scope,
                        "tool returned an error",
                        with_cid(
                            json!({
                                "server": self.id,
                                "transport": transport,
                                "toolName": tool,
                                "durMs": duration_ms,
                                "resultChars": utf16_len(&text),
                                "isError": true,
                            }),
                            &options.cid,
                        ),
                    );
                    let error = if text.is_empty() {
                        "The tool reported an error.".to_owned()
                    } else {
                        text
                    };
                    return CallOutcome::failed(error);
                }

                let uri = if options.widgets {
                    widget_uri(&result)
                } else {
                    None
                };
                let widget = match uri {
                    Some(uri) => self
                        .read_widget(&mut link, transport, &uri)
                        .await
                        .map(|html| Widget { uri, html }),
                    None => None,
                };

                let result_chars = if text.is_empty() { 0 } else { utf16_len(&text) };
                self.log.line(
                    Level::Info,
                    &scope,
                    "tool finished",
                    with_cid(
                        json!({
                            "server": self.id,
                            "transport": transport,
                            "toolName": tool,
                            "durMs": duration_ms,
                            "resultChars": result_chars,
                            "isError": false,
                        }),
                        &options.cid,
                    ),
                );
                CallOutcome::answered(text, widget)
            }
            Err(error) => {
                self.log.line(
                    Level::Error,
                    &scope,
                    "tool call threw",
                    with_cid(
                        json!({
                            "server": self.id,
                            "transport": transport,
                            "toolName": tool,
                            "durMs": elapsed_ms(started),
                            "isError": true,
                            "reason": error.message,
                        }),
                        &options.cid,
                    ),
                );
                CallOutcome::failed(error.message)
            }
        }
    }

    /// One request on the open link. Gives up as soon as the server is stopped.
    async fn send(
        &self,
        link: &mut OpenLink<'_, H, P>,
        method: &str,
        params: Value,
    ) -> Result<Value, LinkError> {
        let mut stopped = self.stopped.clone();
        tokio::select! {
            biased;
            _ = stopped.wait_for(|stop| *stop) => {
                Err(LinkError::plain(was_stopped(&self.id)))
            }
            result = link.request(method, params, self.limits.call) => result.map_err(|error| {
                if error.too_large {
                    LinkError::plain(answer_too_large(&self.id))
                } else {
                    error
                }
            }),
        }
    }

    async fn read_widget(
        &self,
        link: &mut OpenLink<'_, H, P>,
        transport: &str,
        uri: &str,
    ) -> Option<String> {
        let resource = match self.send(link, "resources/read", json!({"uri": uri})).await {
            Ok(resource) => resource,
            Err(error) => {
                self.log.line(
                    Level::Warn,
                    &scope_for(&self.id),
                    "could not read widget",
                    json!({"server": self.id, "transport": transport, "reason": error.message}),
                );
                return None;
            }
        };

        // Prefer the part that says it is HTML; fall back to the first with any text, since not every server sets a mime type.
        let empty = Vec::new();
        let contents = resource
            .get("contents")
            .and_then(Value::as_array)
            .unwrap_or(&empty);
        let with_text: Vec<&Value> = contents
            .iter()
            .filter(|one| {
                one.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| !trim(text).is_empty())
            })
            .collect();
        let html = with_text
            .iter()
            .find(|one| mime_of(one).contains("html"))
            .or(with_text.first())
            .copied()?;

        let markup = to_js_string(html.get("text").unwrap_or(&Value::Null));
        let chars = utf16_len(&markup);
        if chars > MAX_WIDGET_CHARS {
            self.log.line(
                Level::Warn,
                &scope_for(&self.id),
                "widget too large to show",
                json!({"server": self.id, "transport": transport, "chars": chars}),
            );
            return None;
        }

        Some(markup)
    }
}

/// Keeps the starts and stops of one server in order.
struct Gate {
    /// Held by the one start or stop that is under way.
    turn: tokio::sync::Mutex<()>,
    /// Counts the stops. A start that sees a new one ends.
    stops: tokio::sync::watch::Sender<u64>,
}

/// The servers in the order they were first asked for, and a gate for each one ever started, in that order too.
struct Table<H: Http, P: Process> {
    live: Vec<Live<H, P>>,
    gates: Vec<(String, Arc<Gate>)>,
}

impl<H: Http, P: Process> Table<H, P> {
    fn gate(&mut self, id: &str) -> Arc<Gate> {
        if let Some((_, gate)) = self.gates.iter().find(|(name, _)| name == id) {
            return Arc::clone(gate);
        }
        let gate = Arc::new(Gate {
            turn: tokio::sync::Mutex::new(()),
            stops: tokio::sync::watch::channel(0).0,
        });
        self.gates.push((id.to_owned(), Arc::clone(&gate)));
        gate
    }

    /// Puts a server in its place. Which one is ready first changes from start to start, and the tools the model is told
    /// about should not move with it.
    fn add(&mut self, live: Live<H, P>) {
        self.live.push(live);
        let gates = &self.gates;
        self.live
            .sort_by_key(|live| gates.iter().position(|(id, _)| *id == live.id));
    }

    fn running(&self, id: &str) -> Option<&Live<H, P>> {
        self.live.iter().find(|live| live.id == id && live.alive())
    }

    fn crashed(&self, id: &str) -> Option<&Live<H, P>> {
        self.live.iter().find(|live| live.id == id && !live.alive())
    }
}

/// The package installs under way.
#[derive(Default)]
struct Installs {
    /// Held by the one that runs, since all packages share one folder.
    turn: tokio::sync::Mutex<()>,
    /// The packages asked for. Until its install ends, a package can look whole and not be.
    unfinished: Mutex<Vec<String>>,
}

impl Installs {
    fn unfinished(&self) -> MutexGuard<'_, Vec<String>> {
        self.unfinished
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Every server, by id. Nothing here waits on a server while it holds the table, so one that is slow to start or to
/// answer holds up only its own calls.
pub struct Servers<H: Http, L: Launcher> {
    http: H,
    launcher: L,
    log: Arc<dyn Log>,
    ports: Ports,
    limits: Limits,
    table: Mutex<Table<H, L::Process>>,
    installs: Arc<Installs>,
    changed: Arc<Notify>,
}

impl<H: Http + Clone + 'static, L: Launcher> Servers<H, L> {
    /// The vault, the provisioner and the clock come in through `ports`, so the host decides where secrets and packages live.
    pub fn new(http: H, launcher: L, log: Arc<dyn Log>, ports: Ports) -> Self {
        Self {
            http,
            launcher,
            log,
            ports,
            limits: Limits::default(),
            table: Mutex::new(Table {
                live: Vec::new(),
                gates: Vec::new(),
            }),
            installs: Arc::default(),
            changed: Arc::new(Notify::new()),
        }
    }

    fn table(&self) -> MutexGuard<'_, Table<H, L::Process>> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replaces the reference limits, for tests that should not wait on them.
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Every server that takes calls or failed while running, with its tools.
    pub fn list(&self) -> Vec<ServerState> {
        self.table().live.iter().map(state_of).collect()
    }

    /// Notified when the list changes without the owner asking: a server ended, was started again by a call, or offers
    /// other tools.
    pub fn changes(&self) -> Arc<Notify> {
        Arc::clone(&self.changed)
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.table().running(id).is_some()
    }

    /// Starts a server and completes its handshake. Never fails: a server that will not run is a message in the interface.
    /// A server already running is returned as it is.
    pub async fn start(&self, id: &str, config: &ServerConfig) -> ServerState {
        if let Some(live) = self.table().running(id) {
            return state_of(live);
        }

        let Some(definition) = definition_for(id, config) else {
            return failed(id, format!("There is no server called \"{id}\"."));
        };
        self.launch(id, Some((definition, config))).await
    }

    /// Whether a server answers now. One that is not up is started. A remote one that is up is asked for its tools, and
    /// stays listed when it gives no answer, since its next call asks again.
    pub async fn reach(&self, id: &str, config: &ServerConfig) -> ServerState {
        let listed = {
            let table = self.table();
            table.running(id).map(|live| {
                let needs_key = live.launch.definition.declares_env();
                (state_of(live), Arc::clone(&live.link), needs_key)
            })
        };
        let Some((state, link, needs_key)) = listed else {
            return self.start(id, config).await;
        };
        // A server in the middle of a call is there, and a local one is as long as its program runs.
        let Some(mut link) = link.open_idle_remote() else {
            return state;
        };
        match list_tools(&mut link, REACH_TIMEOUT).await {
            Ok(_) => state,
            Err(error) => failed(id, remote_problem(error, needs_key)),
        }
    }

    /// Starts servers side by side, [`STARTS_AT_ONCE`] at a time and in this order, so one that is slow to answer does
    /// not hold up the rest. `started` is called after each one, whether it runs or not.
    pub async fn start_all(
        &self,
        servers: &[(String, ServerConfig)],
        started: impl Fn() + Send + Sync,
    ) {
        let waiting = Mutex::new(servers.iter());
        let lanes: [_; STARTS_AT_ONCE] =
            std::array::from_fn(|_| self.start_waiting(&waiting, &started));
        let [a, b, c, d] = lanes;
        tokio::join!(a, b, c, d);
    }

    /// Starts one waiting server after another until none is left.
    async fn start_waiting(
        &self,
        waiting: &Mutex<std::slice::Iter<'_, (String, ServerConfig)>>,
        started: &(impl Fn() + Sync),
    ) {
        loop {
            let next = waiting
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .next();
            let Some((id, config)) = next else {
                return;
            };
            self.start(id, config).await;
            started();
        }
    }

    /// Starts a server an editor defined, by its program or URL alone, so an id such as `github` never picks up the
    /// catalogue's server of that name.
    pub async fn start_direct(&self, id: &str, config: &ServerConfig) -> ServerState {
        if let Some(live) = self.table().running(id) {
            return state_of(live);
        }
        let Some(definition) = direct_definition(id, config) else {
            return failed(id, "The server names no program and no URL.".to_owned());
        };
        self.launch(id, Some((definition, config))).await
    }

    /// Starts a server and lists it once it is ready, in place of a crashed one of the same id. Without a definition it
    /// starts a crashed server again. Starts of one server take turns, so the ones behind the first find it running.
    async fn launch(&self, id: &str, wanted: Option<(Definition, &ServerConfig)>) -> ServerState {
        let gate = self.table().gate(id);
        let mut stops = gate.stops.subscribe();
        let _turn = tokio::select! {
            biased;
            _ = stops.changed() => return failed(id, was_stopped(id)),
            turn = gate.turn.lock() => turn,
        };

        let wanted = wanted.map(|(definition, config)| {
            Arc::new(Launch {
                definition,
                config: config.clone(),
            })
        });
        let launch = {
            let table = self.table();
            if let Some(live) = table.running(id) {
                return state_of(live);
            }
            wanted.or_else(|| Some(Arc::clone(&table.crashed(id)?.launch)))
        };
        let Some(launch) = launch else {
            return failed(id, not_running(id));
        };

        let started = self.bring_up(id, &launch, &mut stops).await;
        let late = {
            let mut table = self.table();
            // A stop counts itself while it holds the table, so none can slip in between this look and the listing.
            if stops.has_changed().unwrap_or(true) {
                started.ok()
            } else {
                table.live.retain(|live| live.id != id);
                return match started {
                    Ok(live) => {
                        let mut state = state_of(&live);
                        // One that ended right after its start did start. The crash is announced like any other.
                        if state.status == "idle" {
                            state.status = "ready";
                        }
                        table.add(live);
                        state
                    }
                    Err(error) => failed(id, error),
                };
            }
        };
        if let Some(live) = late {
            live.stopped.send_replace(true);
            live.link.open().await.close().await;
        }
        failed(id, was_stopped(id))
    }

    async fn bring_up(
        &self,
        id: &str,
        launch: &Arc<Launch>,
        stops: &mut tokio::sync::watch::Receiver<u64>,
    ) -> Result<Live<H, L::Process>, String> {
        let requirements = launch.definition.requirements();
        let catalogue_config = launch.config.catalogue_config();
        let missing = missing_requirements(Some(&requirements), &catalogue_config);
        if !missing.is_empty() {
            return Err(format!("Not configured yet: {}.", missing.join(", ")));
        }

        if requirements.transport.as_deref() == Some("http") {
            return self.start_remote(id, launch, stops).await;
        }

        if let Definition::Local(local) = &launch.definition {
            return self
                .start_local(id, launch, local, &catalogue_config, stops)
                .await;
        }

        self.start_stdio(id, launch, &requirements, &catalogue_config, stops)
            .await
    }

    /// Stops a server that is listed or starting. Its exit is logged as a stop by the time this returns.
    pub async fn stop(&self, id: &str) -> bool {
        let (gate, live) = {
            let mut table = self.table();
            let gate = table.gate(id);
            gate.stops.send_modify(|count| *count += 1);
            let listed = table.live.iter().position(|live| live.id == id);
            (gate, listed.map(|index| table.live.remove(index)))
        };
        if let Some(live) = &live {
            live.stopped.send_replace(true);
        }
        // A start under way gives its turn back once its process or session is gone.
        let _turn = gate.turn.lock().await;
        if let Some(live) = live {
            live.link.open().await.close().await;
        }
        true
    }

    /// Forgets a remote server's sign-in and stops it. The record goes first, so a stop never leaves a token behind.
    /// False when the sign-in is still stored.
    pub async fn sign_out(&self, id: &str) -> bool {
        let forgotten = forget_sign_in(&self.ports, id);
        self.stop(id).await;
        forgotten
    }

    /// Stops a server and starts it again with the same config.
    pub async fn restart(&self, id: &str, config: &ServerConfig) -> ServerState {
        self.stop(id).await;
        self.start(id, config).await
    }

    /// Stops every server, for quitting. Starts under way end first, so none of them is waited for in turn.
    pub async fn stop_all(&self) {
        let ids: Vec<String> = {
            let table = self.table();
            for (_, gate) in &table.gates {
                gate.stops.send_modify(|count| *count += 1);
            }
            table.gates.iter().map(|(id, _)| id.clone()).collect()
        };
        for id in ids {
            self.stop(&id).await;
        }
    }

    /// Calls a tool on a server and turns its answer into text.
    pub async fn call_tool(
        &self,
        server: &str,
        tool: &str,
        args: Value,
        options: &CallOptions,
    ) -> CallOutcome {
        match self.call_path(server, tool, options).await {
            Ok(link) => link.call_tool(tool, args, options).await,
            Err(refused) => refused,
        }
    }

    /// Where a call to `tool` goes. A server that has crashed is started again first, once, and one that is starting is
    /// waited for. The call itself is never repeated: one the server crashed on may have done its work.
    pub async fn call_path(
        &self,
        server: &str,
        tool: &str,
        options: &CallOptions,
    ) -> Result<LinkHandle<H, L::Process>, CallOutcome> {
        if let Some(link) = self.link(server) {
            return Ok(link);
        }

        let crashed = self.table().crashed(server).is_some();
        if crashed {
            self.log.line(
                Level::Info,
                &scope_for(server),
                "starting a crashed server again",
                with_cid(json!({"server": server, "toolName": tool}), &options.cid),
            );
        }
        let state = self.launch(server, None).await;
        let mut reason = not_running(server);
        if crashed {
            self.changed.notify_one();
            if let Some(error) = state.error {
                reason = format!(
                    "The {server} server had stopped and could not be started again: {error}"
                );
            }
        }
        if let Some(link) = self.link(server) {
            return Ok(link);
        }

        self.log.line(
            Level::Warn,
            &scope_for(server),
            "cannot call tool, server not running",
            with_cid(
                json!({"server": server, "transport": "none", "toolName": tool}),
                &options.cid,
            ),
        );
        Err(CallOutcome::failed(reason))
    }

    fn link(&self, id: &str) -> Option<LinkHandle<H, L::Process>> {
        let table = self.table();
        let live = table.running(id)?;
        Some(LinkHandle {
            id: live.id.clone(),
            link: live.link.clone(),
            stopped: live.stopped.subscribe(),
            log: self.log.clone(),
            limits: self.limits,
        })
    }

    async fn start_remote(
        &self,
        id: &str,
        launch: &Arc<Launch>,
        stops: &mut tokio::sync::watch::Receiver<u64>,
    ) -> Result<Live<H, L::Process>, String> {
        let Launch { definition, config } = &**launch;
        let url = definition.url().unwrap_or_default();
        let mut headers = api_key_headers(&config.env);
        headers.extend(config.headers.iter().cloned());
        let credentials = RemoteCredentials::new(
            self.http.clone(),
            self.ports.clone(),
            self.log.clone(),
            id,
            &url,
            headers,
        );
        let transport = Transport::new(self.http.clone(), url, credentials);

        let live = Live {
            id: id.to_owned(),
            launch: Arc::clone(launch),
            tools: Arc::default(),
            health: None,
            tools_changed: transport.tools_changed(),
            link: Arc::new(Link::Http(tokio::sync::Mutex::new(Box::new(transport)))),
            stopped: tokio::sync::watch::channel(false).0,
        };
        let started = Instant::now();

        let outcome = {
            let mut link = live.link.open().await;
            let shaken = tokio::select! {
                biased;
                _ = stops.changed() => None,
                shaken = self.handshake(id, &mut link, HTTP_CLIENT_VERSION) => Some(shaken),
            };
            let Some(shaken) = shaken else {
                link.close().await;
                return Err(was_stopped(id));
            };
            shaken
        };
        match outcome {
            Ok((hello, tools)) => {
                let summary = handshake_summary("http", id, &hello, tools.len(), started);
                self.watch_tools(&live, &hello, tools);
                self.log
                    .line(Level::Info, &scope_for(id), "connected", summary);
                Ok(live)
            }
            Err(error) => {
                let reason = if error.status.is_some() {
                    Value::Null
                } else {
                    json!(error.message)
                };
                self.log.line(
                    Level::Warn,
                    &scope_for(id),
                    "could not reach server",
                    json!({"server": id, "transport": "http", "status": error.status, "reason": reason}),
                );

                Err(remote_problem(error, definition.declares_env()))
            }
        }
    }

    async fn start_stdio(
        &self,
        id: &str,
        launch: &Arc<Launch>,
        requirements: &Entry,
        config: &CatalogueConfig,
        stops: &mut tokio::sync::watch::Receiver<u64>,
    ) -> Result<Live<H, L::Process>, String> {
        let Some(spec) = command_for(Some(requirements), config) else {
            return Err("Draggy has no command for that server.".to_owned());
        };

        let package = requirements.package.clone().unwrap_or_default();
        let entry = tokio::select! {
            biased;
            _ = stops.changed() => return Err(was_stopped(id)),
            entry = self.provide(id, &package) => entry?,
        };

        // Only the program's name and the number of arguments: paths and env values stay out of the log.
        self.log.line(
            Level::Info,
            &scope_for(id),
            "spawning server",
            json!({
                "server": id,
                "transport": "stdio",
                "command": self.launcher.program_name(),
                "argCount": 1 + spec.args.len(),
            }),
        );

        let mut args = Vec::with_capacity(spec.args.len() + 1);
        args.push(entry);
        args.extend(spec.args.iter().cloned());
        let process = self.launcher.spawn(&args, &spec.env)?;
        self.attach_stdio(id, launch, process, stops).await
    }

    /// Starts a program the user named. Only its file name reaches the log, never its path or env.
    async fn start_local(
        &self,
        id: &str,
        launch: &Arc<Launch>,
        local: &LocalDefinition,
        config: &CatalogueConfig,
        stops: &mut tokio::sync::watch::Receiver<u64>,
    ) -> Result<Live<H, L::Process>, String> {
        let program = Path::new(&local.command)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.log.line(
            Level::Info,
            &scope_for(id),
            "spawning server",
            json!({
                "server": id,
                "transport": "stdio",
                "command": program,
                "argCount": local.args.len(),
            }),
        );
        let process = self.launcher.spawn_program(
            &local.command,
            &local.args,
            &config.env,
            local.cwd.as_deref(),
        )?;
        self.attach_stdio(id, launch, process, stops).await
    }

    /// Runs the handshake of a started process.
    async fn attach_stdio(
        &self,
        id: &str,
        launch: &Arc<Launch>,
        process: L::Process,
        stops: &mut tokio::sync::watch::Receiver<u64>,
    ) -> Result<Live<H, L::Process>, String> {
        let conn = Conn::spawn(id, process, self.log.clone(), Arc::clone(&self.changed));
        let live = Live {
            id: id.to_owned(),
            launch: Arc::clone(launch),
            tools: Arc::default(),
            health: Some(conn.health()),
            tools_changed: conn.tools_changed(),
            link: Arc::new(Link::Stdio(conn)),
            stopped: tokio::sync::watch::channel(false).0,
        };
        let started = Instant::now();

        let outcome = {
            let mut link = live.link.open().await;
            let shaken = tokio::select! {
                biased;
                _ = stops.changed() => None,
                shaken = self.handshake(id, &mut link, STDIO_CLIENT_VERSION) => Some(shaken),
            };
            let Some(shaken) = shaken else {
                link.close().await;
                return Err(was_stopped(id));
            };
            shaken
        };
        match outcome {
            Ok((hello, tools)) => {
                let summary = handshake_summary("stdio", id, &hello, tools.len(), started);
                self.watch_tools(&live, &hello, tools);
                self.log
                    .line(Level::Info, &scope_for(id), "started", summary);
                Ok(live)
            }
            Err(error) => Err(self.fail_handshake(&live, error).await),
        }
    }

    /// The entry point of a server's package, installing the package first when it is not on disk yet.
    async fn provide(&self, id: &str, package: &str) -> Result<String, String> {
        let provisioner = self.ports.provisioner.as_ref();
        if !provisioner.ready() {
            return Err("Extensions are not ready yet.".to_owned());
        }

        let Some(command) = provisioner.install_command(package) else {
            return Err(
                "npm could not be found on this machine, and extensions are installed with it. Install Node.js and try again.".to_owned(),
            );
        };

        let unfinished = self
            .installs
            .unfinished()
            .iter()
            .any(|name| name == package);
        if !unfinished && let Some(entry) = provisioner.entry_point(package) {
            return Ok(entry);
        }

        let scope = scope_for(id);
        let fields = install_fields(&command);
        self.log.line(
            Level::Info,
            &scope,
            "installing server package",
            with_install(
                json!({"server": id, "transport": "stdio", "package": package}),
                &fields,
            ),
        );
        let started = Instant::now();

        // A start can be given up on, but an install cut short leaves a package that looks whole. So it runs to its end.
        let (npm, installs) = (
            Arc::clone(&self.ports.provisioner),
            Arc::clone(&self.installs),
        );
        let name = package.to_owned();
        installs.unfinished().push(name.clone());
        let install = tokio::spawn(async move {
            let _turn = installs.turn.lock().await;
            let outcome = if npm.entry_point(&name).is_some() {
                Ok(())
            } else {
                npm.install(&command).await
            };
            let mut unfinished = installs.unfinished();
            if let Some(index) = unfinished.iter().position(|held| *held == name) {
                unfinished.remove(index);
            }
            outcome
        });
        let installed = install.await.unwrap_or_else(|error| Err(error.to_string()));
        if let Err(detail) = installed {
            self.log.line(
                Level::Warn,
                &scope,
                "server package install failed",
                with_install(
                    json!({"server": id, "transport": "stdio", "package": package, "durMs": elapsed_ms(started), "detail": detail}),
                    &fields,
                ),
            );
            return Err(if detail.is_empty() {
                format!("{package} could not be installed.")
            } else {
                format!("{package} could not be installed: {detail}.")
            });
        }

        let Some(entry) = provisioner.entry_point(package) else {
            return Err(format!(
                "{package} installed but does not say which file to run."
            ));
        };

        self.log.line(
            Level::Info,
            &scope,
            "installed server package",
            with_install(
                json!({"server": id, "transport": "stdio", "package": package, "durMs": elapsed_ms(started)}),
                &fields,
            ),
        );
        Ok(entry)
    }

    /// The stdio handshake failed: stderr is usually the only account of why, so its tail goes into the error.
    async fn fail_handshake(&self, live: &Live<H, L::Process>, error: LinkError) -> String {
        let mut detail = String::new();

        if let Link::Stdio(conn) = &*live.link {
            detail = stderr_tail(&conn.stderr_text());
            conn.detach();
            if !conn.exit_logged() {
                self.log.line(
                    Level::Error,
                    "proc.mcp",
                    "server failed the handshake",
                    json!({
                        "server": live.id,
                        "transport": "stdio",
                        "reason": error.message,
                        "stderr": conn.stderr_dump(),
                    }),
                );
            }
            conn.join().await;
        }

        if detail.is_empty() {
            error.message
        } else {
            format!("{}: {detail}", error.message)
        }
    }

    /// Fills in the listed tools and keeps them current for as long as the server runs.
    fn watch_tools(&self, live: &Live<H, L::Process>, hello: &Value, tools: Vec<Value>) {
        *lock_tools(&live.tools) = tools;
        let watch = ToolWatch {
            id: live.id.clone(),
            link: Arc::clone(&live.link),
            tools: Arc::clone(&live.tools),
            stale: Arc::clone(&live.tools_changed),
            stopped: live.stopped.subscribe(),
            log: Arc::clone(&self.log),
            limit: self.limits.handshake,
            changed: Arc::clone(&self.changed),
            announcer: (live.health.is_none()
                && field(hello, &["capabilities", "tools", "listChanged"]) == Value::Bool(true))
            .then(|| self.http.clone()),
        };
        tokio::spawn(watch.run());
    }

    /// `initialize`, then the `initialized` notification, then `tools/list`. Any failure ends the handshake.
    async fn handshake(
        &self,
        id: &str,
        link: &mut OpenLink<'_, H, L::Process>,
        client_version: &str,
    ) -> Result<(Value, Vec<Value>), LinkError> {
        let limit = self.limits.handshake;
        let hello = link
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": "Draggy", "version": client_version},
                }),
                limit,
            )
            .await?;

        link.notify("notifications/initialized", json!({}), limit)
            .await?;

        let listed = list_tools(link, limit).await?;
        if let Some(reason) = listed.cut {
            self.log.line(
                Level::Warn,
                &scope_for(id),
                "tool list is not complete",
                json!({"server": id, "tools": listed.tools.len(), "reason": loggable(&reason)}),
            );
        }
        Ok((hello, listed.tools))
    }
}

fn not_running(id: &str) -> String {
    format!("The {id} server is not running.")
}

/// What is said about a remote server that gave no useful answer. A refusal by one with no key of its own is most
/// likely a missing sign-in.
fn remote_problem(error: LinkError, needs_key: bool) -> String {
    let refused = error.message.contains("401") || error.message.contains("403");
    if refused && !needs_key {
        "That server wants you to sign in first.".to_owned()
    } else {
        error.message
    }
}

fn was_stopped(id: &str) -> String {
    format!("The {id} server was stopped.")
}

/// The tools a server listed. `cut` says why the list ends before the server's last page.
struct Listed {
    tools: Vec<Value>,
    cut: Option<String>,
}

/// Every page of `tools/list`, all within one `limit`. Trouble after the first page keeps what was listed, since a
/// server that lists some of its tools is worth more than none.
async fn list_tools<H: Http + Clone + 'static, P: Process>(
    link: &mut OpenLink<'_, H, P>,
    limit: Duration,
) -> Result<Listed, LinkError> {
    let deadline = tokio::time::Instant::now() + limit;
    let mut page = link.request("tools/list", json!({}), limit).await?;
    let mut tools = Vec::new();
    let mut names: HashSet<String> = HashSet::new();
    let mut cursors: HashSet<String> = HashSet::new();

    loop {
        // A page that repeats an earlier one adds nothing. Two tools of one page stay, as the server sent them.
        let fresh: Vec<Value> = page
            .get("tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|tool| !tool_name(tool).is_some_and(|name| names.contains(name)))
            .cloned()
            .collect();
        names.extend(fresh.iter().filter_map(tool_name).map(str::to_owned));
        tools.extend(fresh);

        let Some(cursor) = page.get("nextCursor").and_then(Value::as_str) else {
            return Ok(Listed { tools, cut: None });
        };
        let cursor = cursor.to_owned();
        let cut = if !cursors.insert(cursor.clone()) {
            "the server named the same page twice".to_owned()
        } else if cursors.len() >= MAX_TOOL_PAGES {
            format!("the server lists more than {MAX_TOOL_PAGES} pages")
        } else {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            match link
                .request("tools/list", json!({"cursor": cursor}), left)
                .await
            {
                Ok(next) => {
                    page = next;
                    continue;
                }
                Err(error) => error.message,
            }
        };
        return Ok(Listed {
            tools,
            cut: Some(cut),
        });
    }
}

fn tool_name(tool: &Value) -> Option<&str> {
    tool.get("name").and_then(Value::as_str)
}

fn handshake_summary(
    transport: &str,
    id: &str,
    hello: &Value,
    tools: usize,
    started: Instant,
) -> Value {
    let capabilities: Vec<String> = match hello.get("capabilities").and_then(Value::as_object) {
        Some(object) => object.keys().cloned().collect(),
        None => Vec::new(),
    };

    json!({
        "transport": transport,
        "protocol": field(hello, &["protocolVersion"]),
        "server": id,
        "serverVersion": field(hello, &["serverInfo", "version"]),
        "capabilities": capabilities,
        "tools": tools,
        "durMs": elapsed_ms(started),
        "serverName": field(hello, &["serverInfo", "name"]),
    })
}

/// The last four stderr lines, joined, cut to 400 units. Empty when there was no stderr.
fn stderr_tail(text: &str) -> String {
    let trimmed = trim(text);
    let lines: Vec<&str> = trimmed.split('\n').collect();
    let start = lines.len().saturating_sub(4);
    utf16_prefix(&lines[start..].join(" "), DETAIL_CHARS)
}

fn state_of<H: Http, P: Process>(live: &Live<H, P>) -> ServerState {
    // A process error leaves the server in the list, marked as failed. One that ended starts again when it is called.
    let (status, error) = if !live.alive() {
        ("idle", None)
    } else {
        match live.failure() {
            Some(reason) => ("error", Some(reason)),
            None => ("ready", None),
        }
    };

    ServerState {
        id: live.id.clone(),
        status,
        error,
        tools: lock_tools(&live.tools)
            .iter()
            .map(|tool| tool_state(&live.id, tool))
            .collect(),
    }
}

fn tool_state(server_id: &str, tool: &Value) -> ToolState {
    let name_text = match tool.get("name") {
        None => "undefined".to_owned(),
        Some(name) => to_js_string(name),
    };

    ToolState {
        name: tool.get("name").cloned(),
        qualified_name: qualified_name(server_id, &name_text),
        description: match tool.get("description") {
            Some(text) if truthy(Some(text)) => to_js_string(text),
            _ => String::new(),
        },
        annotations: tool
            .get("annotations")
            .filter(|value| truthy(*value))
            .cloned(),
        input_schema: tool
            .get("inputSchema")
            .filter(|value| truthy(*value))
            .cloned()
            .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
    }
}

fn failed(id: &str, error: String) -> ServerState {
    ServerState {
        id: id.to_owned(),
        status: "error",
        error: Some(error),
        tools: Vec::new(),
    }
}

/// The first eight hex digits of the SHA-256 of the arguments. The arguments themselves never reach the log.
fn arg_hash(args: &Value) -> String {
    let text = if truthy(Some(args)) {
        stringify(args)
    } else {
        "{}".to_owned()
    };
    Sha256::digest(text.as_bytes())
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The install fields a log line carries: the program and its arguments, each cut to 80 units.
fn install_fields(command: &InstallCommand) -> Value {
    json!({
        "command": command.file,
        "args": command.args.iter().map(|arg| utf16_prefix(arg, 80)).collect::<Vec<_>>(),
    })
}

/// Adds the install fields to a log line's data.
fn with_install(mut data: Value, fields: &Value) -> Value {
    if let (Some(object), Some(extra)) = (data.as_object_mut(), fields.as_object()) {
        object.extend(extra.clone());
    }
    data
}

fn with_cid(mut data: Value, cid: &Option<String>) -> Value {
    if let (Some(cid), Some(object)) = (cid, data.as_object_mut()) {
        object.insert("cid".to_owned(), json!(cid));
    }
    data
}

fn mime_of(one: &Value) -> String {
    match one.get("mimeType") {
        Some(mime) if truthy(Some(mime)) => to_js_string(mime),
        _ => String::new(),
    }
}

/// Reads a path of object keys, giving null where any step is missing, as `a?.b?.c ?? null` does.
fn field(value: &Value, path: &[&str]) -> Value {
    path.iter()
        .try_fold(value, |current, key| current.get(*key))
        .cloned()
        .unwrap_or(Value::Null)
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
