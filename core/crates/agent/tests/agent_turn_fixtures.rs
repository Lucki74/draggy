//! Whole-turn golden fixtures: `run_turn` driven by the scripted model, tools and host each case in
//! `shared/fixtures/agentturn` describes. `app/src/__tests__/fixtures/agentTurn.test.ts` runs the same JSON through
//! `runAgentTurn`, so both loops must agree. A file marked `rustOnly` scripts child turns the TypeScript driver cannot.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use draggy_agent::agent_loop::{
    AgentPatch, AgentResult, ApprovalAnswer, ApprovalRequest, ChatRequest, ChunkStream, Clock,
    CommandPlaces, Destination, DraggyRef, Engine, EngineFailure, EngineStart, FinalCounts,
    FixedContext, GenerationMetrics, IdSource, MessageRefs, ModelChunk, ModelClient, ModelProfile,
    Permission, PlanItem, Ports, RepairRequest, StreamingCall, TailNotes, ToolAccess, ToolCall,
    ToolCallDelta, ToolContext, ToolRuntime, TurnError, TurnEvent, TurnHost, TurnObserver,
    TurnRequest, Unanswered, WireMessage, is_remote, parse_plan, render_plan, run_turn,
};
use draggy_agent::effort::Effort;
use draggy_agent::engine_errors::gateway_failure;
use draggy_agent::hooks::{HookDecision, HookEvent};
use draggy_agent::permissions::{Grant, PermissionMode, PermissionRule, ToolAnnotations};
use draggy_agent::prompts::{
    CommandSandbox, PromptEnvironment, PromptProfile, PromptSettings, PromptTool, WebMode,
};
use draggy_agent::resume::SearchStep;
use draggy_agent::retry::run_turn_with_quiet_retry;
use draggy_agent::skills::{LoadedSkill, SkillReader};
use draggy_agent::smart::SharedRater;
use draggy_agent::subagent::{
    ChildRunResult, ChildRunSpec, ChildTurn, ChildTurns, SubagentConfig, SubagentHost,
    SubagentInbox, SubagentUpdate, run_child_loop,
};
use draggy_agent::task_manager::{CancelSignal, Message, Seed};
use draggy_agent::tool_channel::{FunctionDefinition, ToolDefinition, read_arguments};
use draggy_providers::types::TokenUsage;
use draggy_research::passages::ReadPage;
use draggy_research::web_marks::{CitedPage, WebMarks, keep_passages, pages_read};
use draggy_risk::{Band, FixedRater, Rater, RaterError, Rating, Shell};
use serde_json::{Map, Value, json};

const AREA: &str = "agentturn";
const ERROR_PAGE: &str = "https://docs.draggy.org/error";

/// Moves 60 ms on every read: past both the 16 ms batch and the 50 ms stream throttle, so every event is delivered.
struct StepClock(Cell<f64>);

/// With `streamMs` time stands still except as the model serves a chunk, so a case can place a cut inside or past
/// the 50 ms stream throttle.
struct ChunkClock(Rc<Cell<f64>>);

impl Clock for ChunkClock {
    fn now_ms(&self) -> f64 {
        self.0.get()
    }

    fn wall_ms(&self) -> f64 {
        self.0.get()
    }
}

impl Clock for StepClock {
    fn now_ms(&self) -> f64 {
        let now = self.0.get() + 60.0;
        self.0.set(now);
        now
    }

    /// The TypeScript driver's `Date.now()` is not its stepping clock, so reading it moves nothing.
    fn wall_ms(&self) -> f64 {
        self.0.get()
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
    /// The status each subagent card last showed, so only a change is logged.
    subagent_status: BTreeMap<String, String>,
    /// What the reply showed last, as the task manager's message holds it.
    shown: AgentPatch,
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

/// Serves a pass chunk by chunk. A stop lands after `abortAfterChunks` chunks and ends the stream. Each chunk served
/// moves the chunk clock, when the case has one, by its step.
struct PassStream {
    chunks: std::vec::IntoIter<Result<ModelChunk, TurnError>>,
    served: usize,
    stop: Option<(usize, CancelSignal)>,
    clock: Option<(Rc<Cell<f64>>, f64)>,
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
        let chunk = self.chunks.next();
        if let (Some(_), Some((now, step))) = (&chunk, &self.clock) {
            now.set(now.get() + step);
        }
        chunk
    }
}

fn streaming_call(call: &ToolCall) -> StreamingCall {
    StreamingCall {
        id: call.id.clone(),
        name: call.name.clone(),
        args_string: call.arguments.to_string(),
    }
}

/// The chunks of one pass, matching the events the TypeScript driver sends one for one.
fn pass_chunks(pass: &Value) -> Vec<Result<ModelChunk, TurnError>> {
    let mut chunks = Vec::new();
    for progress in pass["promptProgress"].as_array().into_iter().flatten() {
        chunks.push(Ok(ModelChunk {
            prompt_progress: serde_json::from_value(progress.clone()).ok(),
            ..ModelChunk::default()
        }));
    }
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
    let calls: Vec<ToolCall> = pass["toolCalls"]
        .as_array()
        .map(|calls| {
            calls
                .iter()
                .map(|call| ToolCall {
                    id: call["id"].as_str().map(str::to_string),
                    name: text(call, "name"),
                    // Arguments given as text arrive as they are, which is how a case sends broken ones.
                    arguments: match call["arguments"].as_str() {
                        Some(text) => read_arguments(text),
                        None => call["arguments"].clone(),
                    },
                })
                .collect()
        })
        .unwrap_or_default();
    if !pass["error"].is_null() {
        // A failing pass's calls are still arriving when the error comes.
        if !calls.is_empty() {
            chunks.push(Ok(ModelChunk {
                tool_call_deltas: calls
                    .iter()
                    .map(|call| ToolCallDelta {
                        id: call.id.clone(),
                        name: Some(call.name.clone()),
                        arguments: Some(call.arguments.to_string()),
                    })
                    .collect(),
                streaming_calls: Some(calls.iter().map(streaming_call).collect()),
                ..ModelChunk::default()
            }));
        }
        // llama-server's words pass as they are; the gateway's `{ kind, message }` is told as the app's client tells it.
        let error = match pass["error"].as_str() {
            Some(words) => words.to_string(),
            None => gateway_failure(&pass["error"], &|key| key.to_string(), ERROR_PAGE)
                .expect("a gateway error"),
        };
        chunks.push(Ok(ModelChunk {
            error: Some(error),
            ..ModelChunk::default()
        }));
        return chunks;
    }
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
    // A stream hands calls over while they are written, then whole at the finish.
    if pass["streamCalls"] == true {
        chunks.push(Ok(ModelChunk {
            tool_call_deltas: calls
                .iter()
                .map(|call| ToolCallDelta {
                    id: call.id.clone(),
                    name: Some(call.name.clone()),
                    arguments: Some(call.arguments.to_string()),
                })
                .collect(),
            streaming_calls: Some(calls.iter().map(streaming_call).collect()),
            ..ModelChunk::default()
        }));
    }
    // The first call's arguments a piece at a time: the text so far, as the engine's stream gathers it.
    let mut so_far = String::new();
    for piece in strings(&pass["argumentPieces"]) {
        let first = so_far.is_empty();
        so_far.push_str(&piece);
        chunks.push(Ok(ModelChunk {
            tool_call_deltas: vec![ToolCallDelta {
                id: calls[0].id.clone().filter(|_| first),
                name: first.then(|| calls[0].name.clone()),
                arguments: Some(piece),
            }],
            streaming_calls: Some(vec![StreamingCall {
                args_string: so_far.clone(),
                ..streaming_call(&calls[0])
            }]),
            ..ModelChunk::default()
        }));
    }
    // The engine's stream hands calls over only on a tool-call finish; a reply cut off before that leaves them
    // still arriving.
    let (calls, streaming_calls) = if reason == "tool_calls" || calls.is_empty() {
        (calls, None)
    } else {
        let streaming = calls.iter().map(streaming_call).collect();
        (Vec::new(), Some(streaming))
    };
    chunks.push(Ok(ModelChunk {
        tool_calls: calls,
        streaming_calls,
        done: Some(FinalCounts {
            done_reason: Some(reason.to_string()),
            prompt_eval_count: number("prompt", 120.0),
            eval_count: number("eval", 40.0),
            prompt_eval_duration_ns: prompt_ms * 1e6,
            eval_duration_ns: eval_ms * 1e6,
            total_duration_ns: (prompt_ms + eval_ms) * 1e6,
            usage: counts["reasoning"].as_u64().map(|reasoning| TokenUsage {
                reasoning,
                ..TokenUsage::default()
            }),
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
fn request_shape(request: &ChatRequest, window_details: bool) -> Value {
    let mut shape = json!({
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
    });
    if let Some(level) = &request.thinking_level {
        shape["thinkingLevel"] = json!(level);
    }
    if let Some(budget) = request.thinking_budget {
        shape["thinkingBudget"] = json!(budget);
    }
    if window_details {
        shape["numCtx"] = json!(request.num_ctx);
        shape["grammar"] = json!(request.grammar.is_some());
    }
    shape
}

/// The inbox of the child running now. A pass with `sendToChild` delivers its messages as it is served.
#[derive(Default)]
struct Mail {
    inbox: SubagentInbox,
    child: Option<String>,
}

type SharedMail = Rc<RefCell<Mail>>;

/// The plan as the chat holds it, for a case that starts with one.
type SharedPlan = Rc<RefCell<Option<Vec<PlanItem>>>>;

struct FakeModel {
    passes: VecDeque<Value>,
    repairs: VecDeque<String>,
    requests: Vec<Value>,
    cancel: CancelSignal,
    window_details: bool,
    mail: SharedMail,
    plan: SharedPlan,
    chunk_clock: Option<(Rc<Cell<f64>>, f64)>,
}

/// One script of passes for the parent and every child, served in the order the requests come.
struct SharedModel(Rc<RefCell<FakeModel>>);

impl ModelClient for SharedModel {
    fn stream(&mut self, request: ChatRequest) -> Result<ChunkStream, TurnError> {
        self.0.borrow_mut().stream(request)
    }

    fn repair(&mut self, request: RepairRequest) -> Option<String> {
        self.0.borrow_mut().repair(request)
    }
}

impl ModelClient for FakeModel {
    fn stream(&mut self, request: ChatRequest) -> Result<ChunkStream, TurnError> {
        self.requests
            .push(request_shape(&request, self.window_details));
        let pass = self
            .passes
            .front()
            .cloned()
            .unwrap_or_else(|| panic!("the fixture has no pass {}", self.requests.len()));
        if flag(&pass, "refuseGrammar") && request.grammar.is_some() {
            return Err(TurnError::GrammarRefused(
                "failed to parse grammar".to_string(),
            ));
        }
        self.passes.pop_front();
        // The user changes the plan while the model writes this pass.
        if let Some(edit) = pass["planEdit"].as_str() {
            *self.plan.borrow_mut() = Some(parse_plan(edit));
        }
        let mut mail = self.mail.borrow_mut();
        let Mail { inbox, child } = &mut *mail;
        for note in strings(&pass["sendToChild"]) {
            let child = child.as_deref().expect("a pass sends to a running child");
            inbox.push(child, &note);
        }
        if let Some(body) = pass["overflow"].as_str() {
            return Err(TurnError::Model(body.to_string()));
        }
        let stop = pass["abortAfterChunks"]
            .as_u64()
            .map(|after| (after as usize, self.cancel.clone()));
        Ok(Box::new(PassStream {
            chunks: pass_chunks(&pass).into_iter(),
            served: 0,
            stop,
            clock: self.chunk_clock.clone(),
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

const CONTEXT_BUCKETS: [i64; 7] = [4096, 8192, 16384, 32768, 65536, 131072, 262144];
const FALLBACK_CONTEXT_LENGTH: i64 = 8192;
const REPLY_HEADROOM_TOKENS: i64 = 2048;

/// The built-in engine as `llama.ts` keeps it for the one model of a case: the window it runs at, the window the next
/// pass asks for, the ceiling a failed start taught, and whether it refused a grammar since it started.
#[derive(Default)]
struct FakeEngine {
    loaded: i64,
    tally: i64,
    ceiling: Option<i64>,
    memory_limit: Option<i64>,
    serves: Option<i64>,
    chars_per_token: Option<f64>,
    grammar_refused: bool,
}

impl FakeEngine {
    fn of(input: &Value, fixed: Option<FixedContext>) -> Self {
        let engine = &input["engine"];
        let fixed_tokens = match fixed {
            Some(FixedContext::Tokens(tokens)) => Some(tokens),
            _ => None,
        };
        Self {
            loaded: engine["loaded"].as_i64().or(fixed_tokens).unwrap_or(4096),
            memory_limit: engine["memoryLimit"].as_i64(),
            serves: engine["serves"].as_i64(),
            chars_per_token: engine["charsPerToken"].as_f64(),
            ..Self::default()
        }
    }

    fn under_ceiling(&self, size: i64) -> i64 {
        self.ceiling.map_or(size, |ceiling| size.min(ceiling))
    }

    /// `pickContextSize`: the smallest bucket that holds the prompt and a reply.
    fn pick(tokens: i64, max_context: Option<i64>) -> i64 {
        let cap = max_context.unwrap_or(FALLBACK_CONTEXT_LENGTH);
        let needed = tokens + REPLY_HEADROOM_TOKENS;
        CONTEXT_BUCKETS
            .iter()
            .find(|&&bucket| bucket >= needed)
            .map_or(cap.min(CONTEXT_BUCKETS[6]), |&bucket| bucket.min(cap))
    }

    fn next_from(&self, max_context: Option<i64>, from: i64) -> Option<i64> {
        let loaded = from.max(self.tally);
        let cap = self.under_ceiling(max_context.unwrap_or(FALLBACK_CONTEXT_LENGTH));
        CONTEXT_BUCKETS
            .iter()
            .copied()
            .find(|&bucket| bucket > loaded && bucket <= cap)
    }

    /// `noteEngineStart`: a window that started is asked for from now on, and is one memory allows.
    fn note_start(&mut self, served: i64) {
        self.tally = self.tally.max(served);
        if let Some(ceiling) = self.ceiling.filter(|&ceiling| served > ceiling) {
            self.ceiling = Some(served.max(ceiling));
        }
    }
}

impl Engine for FakeEngine {
    fn context_size(
        &mut self,
        model: &str,
        chars: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64 {
        let tokens = (chars as f64 / 3.0).ceil() as i64;
        self.context_size_for_tokens(model, tokens, max_context, fixed)
    }

    fn context_size_for_tokens(
        &mut self,
        model: &str,
        prompt_tokens: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64 {
        let size = self.peek_context_size(model, prompt_tokens, max_context, fixed);
        self.tally = size;
        size
    }

    fn peek_context_size(
        &mut self,
        model: &str,
        prompt_tokens: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64 {
        match fixed {
            _ if is_remote(model) => max_context.unwrap_or(FALLBACK_CONTEXT_LENGTH),
            Some(FixedContext::Max) => max_context.unwrap_or(FALLBACK_CONTEXT_LENGTH),
            Some(FixedContext::Tokens(tokens)) => tokens,
            None => self.under_ceiling(self.tally.max(Self::pick(prompt_tokens, max_context))),
        }
    }

    fn limit_context_size(&mut self, _model: &str, size: i64) {
        self.ceiling = Some(size);
        self.tally = size;
    }

    fn next_context_size(&mut self, model: &str, max_context: Option<i64>) -> Option<i64> {
        if is_remote(model) {
            return None;
        }
        self.next_from(max_context, 0)
    }

    fn grow_context(&mut self, _model: &str, max_context: Option<i64>, from: i64) -> Option<i64> {
        let next = self.next_from(max_context, from);
        if let Some(size) = next {
            self.tally = size;
        }
        next
    }

    fn is_loaded_at(&mut self, _model: &str, num_ctx: i64, exact: bool) -> Option<bool> {
        let too_wide = exact && self.loaded > num_ctx.max(CONTEXT_BUCKETS[0]);
        Some(self.loaded >= num_ctx && !too_wide)
    }

    fn start(&mut self, model: &str, num_ctx: i64, exact: bool) -> Result<(), String> {
        self.start_with_info(model, num_ctx, exact)
            .map(|_| ())
            .map_err(|failure| failure.message)
    }

    fn start_with_info(
        &mut self,
        _model: &str,
        num_ctx: i64,
        _exact: bool,
    ) -> Result<EngineStart, EngineFailure> {
        if num_ctx != self.loaded {
            if self.memory_limit.is_some_and(|limit| num_ctx > limit) {
                return Err(EngineFailure {
                    message: "out of memory".to_string(),
                    engine_missing: false,
                });
            }
            self.loaded = self.serves.unwrap_or(num_ctx);
            // A fresh start may run another engine build, so the grammar is asked about again.
            self.grammar_refused = false;
        }
        self.note_start(self.loaded);
        Ok(EngineStart {
            context_size: Some(self.loaded),
        })
    }

    fn gpu_percent(&mut self, _model: &str) -> Option<f64> {
        None
    }

    fn grammar_refused(&mut self, _model: &str) -> bool {
        self.grammar_refused
    }

    fn note_grammar_refused(&mut self, _model: &str) {
        self.grammar_refused = true;
    }

    fn tokenize(&mut self, _model: &str, text: &str) -> Option<usize> {
        self.chars_per_token
            .map(|ratio| (text.encode_utf16().count() as f64 / ratio).ceil() as usize)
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
    /// The place the tool posts to, which the question names.
    destination: Option<String>,
    /// Whether that place may belong to someone else.
    others: bool,
    /// The result of a call whose place cannot be found out, which is not asked about.
    no_destination: Option<String>,
    /// The type of the step the tool shows as it runs, as a real tool's own row.
    step: Option<String>,
    /// How long the tool works under its row, which it shows first and completes after.
    run_ms: Option<f64>,
    /// What a call would write to a file, as the file tools say it.
    file_change: Option<Value>,
    /// The tool records its `steps` as the plan, as the app's own does.
    writes_plan: bool,
    /// The page each call reads, by turns, which `read_url` keeps for the reply's marks.
    pages: VecDeque<ReadPage>,
}

struct FakeTools {
    marks: Option<WebMarks>,
    tools: BTreeMap<String, FixtureTool>,
    names: Vec<String>,
    log: Log,
    /// The time that stands still between chunks, which a tool with `runMs` moves on.
    time: Rc<Cell<f64>>,
}

/// The fixture's tools as one turn sees them: all of them for the parent, a child's groups for a child.
struct SharedTools {
    inner: Rc<RefCell<FakeTools>>,
    visible: Option<Vec<String>>,
}

impl SharedTools {
    fn shows(&self, name: &str) -> bool {
        self.visible
            .as_ref()
            .is_none_or(|visible| visible.iter().any(|shown| shown == name))
    }
}

impl ToolRuntime for SharedTools {
    fn annotations(&self, name: &str) -> ToolAnnotations {
        if !self.shows(name) {
            return ToolAnnotations::default();
        }
        self.inner.borrow().annotations(name)
    }

    fn file_change(&self, name: &str, _args: &Value) -> Option<Value> {
        self.inner.borrow().tools.get(name)?.file_change.clone()
    }

    fn run(&mut self, name: &str, args: &Value, ctx: &mut ToolContext<'_>) -> String {
        let mut tools = self.inner.borrow_mut();
        // The registry's words for a tool outside the turn's groups or its read-only filter.
        if tools.tools.contains_key(name) && !self.shows(name) {
            return format!("TOOL RESULT ({name}): This tool is not available here.");
        }
        let listed = self.visible.clone().unwrap_or_else(|| tools.names.clone());
        tools.run_listed(name, args, ctx, &listed)
    }

    fn destination(&mut self, name: &str, _args: &Value) -> Result<Option<Destination>, String> {
        let tools = self.inner.borrow();
        let Some(tool) = tools.tools.get(name) else {
            return Ok(None);
        };
        match &tool.no_destination {
            Some(result) => Err(result.clone()),
            None => Ok(tool.destination.clone().map(|target| Destination {
                target,
                others: tool.others,
            })),
        }
    }

    fn check_marks(
        &mut self,
        text: &str,
        streaming: bool,
        steps: &mut Vec<SearchStep>,
    ) -> Option<String> {
        let mut tools = self.inner.borrow_mut();
        let settled = tools.marks.as_mut()?.settle(text, streaming);
        for step in steps {
            keep_passages(&settled.cited, &mut step.extra);
        }
        Some(settled.text)
    }
}

fn page_of(value: &Value) -> ReadPage {
    ReadPage {
        url: text(value, "url"),
        title: text(value, "title"),
        site: value["site"].as_str().map(str::to_string),
        published: None,
        text: text(value, "text"),
    }
}

impl FakeTools {
    fn annotations(&self, name: &str) -> ToolAnnotations {
        self.tools
            .get(name)
            .map(|tool| tool.annotations)
            .unwrap_or_default()
    }

    fn run_listed(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        listed: &[String],
    ) -> String {
        let Some(tool) = self.tools.get_mut(name) else {
            // The registry's words, so the model reads the same refusal on both sides.
            return format!(
                "TOOL ERROR: There is no tool called \"{name}\". Available tools: {}.",
                listed.join(", ")
            );
        };
        {
            let mut log = self.log.borrow_mut();
            log.tool_runs.push(json!({"name": name, "args": args}));
            log.events
                .push(json!({"type": "tool", "name": name, "args": args}));
        }
        if tool.abort_on_call {
            ctx.cancel.abort();
        }
        if tool.writes_plan {
            ctx.plan = Some(parse_plan(&text(args, "steps")));
        }
        let page = tool.pages.pop_front();
        if let Some(kind) = &tool.step {
            let id = match &page {
                Some(page) => format!("{name}-{}", page.url),
                None => format!("{name}-step"),
            };
            ctx.steps.push(SearchStep {
                id: Some(id.clone()),
                kind: kind.clone(),
                content: Some(name.to_string()),
                is_complete: Some(tool.run_ms.is_none()),
                ..SearchStep::default()
            });
            // As `pushStep` in the TypeScript driver's tools, which syncs the list.
            ctx.show_steps();
            if let Some(ms) = tool.run_ms {
                self.time.set(self.time.get() + ms);
                self.log
                    .borrow_mut()
                    .events
                    .push(json!({"type": "toolDone", "name": name}));
                for step in ctx.steps.iter_mut() {
                    if step.id.as_deref() == Some(id.as_str()) {
                        step.is_complete = Some(true);
                    }
                }
            }
            if let (Some(page), Some(marks)) = (page, &mut self.marks) {
                let cited = CitedPage {
                    id: marks.add(&page),
                    title: page.title,
                    url: page.url,
                    passages: Vec::new(),
                };
                let step = ctx.steps.last_mut().expect("the step above");
                step.extra.insert("cited".to_owned(), json!(cited));
            }
        }
        tool.outputs
            .pop_front()
            .unwrap_or_else(|| panic!("the fixture tool {name} has no output left"))
    }
}

/// The user's answers and the budget's, shared by the parent turn and every child turn.
struct HostState {
    can_ask: bool,
    answers: VecDeque<ApprovalAnswer>,
    /// Where commands run, one answer per read, then the turn's own place. `None` when the case sets no host for it.
    places: Option<VecDeque<CommandSandbox>>,
    turn_place: Option<CommandSandbox>,
    /// The window never answers where commands run. Rust-only: the web loop reads the place itself.
    unanswered: bool,
    /// The user stops the turn while the window reads where commands run, at this read (1-based).
    stop_at_place: Option<(u64, CancelSignal)>,
    place_reads: u64,
    check_budget: VecDeque<Option<String>>,
    pass_budget: VecDeque<Option<String>>,
    /// What the PreToolUse and PostToolUse hooks decide, by event, for a case that sets any. `tools` names the tools a
    /// hook matches; without it every tool does.
    tool_hooks: Option<Value>,
    /// The case logs each SessionStart and Stop hook.
    lifecycle_hooks: bool,
    /// What the SessionStart hook prints, which joins the model's context.
    start_hook_says: Option<String>,
}

#[derive(Clone)]
struct FakeHost {
    state: Rc<RefCell<HostState>>,
    plan: SharedPlan,
    log: Log,
}

impl TurnHost for FakeHost {
    fn text(&self, key: &str) -> String {
        key.to_string()
    }

    fn can_ask(&self) -> bool {
        self.state.borrow().can_ask
    }

    fn check_budget(&mut self, _model: &str) -> Option<String> {
        self.state.borrow_mut().check_budget.pop_front().flatten()
    }

    fn pass_budget(&mut self, _model: &str, _spent: &[GenerationMetrics]) -> Option<String> {
        self.state.borrow_mut().pass_budget.pop_front().flatten()
    }

    fn on_child_metrics(&mut self, metrics: &GenerationMetrics) {
        self.log.borrow_mut().events.push(json!({
            "type": "childMetrics",
            "model": metrics.model,
            "promptTokens": count(metrics.prompt_tokens),
            "responseTokens": count(metrics.response_tokens),
        }));
    }

    fn request_approval(&mut self, request: &ApprovalRequest) -> Option<ApprovalAnswer> {
        let mut log = self.log.borrow_mut();
        let target = request.destination.as_ref().or(request.target.as_ref());
        log.approvals
            .push(json!({"tool": request.tool, "target": target, "reason": request.reason}));
        let mut event = json!({
            "type": "approval",
            "tool": request.tool,
            "target": target,
            "reason": request.reason,
        });
        // What the card on screen shows of the change, or of the call, while it waits.
        let card = log
            .shown
            .steps
            .last()
            .and_then(|step| step.approval.as_ref());
        for field in ["change", "given"] {
            if let Some(shown) = card.and_then(|approval| approval.extra.get(field)) {
                event[field] = shown.clone();
            }
        }
        log.events.push(event);
        Some(
            self.state
                .borrow_mut()
                .answers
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
        self.plan.borrow().clone()
    }

    fn on_plan(&mut self, items: &[PlanItem]) {
        *self.plan.borrow_mut() = Some(items.to_vec());
    }

    fn run_tool_hook(
        &mut self,
        event: HookEvent,
        tool: &str,
        _input: &Value,
        _response: Option<&str>,
    ) -> HookDecision {
        let Some(hooks) = self.state.borrow().tool_hooks.clone() else {
            return HookDecision::Continue { context: None };
        };
        self.log
            .borrow_mut()
            .events
            .push(json!({"type": "hook", "event": event.name(), "tool": tool}));
        let hook = &hooks[event.name()];
        if hook["tools"].is_array() && !strings(&hook["tools"]).iter().any(|name| name == tool) {
            return HookDecision::Continue { context: None };
        }
        serde_json::from_value(hook.clone()).unwrap_or(HookDecision::Continue { context: None })
    }

    fn run_lifecycle_hook(&mut self, event: HookEvent, _stop_hook_active: bool) -> HookDecision {
        if self.state.borrow().lifecycle_hooks {
            self.log
                .borrow_mut()
                .events
                .push(json!({"type": "hook", "event": event.name()}));
        }
        let context = (event == HookEvent::SessionStart)
            .then(|| self.state.borrow().start_hook_says.clone())
            .flatten();
        HookDecision::Continue { context }
    }

    fn command_places(&mut self) -> Option<&mut dyn CommandPlaces> {
        if self.state.borrow().places.is_some() {
            Some(self)
        } else {
            None
        }
    }
}

impl CommandPlaces for FakeHost {
    fn place(&mut self) -> Result<Option<CommandSandbox>, Unanswered> {
        let mut state = self.state.borrow_mut();
        state.place_reads += 1;
        if let Some((read, stop)) = &state.stop_at_place
            && *read == state.place_reads
        {
            stop.abort();
        }
        if state.unanswered {
            return Err(Unanswered);
        }
        let turn = state.turn_place;
        Ok(state.places.as_mut().and_then(VecDeque::pop_front).or(turn))
    }

    fn settled(&mut self) {
        self.log
            .borrow_mut()
            .events
            .push(json!({"type": "sandboxSettled"}));
    }

    fn set_up(&mut self) {
        self.log
            .borrow_mut()
            .events
            .push(json!({"type": "sandboxSetUp"}));
    }
}

struct FakeObserver {
    log: Log,
    /// Records each settled list of steps a sync shows, for a case that sets `recordSteps`.
    record_steps: bool,
    /// The kinds of the steps last shown, by a patch or a sync.
    shown_kinds: Value,
    /// Records what the row of a load or a prompt being read says, for a case that sets `recordWaits`.
    record_waits: bool,
    shown_wait: Value,
    /// Records what the row of a call still being written says, for a case that sets `recordLive`.
    record_live: bool,
    shown_live: Value,
}

impl FakeObserver {
    fn note_wait(&mut self, log: &mut EventLog, steps: &[SearchStep]) {
        let wait = steps
            .iter()
            .find(|step| step.kind == "loading")
            .map_or(Value::Null, |step| {
                json!({
                    "content": step.content,
                    "loaded": step.extra.get("loaded").is_some_and(|loaded| loaded == true),
                    "prompt": step.extra.get("prompt"),
                    "retry": step.extra.contains_key("retry"),
                })
            });
        if self.record_waits && wait != self.shown_wait {
            self.shown_wait = wait.clone();
            log.events.push(json!({"type": "modelWait", "shows": wait}));
        }
    }

    fn note_live(&mut self, log: &mut EventLog, steps: &[SearchStep]) {
        let Some(step) = steps.iter().find(|step| step.kind == "tool_call") else {
            return;
        };
        let Some(args) = step.extra.get("liveArgs").filter(|_| self.record_live) else {
            return;
        };
        let entries: Vec<Value> = args["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| {
                json!({
                    "key": entry["key"],
                    "value": entry["value"],
                    "kind": entry["kind"],
                    "open": entry["open"],
                })
            })
            .collect();
        let live = json!({
            "tool": step.extra.get("tool"),
            "entries": entries,
            "complete": args["complete"],
        });
        if live != self.shown_live {
            self.shown_live = live.clone();
            log.events.push(json!({"type": "liveCall", "shows": live}));
        }
    }
}

impl TurnObserver for FakeObserver {
    fn on_events(&mut self, events: &[TurnEvent]) {
        let shared = self.log.clone();
        let mut log = shared.borrow_mut();
        for event in events {
            match event {
                TurnEvent::Patch(patch) => {
                    log.shown = patch.clone();
                    self.note_wait(&mut log, &patch.steps);
                    self.note_live(&mut log, &patch.steps);
                    // A snapshot taken while a thought or reply streams depends on timing; the settled ones are compared.
                    let streaming = patch.steps.iter().any(|step| {
                        (step.kind == "thinking" || step.kind == "text")
                            && step.is_complete != Some(true)
                    });
                    if streaming {
                        continue;
                    }
                    let kinds = json!(
                        patch
                            .steps
                            .iter()
                            .map(|step| step.kind.clone())
                            .collect::<Vec<_>>()
                    );
                    self.shown_kinds = kinds.clone();
                    let shape = json!({
                        "type": "patch",
                        "textContent": patch.text_content,
                        "stepTypes": kinds,
                    });
                    if log.events.last() != Some(&shape) {
                        log.events.push(shape);
                    }
                }
                TurnEvent::OutOfContext(value) => {
                    log.events
                        .push(json!({"type": "outOfContext", "value": value}));
                }
                TurnEvent::StartContext(context) => log
                    .events
                    .push(json!({"type": "startContext", "context": context})),
                TurnEvent::Metrics(metrics) => log.events.push(json!({
                    "type": "metrics",
                    "promptTokens": count(metrics.prompt_tokens),
                    "responseTokens": count(metrics.response_tokens),
                })),
                TurnEvent::Steps(steps) => {
                    log.shown.steps = steps.clone();
                    self.note_wait(&mut log, steps);
                    self.note_live(&mut log, steps);
                    let streaming = steps.iter().any(|step| {
                        (step.kind == "thinking" || step.kind == "text")
                            && step.is_complete != Some(true)
                    });
                    let kinds = json!(
                        steps
                            .iter()
                            .map(|step| step.kind.clone())
                            .collect::<Vec<_>>()
                    );
                    if self.record_steps && !streaming && kinds != self.shown_kinds {
                        self.shown_kinds = kinds.clone();
                        log.events
                            .push(json!({"type": "steps", "stepTypes": kinds}));
                    }
                    for (id, state) in steps
                        .iter()
                        .filter_map(|step| Some((step.id.clone()?, step.subagent()?)))
                    {
                        let status = state.status.name().to_string();
                        if log.subagent_status.get(&id) != Some(&status) {
                            log.events
                                .push(json!({"type": "subagent", "status": status}));
                            log.subagent_status.insert(id, status);
                        }
                    }
                }
                TurnEvent::Live(_) => {}
            }
        }
    }
}

/// A child turn's host: the parent's answers and budget, and this child's inbox for notes sent while it runs.
struct ChildHost {
    parent: FakeHost,
    mail: SharedMail,
    step_id: String,
}

impl TurnHost for ChildHost {
    fn text(&self, key: &str) -> String {
        key.to_string()
    }

    fn can_ask(&self) -> bool {
        self.parent.can_ask()
    }

    fn request_approval(&mut self, request: &ApprovalRequest) -> Option<ApprovalAnswer> {
        self.parent.request_approval(request)
    }

    fn on_grant(&mut self, grant: &Grant) {
        self.parent.on_grant(grant);
    }

    fn get_plan(&mut self) -> Option<Vec<PlanItem>> {
        None
    }

    fn on_plan(&mut self, _items: &[PlanItem]) {}

    fn take_steering(&mut self) -> Vec<String> {
        self.mail.borrow_mut().inbox.take(&self.step_id).0
    }

    fn pass_budget(&mut self, model: &str, spent: &[GenerationMetrics]) -> Option<String> {
        self.parent.pass_budget(model, spent)
    }

    fn command_places(&mut self) -> Option<&mut dyn CommandPlaces> {
        self.parent.command_places()
    }

    fn run_tool_hook(
        &mut self,
        event: HookEvent,
        tool: &str,
        input: &Value,
        response: Option<&str>,
    ) -> HookDecision {
        self.parent.run_tool_hook(event, tool, input, response)
    }

    // Handed on, so a loop that runs these for a child shows them twice.
    fn run_lifecycle_hook(&mut self, event: HookEvent, stop_hook_active: bool) -> HookDecision {
        self.parent.run_lifecycle_hook(event, stop_hook_active)
    }
}

/// Hands a child turn's steps on to the parent's card.
struct ChildObserver<'a> {
    on_steps: &'a mut dyn FnMut(&[SearchStep]),
}

impl TurnObserver for ChildObserver<'_> {
    fn on_events(&mut self, events: &[TurnEvent]) {
        for event in events {
            if let TurnEvent::Steps(steps) = event {
                (self.on_steps)(steps);
            }
        }
    }
}

/// Runs each child in process, on the same scripted model, tools and answers as its parent.
struct FixtureSubagents<'a> {
    input: &'a Value,
    model: Rc<RefCell<FakeModel>>,
    tools: Rc<RefCell<FakeTools>>,
    host: FakeHost,
    mail: SharedMail,
}

impl SubagentHost for FixtureSubagents<'_> {
    fn run(&mut self, specs: Vec<ChildRunSpec>, on_update: &mut dyn FnMut(usize, SubagentUpdate)) {
        for (child, spec) in specs.into_iter().enumerate() {
            let ended = self.run_one(spec, &mut |update| on_update(child, update));
            on_update(child, SubagentUpdate::Ended(Box::new(ended)));
        }
    }
}

impl FixtureSubagents<'_> {
    fn run_one(
        &mut self,
        spec: ChildRunSpec,
        on_update: &mut dyn FnMut(SubagentUpdate),
    ) -> ChildRunResult {
        self.host.log.borrow_mut().events.push(json!({
            "type": "childRun",
            "model": spec.model,
            "groups": spec.groups,
            "readOnlyTools": spec.read_only_tools,
            "slots": spec.slots,
            "loopLimit": spec.loop_limit,
        }));
        {
            let mut mail = self.mail.borrow_mut();
            mail.inbox.open(&spec.step_id);
            mail.child = Some(spec.step_id.clone());
        }
        let mut turns = FixtureChildTurns {
            owner: self,
            ids: 0,
        };
        let result = run_child_loop(&spec, &mut turns, on_update);
        let mut mail = self.mail.borrow_mut();
        mail.inbox.close(&spec.step_id);
        mail.child = None;
        result
    }
}

struct FixtureChildTurns<'a, 'b> {
    owner: &'a FixtureSubagents<'b>,
    ids: u32,
}

impl FixtureChildTurns<'_, '_> {
    /// The fixture tools in the child's groups, read-only ones only unless it may edit.
    fn visible(&self, spec: &ChildRunSpec) -> Vec<String> {
        let tools = self.owner.input["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        tools
            .iter()
            .filter(|tool| {
                spec.groups
                    .contains(&tool["group"].as_str().unwrap_or("files").to_string())
            })
            .filter(|tool| !spec.read_only_tools || flag(&tool["annotations"], "readOnly"))
            .map(|tool| text(tool, "name"))
            .collect()
    }
}

impl ChildTurns for FixtureChildTurns<'_, '_> {
    fn run_turn(
        &mut self,
        turn: ChildTurn<'_>,
        on_steps: &mut dyn FnMut(&[SearchStep]),
    ) -> Result<AgentResult, TurnError> {
        let spec = turn.spec;
        let visible = self.visible(spec);
        let mut request = turn_request(self.owner.input);
        request.profile.model = spec.model.clone();
        request.profile.loop_limit = Some(spec.loop_limit);
        request
            .tools
            .retain(|tool| visible.contains(&tool.function.name));
        request
            .prompt_tools
            .retain(|tool| visible.contains(&tool.name));
        request.messages = turn.conversation.to_vec();
        request.seed = None;
        request.is_continuation = false;
        request.permission = Some(spec.permission.clone());
        request.subagent = spec.child_config();
        let mut engine = FakeEngine::of(self.owner.input, request.profile.fixed_context);
        let mut tools = SharedTools {
            inner: self.owner.tools.clone(),
            visible: Some(visible),
        };
        let mut host = ChildHost {
            parent: self.owner.host.clone(),
            mail: self.owner.mail.clone(),
            step_id: spec.step_id.clone(),
        };
        let mut observer = ChildObserver { on_steps };
        let clock = StepClock(Cell::new(1_000.0));
        run_turn(
            &request,
            &mut TailNotes::default(),
            Ports {
                model: &mut SharedModel(self.owner.model.clone()),
                engine: &mut engine,
                skills: &mut NoSkills,
                tools: &mut tools,
                host: &mut host,
                observer: &mut observer,
                refs: &mut Refs,
                ids: &mut Ids::default(),
                clock: &clock,
                cancel: &spec.cancel,
                subagents: None,
            },
        )
    }

    fn take_messages(&mut self) -> Vec<String> {
        let step_id = self.owner.mail.borrow().child.clone().unwrap_or_default();
        self.owner.mail.borrow_mut().inbox.take(&step_id).0
    }

    fn check_budget(&mut self, model: &str) -> Option<String> {
        self.owner.host.clone().check_budget(model)
    }

    fn pass_budget(&mut self, model: &str, spent: &[GenerationMetrics]) -> Option<String> {
        self.owner.host.clone().pass_budget(model, spent)
    }

    fn next_id(&mut self) -> String {
        self.ids += 1;
        format!("c{}", self.ids)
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

/// With time standing still the loop holds a pass's last events back, so a `timings` case keeps the tools' own.
fn timed_events(events: &[Value], timings: bool) -> Vec<Value> {
    events
        .iter()
        .filter(|event| {
            !timings
                || ["tool", "toolDone", "steps"].contains(&event["type"].as_str().unwrap_or(""))
        })
        .cloned()
        .collect()
}

/// A step's shape, with when it started and how long it took for a case that sets `timings`.
fn timed_shape(step: &SearchStep, timings: bool) -> Value {
    let mut shape = step_shape(step);
    if timings {
        for key in ["startedAt", "tookMs"] {
            shape[key] = step
                .extra
                .get(key)
                .and_then(Value::as_f64)
                .map_or(Value::Null, count);
        }
    }
    shape
}

/// A step without the ids and timings that change from run to run.
fn step_shape(step: &SearchStep) -> Value {
    let full = serde_json::to_value(step).expect("a step serializes");
    let mut shape = Map::new();
    shape.insert("type".into(), full["type"].clone());
    shape.insert("content".into(), full["content"].clone());
    shape.insert("isComplete".into(), full["isComplete"].clone());
    if !full["hiddenTokens"].is_null() {
        shape.insert("hiddenTokens".into(), full["hiddenTokens"].clone());
    }
    if let Some(answer) = full["answer"].as_str().filter(|value| !value.is_empty()) {
        shape.insert("answer".into(), json!(answer));
    }
    if let Some(cited) = step.extra.get("cited") {
        shape.insert("cited".into(), cited.clone());
    }
    let approval = &full["approval"];
    if approval.is_object() {
        shape.insert(
            "approval".into(),
            json!({"tool": approval["tool"], "target": approval["target"], "reason": approval["reason"]}),
        );
        for field in ["sandbox", "rerouted", "change", "given"] {
            if !approval[field].is_null() {
                shape["approval"][field] = approval[field].clone();
            }
        }
        // What "Always" would remember, so a card that offers it where it must not differs.
        // Empty on a card that is no command: no lasting answer is offered for it.
        let once = approval["kind"].is_null() && approval["allows"].is_array();
        if once
            || approval["allows"]
                .as_array()
                .is_some_and(|allows| !allows.is_empty())
        {
            shape["approval"]["allows"] = approval["allows"].clone();
        }
    }
    if let Some(state) = step.subagent() {
        let mut card = json!({
            "task": state.task,
            "label": state.label,
            "status": state.status,
            "readOnly": state.read_only,
            "toolCount": state.tool_count,
            "steps": state.steps.iter().map(step_shape).collect::<Vec<_>>(),
        });
        if let Some(summary) = state.summary {
            card["summary"] = json!(summary);
        }
        if let Some(reply) = state.reply {
            card["reply"] = json!(reply);
        }
        shape.insert("subagent".into(), card);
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

fn place(value: &Value) -> Option<CommandSandbox> {
    serde_json::from_value(value.clone()).ok()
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
        Some("smart") => PermissionMode::Smart,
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
        host_commands: flag(value, "hostCommands"),
        rater: fixed_rater(&value["rater"]),
    })
}

/// Rates this many commands and is gone for the rest, as a model removed during the turn.
#[derive(Debug)]
struct Leaving(FixedRater, std::sync::Mutex<u64>);

impl Rater for Leaving {
    fn rate(&self, command: &str, shell: Shell) -> Result<Rating, RaterError> {
        let mut left = self.1.lock().unwrap();
        *left = left.checked_sub(1).ok_or(RaterError::Missing)?;
        self.0.rate(command, shell)
    }
}

/// A stand-in for the risk model, as in `fixtures.rs`: it rates by the listed texts or fails.
fn fixed_rater(value: &Value) -> Option<SharedRater> {
    if value.is_null() {
        return None;
    }
    let bands = value["bands"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|pair| {
            let band = match pair[1].as_str() {
                Some("risky") => Band::Risky,
                Some("review") => Band::Review,
                _ => Band::NotFlagged,
            };
            (pair[0].as_str().unwrap_or_default().to_string(), band)
        })
        .collect();
    let error = value["error"]
        .as_str()
        .map(|error| RaterError::Engine(error.to_string()));
    let rater = FixedRater { bands, error };
    let left = value["ratesOnly"].as_u64().unwrap_or(u64::MAX);
    Some(SharedRater(Arc::new(Leaving(rater, left.into()))))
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
        auto_memory: None,
        project_files: input
            .get("projectFiles")
            .map(|files| serde_json::from_value(files.clone()).expect("project files")),
        resume_research_prompt: None,
        no_limits: false,
        profile: ModelProfile {
            // The engine lists no local model the probe could not identify, so its window has no known maximum.
            max_context: (model.starts_with('@') || tool_access != ToolAccess::Text)
                .then(|| profile["maxContext"].as_i64().unwrap_or(32768)),
            model,
            tool_access,
            can_think: profile["canThink"].as_bool(),
            efforts: serde_json::from_value(profile["efforts"].clone()).unwrap_or_default(),
            // The reference keeps a slow model from thinking until the settings allow it.
            thinking_allowed: !slow || flag(settings, "slowModelThinking"),
            native_vision: flag(profile, "nativeVision"),
            prompt_profile: PromptProfile::Compact,
            scene_example: false,
            loop_limit: slow.then_some(6),
            // A null fixed window leaves it on automatic.
            fixed_context: match profile.get("fixedContext") {
                Some(Value::Null) => None,
                fixed => Some(FixedContext::Tokens(
                    fixed.and_then(Value::as_i64).unwrap_or(4096),
                )),
            },
            constrained_tool_calls: flag(settings, "constrainedToolCalls"),
            colibri: false,
        },
        workspace_id: "default".to_string(),
        // The app's defaults, as `defaultSettings` gives them to the TypeScript driver.
        settings: PromptSettings {
            effort: Effort::from_name(settings["effort"].as_str().unwrap_or("auto"))
                .expect("a known effort"),
            allow_max_in_chat: true,
            web_mode: web_mode(settings["webMode"].as_str().unwrap_or("on")),
            custom_instructions: Vec::new(),
            project_instructions: None,
        },
        environment: PromptEnvironment {
            has_folder: flag(environment, "hasFolder"),
            project_root: environment["projectRoot"].as_str().map(str::to_string),
            code_execution: flag(environment, "codeExecution"),
            library_ready: flag(environment, "libraryReady"),
            has_skills: flag(environment, "hasSkills"),
            command_sandbox: place(&environment["commandSandbox"]),
            no_sandbox: flag(input, "mac"),
            ..PromptEnvironment::default()
        },
        // A `hidden` tool runs but is not offered. `hiddenWithoutSandbox` is offered as the app offers a request to
        // leave the sandbox: only while the sandbox is ready or its state is not read yet, and on a Mac only once read.
        tools: tools
            .iter()
            .filter(|tool| !flag(tool, "hidden"))
            .filter(|tool| {
                let place = environment["commandSandbox"].as_str();
                !flag(tool, "hiddenWithoutSandbox")
                    || place == Some("vm")
                    || (place.is_none() && !flag(input, "mac"))
            })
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
            tool_results: seed.get("toolResults").map(strings).unwrap_or_default(),
        }),
        compaction: serde_json::from_value(input["compaction"].clone()).expect("a fold's notes"),
        permission: permission_of(&input["permission"]),
        context_base: None,
        subagent: subagent_config(input),
    }
}

/// As the app does, a case that names no open groups opens those of its tools.
fn subagent_config(input: &Value) -> SubagentConfig {
    let mut config: SubagentConfig =
        serde_json::from_value(input["subagent"].clone()).unwrap_or_default();
    if input["subagent"]["openGroups"].is_null() {
        let tools = input["tools"].as_array().into_iter().flatten();
        config.open_groups = tools.map(|tool| text(tool, "group")).collect();
    }
    config
}

fn result_shape(result: &AgentResult, log: &EventLog, input: &Value) -> Value {
    let mut shape = json!({
        "content": result.content,
        "textContent": result.text_content,
        "loops": result.loops,
        "exhausted": result.exhausted,
        "aborted": result.aborted,
        "outOfContext": result.out_of_context,
        "toolCalls": result.tool_calls,
        "steps": result.steps.iter().map(|step| timed_shape(step, flag(input, "timings"))).collect::<Vec<_>>(),
        "toolRuns": log.tool_runs,
        "approvals": log.approvals,
        "grants": log.grants,
    });
    if let Some(ending) = result.ending {
        shape["ending"] = json!(ending);
    }
    if flag(input, "windowDetails") {
        shape["toolResults"] = json!(result.tool_results);
        shape["outOfContextInfo"] = json!(result.out_of_context_info);
    }
    if let Some(stop) = &result.budget_stop {
        shape["budgetStop"] = json!(stop);
    }
    // What the turn spent, which its statistics row and the budget count.
    if flag(input, "spentDetails") {
        shape["spent"] = result.metrics.as_ref().map_or(Value::Null, |metrics| {
            json!({ "promptTokens": count(metrics.prompt_tokens), "responseTokens": count(metrics.response_tokens) })
        });
    }
    shape
}

/// Runs one case through `run_turn`. The error, when there is one, comes back beside the comparable shape.
fn drive(input: &Value) -> (Value, Option<String>) {
    let request = turn_request(input);
    let log: Log = Rc::default();
    let cancel = CancelSignal::new();
    let mail = SharedMail::default();
    let plan: SharedPlan = Rc::new(RefCell::new(input["plan"].as_str().map(parse_plan)));
    let model = Rc::new(RefCell::new(FakeModel {
        passes: input["passes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into(),
        repairs: strings(&input["repairs"]).into(),
        requests: Vec::new(),
        cancel: cancel.clone(),
        window_details: flag(input, "windowDetails"),
        mail: mail.clone(),
        plan: plan.clone(),
        chunk_clock: None,
    }));
    let chunk_time = Rc::new(Cell::new(1_000.0));
    let stream_ms = input["streamMs"].as_f64();
    if let Some(step) = stream_ms {
        model.borrow_mut().chunk_clock = Some((chunk_time.clone(), step));
    }
    let mut engine = FakeEngine::of(input, request.profile.fixed_context);
    let fixture_tools = input["tools"].as_array().cloned().unwrap_or_default();
    let read_before = request.messages.iter().flat_map(|message| &message.steps);
    let read_before = read_before.flatten();
    let seeded = request.seed.iter().flat_map(|seed| &seed.steps);
    let earlier = pages_read(read_before.chain(seeded).map(|step| &step.extra));
    let tools = Rc::new(RefCell::new(FakeTools {
        marks: flag(input, "webMarks").then(|| WebMarks::new(earlier)),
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
                        destination: tool["destination"].as_str().map(str::to_string),
                        others: flag(tool, "others"),
                        no_destination: tool["noDestination"].as_str().map(str::to_string),
                        step: tool["step"].as_str().map(str::to_string),
                        run_ms: tool["runMs"].as_f64(),
                        file_change: tool.get("fileChange").cloned(),
                        writes_plan: flag(tool, "writesPlan"),
                        pages: tool["pages"]
                            .as_array()
                            .map(|pages| pages.iter().map(page_of).collect())
                            .unwrap_or_default(),
                    },
                )
            })
            .collect(),
        log: log.clone(),
        time: chunk_time.clone(),
    }));
    let budget = |key: &str| -> VecDeque<Option<String>> {
        input[key]
            .as_array()
            .map(|answers| {
                answers
                    .iter()
                    .map(|answer| answer.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut host = FakeHost {
        state: Rc::new(RefCell::new(HostState {
            can_ask: input["permission"]["canAsk"].as_bool().unwrap_or(true),
            answers: strings(&input["approvals"])
                .iter()
                .map(|answer| serde_json::from_value(json!(answer)).expect("a known answer"))
                .collect(),
            check_budget: budget("checkBudget"),
            pass_budget: budget("passBudget"),
            tool_hooks: input.get("toolHooks").cloned(),
            lifecycle_hooks: flag(input, "lifecycleHooks"),
            start_hook_says: input["startHookSays"].as_str().map(str::to_string),
            places: input["commandPlaces"].as_array().map(|places| {
                places
                    .iter()
                    .map(|value| place(value).expect("a place"))
                    .collect()
            }),
            turn_place: place(&input["environment"]["commandSandbox"]),
            unanswered: flag(input, "placesUnanswered"),
            stop_at_place: input["stopAtPlace"]
                .as_u64()
                .map(|read| (read, cancel.clone())),
            place_reads: 0,
        })),
        plan: plan.clone(),
        log: log.clone(),
    };
    let mut subagents = FixtureSubagents {
        input,
        model: model.clone(),
        tools: tools.clone(),
        host: host.clone(),
        mail,
    };
    // A case runs children only when it sets them up; `hosted: false` leaves the host out.
    let hosted = input["subagent"].is_object() && input["subagent"]["hosted"] != false;
    let mut observer = FakeObserver {
        log: log.clone(),
        record_steps: flag(input, "recordSteps"),
        shown_kinds: Value::Null,
        record_waits: flag(input, "recordWaits"),
        shown_wait: Value::Null,
        record_live: flag(input, "recordLive"),
        shown_live: Value::Null,
    };
    if flag(input, "abortBeforeStart") {
        cancel.abort();
    }
    let step_clock = StepClock(Cell::new(1_000.0));
    let chunk_clock = ChunkClock(chunk_time);
    let clock: &dyn Clock = if stream_ms.is_some() {
        &chunk_clock
    } else {
        &step_clock
    };
    let quiet_retry = flag(input, "quietRetry");
    let wait_log = log.clone();
    // The waits are logged, not slept, as the TypeScript driver logs them.
    let mut wait = |ms: u64| {
        wait_log
            .borrow_mut()
            .events
            .push(json!({"type": "wait", "ms": ms}));
    };
    let ports = Ports {
        model: &mut SharedModel(model.clone()),
        engine: &mut engine,
        skills: &mut NoSkills,
        tools: &mut SharedTools {
            inner: tools,
            visible: None,
        },
        host: &mut host,
        observer: &mut observer,
        refs: &mut Refs,
        ids: &mut Ids::default(),
        clock,
        cancel: &cancel,
        subagents: hosted.then_some(&mut subagents as &mut dyn SubagentHost),
    };
    let outcome = if quiet_retry {
        run_turn_with_quiet_retry(&request, &mut TailNotes::default(), ports, &mut wait)
    } else {
        run_turn(&request, &mut TailNotes::default(), ports)
    };
    let log = log.borrow();
    let requests = std::mem::take(&mut model.borrow_mut().requests);
    let shape_of = |result: &AgentResult| {
        let mut shape = result_shape(result, &log, input);
        if let Some(items) = plan.borrow().as_ref() {
            shape["plan"] = json!(render_plan(items));
        }
        shape
    };
    let (mut shape, error) = match outcome {
        Ok(result) => (
            json!({
                "outcome": "ok",
                "requests": requests,
                "result": shape_of(&result),
                "events": timed_events(&log.events, flag(input, "timings")),
            }),
            None,
        ),
        Err(error) => (
            json!({"outcome": "error", "requests": requests, "events": log.events}),
            Some(error.to_string()),
        ),
    };
    // Under the quiet retry a case also pins what the reply showed last, which is what a failed turn leaves on screen.
    if quiet_retry {
        shape["shown"] = json!({
            "textContent": log.shown.text_content,
            "steps": log.shown.steps.iter().map(step_shape).collect::<Vec<_>>(),
        });
    }
    (shape, error)
}

/// Each language's JSON parser words an error its own way, so the cases only pin that its words are there.
fn without_parser_words(outcome: &Value) -> Value {
    const MARK: &str = "Parse error: ";
    let shape = outcome.to_string();
    let mut parts = shape.split(MARK);
    let mut kept = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let end = part
            .find("\\n")
            .expect("the line of the parser's words ends");
        kept.push_str(MARK);
        kept.push_str("(parser)");
        kept.push_str(&part[end..]);
    }
    serde_json::from_str(&kept).expect("the outcome still reads as JSON")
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
            let actual = without_parser_words(&actual);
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

/// A shared command case's input, for the Rust-only cases below.
fn command_case(name: &str) -> Value {
    draggy_testkit::cases(AREA, "commands.json")
        .into_iter()
        .find(|case| case["name"] == name)
        .unwrap_or_else(|| panic!("no command case {name:?}"))["input"]
        .clone()
}

/// The text each tool call was answered with, from the turn's last request.
fn tool_answers(actual: &Value) -> Vec<String> {
    let requests = actual["requests"].as_array().expect("requests");
    requests[requests.len() - 1]["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| text(message, "content"))
        .collect()
}

#[test]
fn a_command_never_runs_on_this_computer_on_a_guess_when_the_window_does_not_answer() {
    let unanswered = |mut input: Value| {
        input["placesUnanswered"] = json!(true);
        input["commandPlaces"] = json!([]);
        drive(&input).0
    };

    // A turn that began with the sandbox keeps it.
    let sandboxed = unanswered(command_case(
        "a ready sandbox runs a command in Turbo without asking",
    ));
    assert_eq!(sandboxed["result"]["approvals"], json!([]));
    assert_eq!(
        sandboxed["result"]["toolRuns"],
        json!([{"name": "run_command", "args": {"command": "npm test"}}])
    );

    // A turn on this computer asks about the command first.
    let mut yolo = command_case("YOLO runs a command on this computer without asking");
    yolo["approvals"] = json!(["once"]);
    let asked = unanswered(yolo.clone());
    assert_eq!(
        asked["result"]["approvals"].as_array().map(Vec::len),
        Some(1)
    );
    assert_eq!(asked["result"]["grants"], json!([]));
    assert_eq!(
        asked["result"]["toolRuns"],
        json!([{"name": "run_command", "args": {"command": "npm test"}}])
    );

    // With nobody to ask, a turn on this computer or in a place not known yet refuses it.
    let mut unknown = command_case("a ready sandbox runs a command in Turbo without asking");
    unknown["environment"]["commandSandbox"] = Value::Null;
    yolo["permission"]["canAsk"] = json!(false);
    unknown["permission"]["canAsk"] = json!(false);
    for input in [yolo, unknown] {
        let refused = unanswered(input);
        assert_eq!(refused["result"]["toolRuns"], json!([]));
        assert_eq!(
            tool_answers(&refused),
            vec![
                "TOOL RESULT (run_command): The app did not say where commands run, so the command was not run."
            ]
        );
    }
}

#[test]
fn typing_into_a_task_asks_in_every_mode_but_yolo() {
    let specs: Value = serde_json::from_str(include_str!("../../../../shared/tools/tasks.json"))
        .expect("the shared task tools");
    let spec = specs
        .as_array()
        .expect("tools")
        .iter()
        .find(|spec| spec["function"]["name"] == "task_input")
        .expect("task_input");
    let typed = |sandbox: &str, mode: &str| {
        let mut input =
            command_case("a project whose sandbox failed asks before every command even in Turbo");
        input["environment"]["commandSandbox"] = json!(sandbox);
        input["permission"]["mode"] = json!(mode);
        input["tools"] = json!([{
            "name": "task_input",
            "description": "Type into a background task.",
            "parameters": {"task_id": {"type": "string"}, "text": {"type": "string"}},
            "required": ["task_id"],
            "annotations": spec["annotations"],
            "outputs": ["TOOL RESULT (task_input): Sent.", "TOOL RESULT (task_input): Sent."]
        }]);
        input["passes"][0]["toolCalls"] = json!([
            {"id": "call_0", "name": "task_input", "arguments": {"task_id": "t1", "text": "y"}},
            {"id": "call_1", "name": "task_input", "arguments": {"task_id": "t1", "text": "rm -rf build"}}
        ]);
        input["approvals"] = json!(["once", "once"]);
        let result = drive(&input).0["result"].clone();
        let targets: Vec<Value> = result["approvals"]
            .as_array()
            .expect("approvals")
            .iter()
            .map(|approval| approval["target"].clone())
            .collect();
        assert_eq!(result["toolRuns"].as_array().map(Vec::len), Some(2));
        assert_eq!(result["grants"], json!([]));
        targets
    };
    let both = vec![json!("y"), json!("rm -rf build")];
    // Each text is asked about and shown on the card, a y included, with a sandbox or without one.
    for sandbox in ["vm", "failed", "notSetUp", "unavailable", "mac"] {
        for mode in ["ask", "acceptEdits", "smart", "turbo"] {
            assert_eq!(typed(sandbox, mode), both, "{sandbox} {mode}");
        }
        assert_eq!(typed(sandbox, "auto"), Vec::<Value>::new(), "{sandbox}");
    }
}

#[test]
fn a_command_tool_the_turn_did_not_offer_is_not_enabled() {
    for (sandbox, name) in [
        ("host", "request_outside_sandbox"),
        ("mac", "request_outside_sandbox"),
        ("host", "run_as_admin"),
    ] {
        let mut input = command_case("YOLO runs a command on this computer without asking");
        input["environment"]["commandSandbox"] = json!(sandbox);
        let mut tool = input["tools"][1].clone();
        tool["name"] = json!(name);
        tool["hidden"] = json!(true);
        tool["outputs"] = json!(["TOOL RESULT: ran here."]);
        input["tools"][1] = tool;
        input["passes"][0]["toolCalls"][0]["name"] = json!(name);
        input["passes"][0]["toolCalls"][0]["arguments"]["reason"] = json!("why");
        let actual = drive(&input).0;
        assert_eq!(actual["result"]["toolRuns"], json!([]), "{sandbox} {name}");
        assert_eq!(
            tool_answers(&actual),
            vec![format!(
                "TOOL RESULT ({name}): This tool is not enabled right now."
            )]
        );
    }
}

/// A turn that cannot run commands gets no command tools from the app, so a request to leave the sandbox the model
/// names anyway is a call to a tool the turn does not have: whatever is asked and answered, nothing runs.
#[test]
fn a_turn_that_cannot_run_commands_never_runs_a_request_to_leave_the_sandbox() {
    let summary = |place: Value, mode: &str| {
        let mut input = command_case(
            "a request to leave the sandbox that became ready mid turn asks and runs on this computer",
        );
        input["environment"] = json!({"hasFolder": false, "canRunCommands": false, "chatFolder": false, "commandSandbox": place});
        input["commandPlaces"] = json!([]);
        input["permission"]["mode"] = json!(mode);
        input["tools"] = json!([]);
        let actual = drive(&input).0;
        let result = &actual["result"];
        assert_eq!(result["toolRuns"], json!([]), "{place} {mode}");
        assert_eq!(
            tool_answers(&actual),
            ["TOOL ERROR: There is no tool called \"request_outside_sandbox\". Available tools: ."],
            "{place} {mode}"
        );
        (
            result["approvals"].as_array().map_or(0, Vec::len),
            result["grants"].clone(),
        )
    };
    let none = json!([]);
    let web_grant = json!([{"tool": "request_outside_sandbox", "target": "npm install"}]);
    // With the sandbox ready, Ask first asks and keeps what the web loop keeps; the other modes let the call reach
    // the tools, which do not have it.
    assert_eq!(summary(json!("vm"), "ask"), (1, web_grant));
    assert_eq!(summary(json!("vm"), "acceptEdits"), (0, none.clone()));
    assert_eq!(summary(json!("vm"), "smart"), (0, none.clone()));
    assert_eq!(summary(json!("vm"), "turbo"), (0, none.clone()));
    // Without a ready sandbox the one command is asked about and remembers nothing.
    for place in [Value::Null, json!("notSetUp")] {
        for mode in ["ask", "acceptEdits", "smart", "turbo"] {
            assert_eq!(summary(place.clone(), mode), (1, none.clone()));
        }
    }
}

/// A child's command without a sandbox is asked about on the card the child shows, runs on this computer after a yes,
/// and leaves no grant, whatever the answer, as the web loop's child does.
#[test]
fn a_childs_command_without_a_sandbox_runs_here_after_a_yes_and_leaves_no_grant() {
    let mut input = draggy_testkit::cases(AREA, "subagent.json")
        .into_iter()
        .find(|case| {
            case["name"] == "a grant given inside a child stays there and the parent asks again"
        })
        .expect("the child grant case")["input"]
        .clone();
    let commands = command_case(
        "a chat without a project and no sandbox set up asks to run once on this computer",
    );
    let mut tools: Vec<Value> = commands["tools"].as_array().cloned().unwrap_or_default();
    for tool in &mut tools {
        tool["group"] = json!("shell");
    }
    tools.push(
        input["tools"]
            .as_array()
            .and_then(|tools| tools.iter().find(|tool| tool["name"] == "run_subagent"))
            .cloned()
            .expect("run_subagent"),
    );
    input["tools"] = json!(tools);
    input["environment"] = json!({"hasFolder": true, "canRunCommands": true, "chatFolder": false, "commandSandbox": "notSetUp"});
    input["commandPlaces"] = json!([]);
    input["passes"] = json!([
        {"toolCalls": [{"id": "call_0", "name": "run_subagent", "arguments": {"task": "Run the check", "tools": "shell", "allow_edits": true}}]},
        {"toolCalls": [{"id": "c_0", "name": "run_command", "arguments": {"command": "echo approved-ok"}}]},
        {"content": ["Ran it."]},
        {"content": ["Done."]}
    ]);
    input["subagent"] = json!({"openGroups": ["files", "shell"]});
    input["approvals"] = json!(["once", "workspace"]);
    let actual = drive(&input).0;
    let result = &actual["result"];
    // The command ran in the child: the parent shows the child's card and no command of its own.
    let kinds: Vec<&str> = result["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .filter_map(|step| step["type"].as_str())
        .collect();
    assert_eq!(kinds, ["approval", "subagent"]);
    let asked: Vec<Value> = result["approvals"]
        .as_array()
        .expect("approvals")
        .iter()
        .map(|approval| approval["tool"].clone())
        .collect();
    assert_eq!(
        asked,
        [json!("run_subagent"), json!("request_outside_sandbox")]
    );
    assert_eq!(
        result["toolRuns"],
        json!([{"name": "request_outside_sandbox", "args": {"command": "echo approved-ok", "reason": "The sandbox VM is not available on this computer."}}])
    );
    assert_eq!(result["grants"], json!([]));
}

/// The shared case "a sandbox that failed during the turn ..." with the window silent instead of answering `failed`, as
/// only the Rust loop can be: the cards offer the one command only and no answer leaves a grant.
#[test]
fn a_silent_window_offers_a_command_once_only() {
    let shared = draggy_testkit::cases(AREA, "commands.json")
        .into_iter()
        .find(|case| {
            case["name"] == "a sandbox that failed during the turn offers a direct request to leave it once only"
        })
        .expect("the shared case");
    let mut input = shared["input"].clone();
    input["commandPlaces"] = json!([]);
    input["placesUnanswered"] = json!(true);
    // A command meant for the sandbox is asked about too, as Ask first asks; neither card remembers anything.
    input["passes"][0]["toolCalls"]
        .as_array_mut()
        .expect("calls")
        .push(json!({"id": "call_1", "name": "run_command", "arguments": {"command": "npm test"}}));
    input["tools"][0]["outputs"] = json!(["TOOL RESULT (run_command): Exit code 0.\n\nok"]);
    input["approvals"] = json!(["workspace", "workspace"]);
    let result = drive(&input).0["result"].clone();
    let cards: Vec<Value> = result["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .map(|step| {
            json!([
                step["answer"],
                step["approval"]["tool"],
                step["approval"]["allows"]
            ])
        })
        .collect();
    assert_eq!(
        cards,
        [
            json!(["workspace", "request_outside_sandbox", null]),
            json!(["workspace", "run_command", null])
        ]
    );
    assert_eq!(result["grants"], shared["expected"]["result"]["grants"]);
    assert_eq!(result["grants"], json!([]));
    let ran: Vec<Value> = result["toolRuns"]
        .as_array()
        .expect("runs")
        .iter()
        .map(|run| run["name"].clone())
        .collect();
    assert_eq!(
        ran,
        [json!("request_outside_sandbox"), json!("run_command")]
    );
}

/// A child whose window is silent offers its request to leave the sandbox once only as well.
#[test]
fn a_childs_card_with_a_silent_window_offers_the_command_once_only() {
    let mut input = draggy_testkit::cases(AREA, "subagent.json")
        .into_iter()
        .find(|case| {
            case["name"] == "a grant given inside a child stays there and the parent asks again"
        })
        .expect("the child grant case")["input"]
        .clone();
    let commands =
        command_case("a ready sandbox lets a direct request to leave it ask with grants");
    let mut tools: Vec<Value> = commands["tools"].as_array().cloned().unwrap_or_default();
    for tool in &mut tools {
        tool["group"] = json!("shell");
    }
    tools.push(
        input["tools"]
            .as_array()
            .and_then(|tools| tools.iter().find(|tool| tool["name"] == "run_subagent"))
            .cloned()
            .expect("run_subagent"),
    );
    input["tools"] = json!(tools);
    input["environment"] = json!({"hasFolder": true, "canRunCommands": true, "chatFolder": false, "commandSandbox": "vm"});
    input["commandPlaces"] = json!([]);
    input["placesUnanswered"] = json!(true);
    input["subagent"] = json!({"openGroups": ["files", "shell"]});
    input["passes"] = json!([
        {"toolCalls": [{"id": "call_0", "name": "run_subagent", "arguments": {"task": "Install", "tools": "shell", "allow_edits": true}}]},
        {"toolCalls": [{"id": "c_0", "name": "request_outside_sandbox", "arguments": {"command": "npm install", "reason": "needs the network"}}]},
        {"content": ["Installed."]},
        {"content": ["Done."]}
    ]);
    input["approvals"] = json!(["once", "workspace"]);
    let result = drive(&input).0["result"].clone();
    let card = &result["steps"][1]["subagent"]["steps"][0];
    assert_eq!(card["approval"]["tool"], "request_outside_sandbox");
    assert_eq!(card["answer"], "workspace");
    assert!(card["approval"]["allows"].is_null(), "{card}");
    assert_eq!(result["grants"], json!([]));
    assert_eq!(
        result["toolRuns"],
        json!([{"name": "request_outside_sandbox", "args": {"command": "npm install", "reason": "needs the network"}}])
    );
}
