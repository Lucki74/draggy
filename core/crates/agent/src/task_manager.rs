//! The bookkeeping behind running turns: which conversations are generating, what each turn sends, how a finished
//! turn is written back, and which approvals are waiting. Port of `src/agent/taskManager.ts`.
//!
//! The loop and the fold run behind the caller: a command leaves turns to run in [`TaskManager::take_effects`], and
//! each is reported back with [`TaskManager::finish_turn`]. Time and ids are parameters, so tests are deterministic.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use draggy_providers::types::TokenUsage;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::agent_loop::ReplyEnding;
use crate::auto_continue::OutOfContextInfo;
use crate::compaction::CompactionState;
use crate::js::utf16_len;
use crate::live_turn::{LiveTurn, LiveTurns};
use crate::permissions::Grant;
use crate::resume::SearchStep;
use crate::turn_history::{model_history, promote_shown};

mod finish;
mod fold;
mod history;
mod line;
mod queue;

use finish::settled_steps;
use line::Line;
pub use line::{ChatContext, ChildRunId, HostView, Outgoing};

/// `AgentTurn` of `app/src/chat/agentPolicy.ts`: a file-defined agent's model, tools and mode, carried as sent.
pub type AgentTurn = Value;

/// A file the user attached to a message.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub content: String,
}

/// An earlier version of a message, kept when it is regenerated or edited.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageVersion {
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_time: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<SearchStep>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Value>,
    #[serde(
        rename = "provider_state",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub provider_state: Option<Value>,
    /// Every other key the version was kept with, such as the conversation that followed it in `tail`.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Whether a fold is still being written or has been written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FoldStatus {
    Running,
    Done,
}

/// The marker a reply shows while a fold runs under it, and after it has finished.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FoldMarker {
    pub status: FoldStatus,
    pub tokens: i64,
    pub at: f64,
}

/// One message of a conversation.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<Attachment>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versions: Option<Vec<MessageVersion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_version_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<SearchStep>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_time: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Value>,
    #[serde(
        rename = "provider_state",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub provider_state: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fold: Option<FoldMarker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<bool>,
    /// Why the reply failed, shown beside it and never sent to the model as its own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<bool>,
    /// The context window ran out before the reply was done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<bool>,
    /// Why the reply is short of an answer, as `ReplyEnding` names it. Absent on a cut reply from an older version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<String>,
    /// The app closed while the reply was being written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_results: Option<Vec<String>>,
    /// What the SessionStart hooks said before this reply, sent again with every later turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_context: Option<String>,
    /// The line as typed, when `content` is a command's expanded prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed_text: Option<String>,
    /// Every other key the message was sent with, kept so a saved message is not trimmed.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One conversation: its messages, whether it is generating, and where it was last folded.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSession {
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// None for a session saved without a workspace, which the window then reads as the open one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default)]
    pub updated_at: f64,
    #[serde(default)]
    pub is_generating: bool,
    #[serde(default)]
    pub is_out_of_context: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<CompactionState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Value>,
    /// The window a cut reply ran out in. Kept while the app runs, never saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_of_context_info: Option<OutOfContextInfo>,
    /// Every other key the session was sent with.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The speed and size a finished pass reports, as the agent loop measured them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnMetrics {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub prompt_tokens: f64,
    #[serde(default)]
    pub response_tokens: f64,
    #[serde(default)]
    pub response_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_to_first_token_ms: Option<f64>,
    #[serde(default)]
    pub load_ms: f64,
    /// The token split of each request the turn made, for the host to price.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pass_usage: Vec<TokenUsage>,
}

/// What a turn produced, as the agent loop reports it when it stops.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TurnResult {
    pub steps: Vec<SearchStep>,
    pub text_content: String,
    pub exhausted: bool,
    pub out_of_context: bool,
    /// How the reply ended short of an answer, when it did.
    pub ending: Option<ReplyEnding>,
    pub aborted: bool,
    pub metrics: Option<TurnMetrics>,
    pub provider_state: Option<Value>,
    pub loops: f64,
    pub tool_calls: BTreeMap<String, f64>,
    /// The tool output the turn gathered, kept on the reply so a continuation can read it.
    pub tool_results: Vec<String>,
    /// Why the budget stopped the turn after a pass, which fails the reply once its words are written.
    pub budget_stop: Option<String>,
}

/// One finished turn as the statistics page keeps it. Kept on this machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricRow {
    pub recorded_at: f64,
    pub workspace_id: String,
    pub chat_id: String,
    pub model: String,
    pub prompt_tokens: f64,
    pub response_tokens: f64,
    pub response_ms: f64,
    pub first_token_ms: Option<f64>,
    pub load_ms: f64,
    pub task_ms: f64,
    pub loops: f64,
    pub tools: BTreeMap<String, f64>,
    /// The token split of each request, so the host can price the turn and record the cost columns.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pass_usage: Vec<TokenUsage>,
    /// The user stopped the turn: it counts toward spend and the budget, never toward speed.
    #[serde(default)]
    pub aborted: bool,
}

/// How a turn was started, which decides how it lays out its reply and what it may skip.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TurnOptions {
    /// Replace the last reply, keeping the old one as a version.
    pub is_retry: bool,
    /// Carry on where a reply that ran out of room stopped.
    pub is_continuation: bool,
    /// Let a running fold finish first. Only for turns that add to the conversation.
    pub wait_for_fold: bool,
    /// The file-defined agent this send runs as. Its model replaces the chat's for this turn.
    pub agent: Option<AgentTurn>,
    /// An interrupted research run the turn carries on.
    pub resume_research_run_id: Option<String>,
    /// The user chose to continue past the budget, which holds for this one send.
    pub over_budget: bool,
    /// The cut this continuation carries on, so the window loads one size up first.
    pub grow_from: Option<OutOfContextInfo>,
}

/// Where a continuation picks up: the reply as it stands, steps included.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Seed {
    pub content: String,
    pub text_content: String,
    pub steps: Vec<SearchStep>,
    /// The tool output the cut-off reply had gathered, sent back whole rather than as a summary.
    pub tool_results: Vec<String>,
}

/// A fold a turn must wait for before it sends. `started` says whether anything is being folded yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoldWait {
    pub started: bool,
}

/// A flag that is set when a turn or fold is stopped. Shared between the manager and whoever runs the turn.
/// A child signal also reads as stopped once any signal above it is, so stopping a parent turn stops its subagents.
#[derive(Debug, Clone, Default)]
pub struct CancelSignal(Arc<CancelNode>);

#[derive(Debug, Default)]
struct CancelNode {
    aborted: AtomicBool,
    parent: Option<Arc<CancelNode>>,
}

impl CancelSignal {
    pub fn new() -> Self {
        Self::default()
    }

    /// A signal that stops with this one, but whose own stop leaves this one and its other children running.
    pub fn child(&self) -> Self {
        Self(Arc::new(CancelNode {
            aborted: AtomicBool::new(false),
            parent: Some(self.0.clone()),
        }))
    }

    pub fn abort(&self) {
        self.0.aborted.store(true, Ordering::SeqCst);
    }

    /// Whether both are the same signal rather than two alike.
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn is_aborted(&self) -> bool {
        let mut node = Some(&self.0);
        while let Some(current) = node {
            if current.aborted.load(Ordering::SeqCst) {
                return true;
            }
            node = current.parent.as_ref();
        }
        false
    }
}

/// A turn the manager started. The caller runs the agent loop with it and reports back with [`TaskManager::finish_turn`].
#[derive(Debug, Clone)]
pub struct Turn {
    pub chat_id: String,
    /// Distinguishes this turn from a later one on the same chat, which replaces it.
    pub generation: u64,
    pub model: String,
    /// The messages the turn is sent with, as the model is shown them.
    pub context: Vec<Message>,
    pub seed: Option<Seed>,
    pub started_at: f64,
    pub options: TurnOptions,
    pub signal: CancelSignal,
    pub fold_wait: Option<FoldWait>,
    /// The reply this turn writes into. None only when a retry or continuation found no reply to carry on.
    pub message_id: Option<String>,
}

/// How a turn ended, as the agent loop reports it.
#[derive(Debug, Clone, PartialEq)]
pub enum TurnOutcome {
    Finished(Box<TurnResult>),
    /// A failure with the message the user sees. An empty message reads as the generic failure.
    Failed(String),
    /// The budget refused the send before the model was asked, with the words the person reads.
    OverBudget(String),
    /// The turn was stopped, which writes nothing.
    Aborted,
}

/// What a running turn's events change in its reply. A turn that is no longer the chat's newest writes nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum TurnPatch {
    Reply {
        content: String,
        text_content: String,
        steps: Vec<SearchStep>,
    },
    Steps(Vec<SearchStep>),
    Metrics(Value),
    OutOfContext {
        value: bool,
        info: Option<OutOfContextInfo>,
    },
    StartContext(String),
    Plan(Value),
    /// A quiet line in the chat, such as a hook that failed, written as a user message the person sees.
    Notice {
        id: String,
        notice: String,
        content: String,
    },
}

/// A turn that is over, as the window hears it: a turn that was not stopped tells it the chat finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub chat_id: String,
    pub aborted: bool,
    pub failed: bool,
    /// The context cut the reply, which goes straight on in a bigger window, so the chat is not done.
    pub continuing: bool,
}

/// A fold the manager asks for. The caller runs the summary and writes it back through the fold methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldRequest {
    pub chat_id: String,
    /// Asked for now, as `/compact` does, rather than in the idle gap after a turn.
    pub manual: bool,
}

/// What the manager's commands left for its owner to carry out. Each list keeps the order its entries happened in;
/// the order between lists is not kept, so the owner must not read one list's entries as before another's.
#[derive(Debug, Default)]
pub struct Effects {
    /// Turns to run. A stop can let the engine line move, so one command can start several.
    pub turns: Vec<Turn>,
    /// Calls that were waiting on the user, refused because their chat stopped.
    pub refused: Vec<ApprovalDelivery>,
    pub ended: Vec<Ended>,
    pub folds: Vec<FoldRequest>,
    /// Finished turns worth recording for the statistics page.
    pub metrics: Vec<MetricRow>,
}

/// A message waiting for the chat's running turn to end.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessage {
    pub id: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<Attachment>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentTurn>,
}

/// An approval answer delivered to the turn that was waiting for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalDelivery {
    pub approval_id: String,
    pub chat_id: String,
    pub answer: String,
}

/// Whether a fold may start for a chat, or what it says instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactGate {
    /// A fold is already running; the caller waits for it.
    InFlight,
    /// There is no model or no conversation to fold.
    Nothing,
    /// The conversation is generating, so folding would rewrite what is being sent.
    Busy,
    /// Folding may start.
    Proceed,
}

#[derive(Debug)]
struct Run {
    chat_id: String,
    generation: u64,
    signal: CancelSignal,
    /// The models the turn uses right now: its own, then any child's on another model.
    models: Vec<String>,
    message_id: Option<String>,
}

#[derive(Debug)]
struct FoldRun {
    started: bool,
    signal: CancelSignal,
}

#[derive(Debug)]
struct Waiting {
    approval_id: String,
    chat_id: String,
}

/// The state of every conversation's turns, folds, approvals, queues and the engine line. One per app.
#[derive(Debug, Default)]
pub struct TaskManager {
    view: HostView,
    sessions: BTreeMap<String, ChatSession>,
    /// Running turns in the order they started. Replacing a chat's turn keeps its place, as a map does.
    runs: Vec<Run>,
    /// The newest turn per chat, kept after a stop so its last words still land. An older turn writes nothing.
    latest: BTreeMap<String, u64>,
    folds: BTreeMap<String, FoldRun>,
    waiting: Vec<Waiting>,
    granted: Vec<Grant>,
    live: LiveTurns,
    generation: u64,
    queues: BTreeMap<String, Vec<QueuedMessage>>,
    /// Notes the user added while a turn runs, read by the loop between passes.
    steers: BTreeMap<String, Vec<String>>,
    line: Line,
    effects: Effects,
}

impl TaskManager {
    /// A manager for a window whose open workspace is `workspace_id`, with no model chosen yet.
    pub fn new(workspace_id: &str) -> Self {
        Self {
            view: HostView {
                workspace_id: workspace_id.to_string(),
                ..HostView::default()
            },
            ..Self::default()
        }
    }

    pub fn add_session(&mut self, session: ChatSession) {
        self.sessions.insert(session.id.clone(), session);
    }

    /// Lets go of a chat that was deleted, so nothing writes it back.
    pub fn drop_session(&mut self, chat_id: &str) {
        self.sessions.remove(chat_id);
    }

    /// Puts what the window priced a finished reply at beside its other figures.
    /// Puts a priced turn's figures on its reply, its cost included, as the window writes them on "web".
    pub fn set_reply_metrics(&mut self, chat_id: &str, message_id: &str, metrics: Value) {
        if let Some(message) = self
            .sessions
            .get_mut(chat_id)
            .and_then(|session| reply_of(session, Some(message_id)))
        {
            message.metrics = Some(metrics);
        }
    }

    pub fn session(&self, chat_id: &str) -> Option<&ChatSession> {
        self.sessions.get(chat_id)
    }

    /// For the fields the person sets, which the window changes beside the manager.
    pub fn session_mut(&mut self, chat_id: &str) -> Option<&mut ChatSession> {
        self.sessions.get_mut(chat_id)
    }

    /// Whether a chat waits in the engine line.
    pub fn engine_line_waits(&self) -> bool {
        self.line.has_waiting()
    }

    pub fn sessions(&self) -> &BTreeMap<String, ChatSession> {
        &self.sessions
    }

    /// The conversations that are generating, in the order they started.
    pub fn running(&self) -> Vec<String> {
        self.runs.iter().map(|run| run.chat_id.clone()).collect()
    }

    pub fn is_running(&self, chat_id: &str) -> bool {
        self.runs.iter().any(|run| run.chat_id == chat_id)
    }

    pub fn live_turn(&self, chat_id: &str) -> Option<&LiveTurn> {
        self.live.get(chat_id)
    }

    /// What the commands since the last call left to carry out.
    pub fn take_effects(&mut self) -> Effects {
        std::mem::take(&mut self.effects)
    }

    /// The permissions kept for the workspace beyond the turns that asked for them.
    pub fn granted(&self) -> &[Grant] {
        &self.granted
    }

    pub fn grant(&mut self, grant: Grant) {
        self.granted.push(grant);
    }

    /// A call is waiting on the user. Asking again under the same id replaces the earlier wait.
    pub fn request_approval(&mut self, chat_id: &str, approval_id: &str) {
        match self
            .waiting
            .iter_mut()
            .find(|waiting| waiting.approval_id == approval_id)
        {
            Some(waiting) => waiting.chat_id = chat_id.to_string(),
            None => self.waiting.push(Waiting {
                approval_id: approval_id.to_string(),
                chat_id: chat_id.to_string(),
            }),
        }
    }

    /// The user's answer to a waiting call. None when nothing was waiting under that id.
    pub fn answer_approval(&mut self, approval_id: &str, answer: &str) -> Option<ApprovalDelivery> {
        let position = self
            .waiting
            .iter()
            .position(|waiting| waiting.approval_id == approval_id)?;
        let waiting = self.waiting.remove(position);
        Some(ApprovalDelivery {
            approval_id: waiting.approval_id,
            chat_id: waiting.chat_id,
            answer: answer.to_string(),
        })
    }

    /// A message written outside any turn, as Talk mode keeps a spoken one. The first one starts the chat.
    pub fn append_message(&mut self, chat_id: &str, message: Message, title: &str, now: f64) {
        match self.sessions.get_mut(chat_id) {
            Some(session) => {
                session.messages.push(message);
                session.updated_at = now;
            }
            None => self.add_session(ChatSession {
                id: chat_id.to_string(),
                workspace_id: Some(self.view.workspace_id.clone()),
                title: title.to_string(),
                messages: vec![message],
                updated_at: now,
                ..ChatSession::default()
            }),
        }
    }

    /// Starts a turn over `context`, which ends with the user's message or the reply it carries on. Without a model
    /// nothing starts. The chat's running turn stops, and so does a fold the turn does not wait for.
    fn start_turn(
        &mut self,
        chat_id: &str,
        context: Vec<Message>,
        mut options: TurnOptions,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        let Some(model) = self.turn_model(chat_id, options.agent.as_ref()) else {
            // Whoever set the chat's context, such as a routine, hears that its turn failed.
            if self.chat_context(chat_id).is_some() && !self.is_running(chat_id) {
                self.end_turn(chat_id, false, true, false);
            }
            return;
        };

        if let Some(run) = self.runs.iter().find(|run| run.chat_id == chat_id) {
            run.signal.abort();
        }

        let pending_fold = self
            .folds
            .get(chat_id)
            .map(|fold| (fold.started, fold.signal.clone()));
        if let Some((_, signal)) = &pending_fold
            && !options.wait_for_fold
        {
            signal.abort();
        }

        // Retry on a reply the budget stopped is the user's "continue anyway", and holds for this one send.
        options.over_budget = self.line.over_budget_ok.remove(chat_id);

        let (message_id, laid) = self.scaffold(chat_id, context, &options, ids);

        self.generation += 1;
        let generation = self.generation;
        let signal = CancelSignal::new();
        let run = Run {
            chat_id: chat_id.to_string(),
            generation,
            signal: signal.clone(),
            models: vec![model.clone()],
            message_id: message_id.clone(),
        };
        match self.runs.iter_mut().find(|run| run.chat_id == chat_id) {
            Some(existing) => *existing = run,
            None => self.runs.push(run),
        }
        self.latest.insert(chat_id.to_string(), generation);

        let seed = if options.is_continuation {
            seed_for(&laid)
        } else {
            None
        };
        let sent = if options.is_continuation {
            &laid[..]
        } else {
            &laid[..laid.len().saturating_sub(1)]
        };
        let fold_wait = match pending_fold {
            Some((started, _)) if options.wait_for_fold => Some(FoldWait { started }),
            _ => None,
        };

        let turn = Turn {
            chat_id: chat_id.to_string(),
            generation,
            model,
            context: model_history(sent),
            seed,
            started_at: now,
            options,
            signal,
            fold_wait,
            message_id,
        };
        self.effects.turns.push(turn);
    }

    /// Lays out the reply a turn writes into and marks the chat as generating. A retry's or continuation's messages
    /// already end with its reply, which no longer reads as failed, stopped or cut.
    fn scaffold(
        &mut self,
        chat_id: &str,
        context: Vec<Message>,
        options: &TurnOptions,
        ids: &mut dyn FnMut() -> String,
    ) -> (Option<String>, Vec<Message>) {
        let mut messages = context;
        let message_id = if options.is_continuation || options.is_retry {
            match messages.last_mut() {
                Some(last) if last.role == "assistant" => {
                    if options.is_continuation {
                        *last = promote_shown(last);
                    }
                    last.failed = None;
                    last.error = None;
                    last.error_kind = None;
                    last.stopped = None;
                    last.cut = None;
                    last.ending = None;
                    last.interrupted = None;
                    Some(last.id.clone())
                }
                other => {
                    let role = other
                        .map_or("missing", |message| message.role.as_str())
                        .to_string();
                    tracing::warn!(target: "agent.task", role = %role, "turn target not an assistant message");
                    None
                }
            }
        } else {
            let id = ids();
            messages.push(Message {
                id: id.clone(),
                role: "assistant".to_string(),
                steps: Some(Vec::new()),
                ..Message::default()
            });
            Some(id)
        };

        if let Some(session) = self.sessions.get_mut(chat_id) {
            session.messages = messages.clone();
            session.is_generating = true;
        }
        (message_id, messages)
    }

    /// Whether `turn` is the chat's newest, the only one whose writes land.
    pub fn is_latest(&self, turn: &Turn) -> bool {
        self.latest.get(&turn.chat_id) == Some(&turn.generation)
    }

    /// Writes what a running turn's events say into its own reply. Dropped once a newer turn has started.
    pub fn patch_turn(&mut self, turn: &Turn, patch: TurnPatch, now: f64) {
        if !self.is_latest(turn) {
            return;
        }
        let Some(session) = self.sessions.get_mut(&turn.chat_id) else {
            return;
        };
        match patch {
            TurnPatch::OutOfContext { value, info } => {
                session.is_out_of_context = value;
                session.out_of_context_info = info;
            }
            TurnPatch::Plan(items) => session.plan = Some(items),
            TurnPatch::Notice {
                id,
                notice,
                content,
            } => {
                let mut extra = Map::new();
                extra.insert("notice".to_owned(), Value::String(notice));
                session.messages.push(Message {
                    id,
                    role: "user".to_owned(),
                    content,
                    extra,
                    ..Message::default()
                });
            }
            TurnPatch::Reply {
                content,
                text_content,
                steps,
            } => {
                session.updated_at = now;
                if let Some(message) = reply_of(session, turn.message_id.as_deref()) {
                    message.content = content;
                    message.text_content = Some(text_content);
                    message.steps = Some(steps);
                }
            }
            TurnPatch::StartContext(context) => {
                if let Some(message) = reply_of(session, turn.message_id.as_deref()) {
                    message.start_context = Some(context);
                }
            }
            TurnPatch::Steps(steps) => {
                if let Some(message) = reply_of(session, turn.message_id.as_deref()) {
                    message.steps = Some(steps);
                }
            }
            TurnPatch::Metrics(metrics) => {
                if let Some(message) = reply_of(session, turn.message_id.as_deref()) {
                    message.metrics = Some(metrics);
                }
            }
        }
    }

    /// Stops a chat: refuses the calls waiting on the user, queues its unread notes, cancels a message waiting in the engine
    /// line and stops its turn and fold. What the turn wrote stays, marked stopped, so it can be carried on.
    pub fn stop(&mut self, chat_id: &str, now: f64, ids: &mut dyn FnMut() -> String) {
        let refused = self.refuse_waiting(chat_id);
        self.effects.refused.extend(refused);
        self.queue_unread_steers(chat_id, ids);
        let was_parked = self.cancel_parked(chat_id);

        let run = self
            .runs
            .iter()
            .position(|run| run.chat_id == chat_id)
            .map(|position| self.runs.remove(position));
        if run.is_some() || was_parked {
            self.end_turn(chat_id, true, false, false);
        }
        if let Some(run) = run {
            run.signal.abort();
            self.live.set(chat_id, None);
            if !self.engine_busy() {
                self.dispatch_waiting(now, ids);
            }
            if let Some(reply) = run.message_id.as_deref().and_then(|id| {
                self.sessions
                    .get_mut(chat_id)?
                    .messages
                    .iter_mut()
                    .find(|message| message.id == id)
            }) {
                reply.stopped = Some(true);
                if let Some(steps) = settled_steps(reply.steps.take()) {
                    reply.steps = Some(steps);
                }
            }
        }

        if let Some(fold) = self.folds.remove(chat_id) {
            fold.signal.abort();
        }
        self.line.release_held(chat_id);
        if let Some(session) = self.sessions.get_mut(chat_id) {
            session.is_generating = false;
        }
    }

    /// Stops the chat and drops what it had queued, for a chat that is being deleted.
    pub fn forget(&mut self, chat_id: &str, now: f64, ids: &mut dyn FnMut() -> String) {
        self.stop(chat_id, now, ids);
        self.line.leave_line(chat_id);
        self.set_queue(chat_id, Vec::new());
    }

    /// Stops every turn and fold, and refuses the calls waiting in the chats that were running. The sessions keep
    /// their generating flag, as the reference does.
    pub fn stop_all(&mut self) {
        // TS quirk: sessions keep isGenerating after a stop-all, since no finish follows it.
        let chats: Vec<String> = self.runs.iter().map(|run| run.chat_id.clone()).collect();
        for chat_id in &chats {
            let refused = self.refuse_waiting(chat_id);
            self.effects.refused.extend(refused);
        }
        for run in &self.runs {
            run.signal.abort();
        }
        for chat_id in &chats {
            self.live.set(chat_id, None);
        }
        self.runs.clear();

        for fold in self.folds.values() {
            fold.signal.abort();
        }
        self.folds.clear();
    }

    /// Refuses, in order, the calls a chat is waiting on.
    fn refuse_waiting(&mut self, chat_id: &str) -> Vec<ApprovalDelivery> {
        let mut delivered = Vec::new();
        let mut kept = Vec::with_capacity(self.waiting.len());
        for waiting in self.waiting.drain(..) {
            if waiting.chat_id == chat_id {
                delivered.push(ApprovalDelivery {
                    approval_id: waiting.approval_id,
                    chat_id: waiting.chat_id,
                    answer: "no".to_string(),
                });
            } else {
                kept.push(waiting);
            }
        }
        self.waiting = kept;
        delivered
    }
}

/// The reply a turn writes into: its own by id, or the last message when it found none to carry on.
fn reply_of<'a>(session: &'a mut ChatSession, message_id: Option<&str>) -> Option<&'a mut Message> {
    match message_id {
        Some(id) => session.messages.iter_mut().find(|message| message.id == id),
        None => session.messages.last_mut(),
    }
}

/// What a measurement was taken for, so a turn sending exactly those messages can start from it.
pub fn measured_for(model: &str, messages: &[Message]) -> String {
    let last = messages.last();
    let files = last
        .and_then(|message| message.attachments.as_ref())
        .into_iter()
        .flatten()
        .map(|file| format!("{}:{}", file.name, utf16_len(&file.content)));

    let mut parts = vec![
        model.to_string(),
        messages.len().to_string(),
        last.map_or_else(String::new, |message| message.role.clone()),
        last.map_or_else(String::new, |message| message.content.clone()),
    ];
    parts.extend(files);
    parts.join("\n")
}

/// The seed a continuation picks up from: the reply's current version, or the reply itself.
pub fn seed_for(context: &[Message]) -> Option<Seed> {
    let last = context.last()?;
    if last.role != "assistant" {
        return None;
    }

    let (content, text, steps) = match (&last.versions, last.current_version_index) {
        (Some(versions), Some(index)) if index < versions.len() => {
            let version = &versions[index];
            (
                version.content.clone(),
                version.text_content.clone(),
                version.steps.clone(),
            )
        }
        _ => (
            last.content.clone(),
            last.text_content.clone(),
            last.steps.clone(),
        ),
    };

    Some(Seed {
        content,
        text_content: text.unwrap_or_default(),
        steps: steps.unwrap_or_default(),
        tool_results: last.tool_results.clone().unwrap_or_default(),
    })
}

/// The id of the last assistant reply, which is where a fold's marker sits.
pub fn last_reply_id(messages: &[Message]) -> Option<&str> {
    messages
        .iter()
        .rev()
        .find(|message| message.role == "assistant")
        .map(|message| message.id.as_str())
}

/// Sets, or removes, the fold marker of the message with `message_id`.
pub fn mark_fold(messages: &mut [Message], message_id: &str, fold: Option<FoldMarker>) {
    for message in messages
        .iter_mut()
        .filter(|message| message.id == message_id)
    {
        message.fold = fold;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PermissionMode;

    #[test]
    fn a_parent_stop_reaches_every_child_and_a_child_stop_stays_put() {
        let parent = CancelSignal::new();
        let child = parent.child();
        let sibling = parent.child();
        let grandchild = child.child();
        child.abort();
        assert!(child.is_aborted() && grandchild.is_aborted());
        assert!(!parent.is_aborted() && !sibling.is_aborted());
        parent.abort();
        assert!(sibling.is_aborted());
        assert!(parent.child().is_aborted());
    }

    fn counter() -> impl FnMut() -> String {
        let mut next = 0;
        move || {
            next += 1;
            format!("id-{next}")
        }
    }

    fn manager_on(model: Option<&str>) -> TaskManager {
        let mut manager = TaskManager::new("default");
        let view = HostView {
            model: model.map(str::to_string),
            ..HostView::default()
        };
        manager.configure(view, 0.0, &mut counter());
        manager
    }

    fn say(
        manager: &mut TaskManager,
        chat: &str,
        text: &str,
        ids: &mut dyn FnMut() -> String,
    ) -> Option<Turn> {
        let send = Outgoing {
            content: text.to_string(),
            title: "t".to_string(),
            ..Outgoing::default()
        };
        manager.send(chat, send, 1.0, ids);
        manager.take_effects().turns.pop()
    }

    #[test]
    fn a_turn_hears_the_mode_of_its_own_project_and_a_routine_keeps_its_own() {
        let mut manager = manager_on(Some("m"));
        let mut ids = counter();
        let show = |manager: &mut TaskManager, project: &str, mode| {
            let view = HostView {
                workspace_id: project.to_string(),
                permission_mode: mode,
                ..manager.view().clone()
            };
            manager.configure(view, 0.0, &mut counter());
        };
        show(&mut manager, "default", PermissionMode::Auto);
        say(&mut manager, "a", "one", &mut ids);
        show(&mut manager, "other", PermissionMode::Plan);
        assert_eq!(manager.project_mode("a"), Some(PermissionMode::Auto));
        show(&mut manager, "default", PermissionMode::Ask);
        assert_eq!(manager.project_mode("a"), Some(PermissionMode::Ask));

        let own = ChatContext {
            permission_mode: Some(PermissionMode::Auto),
            ..ChatContext::default()
        };
        manager.set_chat_context("a", Some(own));
        assert_eq!(manager.project_mode("a"), None);
    }

    #[test]
    fn configure_updates_off_screen_project_modes_and_respects_fixed_context() {
        let mut manager = manager_on(Some("m"));
        let mut ids = counter();
        let view = HostView {
            workspace_id: "p1".to_string(),
            permission_mode: PermissionMode::Auto,
            project_modes: [("p1".to_string(), PermissionMode::Auto)].into(),
            ..manager.view().clone()
        };
        manager.configure(view, 0.0, &mut counter());
        say(&mut manager, "desk", "one", &mut ids);
        manager.set_chat_context(
            "phone",
            Some(ChatContext {
                workspace_id: Some("p1".to_string()),
                permission_mode: Some(PermissionMode::Auto),
                follows_project_mode: true,
                ..ChatContext::default()
            }),
        );
        say(&mut manager, "phone", "two", &mut ids);
        manager.set_chat_context(
            "routine",
            Some(ChatContext {
                workspace_id: Some("p1".to_string()),
                permission_mode: Some(PermissionMode::Auto),
                ..ChatContext::default()
            }),
        );
        say(&mut manager, "routine", "three", &mut ids);

        let tightened = HostView {
            workspace_id: "p2".to_string(),
            permission_mode: PermissionMode::Plan,
            project_modes: [("p1".to_string(), PermissionMode::Ask)].into(),
            ..manager.view().clone()
        };
        manager.configure(tightened, 0.0, &mut counter());

        assert_eq!(manager.project_mode("desk"), Some(PermissionMode::Ask));
        assert_eq!(manager.project_mode("phone"), Some(PermissionMode::Ask));
        assert_eq!(manager.project_mode("routine"), None);
    }

    #[test]
    fn a_turn_without_a_model_starts_nothing() {
        let mut manager = manager_on(None);
        let mut ids = counter();
        assert!(say(&mut manager, "chat-1", "hello", &mut ids).is_none());
        assert!(manager.session("chat-1").is_some());
        assert!(manager.running().is_empty());
    }

    #[test]
    fn a_replacing_turn_keeps_its_place_in_the_running_list() {
        let mut manager = manager_on(Some("m"));
        let mut ids = counter();
        say(&mut manager, "a", "one", &mut ids);
        say(&mut manager, "b", "two", &mut ids);
        say(&mut manager, "a", "again", &mut ids);
        assert_eq!(manager.running(), vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn a_superseded_turn_does_not_end_the_chat_generation() {
        let mut manager = manager_on(Some("m"));
        let mut ids = counter();
        let first = say(&mut manager, "a", "one", &mut ids).expect("turn");
        let second = say(&mut manager, "a", "two", &mut ids).expect("turn");
        assert!(first.signal.is_aborted());

        manager.finish_turn(&first, TurnOutcome::Aborted, &|_, _| None, 2.0, &mut ids);
        assert!(manager.take_effects().ended.is_empty());
        assert!(manager.is_running("a"));

        manager.finish_turn(&second, TurnOutcome::Aborted, &|_, _| None, 2.0, &mut ids);
        assert!(!manager.is_running("a"));
    }

    #[test]
    fn a_stopped_chat_refuses_its_waiting_calls_and_keeps_others() {
        let mut manager = manager_on(Some("m"));
        let mut ids = counter();
        say(&mut manager, "a", "one", &mut ids);
        say(&mut manager, "b", "two", &mut ids);
        manager.request_approval("a", "x");
        manager.request_approval("b", "y");

        manager.stop("a", 1.0, &mut ids);
        let refused = manager.take_effects().refused;
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].answer, "no");
        assert!(manager.answer_approval("y", "once").is_some());
    }

    #[test]
    fn a_compaction_gate_says_busy_while_generating() {
        let mut manager = manager_on(Some("m"));
        let mut ids = counter();
        say(&mut manager, "a", "one", &mut ids);
        assert_eq!(manager.compact_gate("a"), CompactGate::Busy);
        assert_eq!(manager.compact_gate("missing"), CompactGate::Nothing);
    }

    #[test]
    fn a_measurement_names_the_model_count_and_last_message() {
        let messages = vec![Message {
            id: "m".to_string(),
            role: "user".to_string(),
            content: "hi".to_string(),
            attachments: Some(vec![Attachment {
                name: "a.txt".to_string(),
                kind: "text/plain".to_string(),
                content: "xyz".to_string(),
            }]),
            ..Message::default()
        }];
        assert_eq!(measured_for("q", &messages), "q\n1\nuser\nhi\na.txt:3");
    }
}
