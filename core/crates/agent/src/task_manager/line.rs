//! What decides where a send goes: the window's model and project, each chat's own context, and the line for the
//! local engine, which answers one chat at a time. A send that must wait is parked with a reply saying its place.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::{
    AgentTurn, Attachment, ChatSession, Ended, Message, QueuedMessage, SearchStep, TaskManager,
    Turn, TurnOptions,
};
use crate::budget::BudgetSettings;
use crate::permissions::PermissionMode;

/// The workspace a session belongs to; one saved without any is the default one.
const DEFAULT_WORKSPACE_ID: &str = "default";

/// What the window's `TaskHost` getters return, pushed whenever it changes. Port of `TaskHost` without callbacks.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    /// The model on screen, which a chat without its own model runs.
    pub model: Option<String>,
    /// The model a plan turn runs, when the settings name one.
    pub plan_model: Option<String>,
    pub workspace_id: String,
    pub permission_mode: PermissionMode,
    /// Live mode of every project, so off-screen chats still hear of stricter modes.
    #[serde(default)]
    pub project_modes: BTreeMap<String, PermissionMode>,
    /// Models that run in the cloud. Every other model waits its turn for the local engine.
    #[serde(default)]
    pub cloud_models: BTreeSet<String>,
    #[serde(default)]
    pub one_turn_at_a_time: bool,
    /// The settings pin the window size, so a context failure cannot be met by growing it.
    #[serde(default)]
    pub fixed_context: bool,
    /// The window's text for the keys the manager writes into a chat. A missing key reads as itself.
    #[serde(default)]
    pub strings: BTreeMap<String, String>,
    /// The spending limits, which the host checks; the manager never reads them.
    #[serde(default)]
    pub budgets: Option<BudgetSettings>,
}

impl Default for HostView {
    fn default() -> Self {
        Self {
            model: None,
            plan_model: None,
            workspace_id: DEFAULT_WORKSPACE_ID.to_string(),
            permission_mode: PermissionMode::Auto,
            project_modes: BTreeMap::new(),
            cloud_models: BTreeSet::new(),
            one_turn_at_a_time: false,
            fixed_context: false,
            strings: BTreeMap::new(),
            budgets: None,
        }
    }
}

impl HostView {
    /// The window's words for `key`, or the key itself when the window sent none, so a missing one shows.
    pub fn text(&self, key: &str) -> String {
        self.strings
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_string())
    }
}

/// Where one chat runs when that is not the window's own: a routine's project or a compare column's
/// model. The serialisable half of `ChatContext`; its callbacks and environment stay in the window.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatContext {
    pub workspace_id: Option<String>,
    pub model: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    /// Follows live changes to its project's mode instead of locking `permission_mode`.
    #[serde(default)]
    pub follows_project_mode: bool,
    /// Nobody is there to answer: a call that needs approval is refused and a question is dismissed.
    #[serde(default)]
    pub unattended: bool,
    /// The context goes when the chat's turn ends, stopped or not, before its next turn is chosen. Routines and
    /// compare columns clear theirs in `onEnded`, which runs at that point in the reference.
    #[serde(default)]
    pub ends_with_turn: bool,
}

/// A chat's message waiting behind another chat's turn, with the reply that shows its place.
#[derive(Debug, Clone)]
struct Parked {
    reply_id: String,
    step_id: String,
    agent: Option<AgentTurn>,
}

/// A child run counted against its parent turn's hold on the engine.
pub type ChildRunId = u64;

#[derive(Debug, Clone)]
struct ChildRun {
    chat_id: String,
    generation: u64,
    model: String,
}

/// The state behind the engine line and each chat's own context.
#[derive(Debug, Default)]
pub(super) struct Line {
    contexts: BTreeMap<String, ChatContext>,
    /// The mode each project was last seen in, so a turn hears of a switch even with another project on screen.
    modes: BTreeMap<String, PermissionMode>,
    /// Chats whose next message waits until their project is on screen again, oldest first.
    held: Vec<String>,
    parked: BTreeMap<String, Parked>,
    /// Chats waiting for the engine, oldest first.
    waiting: Vec<String>,
    /// The agent of each chat's latest send, reapplied to its continuations and retries.
    pub(super) chat_agent: BTreeMap<String, Option<AgentTurn>>,
    /// Chats whose next send may go over budget: the user chose to continue anyway.
    pub(super) over_budget_ok: BTreeSet<String>,
    children: BTreeMap<ChildRunId, ChildRun>,
    next_child: ChildRunId,
}

impl Line {
    pub(super) fn has_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub(super) fn release_held(&mut self, chat_id: &str) {
        self.held.retain(|held| held != chat_id);
    }

    pub(super) fn leave_line(&mut self, chat_id: &str) {
        self.waiting.retain(|waiting| waiting != chat_id);
    }

    pub(super) fn is_parked(&self, chat_id: &str) -> bool {
        self.parked.contains_key(chat_id)
    }
}

/// A message as the user sent it, which may wait in the line before it becomes a turn.
#[derive(Debug, Clone, Default)]
pub struct Outgoing {
    pub content: String,
    pub attachments: Option<Vec<Attachment>>,
    pub typed_text: Option<String>,
    pub agent: Option<AgentTurn>,
    /// The name a new chat starts with.
    pub title: String,
}

fn non_empty(value: Option<&String>) -> Option<&String> {
    value.filter(|text| !text.is_empty())
}

impl TaskManager {
    /// Points the manager at the window as it is now, and starts what waited for the project now on screen.
    pub fn configure(&mut self, view: HostView, now: f64, ids: &mut dyn FnMut() -> String) {
        self.view = view;
        for (project, mode) in &self.view.project_modes {
            self.line.modes.insert(project.clone(), *mode);
        }
        let project = self.view.workspace_id.clone();
        self.line.modes.insert(project, self.view.permission_mode);
        if !self.line.held.is_empty() {
            self.resume_held(now, ids);
        }
    }

    pub fn view(&self) -> &HostView {
        &self.view
    }

    /// The mode of the chat's project now. None for a chat with a fixed mode of its own, as a routine's.
    pub fn project_mode(&self, chat_id: &str) -> Option<PermissionMode> {
        let context = self.line.contexts.get(chat_id);
        if context.is_some_and(|context| {
            context.permission_mode.is_some() && !context.follows_project_mode
        }) {
            return None;
        }
        let session = self.session(chat_id)?;
        let project = context
            .and_then(|context| context.workspace_id.as_deref())
            .or(session.workspace_id.as_deref())
            .filter(|id| !id.is_empty())
            .unwrap_or(DEFAULT_WORKSPACE_ID);
        self.line.modes.get(project).copied()
    }

    /// Runs a chat in its own project, mode and model, or back on the window's with None.
    pub fn set_chat_context(&mut self, chat_id: &str, context: Option<ChatContext>) {
        match context {
            Some(context) => self.line.contexts.insert(chat_id.to_string(), context),
            None => self.line.contexts.remove(chat_id),
        };
    }

    pub fn chat_context(&self, chat_id: &str) -> Option<&ChatContext> {
        self.line.contexts.get(chat_id)
    }

    /// Tells the owner the chat's turn is over and drops a context that lasts one turn, so what runs next in the
    /// chat runs on the window's own model, project and mode. A cut reply that goes on keeps the context.
    pub(super) fn end_turn(
        &mut self,
        chat_id: &str,
        aborted: bool,
        failed: bool,
        continuing: bool,
    ) {
        self.effects.ended.push(Ended {
            chat_id: chat_id.to_string(),
            aborted,
            failed,
            continuing,
        });
        if !continuing
            && self
                .line
                .contexts
                .get(chat_id)
                .is_some_and(|context| context.ends_with_turn)
        {
            self.line.contexts.remove(chat_id);
        }
    }

    /// The model a turn of this chat runs: its agent's, else the plan model in plan mode, else the chat's or the
    /// window's. None when there is no model at all.
    pub fn turn_model(&self, chat_id: &str, agent: Option<&AgentTurn>) -> Option<String> {
        let context = self.line.contexts.get(chat_id);
        let own = context.and_then(|context| non_empty(context.model.as_ref()));
        let active = own.or(non_empty(self.view.model.as_ref()))?;
        let mode = context
            .and_then(|context| context.permission_mode)
            .unwrap_or(self.view.permission_mode);
        // A plan turn runs on the plan model, unless its chat names its own model.
        let planned = if mode == PermissionMode::Plan && own.is_none() {
            non_empty(self.view.plan_model.as_ref()).unwrap_or(active)
        } else {
            active
        };
        let agent_model = agent
            .and_then(|agent| agent.get("model"))
            .and_then(|model| model.as_str());
        Some(agent_model.map_or_else(|| planned.clone(), str::to_string))
    }

    /// The local engine runs one model at a time, so a run holds it while any of its models is not a cloud one.
    fn holds_engine(&self, models: &[String]) -> bool {
        models
            .iter()
            .any(|model| !self.view.cloud_models.contains(model))
    }

    pub(super) fn engine_busy(&self) -> bool {
        self.runs.iter().any(|run| self.holds_engine(&run.models))
    }

    /// Whether the turn this chat would start next, from its queue or a send, needs the engine.
    pub(super) fn queued_turn_holds_engine(&self, chat_id: &str) -> bool {
        let agent = self
            .queue(chat_id)
            .first()
            .and_then(|item| item.agent.as_ref());
        self.holds_engine(&[self.turn_model(chat_id, agent).unwrap_or_default()])
    }

    /// A chat without its own context takes the project on screen, so it must not start while another one is.
    pub(super) fn in_other_project(&self, session: &ChatSession) -> bool {
        let workspace = session
            .workspace_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .unwrap_or(DEFAULT_WORKSPACE_ID);
        !self.line.contexts.contains_key(&session.id) && workspace != self.view.workspace_id
    }

    /// Starts what waited for the project now on screen.
    fn resume_held(&mut self, now: f64, ids: &mut dyn FnMut() -> String) {
        for chat_id in self.line.held.clone() {
            let session = self.sessions.get(&chat_id);
            if session.is_some_and(|session| self.in_other_project(session)) {
                continue;
            }
            self.line.release_held(&chat_id);
            if session.is_none() || self.is_running(&chat_id) {
                continue;
            }
            if self.engine_busy() && self.queued_turn_holds_engine(&chat_id) {
                self.wait_for_turn(&chat_id);
            } else {
                self.dispatch_next(&chat_id, now, ids);
            }
        }
    }

    /// A new message from the user. While another chat's turn holds the engine it waits in the line.
    pub fn send(
        &mut self,
        chat_id: &str,
        send: Outgoing,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        self.send_in_order(chat_id, send, false, now, ids);
    }

    /// `send`, where a message that must wait goes `ahead` of the chat's queue or behind it.
    pub(super) fn send_in_order(
        &mut self,
        chat_id: &str,
        send: Outgoing,
        ahead: bool,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        let local = self.holds_engine(&[self
            .turn_model(chat_id, send.agent.as_ref())
            .unwrap_or_default()]);
        if self.view.one_turn_at_a_time && local && self.engine_busy() && !self.is_running(chat_id)
        {
            let mut queue = self.queue(chat_id).to_vec();
            if self.line.is_parked(chat_id) || (!queue.is_empty() && !ahead) {
                let item = QueuedMessage {
                    id: ids(),
                    content: send.content,
                    attachments: send.attachments,
                    typed_text: send.typed_text,
                    agent: send.agent,
                };
                queue.insert(if ahead { 0 } else { queue.len() }, item);
                self.set_queue(chat_id, queue);
                self.wait_for_turn(chat_id);
            } else {
                self.park(chat_id, send, now, ids);
            }
            return;
        }
        self.deliver(chat_id, send, None, now, ids);
    }

    /// Starts the turn, and the conversation if this is its first message.
    pub(super) fn deliver(
        &mut self,
        chat_id: &str,
        send: Outgoing,
        resume_research_run_id: Option<String>,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        self.line
            .chat_agent
            .insert(chat_id.to_string(), send.agent.clone());
        let user = Message {
            id: ids(),
            role: "user".to_string(),
            content: send.content,
            attachments: send.attachments,
            typed_text: send.typed_text.filter(|text| !text.is_empty()),
            ..Message::default()
        };
        // TS quirk: with no model the session is kept but the message is not, since no turn starts.
        if !self.sessions.contains_key(chat_id) {
            self.add_session(ChatSession {
                id: chat_id.to_string(),
                workspace_id: Some(self.workspace_for(chat_id)),
                title: send.title,
                updated_at: now,
                ..ChatSession::default()
            });
        }
        let mut context = self.sessions[chat_id].messages.clone();
        context.push(user);
        let options = TurnOptions {
            wait_for_fold: true,
            agent: send.agent,
            resume_research_run_id,
            ..TurnOptions::default()
        };
        self.start_turn(chat_id, context, options, now, ids);
    }

    fn workspace_for(&self, chat_id: &str) -> String {
        self.line
            .contexts
            .get(chat_id)
            .and_then(|context| context.workspace_id.clone())
            .unwrap_or_else(|| self.view.workspace_id.clone())
    }

    /// Puts the message in its chat at once, with a reply saying it waits, so the chat exists meanwhile.
    fn park(&mut self, chat_id: &str, send: Outgoing, now: f64, ids: &mut dyn FnMut() -> String) {
        let user = Message {
            id: ids(),
            role: "user".to_string(),
            content: send.content,
            attachments: send.attachments,
            typed_text: send.typed_text.filter(|text| !text.is_empty()),
            ..Message::default()
        };
        let parked = Parked {
            reply_id: ids(),
            step_id: ids(),
            agent: send.agent,
        };
        let reply = Message {
            id: parked.reply_id.clone(),
            role: "assistant".to_string(),
            steps: Some(Vec::new()),
            ..Message::default()
        };
        self.line.parked.insert(chat_id.to_string(), parked);

        match self.sessions.get_mut(chat_id) {
            Some(session) => {
                session.is_generating = true;
                session.updated_at = now;
                session.messages.extend([user, reply]);
            }
            None => {
                let workspace = self.workspace_for(chat_id);
                self.add_session(ChatSession {
                    id: chat_id.to_string(),
                    workspace_id: Some(workspace),
                    title: send.title,
                    messages: vec![user, reply],
                    updated_at: now,
                    is_generating: true,
                    ..ChatSession::default()
                });
            }
        }
        self.wait_for_turn(chat_id);
    }

    /// Sends what the chat has waiting: its parked message, else its first queued one. A deleted chat drops both,
    /// since sending would bring it back, and a chat whose project is off screen holds them.
    pub(super) fn dispatch_next(
        &mut self,
        chat_id: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) -> bool {
        let Some(session) = self.sessions.get(chat_id) else {
            self.line.parked.remove(chat_id);
            self.set_queue(chat_id, Vec::new());
            return false;
        };
        let waiting = self.line.is_parked(chat_id) || !self.queue(chat_id).is_empty();
        if waiting && self.in_other_project(session) {
            if !self.line.held.iter().any(|held| held == chat_id) {
                self.line.held.push(chat_id.to_string());
            }
            return false;
        }
        if let Some(parked) = self.line.parked.remove(chat_id) {
            self.release_parked(chat_id, parked, now, ids);
            self.label_parked();
            return true;
        }
        let mut queue = self.queue(chat_id).to_vec();
        if queue.is_empty() {
            return false;
        }
        let next = queue.remove(0);
        self.set_queue(chat_id, queue);
        let send = Outgoing {
            content: next.content,
            attachments: next.attachments,
            typed_text: next.typed_text,
            agent: next.agent,
            title: String::new(),
        };
        self.send(chat_id, send, now, ids);
        true
    }

    /// The chat's turn at last: the waiting reply goes and the stored message runs as a normal turn.
    fn release_parked(
        &mut self,
        chat_id: &str,
        parked: Parked,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        let has_model = non_empty(
            self.line
                .contexts
                .get(chat_id)
                .and_then(|context| context.model.as_ref()),
        )
        .is_some()
            || non_empty(self.view.model.as_ref()).is_some();
        let Some(session) = self.sessions.get_mut(chat_id) else {
            return;
        };
        session
            .messages
            .retain(|message| message.id != parked.reply_id);
        if !has_model {
            session.is_generating = false;
            return;
        }
        let messages = session.messages.clone();
        self.line
            .chat_agent
            .insert(chat_id.to_string(), parked.agent.clone());
        let options = TurnOptions {
            wait_for_fold: true,
            agent: parked.agent,
            ..TurnOptions::default()
        };
        self.start_turn(chat_id, messages, options, now, ids);
    }

    /// Hands the engine to the chat that has waited longest.
    pub(super) fn dispatch_waiting(&mut self, now: f64, ids: &mut dyn FnMut() -> String) {
        while !self.line.waiting.is_empty() && !self.engine_busy() {
            let chat_id = self.line.waiting.remove(0);
            self.dispatch_next(&chat_id, now, ids);
        }
    }

    pub(super) fn wait_for_turn(&mut self, chat_id: &str) {
        if !self.line.waiting.iter().any(|waiting| waiting == chat_id) {
            self.line.waiting.push(chat_id.to_string());
        }
        self.label_parked();
    }

    /// Rewrites each waiting reply with its place in line, which moves as the chats ahead of it go.
    fn label_parked(&mut self) {
        let total = self.line.waiting.len();
        let template = self.view.text("messageQueued");
        for (index, chat_id) in self.line.waiting.iter().enumerate() {
            let Some(parked) = self.line.parked.get(chat_id) else {
                continue;
            };
            let content = template
                .replacen("{position}", &(index + 1).to_string(), 1)
                .replacen("{total}", &total.to_string(), 1);
            let reply = self.sessions.get_mut(chat_id).and_then(|session| {
                session
                    .messages
                    .iter_mut()
                    .find(|message| message.id == parked.reply_id)
            });
            if let Some(reply) = reply {
                reply.steps = Some(vec![SearchStep {
                    id: Some(parked.step_id.clone()),
                    kind: "loading".to_string(),
                    content: Some(content),
                    is_complete: Some(false),
                    ..SearchStep::default()
                }]);
            }
        }
    }

    /// Stopping a waiting chat leaves its message sent and its reply stopped, as a stopped turn does. True when
    /// the chat was waiting.
    pub(super) fn cancel_parked(&mut self, chat_id: &str) -> bool {
        let Some(parked) = self.line.parked.remove(chat_id) else {
            return false;
        };
        self.line.leave_line(chat_id);
        if let Some(reply) = self.sessions.get_mut(chat_id).and_then(|session| {
            session
                .messages
                .iter_mut()
                .find(|message| message.id == parked.reply_id)
        }) {
            reply.stopped = Some(true);
            reply.steps = Some(Vec::new());
        }
        self.label_parked();
        true
    }

    /// A child of `turn` started on `model`, which holds the engine with the turn while it is a local one.
    pub fn child_run(&mut self, turn: &Turn, model: &str) -> ChildRunId {
        if let Some(run) = self
            .runs
            .iter_mut()
            .find(|run| run.chat_id == turn.chat_id && run.generation == turn.generation)
        {
            run.models.push(model.to_string());
        }
        self.line.next_child += 1;
        let id = self.line.next_child;
        self.line.children.insert(
            id,
            ChildRun {
                chat_id: turn.chat_id.clone(),
                generation: turn.generation,
                model: model.to_string(),
            },
        );
        id
    }

    /// A child run ended. Its model no longer holds the engine, so a chat waiting for it may go.
    pub fn child_ended(&mut self, id: ChildRunId, now: f64, ids: &mut dyn FnMut() -> String) {
        if let Some(child) = self.line.children.remove(&id)
            && let Some(run) = self
                .runs
                .iter_mut()
                .find(|run| run.chat_id == child.chat_id && run.generation == child.generation)
            && let Some(at) = run.models.iter().position(|model| *model == child.model)
        {
            run.models.remove(at);
        }
        if !self.engine_busy() {
            self.dispatch_waiting(now, ids);
        }
    }
}
