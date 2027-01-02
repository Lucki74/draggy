//! Small translations between the task manager, storage and the window.

use std::collections::BTreeMap;

use draggy_agent::agent_loop::{AgentResult, GenerationMetrics, PlanItem};
use draggy_agent::task_manager::{
    Attachment, ChatSession, Outgoing, QueuedMessage, TurnMetrics, TurnResult,
};
use draggy_storage::{Chat, ChatMetaPatch, Storage, StoredQueueItem};
use serde_json::{Value, json};

use super::protocol::{ChatStateEvent, TaskCommand};

pub(super) fn event_for<'a>(
    events: &'a mut BTreeMap<String, ChatStateEvent>,
    chat_id: &str,
) -> &'a mut ChatStateEvent {
    events
        .entry(chat_id.to_owned())
        .or_insert_with(|| ChatStateEvent {
            chat_id: chat_id.to_owned(),
            revision: 0,
            session: None,
            queue: None,
            steers: None,
        })
}

/// The chat a command acts on, which must be read from storage before it runs. A chat being deleted is not read.
pub(super) fn command_chat(command: &TaskCommand) -> Option<&str> {
    match command {
        TaskCommand::Attach
        | TaskCommand::Resend { .. }
        | TaskCommand::Configure { .. }
        | TaskCommand::StopAll
        | TaskCommand::Forget { .. } => None,
        TaskCommand::Create { session } => Some(&session.id),
        TaskCommand::ChatContext { chat_id, .. }
        | TaskCommand::Send { chat_id, .. }
        | TaskCommand::SendNow { chat_id, .. }
        | TaskCommand::Enqueue { chat_id, .. }
        | TaskCommand::Steer { chat_id, .. }
        | TaskCommand::Unsteer { chat_id, .. }
        | TaskCommand::EditQueued { chat_id, .. }
        | TaskCommand::RemoveQueued { chat_id, .. }
        | TaskCommand::RestoreQueued { chat_id, .. }
        | TaskCommand::MoveQueued { chat_id, .. }
        | TaskCommand::SendQueuedNow { chat_id, .. }
        | TaskCommand::Stop { chat_id }
        | TaskCommand::Regenerate { chat_id, .. }
        | TaskCommand::EditMessage { chat_id, .. }
        | TaskCommand::SwitchVersion { chat_id, .. }
        | TaskCommand::RewindTo { chat_id, .. }
        | TaskCommand::Continue { chat_id }
        | TaskCommand::DismissOutOfContext { chat_id }
        | TaskCommand::ResumeResearch { chat_id, .. }
        | TaskCommand::Compact { chat_id }
        | TaskCommand::Append { chat_id, .. }
        | TaskCommand::FoldStarted { chat_id, .. }
        | TaskCommand::DismissNotice { chat_id, .. } => Some(chat_id),
    }
}

pub(super) fn outgoing(
    content: String,
    attachments: Option<Vec<Attachment>>,
    typed_text: Option<String>,
    agent: Option<Value>,
    title: String,
) -> Outgoing {
    Outgoing {
        content,
        attachments,
        typed_text,
        agent,
        title,
    }
}

pub(super) fn loading_step(
    strings: &BTreeMap<String, String>,
    key: &str,
) -> draggy_agent::resume::SearchStep {
    draggy_agent::resume::SearchStep {
        id: Some(crate::ipc::api_server::new_id()),
        kind: "loading".to_owned(),
        content: Some(strings.get(key).cloned().unwrap_or_else(|| key.to_owned())),
        is_complete: Some(false),
        ..Default::default()
    }
}

/// The fields `patch` names, written onto a chat Rust holds.
pub(super) fn apply_meta(session: &mut ChatSession, patch: &ChatMetaPatch) {
    if let Some(title) = &patch.title {
        session.title.clone_from(title);
    }
    if let Some(workspace_id) = &patch.workspace_id {
        session.workspace_id = Some(workspace_id.clone());
    }
    if let Some(plan) = &patch.plan {
        session.plan.clone_from(plan);
    }
    if let Some(pinned) = patch.pinned {
        session.extra.insert("pinned".to_owned(), json!(pinned));
    }
    let view = patch.view.clone().map(|view| view.map(Value::String));
    for (key, value) in [("view", &view), ("generation", &patch.generation)] {
        match value {
            Some(Some(value)) => {
                session.extra.insert(key.to_owned(), value.clone());
            }
            Some(None) => {
                session.extra.remove(key);
            }
            None => {}
        }
    }
}

/// The chat's plan as the loop reads it.
pub(super) fn plan_of(session: &ChatSession) -> Option<Vec<PlanItem>> {
    serde_json::from_value(session.plan.clone()?).ok()
}

pub(super) fn session_of(chat: &Chat) -> Result<ChatSession, String> {
    serde_json::to_value(chat)
        .and_then(serde_json::from_value)
        .map_err(|error| error.to_string())
}

pub(super) fn chat_of(session: &ChatSession) -> Result<Chat, String> {
    serde_json::to_value(session)
        .and_then(serde_json::from_value)
        .map_err(|error| error.to_string())
}

pub(super) fn stored_item(item: &QueuedMessage) -> StoredQueueItem {
    StoredQueueItem {
        id: item.id.clone(),
        content: item.content.clone(),
        attachments: item
            .attachments
            .as_ref()
            .map(|files| files.iter().map(|file| json!(file)).collect()),
        typed_text: item.typed_text.clone(),
        agent: item.agent.clone(),
    }
}

/// The stored files that still read as files. One that does not costs only itself.
fn readable_files(files: Vec<Value>) -> Vec<Attachment> {
    let read = |file| match serde_json::from_value(file) {
        Ok(file) => Some(file),
        Err(error) => {
            tracing::warn!(target: "agent.chats", %error, "a queued message's file could not be read");
            None
        }
    };
    files.into_iter().filter_map(read).collect()
}

/// The queues an earlier launch kept. A queue that cannot be read is left in storage and starts empty.
pub(super) fn stored_queues(storage: Option<&Storage>) -> BTreeMap<String, Vec<QueuedMessage>> {
    let Some(storage) = storage else {
        return BTreeMap::new();
    };
    match storage.load_queues() {
        Ok(queues) => queues
            .into_iter()
            .map(|(chat_id, items)| {
                let items = items
                    .into_iter()
                    .map(|item| QueuedMessage {
                        id: item.id,
                        content: item.content,
                        attachments: item.attachments.map(readable_files),
                        typed_text: item.typed_text,
                        agent: item.agent,
                    })
                    .collect();
                (chat_id, items)
            })
            .collect(),
        Err(error) => {
            tracing::warn!(target: "agent.chats", %error, "stored queues not read");
            BTreeMap::new()
        }
    }
}

/// `AgentResult` as the task manager writes it back.
pub(super) fn turn_result(result: AgentResult) -> TurnResult {
    TurnResult {
        steps: result.steps,
        text_content: result.text_content,
        exhausted: result.exhausted,
        out_of_context: result.out_of_context,
        ending: result.ending,
        aborted: result.aborted,
        metrics: result.metrics.map(turn_metrics),
        provider_state: result
            .provider_state
            .and_then(|state| serde_json::to_value(state).ok()),
        loops: result.loops as f64,
        tool_calls: result
            .tool_calls
            .into_iter()
            .map(|(tool, count)| (tool, f64::from(count)))
            .collect(),
        tool_results: result.tool_results,
        budget_stop: result.budget_stop,
    }
}

pub(super) fn turn_metrics(metrics: GenerationMetrics) -> TurnMetrics {
    TurnMetrics {
        model: metrics.model,
        prompt_tokens: metrics.prompt_tokens,
        response_tokens: metrics.response_tokens,
        response_ms: metrics.response_ms,
        time_to_first_token_ms: metrics.time_to_first_token_ms,
        load_ms: metrics.load_ms,
        pass_usage: metrics.pass_usage,
    }
}
