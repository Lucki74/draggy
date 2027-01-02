//! `draggy acp`: the Agent Client Protocol over stdio, so an editor such as Zed drives the agent loop.
//! Implements ACP protocol version 1, as `schema/v1` of github.com/agentclientprotocol/agent-client-protocol defines it.

use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::{ApprovalAnswer, ApprovalRequest};
use draggy_agent::compaction::{CompactionState, compaction_survives};
use draggy_agent::context_fit::shrink_text;
use draggy_agent::permissions::{Grant, PermissionMode};
use draggy_agent::task_manager::{CancelSignal, Message, mark_failed};
use draggy_agent_tools::{EditorFiles, EditorTerminal, ToolSpec};
use draggy_providers::types::ErrorKind;
use draggy_tools::shell::{CommandOutput, NON_INTERACTIVE_ENV, ShellInvocation, clip};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::connect::{self, ConnectError};
use crate::host::{Asker, STOP_POLL};
use crate::prompt::{self, Prompt};
use crate::session::{self, Halt, Outside, Refused, Session, Turn};
use crate::store::{Saved, Store};
use crate::stream::{Event, Outcome, Report, Sink, Summary, printable};
use crate::{MODES, Options, mcp, mode_id, mode_of};

/// The protocol version this build speaks. Initialize answers it whatever the editor asks, as the spec says.
pub const PROTOCOL_VERSION: u64 = 1;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
const RESOURCE_NOT_FOUND: i64 = -32002;
/// ACP's code for a session that needs one of the advertised auth methods first.
const AUTH_REQUIRED: i64 = -32000;
/// The one auth method: the editor runs `draggy acp --setup` in a terminal, then calls `authenticate`.
const AUTH_METHOD_ID: &str = "draggy-setup";
/// How long killing or releasing an editor terminal may take. A cancel does not cut it short, so nothing is left behind.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);
/// How much of a command's output the editor keeps for us, about four times what the model is shown.
const OUTPUT_BYTE_LIMIT: u64 = 131_072;

/// What the editor sent back for one of our requests: its result, or its error object.
type Answer = Result<Value, Value>;

/// The editor's end of the pipe. Lines go out through one writer thread; answers come back by id.
struct Peer {
    out: Mutex<Option<Sender<String>>>,
    pending: Mutex<HashMap<u64, Sender<Answer>>>,
    /// Set when stdin ends, under the `pending` lock, so no request waits on an editor that is gone.
    closed: AtomicBool,
    next: AtomicU64,
}

/// Why a request ended without an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unanswered {
    Cancelled,
    TimedOut,
    Closed,
}

impl Peer {
    fn send(&self, message: &Value) -> io::Result<()> {
        let line = serde_json::to_string(message).map_err(io::Error::other)?;
        let out = self.out.lock().map_err(|_| io::Error::other("poisoned"))?;
        match out.as_ref() {
            Some(out) => out.send(line).map_err(|_| io::Error::other("closed")),
            None => Err(io::Error::other("closed")),
        }
    }

    fn respond(&self, id: &Value, result: Value) {
        let _ = self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    fn fail(&self, id: &Value, code: i64, message: &str, data: Option<Value>) {
        let mut error = json!({"code": code, "message": message});
        if let Some(data) = data {
            error["data"] = data;
        }
        let _ = self.send(&json!({"jsonrpc": "2.0", "id": id, "error": error}));
    }

    fn notify(&self, method: &str, params: Value) -> io::Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// Asks the editor and waits. `None` when the turn stopped first or the editor went away.
    fn request(&self, method: &str, params: Value, cancel: &CancelSignal) -> Option<Answer> {
        self.ask(method, params, Some(cancel), None).ok()
    }

    /// Asks the editor and waits until it answers, the turn stops, or `deadline` passes.
    fn request_until(
        &self,
        method: &str,
        params: Value,
        cancel: &CancelSignal,
        deadline: Instant,
    ) -> Result<Answer, Unanswered> {
        self.ask(method, params, Some(cancel), Some(deadline))
    }

    /// Asks the editor to clean up and waits a short while, through a cancel, since that is when cleanup matters.
    fn request_cleanup(&self, method: &str, params: Value) -> Option<Answer> {
        self.ask(method, params, None, Some(Instant::now() + CLEANUP_TIMEOUT))
            .ok()
    }

    fn ask(
        &self,
        method: &str,
        params: Value,
        cancel: Option<&CancelSignal>,
        deadline: Option<Instant>,
    ) -> Result<Answer, Unanswered> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (send, answer) = mpsc::channel();
        {
            let mut pending = self.pending.lock().map_err(|_| Unanswered::Closed)?;
            if self.closed.load(Ordering::Relaxed) {
                return Err(Unanswered::Closed);
            }
            pending.insert(id, send);
        }
        let sent =
            self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let answer = match sent {
            Ok(()) => wait(&answer, cancel, deadline),
            Err(_) => Err(Unanswered::Closed),
        };
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&id);
        }
        answer
    }

    /// An answer from the editor. One for an id we are not waiting on, such as a late one, is dropped.
    fn settle(&self, id: u64, answer: Answer) {
        let waiting = self.pending.lock().ok().and_then(|mut p| p.remove(&id));
        if let Some(waiting) = waiting {
            let _ = waiting.send(answer);
        }
    }

    /// Stdin ended: nothing more will be answered, so every wait ends now and no new one starts.
    fn close(&self) {
        if let Ok(mut pending) = self.pending.lock() {
            self.closed.store(true, Ordering::Relaxed);
            pending.clear();
        }
    }
}

fn wait(
    answer: &Receiver<Answer>,
    cancel: Option<&CancelSignal>,
    deadline: Option<Instant>,
) -> Result<Answer, Unanswered> {
    loop {
        match answer.recv_timeout(STOP_POLL) {
            Ok(answer) => return Ok(answer),
            Err(RecvTimeoutError::Disconnected) => return Err(Unanswered::Closed),
            Err(RecvTimeoutError::Timeout) => {
                if cancel.is_some_and(CancelSignal::is_aborted) {
                    return Err(Unanswered::Cancelled);
                }
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(Unanswered::TimedOut);
                }
            }
        }
    }
}

/// What the editor said in `initialize` that it can do for us.
#[derive(Debug, Clone, Copy, Default)]
struct ClientCaps {
    read_file: bool,
    write_file: bool,
    terminal: bool,
}

/// One session: its setup, the conversation so far, its model and mode, the grants its "always" answers made, and the
/// running prompt.
struct Slot {
    id: String,
    session: Session,
    state: Mutex<State>,
    /// Tool call ids, unique within the session as the spec asks.
    calls: AtomicU64,
}

struct State {
    history: Vec<Message>,
    /// The notes that stand for the oldest messages when the model is asked. The editor still shows all of them.
    compaction: Option<CompactionState>,
    /// Starts as the session's model; the editor changes it with `session/set_model`, from the next prompt on.
    model: String,
    /// Starts as `--mode`; the editor changes it with `session/set_mode`, from the next prompt on.
    mode: PermissionMode,
    grants: Vec<Grant>,
    running: Option<Arc<Halt>>,
}

struct Server<'a> {
    options: &'a Options,
    runtime: Handle,
    peer: Arc<Peer>,
    /// What `initialize` said; `None` until it comes.
    caps: Option<ClientCaps>,
    /// Every session since the start, new or loaded; none is ever removed.
    sessions: HashMap<String, Arc<Slot>>,
    store: Arc<Store>,
    runs: Vec<JoinHandle<()>>,
}

/// Serves the editor until stdin ends.
pub fn serve(options: &Options) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("draggy: Could not start the runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    let (lines, outgoing) = mpsc::channel::<String>();
    let writer = std::thread::spawn(move || write_lines(&outgoing));
    let mut server = Server {
        options,
        runtime: runtime.handle().clone(),
        peer: Arc::new(Peer {
            out: Mutex::new(Some(lines)),
            pending: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            next: AtomicU64::new(1),
        }),
        caps: None,
        sessions: HashMap::new(),
        store: Arc::new(Store::new(connect::data_dir().as_deref())),
        runs: Vec::new(),
    };
    let mut stdin = io::stdin().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        match stdin.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => server.handle(&String::from_utf8_lossy(&line)),
        }
    }
    server.shutdown();
    let _ = writer.join();
    ExitCode::SUCCESS
}

/// The only writer of stdout: one message per line, flushed, so nothing else can land between them.
fn write_lines(outgoing: &Receiver<String>) {
    let mut stdout = io::stdout().lock();
    for line in outgoing {
        let written = stdout
            .write_all(line.as_bytes())
            .and_then(|()| stdout.write_all(b"\n"))
            .and_then(|()| stdout.flush());
        if written.is_err() {
            return;
        }
    }
}

impl Server<'_> {
    fn handle(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(error) => {
                eprintln!("draggy: A line from the editor is not JSON: {error}");
                return self
                    .peer
                    .fail(&Value::Null, PARSE_ERROR, "Parse error", None);
            }
        };
        let id = message.get("id").cloned();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match (message.get("method").and_then(Value::as_str), id) {
            (Some(method), Some(id)) => self.request(&id, method, &params),
            (Some(method), None) => self.notification(method, &params),
            (None, Some(id))
                if message.get("result").is_some() || message.get("error").is_some() =>
            {
                if let Some(id) = id.as_u64() {
                    let answer = match message.get("error") {
                        Some(error) => Err(error.clone()),
                        None => Ok(message["result"].clone()),
                    };
                    self.peer.settle(id, answer);
                }
            }
            (None, id) => self.peer.fail(
                &id.unwrap_or(Value::Null),
                INVALID_REQUEST,
                "Invalid request: a message needs a method, or a result or error.",
                None,
            ),
        }
    }

    fn request(&mut self, id: &Value, method: &str, params: &Value) {
        let answered = match method {
            "initialize" => Ok(self.initialize(params)),
            _ if self.caps.is_none() => Err((
                INVALID_REQUEST,
                "Send initialize before anything else.".to_owned(),
            )),
            "authenticate" => self.authenticate(params),
            "session/new" => self.new_session(params),
            "session/load" => self.load_session(params),
            "session/set_mode" => self.set_mode(params),
            "session/set_model" => self.set_model(params),
            "session/prompt" => return self.prompt(id, params),
            _ => Err((METHOD_NOT_FOUND, format!("Method not found: {method}"))),
        };
        match answered {
            Ok(result) => self.peer.respond(id, result),
            Err((code, message)) => self.peer.fail(id, code, &message, None),
        }
    }

    /// Only `session/cancel` means anything; other notifications are dropped, as JSON-RPC lets a receiver do.
    fn notification(&self, method: &str, params: &Value) {
        if method != "session/cancel" {
            return;
        }
        let running = self
            .slot(params)
            .ok()
            .and_then(|slot| slot.state.lock().ok()?.running.clone());
        if let Some(halt) = running {
            halt.stop(Outcome::Cancelled);
        }
    }

    fn initialize(&mut self, params: &Value) -> Value {
        let client = &params["clientCapabilities"];
        self.caps = Some(ClientCaps {
            read_file: client["fs"]["readTextFile"].as_bool() == Some(true),
            write_file: client["fs"]["writeTextFile"].as_bool() == Some(true),
            terminal: client["terminal"].as_bool() == Some(true),
        });
        // ACP lets an agent offer a terminal auth method only to a client that says it can run one.
        let auth_methods = if params["clientCapabilities"]["auth"]["terminal"].as_bool()
            == Some(true)
        {
            json!([{
                "id": AUTH_METHOD_ID,
                "name": "Configure Draggy",
                "description": "Choose the Draggy app's local models or a provider and save its API key.",
                "type": "terminal",
                "args": ["--setup"],
            }])
        } else {
            json!([])
        };
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": {"image": true, "audio": false, "embeddedContext": true},
                "mcpCapabilities": {"http": true, "sse": false},
            },
            "authMethods": auth_methods,
            "agentInfo": {"name": "draggy", "title": "Draggy", "version": crate::version()},
        })
    }

    /// Checks that a session could start now, as after the editor ran `draggy acp --setup`. Nothing is kept.
    fn authenticate(&self, params: &Value) -> Result<Value, (i64, String)> {
        match params["methodId"].as_str() {
            Some(AUTH_METHOD_ID) => {}
            Some(other) => {
                return Err((
                    INVALID_PARAMS,
                    format!("Unknown auth method `{other}`. Use `{AUTH_METHOD_ID}`."),
                ));
            }
            None => {
                return Err((INVALID_PARAMS, "authenticate needs a methodId.".to_owned()));
            }
        }
        match connect::connect_default(self.options) {
            Ok(_) => Ok(json!({})),
            Err(ConnectError::AuthRequired(message)) => Err((AUTH_REQUIRED, message)),
            Err(ConnectError::Usage(message)) => Err((INVALID_PARAMS, message)),
        }
    }

    fn new_session(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let session = self.open(params, "session/new")?;
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        // Unique across processes too, since a later process may load it from the store.
        let id = format!("sess_{since:x}_{}", self.sessions.len() + 1);
        let state = State {
            history: Vec::new(),
            compaction: None,
            model: session.model().to_owned(),
            mode: self.options.mode,
            grants: Vec::new(),
            running: None,
        };
        let slot = self.add(id, session, state);
        let mut answer = setup(&slot);
        answer["sessionId"] = json!(slot.id);
        Ok(answer)
    }

    /// Opens a session saved by this process or an earlier one, and replays its conversation before answering.
    fn load_session(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let id = params["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or((INVALID_PARAMS, "session/load needs a sessionId.".to_owned()))?
            .to_owned();
        folder(params, "session/load")?;
        let slot = match self.sessions.get(&id) {
            Some(slot) => Arc::clone(slot),
            None => {
                let saved = self
                    .store
                    .load(&id)
                    .map_err(|error| {
                        (
                            INTERNAL_ERROR,
                            format!("The saved sessions could not be read: {error}"),
                        )
                    })?
                    .ok_or_else(|| (RESOURCE_NOT_FOUND, format!("Unknown session `{id}`.")))?;
                let session = self.open(params, "session/load")?;
                // A model saved for another provider would not be found there.
                let model = if saved.provider == session.provider() && !saved.model.is_empty() {
                    saved.model
                } else {
                    session.model().to_owned()
                };
                let compaction =
                    compaction_survives(saved.compaction.as_ref(), &saved.history, None).cloned();
                let state = State {
                    history: saved.history,
                    compaction,
                    model,
                    mode: saved.mode,
                    grants: Vec::new(),
                    running: None,
                };
                self.add(id, session, state)
            }
        };
        let history = lock(&slot).history.clone();
        for message in &history {
            for call in saved_calls(message) {
                let _ = self.peer.notify(
                    "session/update",
                    json!({"sessionId": slot.id, "update": call}),
                );
            }
            let kind = match message.role.as_str() {
                "user" => "user_message_chunk",
                // A reply that was only tool calls has no text to show.
                "assistant" if !message.content.is_empty() => "agent_message_chunk",
                _ => continue,
            };
            let _ = self.peer.notify(
                "session/update",
                json!({"sessionId": slot.id, "update": {
                    "sessionUpdate": kind,
                    "content": {"type": "text", "text": message.content},
                }}),
            );
        }
        Ok(setup(&slot))
    }

    /// Sets up a session in the folder `method` names.
    fn open(&self, params: &Value, method: &str) -> Result<Session, (i64, String)> {
        let cwd = folder(params, method)?;
        let mut servers =
            mcp::parse(&params["mcpServers"]).map_err(|error| (INVALID_PARAMS, error))?;
        mcp::add_recipe(&mut servers, &self.options.recipe_servers);
        Session::open(self.options, cwd, self.runtime.clone(), servers).map_err(|refused| {
            match refused {
                Refused::AuthRequired(message) => (AUTH_REQUIRED, message),
                Refused::Usage(message) => (INVALID_PARAMS, message),
                Refused::Failed(message) => (INTERNAL_ERROR, message),
            }
        })
    }

    fn add(&mut self, id: String, session: Session, state: State) -> Arc<Slot> {
        let last_call = state
            .history
            .iter()
            .flat_map(saved_calls)
            .filter_map(|call| {
                call["toolCallId"]
                    .as_str()?
                    .strip_prefix("call_")?
                    .parse()
                    .ok()
            })
            .max()
            .unwrap_or(0);
        let slot = Arc::new(Slot {
            id: id.clone(),
            session,
            state: Mutex::new(state),
            // Past the ids a loaded session shows again, so a new call never updates an old one.
            calls: AtomicU64::new(last_call),
        });
        self.sessions.insert(id, Arc::clone(&slot));
        slot
    }

    /// Switches the session's mode for its next prompts, and tells the editor, as the spec has the agent do.
    fn set_mode(&self, params: &Value) -> Result<Value, (i64, String)> {
        let slot = self.slot(params)?;
        let wanted = params["modeId"].as_str().unwrap_or_default();
        let mode =
            mode_of(wanted).map_err(|_| (INVALID_PARAMS, format!("Unknown mode `{wanted}`.")))?;
        lock(&slot).mode = mode;
        persist(&self.store, &slot);
        let _ = self.peer.notify(
            "session/update",
            json!({"sessionId": slot.id, "update": {
                "sessionUpdate": "current_mode_update",
                "currentModeId": mode_id(mode),
            }}),
        );
        Ok(json!({}))
    }

    /// Switches the session's model for its next prompts. Any id goes, since a provider can serve more than it lists.
    fn set_model(&self, params: &Value) -> Result<Value, (i64, String)> {
        let slot = self.slot(params)?;
        let model = params["modelId"]
            .as_str()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .ok_or((
                INVALID_PARAMS,
                "session/set_model needs a modelId.".to_owned(),
            ))?;
        lock(&slot).model = model.to_owned();
        persist(&self.store, &slot);
        Ok(json!({}))
    }

    fn slot(&self, params: &Value) -> Result<Arc<Slot>, (i64, String)> {
        let id = params["sessionId"].as_str().unwrap_or_default();
        self.sessions
            .get(id)
            .cloned()
            .ok_or_else(|| (RESOURCE_NOT_FOUND, format!("Unknown session `{id}`.")))
    }

    /// Starts the prompt on its own thread, so cancels and answers keep coming in; that thread answers it.
    fn prompt(&mut self, id: &Value, params: &Value) {
        let started = self.slot(params).and_then(|slot| {
            let asked =
                prompt::parse(&params["prompt"]).map_err(|error| (INVALID_PARAMS, error))?;
            let halt = Arc::new(Halt::new());
            let mut state = slot
                .state
                .lock()
                .map_err(|_| (INTERNAL_ERROR, "poisoned".to_owned()))?;
            if state.running.is_some() {
                return Err((
                    INVALID_REQUEST,
                    "A prompt is already running in this session.".to_owned(),
                ));
            }
            state.running = Some(Arc::clone(&halt));
            Ok((Arc::clone(&slot), asked, halt))
        });
        let (slot, asked, halt) = match started {
            Ok(started) => started,
            Err((code, message)) => {
                let data =
                    (code == RESOURCE_NOT_FOUND).then(|| json!({"sessionId": params["sessionId"]}));
                return self.peer.fail(id, code, &message, data);
            }
        };
        let deadline = Arc::clone(&halt);
        let limit = Duration::from_secs(self.options.timeout_secs);
        let timer = self.runtime.spawn(async move {
            deadline.stop_after(limit).await;
        });
        let peer = Arc::clone(&self.peer);
        let store = Arc::clone(&self.store);
        let caps = self.caps.unwrap_or_default();
        let id = id.clone();
        self.runs.retain(|run| !run.is_finished());
        self.runs.push(std::thread::spawn(move || {
            // A panic would leave the prompt unanswered and the session busy for good, so it ends the prompt instead.
            let answer = catch_unwind(AssertUnwindSafe(|| {
                run_prompt(&slot, &peer, &store, caps, asked, &halt, limit)
            }))
            .unwrap_or_else(|_| {
                let mut state = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.running = None;
                Err("The turn stopped on an internal error.".to_owned())
            });
            timer.abort();
            match answer {
                Ok(stop) => peer.respond(&id, json!({"stopReason": stop})),
                Err(message) => peer.fail(&id, INTERNAL_ERROR, &message, None),
            }
        }));
    }

    /// Stdin ended: every run stops, every wait on the editor ends, the editor's MCP servers stop, and the writer drains.
    fn shutdown(&mut self) {
        for slot in self.sessions.values() {
            let running = slot
                .state
                .lock()
                .ok()
                .and_then(|state| state.running.clone());
            if let Some(halt) = running {
                halt.stop(Outcome::Cancelled);
            }
        }
        self.peer.close();
        for run in self.runs.drain(..) {
            let _ = run.join();
        }
        // Each session's MCP servers stop as it drops: stdio children end and HTTP sessions are closed.
        self.sessions.clear();
        if let Ok(mut out) = self.peer.out.lock() {
            out.take();
        }
    }
}

/// What `session/new` and `session/load` answer besides the id: the modes and the models, with the current ones.
fn setup(slot: &Slot) -> Value {
    let state = lock(slot);
    let modes: Vec<Value> = MODES
        .iter()
        .map(|(id, _, name, description)| {
            json!({"id": id, "name": name, "description": description})
        })
        .collect();
    let listed = slot.session.models();
    let current = (!listed.contains(&state.model)).then_some(&state.model);
    let models: Vec<Value> = current
        .into_iter()
        .chain(listed)
        .map(|id| json!({"modelId": id, "name": id}))
        .collect();
    json!({
        "modes": {"currentModeId": mode_id(state.mode), "availableModes": modes},
        "models": {"currentModelId": state.model, "availableModels": models},
    })
}

fn lock(slot: &Slot) -> std::sync::MutexGuard<'_, State> {
    slot.state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The absolute folder `method` names in `cwd`.
fn folder<'a>(params: &'a Value, method: &str) -> Result<&'a Path, (i64, String)> {
    let cwd = params["cwd"]
        .as_str()
        .map(Path::new)
        .filter(|cwd| cwd.is_absolute())
        .ok_or((INVALID_PARAMS, format!("{method} needs an absolute cwd.")))?;
    if !cwd.is_dir() {
        return Err((
            INVALID_PARAMS,
            format!("{method}: the cwd {} is not a folder.", cwd.display()),
        ));
    }
    Ok(cwd)
}

/// Saves a session that has a conversation, for `session/load`. A failure is logged: the prompt itself went through.
fn persist(store: &Store, slot: &Slot) {
    let saved = store.save_with(|| {
        let state = lock(slot);
        if state.history.is_empty() {
            return None;
        }
        Some(Saved {
            id: slot.id.clone(),
            cwd: slot.session.cwd.clone(),
            provider: slot.session.provider().to_owned(),
            model: state.model.clone(),
            mode: state.mode,
            history: state.history.clone(),
            compaction: state.compaction.clone(),
        })
    });
    if let Err(error) = saved {
        eprintln!("draggy: Could not save session {}: {error}", slot.id);
    }
}

/// Runs one prompt and keeps it in the session's history. Returns the stop reason, or the error that ended it.
fn run_prompt(
    slot: &Arc<Slot>,
    peer: &Arc<Peer>,
    store: &Store,
    caps: ClientCaps,
    asked: Prompt,
    halt: &Arc<Halt>,
    limit: Duration,
) -> Result<&'static str, String> {
    let mut turn = {
        let state = lock(slot);
        let mut prompt = session::message("user", &asked.text, state.history.len());
        prompt.attachments = Some(asked.attachments).filter(|attached| !attached.is_empty());
        Turn {
            session_id: slot.id.clone(),
            history: state.history.clone(),
            compaction: state.compaction.clone(),
            prompt,
            model: state.model.clone(),
            mode: state.mode,
            grants: state.grants.clone(),
        }
    };
    let notes = slot.session.fold(&turn, halt, &|| {
        let _ = send_notices(peer, slot);
    });
    if let Some(notes) = notes {
        lock(slot).compaction = Some(notes.clone());
        turn.compaction = Some(notes);
    }
    let current = Arc::new(Current::default());
    let editor = Editor {
        peer: Arc::clone(peer),
        session: slot.id.clone(),
        caps,
        cancel: halt.cancel.clone(),
    };
    let outside = Outside {
        sink: Rc::new(Sink::new(
            Box::new(Updates {
                peer: Arc::clone(peer),
                slot: Arc::clone(slot),
                current: Arc::clone(&current),
            }),
            halt.cancel.clone(),
        )),
        asker: Box::new(Permissions {
            editor: editor.clone(),
            halt: Arc::clone(halt),
            slot: Arc::clone(slot),
            current: Arc::clone(&current),
        }),
        terminal: caps.terminal.then(|| {
            Box::new(Terminal {
                editor: editor.clone(),
                current: Arc::clone(&current),
            }) as Box<dyn EditorTerminal>
        }),
        editor: (caps.read_file || caps.write_file)
            .then(|| Box::new(editor) as Box<dyn EditorFiles>),
    };
    // What opening the session printed, such as where commands run; stderr alone may never reach the user.
    let _ = send_notices(peer, slot);
    let summary = match halt.reason() {
        // Stopped while the notes were written.
        Some(reason) => Summary::of(reason),
        None => slot.session.prompt(&turn, outside, halt),
    };
    // A stop leaves calls the editor was shown and that never ran. Nothing else would end them.
    for id in current.take_ids() {
        current.end_call(&id, "failed", NEVER_RAN);
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": id,
            "status": "failed",
            "content": [{"type": "content", "content": {"type": "text", "text": NEVER_RAN}}],
        });
        let _ = peer.notify(
            "session/update",
            json!({"sessionId": slot.id, "update": update}),
        );
    }
    let failure = (summary.stop_reason == Outcome::Failed).then(|| {
        summary
            .error
            .clone()
            .unwrap_or_else(|| "The turn failed.".to_owned())
    });
    {
        let mut state = lock(slot);
        state.running = None;
        let at = state.history.len();
        let mut prompt = turn.prompt;
        if let Some(kind) = summary.prompt_refused {
            leave_out_refused(&mut prompt, kind);
        }
        state.history.push(prompt);
        let mut reply = session::message("assistant", &summary.text, at + 1);
        reply.start_context = summary.start_context;
        if summary.hooks_unread {
            reply
                .extra
                .insert(session::HOOKS_UNREAD.to_owned(), Value::Bool(true));
        }
        reply.stopped = (summary.stop_reason == Outcome::Cancelled).then_some(true);
        reply.steps = Some(summary.steps).filter(|steps| !steps.is_empty());
        reply.metrics = summary
            .metrics
            .and_then(|metrics| serde_json::to_value(metrics).ok());
        match &failure {
            Some(error) => {
                reply.text_content = Some(summary.text);
                mark_failed(
                    &mut reply,
                    error.clone(),
                    summary.error_kind,
                    &summary.tool_results,
                );
            }
            None => {
                reply.tool_results =
                    Some(summary.tool_results).filter(|results| !results.is_empty());
            }
        }
        let calls = std::mem::take(&mut *lock_calls(&current.calls));
        if !calls.is_empty() {
            reply.extra.insert(CALLS.to_owned(), Value::Array(calls));
        }
        state.history.push(reply);
    }
    // A hook that ran as the turn ended may have left a line.
    let _ = send_notices(peer, slot);
    persist(store, slot);
    match summary.stop_reason {
        Outcome::Done => Ok("end_turn"),
        Outcome::Length => Ok("max_tokens"),
        Outcome::MaxTurns => Ok("max_turn_requests"),
        Outcome::Cancelled => Ok("cancelled"),
        Outcome::Timeout => Err(format!("Stopped after {} s (--timeout).", limit.as_secs())),
        Outcome::Failed => Err(failure.unwrap_or_default()),
    }
}

/// Takes out of a prompt what the provider refused, since every later prompt would send it again and be refused too:
/// all of it when the provider's filter stopped it, else its pictures. The model is told that something is missing.
fn leave_out_refused(prompt: &mut Message, kind: ErrorKind) {
    if kind == ErrorKind::Refused {
        prompt.content = LEFT_OUT.to_owned();
        prompt.attachments = None;
    }
    for attached in prompt.attachments.iter_mut().flatten() {
        if attached.kind.starts_with("image/") {
            attached.content.clear();
        }
    }
}

/// Sends the session's notices printed since the last call as agent text, the one kind of message every editor shows.
fn send_notices(peer: &Peer, slot: &Slot) -> io::Result<()> {
    for line in slot.session.notices.take() {
        peer.notify(
            "session/update",
            json!({"sessionId": slot.id, "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": format!("\n{line}\n")},
            }}),
        )?;
    }
    Ok(())
}

/// The tool calls in flight, shared by the updates and the permission requests of one turn.
/// Parallel read-only calls emit every `tool_call` before their results, so ids queue FIFO.
#[derive(Default)]
struct Current {
    ids: Mutex<VecDeque<String>>,
    denied: AtomicBool,
    /// The editor terminal the call ran in, which its updates keep showing after it is released.
    terminal: Mutex<Option<String>>,
    /// Every call of the turn as `session/load` shows it again, with its long texts cut.
    calls: Mutex<Vec<Value>>,
}

/// What a call says that was still waiting its turn when the reply was stopped.
const NEVER_RAN: &str = "This call did not run, because the reply was stopped.";
/// What stands in the conversation for a prompt the provider's filter stopped.
const LEFT_OUT: &str = "[The provider refused this message, so it was left out.]";
/// Where a saved reply keeps its tool calls.
const CALLS: &str = "toolCalls";
/// Characters kept of each text in a saved call.
const SAVED_TEXT: usize = 4_000;

fn saved_calls(message: &Message) -> &[Value] {
    message
        .extra
        .get(CALLS)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn lock_calls(calls: &Mutex<Vec<Value>>) -> std::sync::MutexGuard<'_, Vec<Value>> {
    calls.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The value with each long text in it cut in the middle.
fn shortened(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(shrink_text(text, SAVED_TEXT)),
        Value::Array(items) => Value::Array(items.iter().map(shortened).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, value)| (name.clone(), shortened(value)))
                .collect(),
        ),
        other => other.clone(),
    }
}

impl Current {
    fn push_id(&self, id: String) {
        self.ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(id);
    }

    fn back_id(&self) -> String {
        self.ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .back()
            .cloned()
            .unwrap_or_default()
    }

    fn pop_id(&self) -> String {
        self.ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .unwrap_or_default()
    }

    /// The calls that have no result yet, oldest first.
    fn take_ids(&self) -> VecDeque<String> {
        std::mem::take(&mut *self.ids.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Keeps how a call ended. A terminal is gone once its session is, so its output is kept as text.
    fn end_call(&self, id: &str, status: &str, output: &str) {
        let mut calls = lock_calls(&self.calls);
        if let Some(call) = calls.iter_mut().find(|call| call["toolCallId"] == id) {
            call["status"] = json!(status);
            let text = shrink_text(output, SAVED_TEXT);
            call["content"] =
                json!([{"type": "content", "content": {"type": "text", "text": text}}]);
        }
    }

    fn set_terminal(&self, id: Option<String>) {
        *self.terminal.lock().unwrap_or_else(PoisonError::into_inner) = id;
    }

    fn terminal(&self) -> Option<String> {
        self.terminal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Sends a turn's events to the editor as `session/update` notifications.
struct Updates {
    peer: Arc<Peer>,
    slot: Arc<Slot>,
    current: Arc<Current>,
}

impl Updates {
    fn tool(&self, name: &str) -> Option<&ToolSpec> {
        self.slot
            .session
            .tools()
            .iter()
            .find(|tool| tool.name() == name)
    }

    fn tool_call(&self, name: &str, arguments: &Value) -> Value {
        let id = format!(
            "call_{}",
            self.slot.calls.fetch_add(1, Ordering::Relaxed) + 1
        );
        self.current.push_id(id.clone());
        self.current.denied.store(false, Ordering::Relaxed);
        self.current.set_terminal(None);
        let kind = match self.tool(name).map(|tool| tool.annotations) {
            Some(flags) if flags.server_hints => "other",
            Some(flags) if flags.executes => "execute",
            Some(flags) if flags.read_only => "read",
            Some(_) => "edit",
            None => "other",
        };
        // Only a file tool is about its `path`: a command runs `command`, and a server tool's arguments are its own.
        let path = matches!(kind, "read" | "edit")
            .then(|| arguments["path"].as_str())
            .flatten()
            .filter(|path| !path.is_empty());
        let command = (kind == "execute")
            .then(|| arguments["command"].as_str())
            .flatten();
        // A page or a made file names what it is about too, though it is not a place the editor can open.
        let named = matches!(kind, "read" | "edit")
            .then(|| {
                arguments["url"]
                    .as_str()
                    .or_else(|| arguments["filename"].as_str())
            })
            .flatten()
            .filter(|named| !named.is_empty());
        let target = path.or(command).or(named);
        let title = target.map_or_else(
            || name.to_owned(),
            |target| format!("{name} {}", printable(target)),
        );
        let locations: Vec<Value> = path
            .map(|path| json!({"path": self.slot.session.cwd.join(path).to_string_lossy()}))
            .into_iter()
            .collect();
        let call = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": id,
            "title": title,
            "kind": kind,
            "status": "pending",
            "rawInput": arguments,
            "locations": locations,
        });
        lock_calls(&self.current.calls).push(shortened(&call));
        call
    }
}

impl Report for Updates {
    fn report(&self, event: &Event) -> io::Result<()> {
        let update = match event {
            Event::MessageDelta { text } if !text.is_empty() => json!({
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": text},
            }),
            Event::ReasoningDelta { text } if !text.is_empty() => json!({
                "sessionUpdate": "agent_thought_chunk",
                "content": {"type": "text", "text": text},
            }),
            Event::ToolCall { name, arguments } => self.tool_call(name, arguments),
            Event::PermissionRequest { allowed: false } => {
                self.current.denied.store(true, Ordering::Relaxed);
                return Ok(());
            }
            Event::PermissionRequest { .. } => json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": self.current.back_id(),
                "status": "in_progress",
            }),
            Event::ToolResult { output, failed } => {
                // A command that ran in the editor's terminal keeps showing it there.
                let content = match self.current.terminal() {
                    Some(terminal) => json!([{"type": "terminal", "terminalId": terminal}]),
                    None => {
                        json!([{"type": "content", "content": {"type": "text", "text": output}}])
                    }
                };
                let id = self.current.pop_id();
                let denied = self.current.denied.load(Ordering::Relaxed);
                let status = if *failed || denied {
                    "failed"
                } else {
                    "completed"
                };
                self.current.end_call(&id, status, output);
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": id,
                    "status": status,
                    "content": content,
                })
            }
            _ => return Ok(()),
        };
        self.peer.notify(
            "session/update",
            json!({"sessionId": self.slot.id, "update": update}),
        )?;
        // A command's git notices, printed as it ended.
        if matches!(event, Event::ToolResult { .. }) {
            send_notices(&self.peer, &self.slot)?;
        }
        Ok(())
    }
}

/// Forwards the loop's permission questions to the editor as `session/request_permission`.
struct Permissions {
    editor: Editor,
    halt: Arc<Halt>,
    slot: Arc<Slot>,
    current: Arc<Current>,
}

impl Asker for Permissions {
    /// "Always" is offered only for a file tool's path inside the folder; a grant without one would cover every path.
    fn ask(&mut self, request: &ApprovalRequest, remembers: bool) -> Option<ApprovalAnswer> {
        let remembers = remembers
            && request
                .target
                .as_deref()
                .is_some_and(|target| inside(&self.slot.session.cwd, target));
        let mut options =
            vec![json!({"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"})];
        if remembers {
            options.push(json!({
                "optionId": "allow_always",
                "name": "Always allow this path in this session",
                "kind": "allow_always",
            }));
        }
        options.push(json!({"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}));
        let mut call = json!({"toolCallId": self.current.back_id()});
        if let Some(destination) = &request.destination {
            call["title"] = json!(format!("{} {}", request.tool, printable(destination)));
        }
        let params = json!({
            "sessionId": self.editor.session,
            "toolCall": call,
            "options": options,
        });
        let answer = self.halt.while_asking(|| {
            self.editor
                .peer
                .request("session/request_permission", params, &self.editor.cancel)
        });
        let outcome = match &answer {
            Some(Ok(result)) => &result["outcome"],
            Some(Err(error)) => {
                eprintln!(
                    "draggy: The editor refused a permission request: {}",
                    printable(&error["message"].to_string())
                );
                &Value::Null
            }
            None => &Value::Null,
        };
        let chosen = (outcome["outcome"] == "selected")
            .then(|| outcome["optionId"].as_str())
            .flatten();
        Some(match chosen {
            Some("allow_once") => ApprovalAnswer::Once,
            Some("allow_always") if remembers => ApprovalAnswer::Workspace,
            _ => ApprovalAnswer::No,
        })
    }

    fn on_grant(&mut self, grant: &Grant) {
        if let Ok(mut state) = self.slot.state.lock() {
            state.grants.push(grant.clone());
        }
    }
}

/// Whether `target` names something below `folder`, not the folder itself or a way out of it.
fn inside(folder: &Path, target: &str) -> bool {
    let path = folder.join(target);
    let Ok(rest) = path.strip_prefix(folder) else {
        return false;
    };
    rest.components().next().is_some()
        && rest
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// The editor's `fs/*` methods, for the file tools, used only where `initialize` said the editor serves them.
#[derive(Clone)]
struct Editor {
    peer: Arc<Peer>,
    session: String,
    caps: ClientCaps,
    cancel: CancelSignal,
}

impl Editor {
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        match self.peer.request(method, params, &self.cancel) {
            Some(answer) => answer.map_err(|error| refused(&error)),
            None => Err("The turn was stopped before the editor answered.".to_owned()),
        }
    }
}

fn refused(error: &Value) -> String {
    format!(
        "The editor refused: {}",
        error["message"].as_str().unwrap_or("no reason given")
    )
}

impl EditorFiles for Editor {
    fn can_read(&self) -> bool {
        self.caps.read_file
    }

    fn can_write(&self) -> bool {
        self.caps.write_file
    }

    fn read(&self, path: &Path) -> Result<String, String> {
        let result = self.call(
            "fs/read_text_file",
            json!({"sessionId": self.session, "path": path.to_string_lossy()}),
        )?;
        result["content"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "The editor sent no content.".to_owned())
    }

    fn write(&self, path: &Path, text: &str) -> Result<(), String> {
        self.call(
            "fs/write_text_file",
            json!({"sessionId": self.session, "path": path.to_string_lossy(), "content": text}),
        )
        .map(|_| ())
    }
}

/// The editor's terminal, used only for commands outside the VM that the user approved one by one.
struct Terminal {
    editor: Editor,
    current: Arc<Current>,
}

impl EditorTerminal for Terminal {
    /// Creates the terminal, shows it on the call at once, waits for the exit, and always releases it. A timeout or a
    /// cancel kills the command first.
    fn run(
        &self,
        invocation: &ShellInvocation,
        cwd: &Path,
        limit: Duration,
        cancel: &CancelSignal,
    ) -> Result<CommandOutput, String> {
        let started = Instant::now();
        let peer = &self.editor.peer;
        let session = &self.editor.session;
        let env: Vec<Value> = NON_INTERACTIVE_ENV
            .iter()
            .map(|(name, value)| json!({"name": name, "value": value}))
            .collect();
        let created = match peer.request_cleanup(
            "terminal/create",
            json!({
                "sessionId": session,
                "command": invocation.file.to_string_lossy(),
                "args": invocation.args,
                "cwd": cwd.to_string_lossy(),
                "env": env,
                "outputByteLimit": OUTPUT_BYTE_LIMIT,
            }),
        ) {
            Some(Ok(value)) => value,
            Some(Err(error)) => return Err(refused(&error)),
            None => return Err("The editor did not answer terminal/create.".to_owned()),
        };
        let id = created["terminalId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("The editor sent no terminal id.")?
            .to_owned();
        if cancel.is_aborted() {
            let terminal = json!({"sessionId": session, "terminalId": id});
            peer.request_cleanup("terminal/kill", terminal.clone());
            peer.request_cleanup("terminal/release", terminal);
            return Ok(stopped(invocation, started));
        }
        self.current.set_terminal(Some(id.clone()));
        let _ = peer.notify(
            "session/update",
            json!({"sessionId": session, "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": self.current.back_id(),
                "status": "in_progress",
                "content": [{"type": "terminal", "terminalId": id}],
            }}),
        );
        let terminal = json!({"sessionId": session, "terminalId": id});
        let waited = peer.request_until(
            "terminal/wait_for_exit",
            terminal.clone(),
            cancel,
            started + limit,
        );
        let ended = match waited {
            Ok(Ok(exit)) => Ok((exit, false)),
            Ok(Err(error)) => Err(refused(&error)),
            Err(Unanswered::TimedOut) => {
                peer.request_cleanup("terminal/kill", terminal.clone());
                Ok((Value::Null, true))
            }
            Err(Unanswered::Cancelled | Unanswered::Closed) => {
                peer.request_cleanup("terminal/kill", terminal.clone());
                peer.request_cleanup("terminal/release", terminal);
                return Ok(stopped(invocation, started));
            }
        };
        let printed = match &ended {
            Ok(_) => peer.request_cleanup("terminal/output", terminal.clone()),
            Err(_) => None,
        };
        peer.request_cleanup("terminal/release", terminal);
        let (exit, timed_out) = ended?;
        let printed = printed.and_then(Result::ok).unwrap_or(Value::Null);
        let shown = clip(printed["output"].as_str().unwrap_or_default());
        let exit_code = exit["exitCode"]
            .as_i64()
            .and_then(|code| i32::try_from(code).ok());
        Ok(CommandOutput {
            success: exit_code == Some(0) && !timed_out,
            exit_code: exit_code.filter(|_| !timed_out),
            signal: exit["signal"].as_str().map(str::to_owned),
            timed_out,
            cancelled: false,
            output: shown.text,
            truncated: shown.truncated || printed["truncated"].as_bool() == Some(true),
            shell: invocation.shell.clone(),
            duration: started.elapsed(),
        })
    }
}

/// A command the turn stopped before it ended.
fn stopped(invocation: &ShellInvocation, started: Instant) -> CommandOutput {
    CommandOutput {
        success: false,
        exit_code: None,
        signal: None,
        timed_out: false,
        cancelled: true,
        output: String::new(),
        truncated: false,
        shell: invocation.shell.clone(),
        duration: started.elapsed(),
    }
}
