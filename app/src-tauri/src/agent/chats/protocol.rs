//! What the window and Rust say to each other about core-runtime chats, and the ports a later change moves to Rust.

use std::collections::BTreeMap;
use std::sync::Arc;

use draggy_agent::agent_loop::{PlanItem, TurnRequest};
use draggy_agent::auto_continue::OutOfContextInfo;
use draggy_agent::compaction::CompactionState;
use draggy_agent::task_manager::{
    Attachment, CancelSignal, ChatContext, ChatSession, HostView, Message, QueuedMessage, Seed,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::super::BuildParts;
use super::super::events::AgentEvent;
use super::super::host::Steering;
use super::super::spend::{Prices, TurnSpend};
use super::WindowError;

/// What the window hears: whole chats and queues on `chats:state`, turn bookkeeping on `agent:tasks`, and the live
/// events of each turn on `agent:event`.
pub trait Outbox: Send + Sync {
    fn chat_state(&self, event: &ChatStateEvent);
    fn tasks(&self, event: &TasksEvent);
    fn agent(&self, event: &AgentEvent);
}

/// Where the parts of a turn that still live in the window come from. A later change builds them in Rust.
pub trait TurnWindow: Send + Sync {
    /// The turn's setup: the model's probe, the environment, the permission, memory, skills and strings.
    fn setup(&self, request: &SetupRequest, cancel: &CancelSignal) -> Result<Value, WindowError>;
    /// The window a reply cut at `cut` would grow to, or None when it cannot grow.
    fn next_window(&self, model: &str, cut: &OutOfContextInfo) -> Option<i64>;
    /// Folds the chat's older conversation into notes. None when there was nothing to fold.
    fn fold(
        &self,
        request: &FoldAsk,
        cancel: &CancelSignal,
    ) -> Result<Option<FoldDone>, WindowError>;
    /// A window mounted, so what an earlier one was asked will not be answered.
    fn attached(&self) {}
}

/// Builds a turn's request and parts from the window's setup and what Rust holds of the chat.
pub trait Launch: Send + Sync {
    fn prepare(&self, setup: Value, start: TurnStart) -> Result<(TurnRequest, BuildParts), String>;
    /// Where turns read prices and providers.
    fn prices(&self) -> Arc<dyn Prices>;
}

/// What a turn starts from on the Rust side.
pub struct TurnStart {
    pub run_id: String,
    pub chat_id: String,
    pub messages: Vec<Message>,
    pub is_continuation: bool,
    pub seed: Option<Seed>,
    pub compaction: Option<CompactionState>,
    pub plan: Option<Vec<PlanItem>>,
    pub steering: Steering,
    /// The research run the person asked to carry on, from the Resume banner.
    pub resume_research_run_id: Option<String>,
    /// The turn's budget and prices, which its hosts check and price through.
    pub spend: Arc<TurnSpend>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupRequest {
    pub chat_id: String,
    pub model: String,
    pub is_retry: bool,
    pub is_continuation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_research_run_id: Option<String>,
    /// The chat has its own context in Rust (a compare column or a routine), so a window that holds none
    /// for it must refuse the setup rather than run it with what is on screen.
    pub has_context: bool,
    /// The cut a continuation grows from, so the window loads the next size before it builds the setup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grow_from: Option<OutOfContextInfo>,
    /// What a measurement of exactly these messages was keyed by, so the window can hand it on.
    pub measured_key: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoldAsk {
    pub chat_id: String,
    pub manual: bool,
}

/// A fold the window finished: the notes and how many tokens they replaced.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoldDone {
    pub compaction: CompactionState,
    pub tokens: i64,
}

/// A chat whose state Rust changed: the whole chat, its queue, its unread notes, or any of them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStateEvent {
    pub chat_id: String,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<ChatSession>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<Vec<QueuedMessage>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steers: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TasksEvent {
    Running {
        chats: Vec<String>,
    },
    /// A turn is over. `idle` when nothing runs or waits for the engine any more.
    Ended {
        chat_id: String,
        aborted: bool,
        failed: bool,
        continuing: bool,
        idle: bool,
    },
    SaveFailed {
        chat_id: String,
        reason: String,
    },
    /// A fold is over, whether the person asked for it or it ran after a turn.
    Folded {
        chat_id: String,
        outcome: CompactOutcome,
    },
    SetupRequest {
        request_id: String,
        #[serde(flatten)]
        request: SetupRequest,
    },
    WindowRequest {
        request_id: String,
        model: String,
        cut: OutOfContextInfo,
    },
    FoldRequest {
        request_id: String,
        #[serde(flatten)]
        request: FoldAsk,
    },
    /// A request the window no longer needs to answer.
    Cancel {
        request_id: String,
    },
}

/// What a fold the person asked for does at once: nothing to fold, not while the chat runs, or folding until
/// `folded` says how it went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FoldStart {
    Nothing,
    Busy,
    Folding,
}

/// How a fold went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CompactOutcome {
    Done,
    Nothing,
    Busy,
    Failed,
}

/// One call of the window's `TaskManager`, as `agent:task` carries it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TaskCommand {
    /// The window mounted: what runs and waits, and requests an earlier window never answered fail.
    Attach,
    /// The window missed part of a run's reply, so it is sent whole again.
    Resend {
        run_id: String,
    },
    Configure {
        view: HostView,
    },
    ChatContext {
        chat_id: String,
        context: Option<ChatContext>,
    },
    Send {
        chat_id: String,
        content: String,
        attachments: Option<Vec<Attachment>>,
        typed_text: Option<String>,
        agent: Option<Value>,
        #[serde(default)]
        title: String,
    },
    SendNow {
        chat_id: String,
        content: String,
        attachments: Option<Vec<Attachment>>,
        typed_text: Option<String>,
        agent: Option<Value>,
        #[serde(default)]
        title: String,
    },
    Enqueue {
        chat_id: String,
        content: String,
        attachments: Option<Vec<Attachment>>,
        typed_text: Option<String>,
        agent: Option<Value>,
        #[serde(default)]
        title: String,
    },
    Steer {
        chat_id: String,
        content: String,
        #[serde(default)]
        title: String,
    },
    /// Takes back a note by its words, which stay the same while the notes before it are read.
    Unsteer {
        chat_id: String,
        note: String,
    },
    EditQueued {
        chat_id: String,
        id: String,
        content: String,
        typed_text: Option<String>,
        agent: Option<Value>,
    },
    RemoveQueued {
        chat_id: String,
        id: String,
    },
    RestoreQueued {
        chat_id: String,
        items: Vec<QueuedMessage>,
    },
    MoveQueued {
        chat_id: String,
        id: String,
        offset: i64,
    },
    SendQueuedNow {
        chat_id: String,
        id: String,
    },
    Stop {
        chat_id: String,
    },
    Forget {
        chat_id: String,
    },
    StopAll,
    Regenerate {
        chat_id: String,
        index: Option<usize>,
    },
    EditMessage {
        chat_id: String,
        index: usize,
        content: String,
    },
    SwitchVersion {
        chat_id: String,
        index: usize,
        version: usize,
    },
    RewindTo {
        chat_id: String,
        index: usize,
    },
    Continue {
        chat_id: String,
    },
    DismissOutOfContext {
        chat_id: String,
    },
    ResumeResearch {
        chat_id: String,
        run_id: String,
        content: String,
        #[serde(default)]
        title: String,
    },
    Compact {
        chat_id: String,
    },
    /// A chat the window made whole: a new, forked, imported or compare chat.
    Create {
        session: Box<ChatSession>,
    },
    /// A message written outside any turn, as Talk mode keeps a spoken one.
    Append {
        chat_id: String,
        message: Box<Message>,
        #[serde(default)]
        title: String,
    },
    FoldStarted {
        chat_id: String,
        tokens: i64,
    },
    /// A notice card the person is done with, such as an offer to keep a skill.
    DismissNotice {
        chat_id: String,
        message_id: String,
    },
}

/// What runs and waits, for a window that mounts while turns go on.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSnapshot {
    pub running: Vec<String>,
    pub queues: BTreeMap<String, Vec<QueuedMessage>>,
    pub steers: BTreeMap<String, Vec<String>>,
}
