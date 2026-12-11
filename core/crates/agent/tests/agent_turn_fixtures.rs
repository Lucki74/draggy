//! Whole-turn golden fixtures: `run_turn` driven by the scripted model, tools and host each case in
//! `shared/fixtures/agentturn` describes. `app/src/__tests__/fixtures/agentTurn.test.ts` runs the same JSON through
//! `runAgentTurn`, so both loops must agree.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use draggy_agent::agent_loop::{
    AgentResult, ApprovalAnswer, ApprovalRequest, ChatRequest, ChunkStream, Clock, DraggyRef,
    Engine, FinalCounts, FixedContext, IdSource, MessageRefs, ModelChunk, ModelClient,
    ModelProfile, Permission, PlanItem, Ports, RepairRequest, TailNotes, ToolAccess, ToolCall,
    ToolContext, ToolRuntime, TurnError, TurnEvent, TurnHost, TurnObserver, TurnRequest,
    WireMessage, run_turn,
};
use draggy_agent::effort::Effort;
use draggy_agent::permissions::{Grant, PermissionMode, PermissionRule, ToolAnnotations};
use draggy_agent::prompts::{
    PromptEnvironment, PromptProfile, PromptSettings, PromptTool, WebMode,
};
use draggy_agent::resume::SearchStep;
use draggy_agent::skills::{LoadedSkill, SkillReader};
use draggy_agent::task_manager::{CancelSignal, Message, Seed};
use draggy_agent::tool_channel::{FunctionDefinition, ToolDefinition};
use serde_json::{Map, Value, json};

const AREA: &str = "agentturn";

/// Moves 60 ms on every read: past both the 16 ms batch and the 50 ms stream throttle, so every event is delivered.
struct StepClock(Cell<f64>);

impl Clock for StepClock {
    fn now_ms(&self) -> f64 {
        let now = self.0.get() + 60.0;
        self.0.set(now);
        now
    }
}

#[derive(Default)]
struct Ids(u32);

impl IdSource for Ids {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("s{}", self.0)
    }
}

/// What the turn did, in the order it did it, shared by the tools, the host and the observer.
#[derive(Default)]
struct EventLog {
    events: Vec<Value>,
    tool_runs: Vec<Value>,
    approvals: Vec<Value>,
    grants: Vec<Value>,
}

type Log = Rc<RefCell<EventLog>>;

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_string()
}

fn flag(value: &Value, key: &str) -> bool {
    value[key].as_bool().unwrap_or(false)
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Serves a pass chunk by chunk. A stop lands after `abortAfterChunks` chunks and ends the stream.
struct PassStream {
    chunks: std::vec::IntoIter<Result<ModelChunk, TurnError>>,
    served: usize,
    stop: Option<(usize, CancelSignal)>,
}

impl Iterator for PassStream {
    type Item = Result<ModelChunk, TurnError>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some((after, cancel)) = &self.stop
            && self.served == *after
        {
            cancel.abort();
            return None;
        }
        self.served += 1;
        self.chunks.next()
    }
}

/// The chunks of one pass, matching the events the TypeScript driver sends one for one.
fn pass_chunks(pass: &Value) -> Vec<Result<ModelChunk, TurnError>> {
    let mut chunks = Vec::new();
    for piece in strings(&pass["thinking"]) {
        chunks.push(Ok(ModelChunk {
            thinking: piece,
            ..ModelChunk::default()
        }));
    }
    for piece in strings(&pass["content"]) {
        chunks.push(Ok(ModelChunk {
            content: piece,
            ..ModelChunk::default()
        }));
    }
    if let Some(error) = pass["error"].as_str() {
        chunks.push(Ok(ModelChunk {
            error: Some(error.to_string()),
            ..ModelChunk::default()
        }));
        return chunks;
    }
    let calls: Vec<ToolCall> = pass["toolCalls"]
        .as_array()
        .map(|calls| {
            calls
                .iter()
                .map(|call| ToolCall {
                    id: call["id"].as_str().map(str::to_string),
                    name: text(call, "name"),
                    arguments: call["arguments"].clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    let counts = &pass["counts"];
    let number = |key: &str, default: f64| counts[key].as_f64().unwrap_or(default);
    let prompt_ms = number("promptMs", 60.0);
    let eval_ms = number("evalMs", 400.0);
    let reason = pass["finishReason"]
        .as_str()
        .unwrap_or(if calls.is_empty() {
            "stop"
        } else {
            "tool_calls"
        });
    chunks.push(Ok(ModelChunk {
        tool_calls: calls,
        done: Some(FinalCounts {
            done_reason: Some(reason.to_string()),
            prompt_eval_count: number("prompt", 120.0),
            eval_count: number("eval", 40.0),
            prompt_eval_duration_ns: prompt_ms * 1e6,
            eval_duration_ns: eval_ms * 1e6,
            total_duration_ns: (prompt_ms + eval_ms) * 1e6,
            ..FinalCounts::default()
        }),
        ..ModelChunk::default()
    }));
    chunks
}

fn wire_message(message: &WireMessage) -> Value {
    let mut shape = Map::new();
    shape.insert("role".into(), json!(message.role));
    shape.insert("content".into(), json!(message.content));
    if let Some(thinking) = message
        .thinking
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        shape.insert("thinking".into(), json!(thinking));
    }
    if !message.tool_calls.is_empty() {
        let calls: Vec<Value> = message
            .tool_calls
            .iter()
            .map(|call| json!({"id": call.id, "name": call.name, "arguments": call.arguments}))
            .collect();
        shape.insert("toolCalls".into(), Value::Array(calls));
    }
    if let Some(id) = message
        .tool_call_id
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        shape.insert("toolCallId".into(), json!(id));
    }
    if let Some(name) = message
        .tool_name
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        shape.insert("toolName".into(), json!(name));
    }
    Value::Object(shape)
}

/// What a request carried, past the system prompt that `prompts.json` already pins.
fn request_shape(request: &ChatRequest) -> Value {
    json!({
        "hasSystem": request.messages.first().is_some_and(|message| message.role == "system"),
        "tools": request.tools.as_ref().map(|tools| {
            tools.iter().map(|tool| tool.function.name.clone()).collect::<Vec<_>>()
        }),
        "think": request.think,
        "messages": request
            .messages
            .iter()
            .filter(|message| message.role != "system")
            .map(wire_message)
            .collect::<Vec<_>>(),
    })
}

struct FakeModel {
    passes: VecDeque<Value>,
    repairs: VecDeque<String>,
    requests: Vec<Value>,
    cancel: CancelSignal,
}

impl ModelClient for FakeModel {
    fn stream(&mut self, request: ChatRequest) -> Result<ChunkStream, TurnError> {
        self.requests.push(request_shape(&request));
        let pass = self
            .passes
            .pop_front()
            .unwrap_or_else(|| panic!("the fixture has no pass {}", self.requests.len()));
        let stop = pass["abortAfterChunks"]
            .as_u64()
            .map(|after| (after as usize, self.cancel.clone()));
        Ok(Box::new(PassStream {
            chunks: pass_chunks(&pass).into_iter(),
            served: 0,
            stop,
        }))
    }

    fn repair(&mut self, _request: RepairRequest) -> Option<String> {
        Some(
            self.repairs
                .pop_front()
                .unwrap_or_else(|| panic!("the fixture has no repair reply left")),
        )
    }
}

struct FakeEngine;

impl Engine for FakeEngine {
    fn context_size(
        &mut self,
        _model: &str,
        _chars: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64 {
        match fixed {
            Some(FixedContext::Tokens(tokens)) => tokens,
            _ => max_context.unwrap_or(4096),
        }
    }

    fn is_loaded_at(&mut self, _model: &str, _num_ctx: i64) -> Option<bool> {
        Some(true)
    }

    fn start(&mut self, _model: &str, _num_ctx: i64, _exact: bool) -> Result<(), String> {
        Ok(())
    }

    fn gpu_percent(&mut self, _model: &str) -> Option<f64> {
        None
    }
}

struct NoSkills;

impl SkillReader for NoSkills {
    fn read(&mut self, _workspace_id: &str, _id: &str) -> Option<LoadedSkill> {
        None
    }
}

struct Refs;

impl MessageRefs for Refs {
    fn reference(&mut self, message: &Message) -> DraggyRef {
        DraggyRef {
            id: message.id.clone(),
            hash: format!("hash:{}", message.content),
        }
    }
}

struct FixtureTool {
    annotations: ToolAnnotations,
    outputs: VecDeque<String>,
    abort_on_call: bool,
}

struct FakeTools {
    tools: BTreeMap<String, FixtureTool>,
    names: Vec<String>,
    log: Log,
}

impl ToolRuntime for FakeTools {
    fn annotations(&self, name: &str) -> ToolAnnotations {
        self.tools
            .get(name)
            .map(|tool| tool.annotations)
            .unwrap_or_default()
    }

    fn run(&mut self, name: &str, args: &Value, ctx: &mut ToolContext<'_>) -> String {
        let Some(tool) = self.tools.get_mut(name) else {
            // The registry's words, so the model reads the same refusal on both sides.
            return format!(
                "TOOL ERROR: There is no tool called \"{name}\". Available tools: {}.",
                self.names.join(", ")
            );
        };
        let mut log = self.log.borrow_mut();
        log.tool_runs.push(json!({"name": name, "args": args}));
        log.events
            .push(json!({"type": "tool", "name": name, "args": args}));
        if tool.abort_on_call {
            ctx.cancel.abort();
        }
        tool.outputs
            .pop_front()
            .unwrap_or_else(|| panic!("the fixture tool {name} has no output left"))
    }
}

struct FakeHost {
    can_ask: bool,
    answers: VecDeque<ApprovalAnswer>,
    log: Log,
}

impl TurnHost for FakeHost {
    fn text(&self, key: &str) -> String {
        key.to_string()
    }

    fn can_ask(&self) -> bool {
        self.can_ask
    }

    fn request_approval(&mut self, request: &ApprovalRequest) -> Option<ApprovalAnswer> {
        let mut log = self.log.borrow_mut();
        log.approvals.push(
            json!({"tool": request.tool, "target": request.target, "reason": request.reason}),
        );
        log.events.push(json!({
            "type": "approval",
            "tool": request.tool,
            "target": request.target,
            "reason": request.reason,
        }));
        Some(
            self.answers
                .pop_front()
                .unwrap_or_else(|| panic!("the fixture has no approval answer left")),
        )
    }

    fn on_grant(&mut self, grant: &Grant) {
        let mut log = self.log.borrow_mut();
        log.grants
            .push(json!({"tool": grant.tool, "target": grant.target}));
        log.events
            .push(json!({"type": "grant", "tool": grant.tool, "target": grant.target}));
    }

    fn get_plan(&mut self) -> Option<Vec<PlanItem>> {
        None
    }

    fn on_plan(&mut self, _items: &[PlanItem]) {}
}

struct FakeObserver {
    log: Log,
}

impl TurnObserver for FakeObserver {
    fn on_events(&mut self, events: &[TurnEvent]) {
        let mut log = self.log.borrow_mut();
        for event in events {
            match event {
                TurnEvent::Patch(patch) => {
                    // A snapshot taken while a thought or reply streams depends on timing; the settled ones are compared.
                    let streaming = patch.steps.iter().any(|step| {
                        (step.kind == "thinking" || step.kind == "text")
                            && step.is_complete != Some(true)
                    });
                    if streaming {
                        continue;
                    }
                    let shape = json!({
                        "type": "patch",
                        "textContent": patch.text_content,
                        "stepTypes": patch.steps.iter().map(|step| step.kind.clone()).collect::<Vec<_>>(),
                    });
                    if log.events.last() != Some(&shape) {
                        log.events.push(shape);
                    }
                }
                TurnEvent::OutOfContext(value) => {
                    log.events
                        .push(json!({"type": "outOfContext", "value": value}));
                }
                TurnEvent::Metrics(metrics) => log.events.push(json!({
                    "type": "metrics",
                    "promptTokens": count(metrics.prompt_tokens),
                    "responseTokens": count(metrics.response_tokens),
                })),
                TurnEvent::Steps(_) | TurnEvent::Live(_) => {}
            }
        }
    }
}

/// A token count as JSON writes a whole number, so 120.0 reads as the reference's 120.
fn count(value: f64) -> Value {
    if value.fract() == 0.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// A step without the ids and timings that change from run to run.
fn step_shape(step: &SearchStep) -> Value {
    let full = serde_json::to_value(step).expect("a step serializes");
    let mut shape = Map::new();
    shape.insert("type".into(), full["type"].clone());
    shape.insert("content".into(), full["content"].clone());
    shape.insert("isComplete".into(), full["isComplete"].clone());
    if let Some(answer) = full["answer"].as_str().filter(|value| !value.is_empty()) {
        shape.insert("answer".into(), json!(answer));
    }
    let approval = &full["approval"];
    if approval.is_object() {
        shape.insert(
            "approval".into(),
            json!({"tool": approval["tool"], "target": approval["target"], "reason": approval["reason"]}),
        );
    }
    Value::Object(shape)
}

fn annotations_of(value: &Value) -> ToolAnnotations {
    ToolAnnotations {
        read_only: flag(value, "readOnly"),
        destructive: flag(value, "destructive"),
        idempotent: flag(value, "idempotent"),
        open_world: flag(value, "openWorld"),
        sandboxed: flag(value, "sandboxed"),
        executes: flag(value, "executes"),
        outside_sandbox: flag(value, "outsideSandbox"),
        server_hints: flag(value, "serverHints"),
    }
}

fn web_mode(name: &str) -> WebMode {
    match name {
        "off" => WebMode::Off,
        "auto" => WebMode::Auto,
        _ => WebMode::On,
    }
}

fn permission_of(value: &Value) -> Option<Permission> {
    if value.is_null() {
        return None;
    }
    let mode = match value["mode"].as_str() {
        Some("plan") => PermissionMode::Plan,
        Some("acceptEdits") => PermissionMode::AcceptEdits,
        Some("turbo") => PermissionMode::Turbo,
        Some("auto") => PermissionMode::Auto,
        _ => PermissionMode::Ask,
    };
    let grants = value["grants"]
        .as_array()
        .map(|grants| {
            grants
                .iter()
                .map(|grant| Grant {
                    tool: text(grant, "tool"),
                    target: grant["target"].as_str().map(str::to_string),
                })
                .collect()
        })
        .unwrap_or_default();
    let rules: Vec<PermissionRule> =
        serde_json::from_value(value["rules"].clone()).unwrap_or_default();
    Some(Permission {
        mode,
        grants,
        rules,
    })
}

fn turn_request(input: &Value) -> TurnRequest {
    let profile = &input["profile"];
    let settings = &input["settings"];
    let environment = &input["environment"];
    let slow = flag(profile, "slow");
    let model = input["model"]
        .as_str()
        .unwrap_or(if slow { "@c1/slow-model" } else { "test-model" })
        .to_string();
    let tool_access = match profile["toolAccess"].as_str() {
        Some("native") => ToolAccess::Native,
        Some("text") => ToolAccess::Text,
        _ => ToolAccess::Unavailable,
    };
    let tools = input["tools"].as_array().cloned().unwrap_or_default();
    TurnRequest {
        profile: ModelProfile {
            model,
            tool_access,
            probed: flag(profile, "probed"),
            has_thinking: flag(profile, "hasThinking"),
            // The reference keeps a slow model from thinking until the settings allow it.
            thinking_allowed: !slow || flag(settings, "slowModelThinking"),
            native_vision: flag(profile, "nativeVision"),
            prompt_profile: PromptProfile::Compact,
            loop_limit: slow.then_some(6),
            max_context: Some(profile["maxContext"].as_i64().unwrap_or(32768)),
            fixed_context: Some(FixedContext::Tokens(
                profile["fixedContext"].as_i64().unwrap_or(4096),
            )),
            constrained_tool_calls: flag(settings, "constrainedToolCalls"),
            colibri: false,
        },
        workspace_id: "default".to_string(),
        // The app's defaults, as `defaultSettings` gives them to the TypeScript driver.
        settings: PromptSettings {
            effort: Effort::from_name(settings["effort"].as_str().unwrap_or("max"))
                .expect("a known effort"),
            allow_max_in_chat: true,
            web_mode: web_mode(settings["webMode"].as_str().unwrap_or("on")),
            custom_instructions: Vec::new(),
        },
        environment: PromptEnvironment {
            has_folder: flag(environment, "hasFolder"),
            project_root: environment["projectRoot"].as_str().map(str::to_string),
            code_execution: flag(environment, "codeExecution"),
            library_ready: flag(environment, "libraryReady"),
            has_skills: flag(environment, "hasSkills"),
            ..PromptEnvironment::default()
        },
        tools: tools
            .iter()
            .map(|tool| ToolDefinition {
                kind: "function".to_string(),
                function: FunctionDefinition {
                    name: text(tool, "name"),
                    description: text(tool, "description"),
                    parameters: json!({
                        "type": "object",
                        "properties": tool["parameters"],
                        "required": tool["required"].as_array().cloned().unwrap_or_default(),
                    }),
                },
            })
            .collect(),
        prompt_tools: tools
            .iter()
            .map(|tool| PromptTool {
                name: text(tool, "name"),
                group: "files".to_string(),
                usage: text(tool, "usage"),
                required: strings(&tool["required"]),
            })
            .collect(),
        memory: None,
        skills: Vec::new(),
        date: text(input, "date"),
        now: text(input, "now"),
        messages: serde_json::from_value(input["messages"].clone()).expect("messages parse"),
        is_continuation: flag(input, "isContinuation"),
        seed: input["seed"].as_object().map(|seed| Seed {
            content: seed["content"].as_str().unwrap_or_default().to_string(),
            text_content: seed["textContent"].as_str().unwrap_or_default().to_string(),
            steps: serde_json::from_value(seed["steps"].clone()).unwrap_or_default(),
        }),
        compaction: None,
        permission: permission_of(&input["permission"]),
        context_base: None,
    }
}

fn result_shape(result: &AgentResult, log: &EventLog) -> Value {
    json!({
        "content": result.content,
        "textContent": result.text_content,
        "loops": result.loops,
        "exhausted": result.exhausted,
        "aborted": result.aborted,
        "outOfContext": result.out_of_context,
        "toolCalls": result.tool_calls,
        "steps": result.steps.iter().map(step_shape).collect::<Vec<_>>(),
        "toolRuns": log.tool_runs,
        "approvals": log.approvals,
        "grants": log.grants,
    })
}

/// Runs one case through `run_turn`. The error, when there is one, comes back beside the comparable shape.
fn drive(input: &Value) -> (Value, Option<String>) {
    let request = turn_request(input);
    let log: Log = Rc::default();
    let cancel = CancelSignal::new();
    let mut model = FakeModel {
        passes: input["passes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into(),
        repairs: strings(&input["repairs"]).into(),
        requests: Vec::new(),
        cancel: cancel.clone(),
    };
    let fixture_tools = input["tools"].as_array().cloned().unwrap_or_default();
    let mut tools = FakeTools {
        names: fixture_tools
            .iter()
            .map(|tool| text(tool, "name"))
            .collect(),
        tools: fixture_tools
            .iter()
            .map(|tool| {
                (
                    text(tool, "name"),
                    FixtureTool {
                        annotations: annotations_of(&tool["annotations"]),
                        outputs: strings(&tool["outputs"]).into(),
                        abort_on_call: flag(tool, "abortOnCall"),
                    },
                )
            })
            .collect(),
        log: log.clone(),
    };
    let mut host = FakeHost {
        can_ask: input["permission"]["canAsk"].as_bool().unwrap_or(true),
        answers: strings(&input["approvals"])
            .iter()
            .map(|answer| serde_json::from_value(json!(answer)).expect("a known answer"))
            .collect(),
        log: log.clone(),
    };
    let mut observer = FakeObserver { log: log.clone() };
    if flag(input, "abortBeforeStart") {
        cancel.abort();
    }
    let clock = StepClock(Cell::new(1_000.0));
    let outcome = run_turn(
        &request,
        &mut TailNotes::default(),
        Ports {
            model: &mut model,
            engine: &mut FakeEngine,
            skills: &mut NoSkills,
            tools: &mut tools,
            host: &mut host,
            observer: &mut observer,
            refs: &mut Refs,
            ids: &mut Ids::default(),
            clock: &clock,
            cancel: &cancel,
        },
    );
    let log = log.borrow();
    match outcome {
        Ok(result) => (
            json!({
                "outcome": "ok",
                "requests": model.requests,
                "result": result_shape(&result, &log),
                "events": log.events,
            }),
            None,
        ),
        Err(error) => (
            json!({"outcome": "error", "requests": model.requests, "events": log.events}),
            Some(error.to_string()),
        ),
    }
}

#[test]
fn whole_turns_match_the_typescript_loop() {
    let files = draggy_testkit::files(AREA);
    assert!(!files.is_empty(), "no agentturn fixtures");
    let mut failures = Vec::new();
    let mut count = 0;
    for file in &files {
        for case in draggy_testkit::cases(AREA, file) {
            count += 1;
            let name = format!("{file} / {}", case["name"].as_str().unwrap_or("?"));
            let mut expected = case["expected"].clone();
            let contains = expected
                .as_object_mut()
                .and_then(|fields| fields.remove("errorContains"));
            let (actual, error) = drive(&case["input"]);
            if let Some(contains) = contains.as_ref().and_then(Value::as_str) {
                let message = error.clone().unwrap_or_default();
                if !message.contains(contains) {
                    failures.push(format!("{name}: error {message:?} lacks {contains:?}"));
                }
            }
            if actual != expected {
                failures.push(format!(
                    "{name}\n  expected: {}\n  actual:   {}",
                    serde_json::to_string(&expected).unwrap_or_default(),
                    serde_json::to_string(&actual).unwrap_or_default(),
                ));
            }
        }
    }
    assert!(count > 0, "no agentturn cases");
    assert!(
        failures.is_empty(),
        "{} of {count} whole-turn cases differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
