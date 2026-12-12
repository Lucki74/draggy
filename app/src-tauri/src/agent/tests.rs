//! Whole turns through `Runs` against a scripted gateway: the real model client, engine, host, prompts and tool
//! registry, with the gateway's answers written out as llama-server's SSE frames.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use draggy_agent::agent_loop::{ApprovalAnswer, ModelProfile, Permission, ToolAccess, TurnRequest};
use draggy_agent::effort::Effort;
use draggy_agent::permissions::PermissionMode;
use draggy_agent::prompts::{PromptEnvironment, PromptProfile, PromptSettings, WebMode};
use draggy_agent::skills::{LoadedSkill, SkillReader};
use draggy_agent::subagent::SubagentConfig;
use draggy_agent::task_manager::{CancelSignal, Message};
use draggy_agent_tools::files::FilesGroup;
use draggy_agent_tools::plan::PlanGroup;
use draggy_agent_tools::{ToolRegistry, WorkspaceContext};
use draggy_providers::http::TransportError;
use serde_json::{Value, json};

use super::engine::{AppEngine, LocalEngine, Served};
use super::events::{AgentEvent, EventBody, KeptEvents};
use super::host::{AppMessageRefs, AppText, AppTurnHost};
use super::model::GatewayModelClient;
use super::prompts::UserReply;
use super::tools::AskUserGroup;
use super::{BuildParts, RunContext, Runs, TurnParts};
use crate::chat_gateway::{EnginePort, Serve};

const MODEL: &str = "@scripted/model";
const WAIT: Duration = Duration::from_secs(10);

/// One answer of the scripted gateway.
pub(super) enum Answer {
    /// A 200 stream, written in these pieces.
    Stream(Vec<String>),
    /// These pieces, then a stream that stays open until the reader goes.
    Hang(Vec<String>),
    /// A refusal with this status and body.
    Refuse(u16, String),
}

/// A gateway that answers each request with the next scripted answer and keeps every body it was sent.
#[derive(Clone, Default)]
pub(super) struct Gateway {
    answers: Arc<Mutex<VecDeque<Answer>>>,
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

    pub fn bodies(&self) -> Vec<Value> {
        self.bodies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn serve(&self) -> Serve {
        let gateway = self.clone();
        Arc::new(move |request, _port, sink, gone| {
            let body = serde_json::from_str(&request.body).unwrap_or(Value::Null);
            gateway
                .bodies
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(body);
            let next = gateway
                .answers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front();
            let (status, pieces, hang) = match next {
                Some(Answer::Stream(pieces)) => (200, pieces, false),
                Some(Answer::Hang(pieces)) => (200, pieces, true),
                Some(Answer::Refuse(status, body)) => (status, vec![body], false),
                None => {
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
            while hang && started.elapsed() < WAIT {
                if gone() {
                    *gateway.left.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some(Instant::now());
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        })
    }
}

pub(super) fn no_port() -> EnginePort {
    Arc::new(|| Box::pin(async { 0 }))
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
fn registry(run: Option<&RunContext>, root: &Path) -> ToolRegistry {
    let runtime = tauri::async_runtime::handle().inner().clone();
    let ask_run = run.cloned().unwrap_or_else(test_context);
    ToolRegistry::new()
        .with_group(PlanGroup::new())
        .with_group(AskUserGroup::new(ask_run, false))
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

fn turn_request(root: &Path, mode: PermissionMode) -> TurnRequest {
    TurnRequest {
        auto_memory: None,
        resume_research_prompt: None,
        profile: ModelProfile {
            model: MODEL.to_owned(),
            tool_access: ToolAccess::Native,
            probed: true,
            has_thinking: false,
            thinking_allowed: true,
            native_vision: false,
            prompt_profile: PromptProfile::Full,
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
        },
        environment: PromptEnvironment {
            has_folder: true,
            project_root: Some(root.display().to_string()),
            code_execution: false,
            library_ready: false,
            has_skills: false,
            command_sandbox: None,
            sandbox_network: false,
            sandbox_tools: Vec::new(),
            browser_not_set_up: false,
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
fn build(gateway: &Gateway, root: &Path, browser: bool) -> BuildParts {
    let serve = gateway.serve();
    let root = root.to_path_buf();
    Box::new(move |run: &RunContext| {
        run.browser_used
            .store(browser, std::sync::atomic::Ordering::SeqCst);
        parts(run, serve, &root)
    })
}

fn parts(run: &RunContext, serve: Serve, root: &Path) -> TurnParts {
    TurnParts {
        model: Box::new(GatewayModelClient {
            serve: Arc::clone(&serve),
            port: no_port(),
            cancel: run.cancel.clone(),
            sampling: serde_json::Map::new(),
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
            text: AppText::default(),
            unattended: false,
            prompts: Arc::clone(&run.prompts),
            events: run.events.clone(),
            cancel: run.cancel.clone(),
            plan: None,
        }),
        refs: Box::new(AppMessageRefs),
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
        let sink = Arc::new(KeptEvents::default());
        let browser = Arc::new(Browser::default());
        let runs = Arc::new(Runs::new(
            Arc::clone(&sink) as Arc<dyn super::events::EventSink>,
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

    /// The first event that `matches`, waiting for it.
    fn wait_for(&self, matches: impl Fn(&EventBody) -> bool) -> AgentEvent {
        let started = Instant::now();
        loop {
            let found = self
                .sink
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .find(|event| matches(&event.body))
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
        let event =
            self.wait_for(|body| matches!(body, EventBody::Done { .. } | EventBody::Failed { .. }));
        match event.body {
            EventBody::Done { result } => Ok(*result),
            EventBody::Failed { message } => Err(message),
            _ => unreachable!(),
        }
    }
}

/// The tool results the model was sent back, in order.
fn tool_messages(body: &Value) -> Vec<String> {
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
