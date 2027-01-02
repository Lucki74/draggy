//! Whole turns through `Runs` against a scripted gateway: the real model client, engine, host, prompts and tool
//! registry, with the gateway's answers written out as llama-server's SSE frames.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use draggy_agent::agent_loop::{
    ApprovalAnswer, IdSource, ModelProfile, Permission, ToolAccess, TurnRequest,
};
use draggy_agent::effort::Effort;
use draggy_agent::permissions::PermissionMode;
use draggy_agent::prompts::{
    BrowserAbsence, PromptEnvironment, PromptProfile, PromptSettings, WebMode,
};
use draggy_agent::skills::{LoadedSkill, SkillReader};
use draggy_agent::subagent::{SubagentConfig, SubagentStatus, SubagentStepState};
use draggy_agent::task_manager::{CancelSignal, Message};
use draggy_agent_tools::files::FilesGroup;
use draggy_agent_tools::plan::PlanGroup;
use draggy_agent_tools::workspace::strip_verbatim;
use draggy_agent_tools::{ToolGroup, ToolRegistry, WorkspaceContext};
use draggy_providers::http::TransportError;
use serde_json::{Value, json};

use super::engine::{AppEngine, LocalEngine, Served};
use super::events::{AgentEvent, EventBody, EventSink, KeptEvents};
use super::host::{AppMessageRefs, AppText, AppTurnHost, WindowPlaces};
use super::model::{ErrorText, GatewayModelClient};
use super::prompts::UserReply;
use super::subagent::{BuildChild, ChildParts, ChildPlace, Children};
use super::tools::{AskUserGroup, SubagentSpecGroup, ToolSetup, files_group};
use super::{BuildParts, RunContext, Runs, TurnParts};
use crate::chat_gateway::{EnginePort, Serve};
use crate::ipc::files::{ChatFiles, FileNews, Quiet, rooted};

pub(super) const MODEL: &str = "@scripted/model";
const WAIT: Duration = Duration::from_secs(10);

/// One answer of the scripted gateway.
pub(super) enum Answer {
    /// A 200 stream, written in these pieces.
    Stream(Vec<String>),
    /// These pieces, then a stream that stays open until the reader goes.
    Hang(Vec<String>),
    /// These pieces, then a word every few milliseconds until the reader goes, as a reply still being written.
    Writing(Vec<String>),
    /// A refusal with this status and body.
    Refuse(u16, String),
    /// This answer once the flag is set, so a test can act while the request is in flight.
    After(Arc<AtomicBool>, Box<Answer>),
}

type Routes = Vec<(String, VecDeque<Answer>)>;

/// A gateway that answers each request with the next scripted answer and keeps every body it was sent.
#[derive(Clone, Default)]
pub(super) struct Gateway {
    answers: Arc<Mutex<VecDeque<Answer>>>,
    /// Answers for the turns whose first user message holds the key, such as a child's task.
    routes: Arc<Mutex<Routes>>,
    pub bodies: Arc<Mutex<Vec<Value>>>,
    /// Set when a hanging stream saw its reader go.
    pub left: Arc<Mutex<Option<Instant>>>,
}

impl Gateway {
    pub fn new(answers: Vec<Answer>) -> Self {
        Self {
            answers: Arc::new(Mutex::new(answers.into())),
            ..Self::default()
        }
    }

    pub fn with_route(self, key: &str, answers: Vec<Answer>) -> Self {
        self.routes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((key.to_owned(), answers.into()));
        self
    }

    /// More answers after the ones still waiting.
    pub fn extend(&self, answers: Vec<Answer>) {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(answers);
    }

    /// The bodies of the turns whose first user message holds `key`.
    pub fn bodies_for(&self, key: &str) -> Vec<Value> {
        self.bodies()
            .into_iter()
            .filter(|body| first_user(body).contains(key))
            .collect()
    }

    fn next_answer(&self, body: &Value) -> Option<Answer> {
        let first = first_user(body);
        let mut routes = self.routes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, answers)) = routes.iter_mut().find(|(key, _)| first.contains(key)) {
            return answers.pop_front();
        }
        drop(routes);
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }

    pub fn bodies(&self) -> Vec<Value> {
        self.bodies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn serve(&self) -> Serve {
        let gateway = self.clone();
        Arc::new(move |request, _port, sink, gone| {
            let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
            let mut next = gateway.next_answer(&body);
            gateway
                .bodies
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(body);
            while let Some(Answer::After(flag, answer)) = next {
                let started = Instant::now();
                while !flag.load(Ordering::SeqCst) && !gone() && started.elapsed() < WAIT {
                    std::thread::sleep(Duration::from_millis(5));
                }
                next = Some(*answer);
            }
            let writing = matches!(next, Some(Answer::Writing(_)));
            let (status, pieces, hang) = match next {
                Some(Answer::Stream(pieces)) => (200, pieces, false),
                Some(Answer::Hang(pieces) | Answer::Writing(pieces)) => (200, pieces, true),
                Some(Answer::Refuse(status, body)) => (status, vec![body], false),
                Some(Answer::After(..)) | None => {
                    return Err(TransportError {
                        message: "no answer scripted".to_owned(),
                        cause_message: None,
                        code: None,
                    });
                }
            };
            sink.head(status, &BTreeMap::new());
            for piece in pieces {
                if !sink.chunk(piece.as_bytes()) {
                    return Ok(());
                }
            }
            let started = Instant::now();
            let mut written = 0;
            while hang && started.elapsed() < WAIT {
                if gone() {
                    *gateway.left.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some(Instant::now());
                    break;
                }
                // Each word differs, so the loop's repetition check never ends the reply.
                written += 1;
                if writing && !sink.chunk(text_delta(&format!(" {written}")).as_bytes()) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        })
    }
}

/// The text of the first user message a body sends, where a child's task is.
fn first_user(body: &Value) -> String {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|message| message["role"] == "user")
        .map(|message| message["content"].to_string())
        .unwrap_or_default()
}

pub(super) fn no_port() -> EnginePort {
    Arc::new(|_| Box::pin(async { crate::chat_gateway::EngineRoute::at(0) }))
}

pub(super) fn frame(payload: &Value) -> String {
    format!("data: {payload}\n\n")
}

pub(super) fn text_delta(text: &str) -> String {
    frame(&json!({"choices": [{"index": 0, "delta": {"content": text}}]}))
}

/// A whole reply of plain text.
pub(super) fn text_reply(text: &str) -> Answer {
    Answer::Stream(vec![
        text_delta(text),
        frame(
            &json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 12, "completion_tokens": 3}}),
        ),
        "data: [DONE]\n\n".to_owned(),
    ])
}

/// A reply that calls one tool, its arguments split across two deltas.
pub(super) fn call_reply(id: &str, name: &str, args: &Value) -> Answer {
    let args = args.to_string();
    let (head, tail) = args.split_at(args.len() / 2);
    Answer::Stream(vec![
        frame(&json!({"choices": [{"index": 0, "delta": {"tool_calls": [
            {"index": 0, "id": id, "type": "function", "function": {"name": name, "arguments": head}}]}}]})),
        frame(&json!({"choices": [{"index": 0, "delta": {"tool_calls": [
            {"index": 0, "function": {"arguments": tail}}]}}]})),
        frame(&json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]})),
        "data: [DONE]\n\n".to_owned(),
    ])
}

struct NoSkills;

impl SkillReader for NoSkills {
    fn read(&mut self, _workspace_id: &str, _id: &str) -> Option<LoadedSkill> {
        None
    }
}

/// No local engine: every model here is a provider's.
struct NoLocal;

impl LocalEngine for NoLocal {
    fn served(&self) -> Option<Served> {
        None
    }

    fn start(&self, _model_path: &str, _context_size: i64, _exact: bool) -> Value {
        json!({"success": false})
    }
}

/// The tools a test turn gets: the plan, `ask_user`, and the file tools over `root`.
pub(super) fn registry(run: Option<&RunContext>, root: &Path) -> ToolRegistry {
    let runtime = tauri::async_runtime::handle().inner().clone();
    let ask_run = run.cloned().unwrap_or_else(test_context);
    ToolRegistry::new()
        .with_group(PlanGroup::new())
        .with_group(AskUserGroup::new(ask_run, false))
        .with_group(SubagentSpecGroup::default())
        .with_group(FilesGroup::new(WorkspaceContext::new(
            root.to_path_buf(),
            runtime,
        )))
}

/// A context for building a registry outside a run, only to read its definitions.
fn test_context() -> RunContext {
    RunContext {
        run_id: "none".to_owned(),
        chat_id: "none".to_owned(),
        cancel: CancelSignal::new(),
        prompts: Arc::default(),
        events: super::events::EventEmitter {
            run_id: "none".to_owned(),
            chat_id: "none".to_owned(),
            sink: Arc::new(KeptEvents::default()),
        },
        windows: Arc::default(),
        browser_used: Arc::default(),
    }
}

pub(super) fn turn_request(root: &Path, mode: PermissionMode) -> TurnRequest {
    TurnRequest {
        auto_memory: None,
        project_files: None,
        resume_research_prompt: None,
        no_limits: false,
        profile: ModelProfile {
            model: MODEL.to_owned(),
            tool_access: ToolAccess::Native,
            can_think: Some(false),
            efforts: None,
            thinking_allowed: true,
            native_vision: false,
            prompt_profile: PromptProfile::Full,
            scene_example: false,
            loop_limit: Some(10),
            max_context: Some(32_768),
            fixed_context: None,
            constrained_tool_calls: false,
            colibri: false,
        },
        workspace_id: "ws".to_owned(),
        settings: PromptSettings {
            effort: Effort::Medium,
            allow_max_in_chat: false,
            web_mode: WebMode::Off,
            custom_instructions: Vec::new(),
            project_instructions: None,
        },
        environment: PromptEnvironment {
            has_folder: true,
            project_root: Some(root.display().to_string()),
            code_execution: false,
            library_ready: false,
            has_skills: false,
            command_sandbox: None,
            no_sandbox: false,
            sandbox_network: false,
            sandbox_tools: Vec::new(),
            browser_absence: None,
            drawing_scripts: false,
        },
        tools: registry(None, root).definitions(),
        prompt_tools: Vec::new(),
        memory: None,
        skills: Vec::new(),
        date: "Saturday, December 12, 2026".to_owned(),
        now: "10:00".to_owned(),
        messages: vec![Message {
            id: "u1".to_owned(),
            role: "user".to_owned(),
            content: "Please help.".to_owned(),
            ..Message::default()
        }],
        is_continuation: false,
        seed: None,
        compaction: None,
        permission: Some(Permission {
            rater: None,
            mode,
            grants: Vec::new(),
            rules: Vec::new(),
            host_commands: false,
        }),
        context_base: None,
        subagent: SubagentConfig::default(),
    }
}

/// The run's real parts over the scripted gateway. `browser` marks the run as one that drove the browser.
pub(super) fn build(gateway: &Gateway, root: &Path, browser: bool) -> BuildParts {
    build_with(gateway, root, browser, child_parts(gateway, root))
}

pub(super) fn build_with(
    gateway: &Gateway,
    root: &Path,
    browser: bool,
    children: BuildChild,
) -> BuildParts {
    let serve = gateway.serve();
    let root = root.to_path_buf();
    Box::new(move |run: &RunContext| {
        run.browser_used.store(browser, Ordering::SeqCst);
        parts(run, serve, &root, children)
    })
}

/// A child's real parts over the same gateway: plan, `ask_user` and the subagent tool too, which the host must hide.
pub(super) fn child_parts(gateway: &Gateway, root: &Path) -> BuildChild {
    let root = root.to_path_buf();
    child_parts_over(gateway, move |run| registry(Some(run), &root))
}

/// A child's real parts over the same gateway, with the tools `tools` gives it.
pub(super) fn child_parts_over(
    gateway: &Gateway,
    tools: impl Fn(&RunContext) -> ToolRegistry + Send + Sync + 'static,
) -> BuildChild {
    let serve = gateway.serve();
    Arc::new(move |run: &RunContext, _: Option<&ChildPlace>| ChildParts {
        model: Box::new(GatewayModelClient {
            serve: Arc::clone(&serve),
            port: no_port(),
            cancel: run.cancel.clone(),
            sampling: serde_json::Map::new(),
            errors: ErrorText::default(),
        }),
        engine: Box::new(AppEngine {
            windows: Arc::clone(&run.windows),
            local: Box::new(NoLocal),
            serve: Arc::clone(&serve),
            port: no_port(),
            cancel: run.cancel.clone(),
        }),
        skills: Box::new(NoSkills),
        tools: tools(run),
        refs: Box::new(AppMessageRefs),
        hooks: None,
    })
}

fn parts(run: &RunContext, serve: Serve, root: &Path, children: BuildChild) -> TurnParts {
    TurnParts {
        model: Box::new(GatewayModelClient {
            serve: Arc::clone(&serve),
            port: no_port(),
            cancel: run.cancel.clone(),
            sampling: serde_json::Map::new(),
            errors: ErrorText::default(),
        }),
        engine: Box::new(AppEngine {
            windows: Arc::clone(&run.windows),
            local: Box::new(NoLocal),
            serve,
            port: no_port(),
            cancel: run.cancel.clone(),
        }),
        skills: Box::new(NoSkills),
        tools: Box::new(registry(Some(run), root)),
        host: Box::new(AppTurnHost {
            inbox: None,
            hooks: None,
            text: AppText::default(),
            unattended: false,
            prompts: Arc::clone(&run.prompts),
            events: run.events.clone(),
            cancel: run.cancel.clone(),
            plan: None,
            steering: None,
            places: WindowPlaces::new(run, &run.run_id, run.cancel.clone()),
            spend: None,
        }),
        refs: Box::new(AppMessageRefs),
        children: Some(Children {
            build: children,
            text: AppText::default(),
            unattended: false,
            profiles: HashMap::new(),
            spend: None,
            steering: None,
            place: None,
        }),
    }
}

/// Counts what the runs did to the browser: stops, then releases.
#[derive(Default)]
struct Browser(Mutex<(u32, u32)>);

impl super::BrowserHooks for Arc<Browser> {
    fn stop(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).0 += 1;
    }

    fn release(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).1 += 1;
    }
}

struct Harness {
    runs: Arc<Runs>,
    sink: Arc<KeptEvents>,
    browser: Arc<Browser>,
    folder: tempfile::TempDir,
}

impl Harness {
    fn new() -> Self {
        Self::sending_through(|kept| kept)
    }

    /// Events pass through the sink `through` makes before they are kept.
    fn sending_through(through: impl FnOnce(Arc<dyn EventSink>) -> Arc<dyn EventSink>) -> Self {
        let sink = Arc::new(KeptEvents::default());
        let browser = Arc::new(Browser::default());
        let runs = Arc::new(Runs::new(
            through(Arc::clone(&sink) as Arc<dyn EventSink>),
            Box::new(Arc::clone(&browser)),
        ));
        Self {
            runs,
            sink,
            browser,
            folder: tempfile::tempdir().expect("temp folder"),
        }
    }

    fn start(&self, gateway: &Gateway, mode: PermissionMode, browser: bool) {
        let request = turn_request(self.folder.path(), mode);
        let parts = build(gateway, self.folder.path(), browser);
        self.runs
            .start("run-1", "chat-1", request, parts)
            .expect("started");
    }

    /// Starts run `number` in its own chat, opened by `Parent <number>` so the gateway can route its answers.
    fn start_parent(
        &self,
        number: u32,
        gateway: &Gateway,
        mode: PermissionMode,
        children: BuildChild,
    ) {
        self.start_parent_with_slots(1, number, gateway, mode, children);
    }

    fn start_parent_with_slots(
        &self,
        slots: usize,
        number: u32,
        gateway: &Gateway,
        mode: PermissionMode,
        children: BuildChild,
    ) {
        let mut request = turn_request(self.folder.path(), mode);
        request.messages[0].content = format!("Parent {number}");
        request.subagent.settings.concurrency = slots;
        request.subagent.open_groups = vec!["files".to_owned()];
        let parts = build_with(gateway, self.folder.path(), false, children);
        self.runs
            .start(
                &format!("run-{number}"),
                &format!("chat-{number}"),
                request,
                parts,
            )
            .expect("started");
    }

    /// The first event that `matches`, waiting for it.
    fn wait_for(&self, matches: impl Fn(&EventBody) -> bool) -> AgentEvent {
        self.wait_event(|event| matches(&event.body))
    }

    /// The first event of any run that `matches`, waiting for it.
    fn wait_event(&self, matches: impl Fn(&AgentEvent) -> bool) -> AgentEvent {
        let started = Instant::now();
        loop {
            let found = self
                .sink
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .find(|event| matches(event))
                .cloned();
            if let Some(event) = found {
                return event;
            }
            assert!(
                started.elapsed() < WAIT,
                "no such event in {:?}",
                self.events()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn events(&self) -> Vec<EventBody> {
        self.sink
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|event| event.body.clone())
            .collect()
    }

    /// How the run ended: its result, or the failure's words.
    fn ended(&self) -> Result<super::events::TurnResult, String> {
        self.ended_run("run-1")
    }

    fn ended_run(&self, run_id: &str) -> Result<super::events::TurnResult, String> {
        let event = self.wait_event(|event| {
            event.run_id == run_id
                && matches!(
                    event.body,
                    EventBody::Done { .. } | EventBody::Failed { .. }
                )
        });
        match event.body {
            EventBody::Done { result } => Ok(*result),
            EventBody::Failed { message } => Err(message),
            _ => unreachable!(),
        }
    }
}

/// The tool results the model was sent back, in order.
pub(super) fn tool_messages(body: &Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["content"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn a_plain_turn_streams_its_answer_and_ends() {
    let harness = Harness::new();
    let gateway = Gateway::new(vec![text_reply("Hello there.")]);
    harness.start(&gateway, PermissionMode::Auto, false);
    let result = harness.ended().expect("done");
    assert_eq!(result.content, "Hello there.");
    assert!(!result.aborted);
    assert!(harness.events().iter().any(|body| matches!(body,
        EventBody::Patch { content, .. } if content == "Hello there.")));
    let sent = gateway.bodies();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["model"], MODEL);
    assert_eq!(sent[0]["stream"], true);
    assert!(
        sent[0]["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty())
    );
    assert!(!harness.runs.is_running("chat-1"));
}

#[test]
fn a_turn_reads_a_file_writes_a_plan_and_asks_the_user() {
    let harness = Harness::new();
    std::fs::write(harness.folder.path().join("notes.txt"), "the port is 8080").expect("notes");
    let gateway = Gateway::new(vec![
        call_reply("c1", "read_file", &json!({"path": "notes.txt"})),
        call_reply(
            "c2",
            "update_plan",
            &json!({"steps": "[x] Read the notes\n[>] Ask"}),
        ),
        call_reply(
            "c3",
            "ask_user",
            &json!({"question": "Which port?", "options": ["8080", "9090"]}),
        ),
        text_reply("Using 9090."),
    ]);
    harness.start(&gateway, PermissionMode::Auto, false);
    let asked = harness.wait_for(|body| matches!(body, EventBody::Question { .. }));
    let EventBody::Question { id, question } = asked.body else {
        unreachable!()
    };
    assert_eq!(question.item.options, ["8080", "9090"]);
    let reply = UserReply {
        choices: vec!["9090".to_owned()],
        ..UserReply::default()
    };
    assert!(harness.runs.prompts().resolve_answer(&id, Some(reply)));
    let result = harness.ended().expect("done");
    assert_eq!(result.content.trim(), "Using 9090.");
    assert_eq!(
        result.tool_calls,
        BTreeMap::from([
            ("ask_user".to_owned(), 1),
            ("read_file".to_owned(), 1),
            ("update_plan".to_owned(), 1)
        ])
    );
    assert!(
        harness
            .events()
            .iter()
            .any(|body| matches!(body, EventBody::Plan { items } if items.len() == 2))
    );
    let last = gateway.bodies().pop().expect("bodies");
    let results = tool_messages(&last);
    assert!(results[0].contains("the port is 8080"), "{results:?}");
    assert!(
        results[2].starts_with("TOOL RESULT (ask_user): The user answered: 9090"),
        "{results:?}"
    );
}

#[test]
fn an_approval_allows_or_refuses_a_write() {
    for (answer, written) in [(ApprovalAnswer::Once, true), (ApprovalAnswer::No, false)] {
        let harness = Harness::new();
        let gateway = Gateway::new(vec![
            call_reply(
                "c1",
                "write_file",
                &json!({"path": "out.txt", "content": "hi"}),
            ),
            text_reply("Finished."),
        ]);
        harness.start(&gateway, PermissionMode::Ask, false);
        let asked = harness.wait_for(|body| matches!(body, EventBody::Approval { .. }));
        let EventBody::Approval { id, tool, .. } = asked.body else {
            unreachable!()
        };
        assert_eq!(tool, "write_file");
        assert!(harness.runs.prompts().resolve_approval(&id, answer));
        let result = harness.ended().expect("done");
        assert_eq!(result.content.trim(), "Finished.");
        assert_eq!(
            harness.folder.path().join("out.txt").exists(),
            written,
            "{answer:?}"
        );
        let results = tool_messages(&gateway.bodies()[1]);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].contains("Created"), written, "{results:?}");
    }
}

#[test]
fn stopping_a_turn_mid_stream_ends_it_at_once() {
    let harness = Harness::new();
    let gateway = Gateway::new(vec![Answer::Hang(vec![text_delta("Half an ans")])]);
    harness.start(&gateway, PermissionMode::Auto, true);
    // The loop sends snapshots as new tokens arrive, so a stalled stream's last words wait in its batch; the result
    // carries them.
    harness.wait_for(|body| matches!(body, EventBody::Steps { .. }));
    let second = turn_request(harness.folder.path(), PermissionMode::Auto);
    let busy = harness.runs.start(
        "run-2",
        "chat-1",
        second,
        build(&gateway, harness.folder.path(), false),
    );
    assert!(busy.is_err(), "a chat runs one turn at a time");
    std::thread::sleep(Duration::from_millis(50));
    let stopped = Instant::now();
    assert!(harness.runs.abort("chat-1"));
    let result = harness.ended().expect("done");
    assert!(result.aborted);
    assert!(result.content.contains("Half an ans"), "{result:?}");
    assert!(
        stopped.elapsed() < Duration::from_secs(2),
        "{:?}",
        stopped.elapsed()
    );
    while gateway
        .left
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_none()
    {
        assert!(
            stopped.elapsed() < Duration::from_secs(2),
            "the gateway never saw the reader go"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // The run drove the browser, so stopping it stops the browser and its end takes the agent's frame off.
    assert_eq!(
        *harness
            .browser
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
        (1, 1)
    );
    assert!(!harness.runs.abort("chat-1"));
}

fn unavailable() -> Answer {
    Answer::Refuse(
        503,
        json!({"error": {"kind": "provider-unreachable", "message": "Service unavailable"}})
            .to_string(),
    )
}

#[test]
fn a_failure_before_anything_was_written_is_retried_quietly() {
    let harness = Harness::new();
    let gateway = Gateway::new(vec![unavailable(), text_reply("Back again.")]);
    harness.start(&gateway, PermissionMode::Auto, false);
    let result = harness.ended().expect("done");
    assert_eq!(result.content, "Back again.");
    assert_eq!(gateway.bodies().len(), 2);
}

#[test]
fn a_failure_after_a_tool_ran_is_not_retried() {
    let harness = Harness::new();
    std::fs::write(harness.folder.path().join("notes.txt"), "notes").expect("notes");
    let gateway = Gateway::new(vec![
        call_reply("c1", "read_file", &json!({"path": "notes.txt"})),
        unavailable(),
        text_reply("Should not be asked for."),
    ]);
    harness.start(&gateway, PermissionMode::Auto, false);
    let failed = harness.ended().expect_err("failed");
    assert!(failed.contains("503"), "{failed}");
    assert_eq!(gateway.bodies().len(), 2);
}

#[test]
fn a_turn_that_panics_still_ends() {
    let harness = Harness::new();
    let request = turn_request(harness.folder.path(), PermissionMode::Auto);
    harness
        .runs
        .start(
            "run-1",
            "chat-1",
            request,
            Box::new(|_| panic!("a broken part")),
        )
        .expect("started");
    assert_eq!(
        harness.ended().expect_err("failed"),
        "The turn stopped on an internal error."
    );
    assert!(!harness.runs.is_running("chat-1"));
}

/// A reply that starts a child on `task`, which may edit when `edits` is set.
pub(super) fn spawn_call(id: &str, task: &str, edits: bool) -> Answer {
    call_reply(
        id,
        "run_subagent",
        &json!({"task": task, "label": task, "allow_edits": edits}),
    )
}

/// The subagent card a batch of steps carries, by its step id.
fn card_of(body: &EventBody) -> Option<(String, SubagentStepState)> {
    let (EventBody::Patch { steps, .. } | EventBody::Steps { steps }) = body else {
        return None;
    };
    steps
        .iter()
        .find_map(|step| Some((step.id.clone()?, step.subagent()?)))
}

fn wait_until(done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < WAIT, "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Harness {
    /// Run `run_id`'s subagent card once it shows `status`.
    fn card(&self, run_id: &str, status: SubagentStatus) -> (String, SubagentStepState) {
        let event = self.wait_event(|event| {
            event.run_id == run_id
                && card_of(&event.body).is_some_and(|(_, card)| card.status == status)
        });
        card_of(&event.body).expect("card")
    }

    /// Answers the approval run `run_id` waits on for `tool`, and returns its id.
    fn approval_for(&self, run_id: &str, tool: &str) -> String {
        let event = self.wait_event(|event| {
            event.run_id == run_id
                && matches!(&event.body, EventBody::Approval { tool: asked, .. } if asked == tool)
        });
        let EventBody::Approval { id, .. } = event.body else {
            unreachable!()
        };
        id
    }

    /// Nothing is left behind once every run ended: no slot, no child and no open question.
    fn assert_settled(&self) {
        wait_until(|| self.runs.slots.counts() == (0, 0));
        assert!(self.runs.subagents.is_empty());
        assert!(self.runs.prompts.is_empty());
    }
}

/// The card a finished turn ends with.
fn final_card(result: &super::events::TurnResult) -> SubagentStepState {
    result
        .steps
        .iter()
        .find_map(|step| step.subagent())
        .expect("a subagent card")
}

#[test]
fn readers_overlap_up_to_the_limit_and_an_editor_runs_alone() {
    use std::sync::mpsc;

    let pool = Arc::new(super::subagent::SlotPool::default());
    let (started_tx, started) = mpsc::channel::<&'static str>();
    let mut releases = HashMap::new();
    let mut threads = Vec::new();
    for (name, read_only) in [
        ("reader-1", true),
        ("reader-2", true),
        ("reader-3", true),
        ("editor", false),
    ] {
        let (release_tx, release) = mpsc::channel::<()>();
        releases.insert(name, release_tx);
        let slot = pool.enqueue(read_only, 2);
        let started_tx = started_tx.clone();
        threads.push(std::thread::spawn(move || {
            assert!(slot.wait(&CancelSignal::new()));
            started_tx.send(name).expect("started");
            release.recv().expect("release");
            drop(slot);
        }));
        // Each queues before the next starts, so the line keeps this order.
        let queued = threads.len();
        wait_until(|| {
            let (running, waiting) = pool.counts();
            running + waiting == queued
        });
    }
    let next = || started.recv_timeout(WAIT).expect("a child started");
    let quiet = || started.recv_timeout(Duration::from_millis(100)).is_err();
    let mut first = [next(), next()];
    first.sort_unstable();
    assert_eq!(first, ["reader-1", "reader-2"]);
    assert!(quiet(), "a third reader waits for the limit");
    assert_eq!(pool.counts(), (2, 2));
    releases["reader-1"].send(()).expect("release");
    assert_eq!(next(), "reader-3");
    releases["reader-2"].send(()).expect("release");
    wait_until(|| pool.counts() == (1, 1));
    assert!(quiet(), "the editor waits for every reader");
    releases["reader-3"].send(()).expect("release");
    assert_eq!(next(), "editor");
    assert_eq!(pool.counts(), (1, 0));
    releases["editor"].send(()).expect("release");
    for thread in threads {
        thread.join().expect("thread");
    }
    assert_eq!(pool.counts(), (0, 0));
}

#[test]
fn stopping_a_queued_subagent_settles_it_at_once() {
    let harness = Harness::new();
    let gateway = Gateway::default()
        .with_route(
            "Parent 1",
            vec![spawn_call("p1", "Task one", false), text_reply("One done.")],
        )
        .with_route(
            "Parent 2",
            vec![spawn_call("p2", "Task two", false), text_reply("Two done.")],
        )
        .with_route("Task one", vec![Answer::Hang(Vec::new())]);
    let children = child_parts(&gateway, harness.folder.path());
    harness.start_parent(1, &gateway, PermissionMode::Auto, Arc::clone(&children));
    harness.card("run-1", SubagentStatus::Running);
    harness.start_parent(2, &gateway, PermissionMode::Auto, children);
    let (step_id, _) = harness.card("run-2", SubagentStatus::Queued);
    wait_until(|| harness.runs.slots.counts() == (1, 1));

    let stopped = Instant::now();
    assert!(harness.runs.stop_subagent(&step_id));
    let result = harness.ended_run("run-2").expect("done");
    assert!(
        stopped.elapsed() < Duration::from_secs(2),
        "{:?}",
        stopped.elapsed()
    );
    assert_eq!(result.content.trim(), "Two done.");
    let card = final_card(&result);
    assert_eq!(card.status, SubagentStatus::Stopped);
    assert_eq!(
        card.summary.as_deref(),
        Some("The subagent was stopped before it started.")
    );
    let told = tool_messages(&gateway.bodies_for("Parent 2")[1]);
    assert!(
        told[0].contains("Subagent stopped after 0 tool calls"),
        "{told:?}"
    );
    // The other chat's child still runs in its slot.
    assert!(harness.runs.is_running("chat-1"));
    assert_eq!(harness.runs.slots.counts(), (1, 0));
    assert!(!harness.runs.stop_subagent(&step_id));

    assert!(harness.runs.abort("chat-1"));
    assert!(harness.ended_run("run-1").expect("done").aborted);
    harness.assert_settled();
}

/// A reply that starts one read-only child per task.
fn spawn_calls(tasks: &[&str]) -> Answer {
    let calls: Vec<Value> = tasks
        .iter()
        .enumerate()
        .map(|(index, task)| {
            let args = json!({"task": task, "label": task}).to_string();
            json!({"index": index, "id": format!("p{index}"), "type": "function",
                "function": {"name": "run_subagent", "arguments": args}})
        })
        .collect();
    Answer::Stream(vec![
        frame(&json!({"choices": [{"index": 0, "delta": {"tool_calls": calls}}]})),
        frame(&json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]})),
        "data: [DONE]\n\n".to_owned(),
    ])
}

#[test]
fn readers_asked_for_in_one_reply_run_together_up_to_the_limit() {
    let harness = Harness::new();
    let answer = Arc::new(AtomicBool::new(false));
    let held = |text: &str| {
        vec![Answer::After(
            Arc::clone(&answer),
            Box::new(text_reply(text)),
        )]
    };
    let gateway = Gateway::default()
        .with_route(
            "Parent 1",
            vec![
                spawn_calls(&["Task one", "Task two", "Task three"]),
                text_reply("All done."),
            ],
        )
        .with_route("Task one", held("First."))
        .with_route("Task two", held("Second."))
        .with_route("Task three", held("Third."));
    let children = child_parts(&gateway, harness.folder.path());
    harness.start_parent_with_slots(2, 1, &gateway, PermissionMode::Auto, children);
    wait_until(|| harness.runs.slots.counts() == (2, 1));
    wait_until(|| {
        ["Task one", "Task two"]
            .iter()
            .all(|task| gateway.bodies_for(task).len() == 1)
    });
    assert!(gateway.bodies_for("Task three").is_empty());

    answer.store(true, Ordering::SeqCst);
    let result = harness.ended_run("run-1").expect("done");
    assert_eq!(result.content.trim(), "All done.");
    let told = tool_messages(&gateway.bodies_for("Parent 1")[1]);
    assert_eq!(told.len(), 3, "{told:?}");
    for (message, summary) in told.iter().zip(["First.", "Second.", "Third."]) {
        assert!(message.contains(summary), "{told:?}");
    }
    harness.assert_settled();
}

#[test]
fn stopping_a_parent_stops_its_queued_and_running_children() {
    let harness = Harness::new();
    let gateway = Gateway::default()
        .with_route(
            "Parent 1",
            vec![spawn_call("p1", "Task one", true), text_reply("Never.")],
        )
        .with_route(
            "Parent 2",
            vec![spawn_call("p2", "Task two", false), text_reply("Never.")],
        )
        .with_route(
            "Task one",
            vec![call_reply(
                "w1",
                "write_file",
                &json!({"path": "out.txt", "content": "hi"}),
            )],
        );
    let children = child_parts(&gateway, harness.folder.path());
    harness.start_parent(1, &gateway, PermissionMode::Ask, Arc::clone(&children));
    let spawn = harness.approval_for("run-1", "run_subagent");
    assert!(
        harness
            .runs
            .prompts
            .resolve_approval(&spawn, ApprovalAnswer::Once)
    );
    // The child's question shows on the parent's run, under an id of its own.
    let write = harness.approval_for("run-1", "write_file");
    assert!(write.starts_with("run-1-sub-run-1-"), "{write}");
    harness.start_parent(2, &gateway, PermissionMode::Auto, children);
    harness.card("run-2", SubagentStatus::Queued);
    wait_until(|| harness.runs.slots.counts() == (1, 1));

    let stopped = Instant::now();
    assert!(harness.runs.abort("chat-1"));
    assert!(harness.runs.abort("chat-2"));
    for run_id in ["run-1", "run-2"] {
        let result = harness.ended_run(run_id).expect("done");
        assert!(result.aborted, "{run_id}");
    }
    assert!(
        stopped.elapsed() < Duration::from_secs(2),
        "{:?}",
        stopped.elapsed()
    );
    harness.assert_settled();
    assert!(
        !harness
            .runs
            .prompts
            .resolve_approval(&write, ApprovalAnswer::Once)
    );
    assert!(!harness.folder.path().join("out.txt").exists());
}

#[test]
fn a_childs_approval_answered_by_its_id_lets_the_child_go_on() {
    for (answer, written) in [(ApprovalAnswer::Once, true), (ApprovalAnswer::No, false)] {
        let harness = Harness::new();
        let gateway = Gateway::default()
            .with_route(
                "Parent 1",
                vec![
                    spawn_call("p1", "Task one", true),
                    text_reply("Parent done."),
                ],
            )
            .with_route(
                "Task one",
                vec![
                    call_reply(
                        "w1",
                        "write_file",
                        &json!({"path": "out.txt", "content": "hi"}),
                    ),
                    text_reply("Child done."),
                ],
            );
        let children = child_parts(&gateway, harness.folder.path());
        harness.start_parent(1, &gateway, PermissionMode::Ask, children);
        let spawn = harness.approval_for("run-1", "run_subagent");
        assert!(
            harness
                .runs
                .prompts
                .resolve_approval(&spawn, ApprovalAnswer::Once)
        );
        // The window answers the child's card with the id the event carried, as for the parent's own.
        let write = harness.approval_for("run-1", "write_file");
        assert!(harness.runs.prompts.resolve_approval(&write, answer));
        let result = harness.ended_run("run-1").expect("done");
        assert_eq!(result.content.trim(), "Parent done.");
        assert_eq!(final_card(&result).status, SubagentStatus::Done);
        assert_eq!(
            harness.folder.path().join("out.txt").exists(),
            written,
            "{answer:?}"
        );
        let child = tool_messages(&gateway.bodies_for("Task one")[1]);
        assert_eq!(child[0].contains("Created"), written, "{child:?}");
        harness.assert_settled();
    }
}

#[test]
fn stopping_one_child_closes_its_approval_and_the_parent_goes_on() {
    let harness = Harness::new();
    let gateway = Gateway::default()
        .with_route(
            "Parent 1",
            vec![
                spawn_call("p1", "Task one", true),
                text_reply("Parent done."),
            ],
        )
        .with_route(
            "Task one",
            vec![call_reply(
                "w1",
                "write_file",
                &json!({"path": "out.txt", "content": "hi"}),
            )],
        );
    let children = child_parts(&gateway, harness.folder.path());
    harness.start_parent(1, &gateway, PermissionMode::Ask, children);
    let spawn = harness.approval_for("run-1", "run_subagent");
    assert!(
        harness
            .runs
            .prompts
            .resolve_approval(&spawn, ApprovalAnswer::Once)
    );
    let write = harness.approval_for("run-1", "write_file");
    let (step_id, _) = harness.card("run-1", SubagentStatus::Running);
    assert!(harness.runs.stop_subagent(&step_id));
    let result = harness.ended_run("run-1").expect("done");
    assert!(!result.aborted);
    assert_eq!(result.content.trim(), "Parent done.");
    assert_eq!(final_card(&result).status, SubagentStatus::Stopped);
    let told = tool_messages(&gateway.bodies_for("Parent 1")[1]);
    assert!(told[0].contains("Subagent stopped"), "{told:?}");
    harness.assert_settled();
    assert!(
        !harness
            .runs
            .prompts
            .resolve_approval(&write, ApprovalAnswer::Once)
    );
    assert!(!harness.folder.path().join("out.txt").exists());
}

#[test]
fn only_the_parent_hears_where_the_browser_can_be_set_up() {
    const HINT: &str = "The agent browser is not set up on this computer";
    let harness = Harness::new();
    let gateway = Gateway::default()
        .with_route(
            "Parent 1",
            vec![spawn_call("p1", "Task one", false), text_reply("Done.")],
        )
        .with_route("Task one", vec![text_reply("Found it.")]);
    let mut request = turn_request(harness.folder.path(), PermissionMode::Auto);
    request.messages[0].content = "Parent 1".to_owned();
    request.subagent.open_groups = vec!["files".to_owned()];
    request.settings.web_mode = WebMode::On;
    request.environment.browser_absence = Some(BrowserAbsence::NotSetUp);
    let parts = build_with(
        &gateway,
        harness.folder.path(),
        false,
        child_parts(&gateway, harness.folder.path()),
    );
    harness
        .runs
        .start("run-1", "chat-1", request, parts)
        .expect("started");
    harness.ended_run("run-1").expect("done");
    let system = |body: &Value| {
        body["messages"][0]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned()
    };
    assert!(system(&gateway.bodies_for("Parent 1")[0]).contains(HINT));
    assert!(!system(&gateway.bodies_for("Task one")[0]).contains(HINT));
}

#[test]
fn a_child_that_panics_fails_and_gives_its_slot_back() {
    let harness = Harness::new();
    let gateway = Gateway::default().with_route(
        "Parent 1",
        vec![
            spawn_call("p1", "Task one", false),
            text_reply("After the panic."),
        ],
    );
    let broken: BuildChild = Arc::new(|_: &RunContext, _: Option<&ChildPlace>| -> ChildParts {
        panic!("a broken child")
    });
    harness.start_parent(1, &gateway, PermissionMode::Auto, broken);
    let result = harness.ended_run("run-1").expect("done");
    assert_eq!(result.content.trim(), "After the panic.");
    let card = final_card(&result);
    assert_eq!(card.status, SubagentStatus::Failed);
    assert_eq!(
        card.summary.as_deref(),
        Some("The subagent failed: it stopped on an internal error.")
    );
    assert!(
        harness
            .events()
            .iter()
            .any(|body| matches!(body, EventBody::ChildRun { active: false, .. }))
    );
    harness.assert_settled();
}

/// The recorded life of one subagent, which `subagentCoreEvents.test.tsx` plays through the window's bridge.
const RECORDING: &str = "../../shared/fixtures/agentevents/subagent.json";

/// Keeps step snapshots back a while, as a busy parent thread does.
struct SlowSteps(Arc<dyn EventSink>);

impl EventSink for SlowSteps {
    fn emit(&self, event: &AgentEvent) {
        if matches!(
            event.body,
            EventBody::Steps { .. } | EventBody::Patch { .. }
        ) {
            std::thread::sleep(Duration::from_millis(50));
        }
        self.0.emit(event);
    }
}

#[test]
fn a_message_a_child_takes_shows_taken_after_the_rows_before_it() {
    let harness = Harness::sending_through(|kept| Arc::new(SlowSteps(kept)));
    std::fs::write(harness.folder.path().join("notes.txt"), "the port is 8080").expect("notes");
    let asked = Arc::new(AtomicBool::new(false));
    let gateway = Gateway::default()
        .with_route(
            "Parent 1",
            vec![
                spawn_call("p1", "Find the port", false),
                text_reply("All done."),
            ],
        )
        .with_route(
            "Find the port",
            vec![
                Answer::After(
                    Arc::clone(&asked),
                    Box::new(call_reply("r1", "read_file", &json!({"path": "notes.txt"}))),
                ),
                text_reply("It is 8080."),
            ],
        );
    let children = child_parts(&gateway, harness.folder.path());
    harness.start_parent(1, &gateway, PermissionMode::Auto, children);
    let (step_id, _) = harness.card("run-1", SubagentStatus::Running);
    wait_until(|| gateway.bodies_for("Find the port").len() == 1);
    assert!(
        harness
            .runs
            .message_subagent(&step_id, "Also check the host.")
    );
    asked.store(true, Ordering::SeqCst);
    harness.ended_run("run-1").expect("done");

    let events = harness.events();
    let shows = |kind: &str| {
        events.iter().position(|body| {
            card_of(body).is_some_and(|(_, card)| {
                card.steps
                    .iter()
                    .any(|step| step.kind == kind && step.is_complete == Some(true))
            })
        })
    };
    let read = shows("reading").expect("the read row");
    let steered = shows("steer").expect("the message row");
    let taken = events
        .iter()
        .rposition(|body| {
            matches!(body, EventBody::SubagentState { active: true, pending, .. } if pending.is_empty())
        })
        .expect("the message taken");
    assert!(read < taken && taken < steered, "{events:?}");
}

/// What the window acts on for a subagent, without what timing decides: a card snapshot keeps the steps the card ends
/// with, since a step dropped later shows only when a batch edge falls first; a snapshot repeating the last card is dropped.
fn subagent_recording(events: &[AgentEvent]) -> Vec<Value> {
    let sent: Vec<Value> = events
        .iter()
        .map(|event| untimed(serde_json::to_value(event).expect("json")))
        .collect();
    let done = sent
        .iter()
        .find(|event| event["type"] == "done")
        .expect("the run ended");
    let lasting: Vec<Value> = subagent_cards(&done["result"]["steps"])
        .iter()
        .filter_map(|card| card["subagent"]["steps"].as_array())
        .flatten()
        .map(|step| step["id"].clone())
        .collect();
    let mut kept: Vec<Value> = Vec::new();
    let mut shown: Option<Vec<Value>> = None;
    for (event, mut sent) in events.iter().zip(sent.iter().cloned()) {
        match &event.body {
            EventBody::Patch { .. } | EventBody::Steps { .. } => {
                let cards = settled_cards(&sent["steps"], &lasting);
                if cards.is_empty() || shown.as_ref() == Some(&cards) {
                    continue;
                }
                shown = Some(cards.clone());
                sent = json!({"runId": sent["runId"], "chatId": sent["chatId"], "type": "steps", "steps": cards});
            }
            EventBody::Done { .. } => {
                sent["result"]["metrics"] = Value::Null;
                sent["result"]["steps"] = json!(settled_cards(&sent["result"]["steps"], &lasting));
            }
            EventBody::SubagentState { .. } | EventBody::ChildRun { .. } => {}
            _ => continue,
        }
        kept.push(sent);
    }
    kept
}

/// `value` without the steps' start times and durations, which the clock decides.
fn untimed(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(key, _)| key != "startedAt" && key != "tookMs")
                .map(|(key, item)| (key, untimed(item)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(untimed).collect()),
        other => other,
    }
}

fn subagent_cards(steps: &Value) -> Vec<Value> {
    steps
        .as_array()
        .into_iter()
        .flatten()
        .filter(|step| step["type"] == "subagent")
        .cloned()
        .collect()
}

/// The subagent cards in `steps`, each with only its settled steps among `lasting`.
fn settled_cards(steps: &Value, lasting: &[Value]) -> Vec<Value> {
    let mut cards = subagent_cards(steps);
    for card in &mut cards {
        if let Some(nested) = card["subagent"]["steps"].as_array_mut() {
            nested.retain(|step| step["isComplete"] == true && lasting.contains(&step["id"]));
        }
    }
    cards
}

#[test]
fn a_subagent_life_reads_as_the_window_expects() {
    let harness = Harness::new();
    std::fs::write(harness.folder.path().join("notes.txt"), "the port is 8080").expect("notes");
    let asked = Arc::new(AtomicBool::new(false));
    let answer: String = (1..=170)
        .map(|line| format!("Port {} serves build {}.\n", 8000 + line * 7, line * line))
        .collect();
    let gateway = Gateway::default()
        .with_route(
            "Parent 1",
            vec![
                spawn_call("p1", "Find the port", false),
                text_reply("All done."),
            ],
        )
        .with_route(
            "Find the port",
            vec![
                Answer::After(
                    Arc::clone(&asked),
                    Box::new(call_reply("r1", "read_file", &json!({"path": "notes.txt"}))),
                ),
                text_reply(&answer),
            ],
        );
    let children = child_parts(&gateway, harness.folder.path());
    harness.start_parent(1, &gateway, PermissionMode::Auto, children);
    let (step_id, _) = harness.card("run-1", SubagentStatus::Running);
    // Sent once the child's first request waits on `asked`, so only its second can take the message.
    wait_until(|| gateway.bodies_for("Find the port").len() == 1);
    assert!(
        harness
            .runs
            .message_subagent(&step_id, "  Also check the host.  ")
    );
    assert!(!harness.runs.message_subagent(&step_id, "   "));
    asked.store(true, Ordering::SeqCst);
    let result = harness.ended_run("run-1").expect("done");
    assert!(!harness.runs.message_subagent(&step_id, "Too late."));
    harness.assert_settled();

    let card = final_card(&result);
    assert_eq!(card.status, SubagentStatus::Done);
    assert!(
        card.summary
            .as_deref()
            .is_some_and(|summary| summary.ends_with("[summary cut]")),
        "{card:?}"
    );
    assert_eq!(card.reply.as_deref(), Some(answer.trim()));
    assert!(card.steps.iter().any(|step| {
        step.kind == "steer"
            && step.content.as_deref() == Some("Also check the host.")
            && step
                .id
                .as_deref()
                .is_some_and(|id| id.starts_with("run-1-sub-run-1-"))
    }));
    let child_asked = gateway.bodies_for("Find the port");
    assert!(!child_asked[0].to_string().contains("Also check the host."));
    assert!(child_asked[1].to_string().contains("Also check the host."));
    assert!(
        child_asked[0]["tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().all(|tool| {
                let name = tool["function"]["name"].as_str().unwrap_or_default();
                !["run_subagent", "update_plan", "ask_user", "write_file"].contains(&name)
            })),
        "a read-only child gets only its own groups' read-only tools"
    );

    let recording = json!({
        "area": "agentEvents",
        "description": "The agent:event payloads of one subagent's life, as the Rust host sends them. Written by `a_subagent_life_reads_as_the_window_expects` with DRAGGY_WRITE_FIXTURES=1.",
        "cases": [{
            "name": "a read-only child is messaged while it runs and answers past the summary cap",
            "expected": subagent_recording(&harness.sink.taken()),
        }],
    });
    // A file's path starts at the test's temp folder, which is {root} in the recording.
    let folder = std::fs::canonicalize(harness.folder.path()).expect("the folder");
    let recording = rooted(&recording, &[folder.clone(), strip_verbatim(folder)]);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(RECORDING);
    if std::env::var_os("DRAGGY_WRITE_FIXTURES").is_some() {
        let text = serde_json::to_string_pretty(&recording).expect("json") + "\n";
        std::fs::write(&path, text).expect("fixture written");
    }
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json");
    assert_eq!(saved, recording);
}

/// The recorded life of a subagent that writes a file, which `subagentUndo.test.tsx` plays through the window's bridge.
const WRITE_RECORDING: &str = "../../shared/fixtures/agentevents/subagent-write.json";

#[test]
fn a_subagent_s_write_reads_as_the_window_expects() {
    let harness = Harness::new();
    let data = harness.folder.path().join("data");
    let gateway = Gateway::default()
        .with_route(
            "Parent 1",
            vec![
                spawn_call("p1", "Write the notes", true),
                text_reply("Parent done."),
            ],
        )
        .with_route(
            "Write the notes",
            vec![
                call_reply(
                    "w1",
                    "write_file",
                    &json!({"path": "notes.md", "content": "notes\n"}),
                ),
                text_reply("Child: wrote it."),
            ],
        );
    // Made before the run, since a new database's thirty disk syncs can take seconds on a busy disk.
    drop(ChatFiles::at(&data, "ws", "chat-1", Box::new(Quiet)));
    let files_data = data.clone();
    let children = child_parts_over(&gateway, move |run| {
        // A chat without a project, as the window sends it, writing through the app's file channels.
        let setup = ToolSetup {
            workspace_id: "ws".to_owned(),
            chat_folder: true,
            ..ToolSetup::default()
        };
        let runtime = tauri::async_runtime::handle().inner().clone();
        let files = files_group(&setup, &run.chat_id, &runtime, |workspace, chat| {
            ChatFiles::at(&files_data, workspace, chat, Box::new(Quiet))
        })
        .expect("the chat folder's file tools");
        ToolRegistry::new().with_group(files)
    });
    harness.start_parent(1, &gateway, PermissionMode::Auto, children);
    let result = harness.ended_run("run-1").expect("done");
    harness.assert_settled();
    let card = final_card(&result);
    assert!(
        card.steps
            .iter()
            .any(|step| step.kind == "edit_file" && step.extra["checkpointId"].is_i64()),
        "{card:?}"
    );

    let recording = json!({
        "area": "agentEvents",
        "description": "The agent:event payloads of one subagent's life, as the Rust host sends them. Written by `a_subagent_s_write_reads_as_the_window_expects` with DRAGGY_WRITE_FIXTURES=1.",
        "cases": [{
            "name": "a child writes a file in the chat's folder, its row carrying the checkpoint",
            "expected": subagent_recording(&harness.sink.taken()),
        }],
    });
    // A file's path starts at the chat's folder, which is {root} in the recording.
    let folder = std::fs::canonicalize(data.join("chats").join("chat-1")).expect("the folder");
    let recording = rooted(&recording, &[folder.clone(), strip_verbatim(folder)]);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(WRITE_RECORDING);
    if std::env::var_os("DRAGGY_WRITE_FIXTURES").is_some() {
        let text = serde_json::to_string_pretty(&recording).expect("json") + "\n";
        std::fs::write(&path, text).expect("fixture written");
    }
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json");
    assert_eq!(saved, recording);
}

/// What the file channels told the window: their log lines and their events.
#[derive(Default)]
struct Heard {
    logged: Mutex<Vec<String>>,
    events: Mutex<Vec<(String, Value)>>,
}

struct Hears(Arc<Heard>);

struct ToolIds(usize);

impl IdSource for ToolIds {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("id-{}", self.0)
    }
}

impl FileNews for Hears {
    fn logged(&self, op: &str, _: &Value) {
        self.0.logged.lock().unwrap().push(op.to_owned());
    }

    fn emit(&self, event: &str, payload: Value) {
        self.0
            .events
            .lock()
            .unwrap()
            .push((event.to_owned(), payload));
    }
}

#[test]
fn a_turn_s_file_tools_act_for_its_workspace_and_chat_and_tell_the_window() {
    let data = tempfile::tempdir().expect("temp dir");
    let mut run = test_context();
    run.run_id = "run-7".to_owned();
    run.chat_id = "chat-7".to_owned();
    // A chat without a project, as the window sends it: the file tools act in the chat's own folder.
    let setup = ToolSetup {
        workspace_id: "ws".to_owned(),
        chat_folder: true,
        ..ToolSetup::default()
    };
    let folder = data.path().join("chats").join("chat-7");
    std::fs::create_dir_all(&folder).expect("the chat's folder");
    let folder = strip_verbatim(std::fs::canonicalize(&folder).expect("the folder"));
    let heard = Arc::new(Heard::default());
    let runtime = tauri::async_runtime::handle().inner().clone();
    let mut group = files_group(&setup, &run.chat_id, &runtime, |workspace, chat| {
        ChatFiles::at(
            data.path(),
            workspace,
            chat,
            Box::new(Hears(Arc::clone(&heard))),
        )
    })
    .expect("the chat folder's file tools");
    let mut steps = Vec::new();
    let mut ids = ToolIds(0);
    let cancel = CancelSignal::new();
    for (tool, args) in [
        (
            "write_file",
            json!({"path": "notes.txt", "content": "one two"}),
        ),
        (
            "edit_file",
            json!({"path": "notes.txt", "find": "two", "replace": "three"}),
        ),
    ] {
        let mut ctx = draggy_agent::agent_loop::ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel: &cancel,
            plan: None,
            images: Vec::new(),
            show: None,
        };
        group.run_outcome(tool, &args, &mut ctx, &AppText::default());
    }
    assert_eq!(
        std::fs::read_to_string(folder.join("notes.txt")).expect("the file"),
        "one three"
    );

    let events = json!(*heard.events.lock().unwrap());
    let changed =
        json!(["file-changed", {"workspaceId": "chat:chat-7", "path": "{root}/notes.txt"}]);
    assert_eq!(
        rooted(&events, std::slice::from_ref(&folder)),
        json!([changed.clone(), changed])
    );
    assert_eq!(*heard.logged.lock().unwrap(), ["write", "edit"]);
    let storage = draggy_storage::Storage::open(data.path()).expect("storage");
    let rows = storage
        .list_checkpoints("chat:chat-7", 0)
        .expect("checkpoints");
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row.chat_id.as_deref() == Some("chat-7")),
        "{rows:?}"
    );
}

#[test]
fn a_parent_that_panics_stops_its_running_child() {
    use draggy_agent::agent_loop::Permission;
    use draggy_agent::subagent::{ChildRunSpec, ParentSpend, SubagentHost};

    let harness = Harness::new();
    let gateway = Gateway::default().with_route("Task one", vec![Answer::Hang(Vec::new())]);
    let child_cancel = Arc::new(Mutex::new(None));
    let real = child_parts(&gateway, harness.folder.path());
    let kept = Arc::clone(&child_cancel);
    let build: BuildChild = Arc::new(move |run: &RunContext, place: Option<&ChildPlace>| {
        *kept.lock().unwrap_or_else(PoisonError::into_inner) = Some(run.cancel.clone());
        real(run, place)
    });
    let request = turn_request(harness.folder.path(), PermissionMode::Auto);
    let mut host = super::subagent::AppSubagentHost {
        run: test_context(),
        slots: Arc::clone(&harness.runs.slots),
        subagents: Arc::clone(&harness.runs.subagents),
        children: Children {
            build,
            text: AppText::default(),
            unattended: false,
            profiles: HashMap::new(),
            spend: None,
            steering: None,
            place: None,
        },
        request: &request,
    };
    let spec = ChildRunSpec {
        step_id: "s1".to_owned(),
        task: "Task one".to_owned(),
        label: "Task one".to_owned(),
        groups: vec!["files".to_owned()],
        read_only: false,
        read_only_tools: false,
        model: MODEL.to_owned(),
        parent_model: MODEL.to_owned(),
        slots: 1,
        loop_limit: 4,
        permission: Permission {
            rater: None,
            mode: PermissionMode::Auto,
            grants: Vec::new(),
            rules: Vec::new(),
            host_commands: false,
        },
        cancel: CancelSignal::new(),
        parent_spent: ParentSpend::default(),
        worktree: false,
    };
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        host.run(vec![spec], &mut |_, _| panic!("a broken parent"));
    }));
    assert!(unwound.is_err());
    let cancel = child_cancel
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .expect("the child started");
    assert!(cancel.is_aborted(), "the orphaned child keeps running");
    harness.assert_settled();
}

#[test]
fn a_task_that_ended_mid_turn_is_told_to_the_model_once_and_not_shown() {
    let harness = Harness::new();
    let gateway = Gateway::new(vec![
        call_reply(
            "c1",
            "write_file",
            &json!({"path": "out.txt", "content": "hi"}),
        ),
        text_reply("Finished."),
    ]);
    let mut request = turn_request(harness.folder.path(), PermissionMode::Auto);
    request.messages[0].content = "Build it.".to_owned();
    let inner = build(&gateway, harness.folder.path(), false);
    let parts: BuildParts = Box::new(move |run| {
        let mut parts = inner(run);
        let mut ended = vec![
            json!({"uid": "u1", "id": "t1", "command": "npm run dev", "status": "failed",
            "exitCode": 1, "durationMs": 12_000.0, "tail": "Port 3000 is taken"}),
        ];
        parts.host = Box::new(AppTurnHost {
            inbox: Some(Box::new(move || std::mem::take(&mut ended))),
            hooks: None,
            text: AppText::default(),
            unattended: false,
            prompts: Arc::clone(&run.prompts),
            events: run.events.clone(),
            cancel: run.cancel.clone(),
            plan: None,
            steering: None,
            places: WindowPlaces::new(run, &run.run_id, run.cancel.clone()),
            spend: None,
        });
        parts
    });
    harness
        .runs
        .start("run-1", "chat-1", request, parts)
        .expect("started");
    let result = harness.ended().expect("done");
    let told = |body: &Value| {
        body["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|message| {
                message["role"] == "user"
                    && message["content"]
                        .as_str()
                        .is_some_and(|text| text.starts_with("[Background tasks ended]"))
            })
            .count()
    };
    let bodies = gateway.bodies();
    assert_eq!(
        bodies.iter().map(told).collect::<Vec<_>>(),
        [1, 1],
        "told once, then kept in the turn's wire"
    );
    let last = serde_json::to_string(&bodies[1]).expect("json");
    assert!(
        last.contains("Port 3000 is taken") && last.contains("npm run dev"),
        "{last}"
    );
    assert!(
        !result.content.contains("Background tasks")
            && !serde_json::to_string(&result.steps)
                .expect("json")
                .contains("Background tasks")
    );
}

#[test]
fn a_file_read_under_a_folder_with_rules_brings_them_once() {
    let harness = Harness::new();
    let sub = harness.folder.path().join("sub");
    std::fs::create_dir_all(&sub).expect("folder");
    std::fs::write(sub.join("AGENTS.md"), "Use tabs in this folder.").expect("rules");
    std::fs::write(sub.join("x.rs"), "fn main() {}").expect("file");
    std::fs::write(sub.join("y.rs"), "fn other() {}").expect("file");
    let gateway = Gateway::new(vec![
        call_reply("c1", "read_file", &json!({"path": "sub/x.rs"})),
        call_reply("c2", "read_file", &json!({"path": "sub/y.rs"})),
        text_reply("Read them."),
    ]);
    harness.start(&gateway, PermissionMode::Auto, false);
    assert_eq!(harness.ended().expect("done").content.trim(), "Read them.");
    let results = tool_messages(&gateway.bodies()[2]);
    let told: Vec<bool> = results
        .iter()
        .map(|result| result.contains("Use tabs in this folder."))
        .collect();
    assert_eq!(told, [true, false], "{results:?}");
}
