//! What a running turn tells the window: the loop's snapshots, the questions it waits on, and how it ended. Each one
//! goes to the main window alone as an `agent:event`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use draggy_agent::agent_loop::{
    AgentResult, ApprovalRequest, GenerationMetrics, PlanItem, ProviderState, ReplyEnding,
    TurnEvent, TurnObserver,
};
use draggy_agent::auto_continue::OutOfContextInfo;
use draggy_agent::live_turn::LiveTurn;
use draggy_agent::permissions::Grant;
use draggy_agent::resume::SearchStep;
use draggy_research::types::ResearchPlan;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use super::chats::{ReplyText, StepDelta};
use super::prompts::UserQuestion;

/// What a `Sandbox` event asks of the window before it answers with where commands run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxAsk {
    Place,
    Settled,
    SetUp,
}

/// The channel every event goes out on.
pub const EVENT_CHANNEL: &str = "agent:event";

/// One event of one run.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEvent {
    pub run_id: String,
    pub chat_id: String,
    #[serde(flatten)]
    pub body: EventBody,
    /// The chat's write count after this event, for a turn whose chat Rust owns; the window drops older ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// The reply the turn writes into, for the same turns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EventBody {
    /// The reply and the timeline as they stand; a later one replaces an earlier one.
    Patch {
        content: String,
        text_content: String,
        steps: Vec<SearchStep>,
    },
    Steps {
        steps: Vec<SearchStep>,
    },
    /// What a `Patch` or a `Steps` changes in the snapshot the window holds, counted from the last whole one.
    /// Without `text` it stands for a `Steps`.
    Delta {
        seq: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<ReplyText>,
        step_count: usize,
        steps: Vec<StepDelta>,
    },
    /// What the model read back from a call that finished, for the chat's own copy; the window is not sent it.
    ToolResult {
        result: String,
    },
    OutOfContext {
        value: bool,
    },
    /// What the SessionStart hooks said, kept with the reply.
    StartContext {
        context: String,
    },
    Metrics {
        metrics: GenerationMetrics,
    },
    Live {
        live: LiveTurn,
    },
    /// A permission the user wants kept for the workspace.
    Grant {
        tool: String,
        target: Option<String>,
    },
    Plan {
        items: Vec<PlanItem>,
    },
    /// A call that waits for the user's answer.
    Approval {
        id: String,
        tool: String,
        target: Option<String>,
        reason: String,
    },
    Question {
        id: String,
        question: UserQuestion,
    },
    ResearchPlan {
        id: String,
        plan: ResearchPlan,
    },
    /// The window reads where commands run, after waiting for a running setup or starting one, and answers it.
    Sandbox {
        id: String,
        ask: SandboxAsk,
    },
    /// Whether the subagent of step `step_id` still takes a stop or a message, and the messages it has not read yet.
    SubagentState {
        step_id: String,
        active: bool,
        pending: Vec<String>,
    },
    /// A quiet line for the chat, such as a hook that failed. `once_key` names a line the chat shows only once.
    Notice {
        notice: String,
        content: String,
        once_key: Option<String>,
    },
    /// A child run on `model` got its slot, or ended.
    ChildRun {
        model: String,
        active: bool,
    },
    Done {
        result: Box<TurnResult>,
    },
    Failed {
        message: String,
    },
}

/// `AgentResult` as the window reads it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnResult {
    pub content: String,
    pub text_content: String,
    pub steps: Vec<SearchStep>,
    pub metrics: Option<GenerationMetrics>,
    pub out_of_context: bool,
    pub loops: usize,
    pub exhausted: bool,
    pub aborted: bool,
    pub tool_calls: BTreeMap<String, u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ending: Option<ReplyEnding>,
    pub provider_state: Option<ProviderState>,
    pub tool_results: Vec<String>,
    pub out_of_context_info: Option<OutOfContextInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_stop: Option<String>,
}

impl From<AgentResult> for TurnResult {
    fn from(result: AgentResult) -> Self {
        Self {
            content: result.content,
            text_content: result.text_content,
            steps: result.steps,
            metrics: result.metrics,
            out_of_context: result.out_of_context,
            loops: result.loops,
            exhausted: result.exhausted,
            aborted: result.aborted,
            tool_calls: result.tool_calls,
            ending: result.ending,
            provider_state: result.provider_state,
            tool_results: result.tool_results,
            out_of_context_info: result.out_of_context_info,
            budget_stop: result.budget_stop,
        }
    }
}

impl EventBody {
    pub fn approval(request: &ApprovalRequest) -> Self {
        Self::Approval {
            id: request.id.clone(),
            tool: request.tool.clone(),
            target: request
                .destination
                .clone()
                .or_else(|| request.target.clone()),
            reason: request.reason.clone(),
        }
    }

    pub fn grant(grant: &Grant) -> Self {
        Self::Grant {
            tool: grant.tool.clone(),
            target: grant.target.clone(),
        }
    }

    fn from_turn(event: &TurnEvent) -> Self {
        match event {
            TurnEvent::Patch(patch) => Self::Patch {
                content: patch.content.clone(),
                text_content: patch.text_content.clone(),
                steps: patch.steps.clone(),
            },
            TurnEvent::Steps(steps) => Self::Steps {
                steps: steps.clone(),
            },
            TurnEvent::OutOfContext(value) => Self::OutOfContext { value: *value },
            TurnEvent::StartContext(context) => Self::StartContext {
                context: context.clone(),
            },
            TurnEvent::Metrics(metrics) => Self::Metrics {
                metrics: metrics.clone(),
            },
            TurnEvent::Live(live) => Self::Live { live: live.clone() },
        }
    }
}

/// Where events go. The app sends them to the window; a test keeps them.
pub trait EventSink: Send + Sync {
    fn emit(&self, event: &AgentEvent);
}

/// Sends each event to the main window only, never to the browser pane's webviews.
pub struct TauriEventSink {
    pub app: AppHandle,
}

impl EventSink for TauriEventSink {
    fn emit(&self, event: &AgentEvent) {
        if let Err(error) = self.app.emit_to("main", EVENT_CHANNEL, event) {
            tracing::warn!(target: "agent", %error, "agent event not delivered");
        }
    }
}

/// Keeps every event, for tests and the event cost measure.
#[derive(Default)]
pub struct KeptEvents(pub Mutex<Vec<AgentEvent>>);

impl KeptEvents {
    pub fn taken(&self) -> Vec<AgentEvent> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl EventSink for KeptEvents {
    fn emit(&self, event: &AgentEvent) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event.clone());
    }
}

/// One run's address on the sink: every event it sends names the run and its chat.
#[derive(Clone)]
pub struct EventEmitter {
    pub run_id: String,
    pub chat_id: String,
    pub sink: Arc<dyn EventSink>,
}

impl EventEmitter {
    pub fn emit(&self, body: EventBody) {
        self.sink.emit(&AgentEvent {
            run_id: self.run_id.clone(),
            chat_id: self.chat_id.clone(),
            body,
            revision: None,
            message_id: None,
        });
    }
}

impl TurnObserver for EventEmitter {
    fn on_events(&mut self, events: &[TurnEvent]) {
        for event in events {
            self.emit(EventBody::from_turn(event));
        }
    }

    fn on_result_kept(&mut self, result: &str) {
        self.emit(EventBody::ToolResult {
            result: result.to_owned(),
        });
    }
}

/// What sending a stream of events costs: how many, how big and how long each takes to serialize.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventCostReport {
    pub event_count: usize,
    pub total_bytes: usize,
    pub max_event_bytes: usize,
    pub total_serialize_us: u128,
    pub p99_serialize_us: u128,
}

/// Serializes each event as the window gets it and measures the cost.
pub fn measure_events(events: &[AgentEvent]) -> EventCostReport {
    let mut sizes = Vec::with_capacity(events.len());
    let mut times = Vec::with_capacity(events.len());
    for event in events {
        let started = Instant::now();
        let bytes = serde_json::to_vec(event).map_or(0, |json| json.len());
        times.push(started.elapsed().as_micros());
        sizes.push(bytes);
    }
    times.sort_unstable();
    let p99 = times
        .get((times.len() * 99).div_ceil(100).saturating_sub(1))
        .copied()
        .unwrap_or(0);
    EventCostReport {
        event_count: events.len(),
        total_bytes: sizes.iter().sum(),
        max_event_bytes: sizes.iter().copied().max().unwrap_or(0),
        total_serialize_us: times.iter().sum(),
        p99_serialize_us: p99,
    }
}

#[cfg(test)]
mod tests {
    use draggy_agent::agent_loop::AgentPatch;
    use serde_json::json;

    use super::*;

    fn step(id: usize, kind: &str, content: &str) -> SearchStep {
        SearchStep {
            id: Some(format!("s{id}")),
            kind: kind.to_owned(),
            content: Some(content.to_owned()),
            is_complete: Some(false),
            ..SearchStep::default()
        }
    }

    fn emitter(sink: &Arc<KeptEvents>) -> EventEmitter {
        EventEmitter {
            run_id: "run-1".to_owned(),
            chat_id: "chat-1".to_owned(),
            sink: Arc::clone(sink) as Arc<dyn EventSink>,
        }
    }

    #[test]
    fn events_read_as_the_window_expects() {
        let sink = Arc::new(KeptEvents::default());
        let mut observer = emitter(&sink);
        observer.on_events(&[
            TurnEvent::Patch(AgentPatch {
                content: "Hi".to_owned(),
                text_content: "Hi".to_owned(),
                steps: vec![step(1, "thinking", "Hmm")],
            }),
            TurnEvent::OutOfContext(true),
        ]);
        observer.emit(EventBody::grant(&Grant {
            tool: "write_file".to_owned(),
            target: None,
        }));
        let sent: Vec<_> = sink
            .taken()
            .iter()
            .map(|event| serde_json::to_value(event).expect("json"))
            .collect();
        assert_eq!(
            sent,
            [
                json!({"runId": "run-1", "chatId": "chat-1", "type": "patch", "content": "Hi", "textContent": "Hi",
                    "steps": [{"id": "s1", "type": "thinking", "content": "Hmm", "isComplete": false}]}),
                json!({"runId": "run-1", "chatId": "chat-1", "type": "outOfContext", "value": true}),
                json!({"runId": "run-1", "chatId": "chat-1", "type": "grant", "tool": "write_file", "target": null}),
            ]
        );
        let done = AgentEvent {
            run_id: "run-1".to_owned(),
            chat_id: "chat-1".to_owned(),
            body: EventBody::Done {
                result: Box::new(TurnResult::from(AgentResult {
                    content: "Done".to_owned(),
                    loops: 2,
                    ..AgentResult::default()
                })),
            },
            revision: None,
            message_id: None,
        };
        let done = serde_json::to_value(&done).expect("json");
        assert_eq!(done["type"], "done");
        assert_eq!(done["result"]["textContent"], "");
        assert_eq!(done["result"]["loops"], 2);
        assert_eq!(done["result"]["outOfContextInfo"], json!(null));
    }

    /// Risk 2: a streamed reply of 1,000 events must not spend its time turning snapshots into JSON.
    #[test]
    fn event_cost_benchmark() {
        let sink = Arc::new(KeptEvents::default());
        let mut observer = emitter(&sink);
        let mut steps = Vec::new();
        let mut content = String::new();
        for index in 0..1_000 {
            content.push_str("Another few words of the streamed answer. ");
            if index % 50 == 0 {
                steps.push(step(index, "tool_call", "read_file src/main.rs"));
            }
            observer.on_events(&[TurnEvent::Patch(AgentPatch {
                content: content.clone(),
                text_content: content.clone(),
                steps: steps.clone(),
            })]);
        }
        let report = measure_events(&sink.taken());
        println!("{report:?}");
        assert_eq!(report.event_count, 1_000);
        assert!(report.max_event_bytes > 80_000, "{report:?}");
        // Unoptimized debug runs under heavy parallel CI load can exceed a few ms; keep a generous sanity ceiling.
        assert!(report.p99_serialize_us < 100_000, "{report:?}");
    }
}
