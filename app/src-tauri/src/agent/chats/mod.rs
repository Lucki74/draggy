//! The chats the window drives under the "core" runtime. One task manager decides what each command does; this
//! module starts the turns it asks for on the app's turn threads, saves what changed and tells the window, so Rust is
//! the only writer of those chats' transcripts and queues.

mod convert;
mod fold;
mod protocol;
mod window;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::AgentResult;
use draggy_agent::settle::settle_session;
use draggy_agent::task_manager::{
    ChatSession, QueuedMessage, TaskManager, Turn, TurnOutcome, TurnPatch, measured_for,
};
use draggy_storage::{ChatMetaPatch, Storage, StoredQueueItem, TurnStateSave};
use serde_json::{Value, json};

use super::events::{AgentEvent, EventBody, EventSink};
use super::host::Steering;
use super::{RunHooks, Runs};
use convert::{
    apply_meta, chat_of, command_chat, event_for, outgoing, session_of, stored_item, stored_queues,
    turn_result,
};

pub use protocol::{
    ChatStateEvent, CompactOutcome, FoldAsk, FoldDone, Launch, Outbox, SetupRequest, TaskCommand,
    TaskSnapshot, TasksEvent, TurnStart, TurnWindow,
};
pub use window::{AskWindow, REPLY_WAIT, WindowError};

/// How long a new turn lets the one it replaced unwind, as the window's manager waits.
const UNWIND_WAIT: Duration = Duration::from_secs(3);
/// A chat a turn is writing is saved within this long of its first unsaved change, as the window saves.
const SAVE_DELAY: Duration = Duration::from_millis(700);
/// How finely a wait looks for a stop.
const SLICE: Duration = Duration::from_millis(50);

/// A running turn and the child runs it counts against the engine.
struct Live {
    turn: Turn,
    children: Vec<(String, draggy_agent::task_manager::ChildRunId)>,
    /// The run was told to stop once its turn was.
    stopping: bool,
}

/// A fold under way: the reply its marker sits under and whether the window has started the summary.
struct FoldMark {
    reply_id: Option<String>,
    started: bool,
}

/// Chats a turn wrote since their last save, by the time of the first unsaved change.
#[derive(Debug, Default)]
pub(crate) struct SaveDue(BTreeMap<String, Instant>);

impl SaveDue {
    /// A later change never pushes the save back, or a streaming reply would wait until it ends.
    pub(crate) fn mark(&mut self, chat_id: &str, now: Instant) {
        self.0.entry(chat_id.to_owned()).or_insert(now);
    }

    pub(crate) fn clear(&mut self, chat_id: &str) {
        self.0.remove(chat_id);
    }

    pub(crate) fn take_due(&mut self, now: Instant, delay: Duration) -> Vec<String> {
        let due: Vec<String> = self
            .0
            .iter()
            .filter(|(_, first)| now.saturating_duration_since(**first) >= delay)
            .map(|(chat_id, _)| chat_id.clone())
            .collect();
        for chat_id in &due {
            self.0.remove(chat_id);
        }
        due
    }

    pub(crate) fn next_in(&self, now: Instant, delay: Duration) -> Option<Duration> {
        self.0
            .values()
            .map(|first| (*first + delay).saturating_duration_since(now))
            .min()
    }
}

struct State {
    manager: TaskManager,
    /// Each chat as it was last stored and sent whole to the window.
    saved: BTreeMap<String, ChatSession>,
    saved_queues: BTreeMap<String, Vec<QueuedMessage>>,
    sent_steers: BTreeMap<String, Vec<String>>,
    sent_running: Vec<String>,
    revisions: BTreeMap<String, u64>,
    /// Chats looked up in storage already, found or not.
    looked_up: BTreeSet<String>,
    due: SaveDue,
    live: HashMap<String, Live>,
    folds: BTreeMap<String, FoldMark>,
    fold_outcomes: BTreeMap<String, CompactOutcome>,
    /// The reply each chat's last finished turn wrote, for its figures.
    finished_reply: BTreeMap<String, Option<String>>,
    /// Chats whose context ends with their turn, before the chat's next turn is decided.
    one_turn: BTreeSet<String>,
    /// Set by the quit flush: nothing is written or started after it.
    closing: bool,
}

impl State {
    fn bump(&mut self, chat_id: &str) -> u64 {
        let revision = self.revisions.entry(chat_id.to_owned()).or_default();
        *revision += 1;
        *revision
    }
}

/// How long the waits last; tests shorten them.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub unwind: Duration,
    pub save: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            unwind: UNWIND_WAIT,
            save: SAVE_DELAY,
        }
    }
}

/// Every chat the window drives under "core": one task manager behind one lock, its saves and its events.
pub struct ChatTurns {
    state: Mutex<State>,
    /// Told when a fold ends or starts and when a save comes due.
    changed: Condvar,
    storage: Option<Arc<Storage>>,
    runs: Arc<Runs>,
    outbox: Arc<dyn Outbox>,
    window: Arc<dyn TurnWindow>,
    launch: Arc<dyn Launch>,
    timing: Timing,
    me: Weak<ChatTurns>,
}

impl ChatTurns {
    /// The owner, with the queues an earlier launch kept and its save timer running.
    pub fn new(
        storage: Option<Arc<Storage>>,
        runs: Arc<Runs>,
        outbox: Arc<dyn Outbox>,
        window: Arc<dyn TurnWindow>,
        launch: Arc<dyn Launch>,
        timing: Timing,
    ) -> Arc<Self> {
        let mut manager = TaskManager::default();
        let queues = stored_queues(storage.as_deref());
        manager.restore_queues(queues.clone());
        let turns = Arc::new_cyclic(|me| Self {
            state: Mutex::new(State {
                manager,
                saved: BTreeMap::new(),
                saved_queues: queues,
                sent_steers: BTreeMap::new(),
                sent_running: Vec::new(),
                revisions: BTreeMap::new(),
                looked_up: BTreeSet::new(),
                due: SaveDue::default(),
                live: HashMap::new(),
                folds: BTreeMap::new(),
                fold_outcomes: BTreeMap::new(),
                finished_reply: BTreeMap::new(),
                one_turn: BTreeSet::new(),
                closing: false,
            }),
            changed: Condvar::new(),
            storage,
            runs,
            outbox,
            window,
            launch,
            timing,
            me: me.clone(),
        });
        let saver = Arc::downgrade(&turns);
        let spawned = std::thread::Builder::new()
            .name("chat-saves".to_owned())
            .spawn(move || save_loop(&saver));
        if let Err(error) = spawned {
            tracing::error!(target: "agent.chats", %error, "chat save timer did not start");
        }
        turns
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs one command of the window's task manager. The value is the method's own answer, where it has one.
    pub fn command(&self, command: TaskCommand) -> Result<Value, String> {
        if let TaskCommand::Compact { chat_id } = &command {
            return Ok(json!(self.compact(chat_id, true)));
        }
        let mut state = self.lock();
        if state.closing {
            return Err("The app is quitting.".to_owned());
        }
        if let Some(chat_id) = command_chat(&command) {
            self.ensure_loaded(&mut state, chat_id);
        }
        if let TaskCommand::Create { session } = &command {
            self.ensure_loaded(&mut state, &session.id);
        }
        let now = now_ms();
        let mut ids = crate::ipc::api_server::new_id;
        let manager = &mut state.manager;
        let value = match command {
            TaskCommand::Attach => {
                self.window.attached();
                json!(TaskSnapshot {
                    running: manager.running(),
                    queues: manager.queues().clone(),
                    steers: manager.pending_steers().clone(),
                })
            }
            TaskCommand::Configure { view } => {
                manager.configure(view, now, &mut ids);
                Value::Null
            }
            TaskCommand::ChatContext {
                chat_id,
                context,
                ends_with_turn,
            } => {
                if context.is_some() && ends_with_turn {
                    state.one_turn.insert(chat_id.clone());
                } else {
                    state.one_turn.remove(&chat_id);
                }
                state.manager.set_chat_context(&chat_id, context);
                Value::Null
            }
            TaskCommand::Send {
                chat_id,
                content,
                attachments,
                typed_text,
                agent,
                title,
            } => {
                let send = outgoing(content, attachments, typed_text, agent, title);
                manager.send(&chat_id, send, now, &mut ids);
                Value::Null
            }
            TaskCommand::SendNow {
                chat_id,
                content,
                attachments,
                typed_text,
                agent,
                title,
            } => {
                let send = outgoing(content, attachments, typed_text, agent, title);
                manager.send_now(&chat_id, send, now, &mut ids);
                Value::Null
            }
            TaskCommand::Enqueue {
                chat_id,
                content,
                attachments,
                title,
            } => {
                manager.enqueue(&chat_id, &content, attachments, &title, now, &mut ids);
                Value::Null
            }
            TaskCommand::Steer {
                chat_id,
                content,
                title,
            } => {
                manager.steer(&chat_id, &content, &title, now, &mut ids);
                Value::Null
            }
            TaskCommand::Unsteer { chat_id, index } => json!(manager.unsteer(&chat_id, index)),
            TaskCommand::EditQueued {
                chat_id,
                id,
                content,
            } => {
                manager.edit_queued(&chat_id, &id, &content);
                Value::Null
            }
            TaskCommand::RemoveQueued { chat_id, id } => {
                manager.remove_queued(&chat_id, &id);
                Value::Null
            }
            TaskCommand::MoveQueued {
                chat_id,
                id,
                offset,
            } => {
                manager.move_queued(&chat_id, &id, offset);
                Value::Null
            }
            TaskCommand::SendQueuedNow { chat_id, id } => {
                manager.send_queued_now(&chat_id, &id, now, &mut ids);
                Value::Null
            }
            TaskCommand::Stop { chat_id } => {
                manager.stop(&chat_id, now, &mut ids);
                Value::Null
            }
            TaskCommand::Forget { chat_id } => {
                manager.forget(&chat_id, now, &mut ids);
                manager.drop_session(&chat_id);
                // A chat the window could not delete comes back, so it is read from storage again.
                state.looked_up.remove(&chat_id);
                state.due.clear(&chat_id);
                Value::Null
            }
            TaskCommand::StopAll => {
                manager.stop_all();
                Value::Null
            }
            TaskCommand::Regenerate { chat_id, index } => {
                manager.regenerate(&chat_id, index, now, &mut ids);
                Value::Null
            }
            TaskCommand::EditMessage {
                chat_id,
                index,
                content,
            } => json!(manager.edit_message(&chat_id, index, &content, now, &mut ids)),
            TaskCommand::SwitchVersion {
                chat_id,
                index,
                version,
            } => {
                manager.switch_version(&chat_id, index, version);
                Value::Null
            }
            TaskCommand::RewindTo { chat_id, index } => json!(manager.rewind_to(&chat_id, index)),
            TaskCommand::Continue { chat_id } => {
                manager.continue_generation(&chat_id, now, &mut ids);
                Value::Null
            }
            TaskCommand::DismissOutOfContext { chat_id } => {
                manager.dismiss_out_of_context(&chat_id);
                Value::Null
            }
            TaskCommand::ResumeResearch {
                chat_id,
                run_id,
                content,
                title,
            } => {
                manager.resume_research(&chat_id, &run_id, &content, &title, now, &mut ids);
                Value::Null
            }
            TaskCommand::Create { session } => {
                if manager.session(&session.id).is_none() {
                    manager.add_session(*session);
                }
                Value::Null
            }
            TaskCommand::Append {
                chat_id,
                message,
                title,
            } => {
                manager.append_message(&chat_id, *message, &title, now);
                Value::Null
            }
            TaskCommand::FoldStarted { chat_id, tokens } => {
                self.fold_started(&mut state, &chat_id, tokens, now);
                Value::Null
            }
            TaskCommand::DismissNotice {
                chat_id,
                message_id,
            } => {
                if let Some(session) = manager.session_mut(&chat_id) {
                    session.messages.retain(|message| {
                        message.id != message_id || !message.extra.contains_key("notice")
                    });
                }
                Value::Null
            }
            TaskCommand::ReplyCost {
                chat_id,
                message_id,
                cost,
            } => {
                manager.set_reply_cost(&chat_id, &message_id, cost);
                Value::Null
            }
            TaskCommand::Compact { .. } => unreachable!("answered above"),
        };
        self.commit(&mut state);
        Ok(value)
    }

    /// What runs and waits right now.
    pub fn snapshot(&self) -> TaskSnapshot {
        let state = self.lock();
        TaskSnapshot {
            running: state.manager.running(),
            queues: state.manager.queues().clone(),
            steers: state.manager.pending_steers().clone(),
        }
    }

    /// Writes the fields the person sets, and keeps Rust's copy in step so a turn's save never undoes them.
    pub fn patch_meta(
        &self,
        chat_id: &str,
        patch: &ChatMetaPatch,
    ) -> Result<bool, draggy_storage::StorageError> {
        let mut state = self.lock();
        self.ensure_loaded(&mut state, chat_id);
        let stored = state.saved.contains_key(chat_id);
        if let Some(session) = state.manager.session_mut(chat_id) {
            apply_meta(session, patch);
        }
        if let Some(saved) = state.saved.get_mut(chat_id) {
            apply_meta(saved, patch);
        }
        // A chat Rust holds but has not stored yet gets these fields with its first save.
        if !stored && state.manager.session(chat_id).is_some() {
            return Ok(true);
        }
        match &self.storage {
            Some(storage) => storage.patch_chat_meta(chat_id, patch),
            None => Ok(false),
        }
    }

    /// The quit's last step before storage closes: saves every chat as it stands and stops the turns without the
    /// Stop path, so a cut reply reads as interrupted when the chat is opened again.
    pub fn flush(&self) {
        let mut state = self.lock();
        if state.closing {
            return;
        }
        state.closing = true;
        self.write_changes(&mut state);
        let runs: Vec<String> = state.live.keys().cloned().collect();
        drop(state);
        self.changed.notify_all();
        for run_id in runs {
            self.runs.abort(&run_id);
        }
    }

    /// Reads a chat from storage the first time a command names it, settled as the window settles a loaded chat.
    fn ensure_loaded(&self, state: &mut State, chat_id: &str) {
        if state.manager.session(chat_id).is_some() || !state.looked_up.insert(chat_id.to_owned()) {
            return;
        }
        let Some(storage) = &self.storage else {
            return;
        };
        let loaded = storage
            .load_chat(chat_id)
            .map_err(|error| error.to_string());
        let session = loaded.and_then(|chat| {
            chat.map(|chat| session_of(&chat).map(settle_session))
                .transpose()
        });
        match session {
            Ok(Some(session)) => {
                state.saved.insert(chat_id.to_owned(), session.clone());
                state.manager.add_session(session);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(target: "agent.chats", chat_id, %error, "chat not read for its turn");
            }
        }
    }

    /// Carries out what the last commands left: stops, saves, the window's news, folds and new turns.
    fn commit(&self, state: &mut State) {
        let effects = state.manager.take_effects();
        for (run_id, live) in &mut state.live {
            if live.turn.signal.is_aborted() && !live.stopping {
                live.stopping = true;
                self.runs.abort(run_id);
            }
        }
        let mut events = self.write_changes(state);

        let steers = state.manager.pending_steers().clone();
        let chats: BTreeSet<String> = steers
            .keys()
            .chain(state.sent_steers.keys())
            .cloned()
            .collect();
        for chat_id in chats {
            let now = steers.get(&chat_id).cloned().unwrap_or_default();
            if state.sent_steers.get(&chat_id).cloned().unwrap_or_default() != now {
                event_for(&mut events, &chat_id).steers = Some(now.clone());
                if now.is_empty() {
                    state.sent_steers.remove(&chat_id);
                } else {
                    state.sent_steers.insert(chat_id, now);
                }
            }
        }
        for (chat_id, mut event) in events {
            event.revision = state.bump(&chat_id);
            self.outbox.chat_state(&event);
        }

        let running = state.manager.running();
        if running != state.sent_running {
            state.sent_running = running.clone();
            self.outbox.tasks(&TasksEvent::Running { chats: running });
        }
        let idle = state.manager.running().is_empty() && !state.manager.engine_line_waits();
        for ended in effects.ended {
            end_context(state, &ended.chat_id);
            self.outbox.tasks(&TasksEvent::Ended {
                chat_id: ended.chat_id,
                aborted: ended.aborted,
                failed: ended.failed,
                idle,
            });
        }
        for row in effects.metrics {
            let message_id = state.finished_reply.get(&row.chat_id).cloned().flatten();
            self.outbox.tasks(&TasksEvent::Metrics {
                chat_id: row.chat_id.clone(),
                message_id,
                aborted: row.aborted,
                row,
            });
        }
        for fold in effects.folds {
            let me = self.me.clone();
            spawn("chat-fold", move || {
                if let Some(turns) = me.upgrade() {
                    turns.compact(&fold.chat_id, fold.manual);
                }
            });
        }
        for turn in effects.turns {
            let me = self.me.clone();
            spawn("chat-turn", move || {
                if let Some(turns) = me.upgrade() {
                    turns.prepare(turn);
                }
            });
        }
    }

    /// Stores every chat and queue that changed since it was last stored. Returns what the window must hear.
    fn write_changes(&self, state: &mut State) -> BTreeMap<String, ChatStateEvent> {
        let mut events = BTreeMap::new();
        let changed: Vec<ChatSession> = state
            .manager
            .sessions()
            .values()
            .filter(|session| state.saved.get(&session.id) != Some(*session))
            .cloned()
            .collect();
        for session in changed {
            let prior = state.saved.get(&session.id);
            if let Err(reason) = self.store(&session, prior) {
                self.save_failed(&session.id, &reason);
            }
            state.due.clear(&session.id);
            event_for(&mut events, &session.id).session = Some(session.clone());
            state.saved.insert(session.id.clone(), session);
        }
        let sessions = state.manager.sessions();
        state
            .saved
            .retain(|chat_id, _| sessions.contains_key(chat_id));

        let queues = state.manager.queues().clone();
        let chats: BTreeSet<String> = queues
            .keys()
            .chain(state.saved_queues.keys())
            .cloned()
            .collect();
        for chat_id in chats {
            let queue = queues.get(&chat_id).cloned().unwrap_or_default();
            if state
                .saved_queues
                .get(&chat_id)
                .cloned()
                .unwrap_or_default()
                == queue
            {
                continue;
            }
            if let Some(storage) = &self.storage {
                let stored: Vec<StoredQueueItem> = queue.iter().map(stored_item).collect();
                if let Err(error) = storage.save_queue(&chat_id, &stored) {
                    self.save_failed(&chat_id, &error.to_string());
                }
            }
            event_for(&mut events, &chat_id).queue = Some(queue.clone());
            if queue.is_empty() {
                state.saved_queues.remove(&chat_id);
            } else {
                state.saved_queues.insert(chat_id, queue);
            }
        }
        events
    }

    /// Writes one chat: a new one whole, a known one as its transcript and loop state.
    fn store(&self, session: &ChatSession, prior: Option<&ChatSession>) -> Result<(), String> {
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        let chat = chat_of(session)?;
        let Some(prior) = prior else {
            storage
                .create_chat_if_missing(&chat)
                .map_err(|error| error.to_string())?;
            return Ok(());
        };
        let plan = (session.plan != prior.plan).then(|| session.plan.clone());
        let compaction = session
            .compaction
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|error| error.to_string())?;
        storage
            .save_turn_state(&TurnStateSave {
                chat_id: session.id.clone(),
                updated_at: session.updated_at,
                is_out_of_context: session.is_out_of_context,
                compaction,
                plan,
                messages: chat.messages.unwrap_or_default(),
            })
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn save_failed(&self, chat_id: &str, reason: &str) {
        tracing::error!(target: "agent.chats", chat_id, reason, "chat not saved");
        self.outbox.tasks(&TasksEvent::SaveFailed {
            chat_id: chat_id.to_owned(),
            reason: reason.to_owned(),
        });
    }

    /// Saves the chats a turn wrote that have waited long enough, then sleeps until the next is due. False once the
    /// app is quitting.
    fn save_due(&self) -> bool {
        let mut state = self.lock();
        if state.closing {
            return false;
        }
        let now = Instant::now();
        for chat_id in state.due.take_due(now, self.timing.save) {
            let Some(session) = state.manager.session(&chat_id).cloned() else {
                continue;
            };
            if state.saved.get(&chat_id) == Some(&session) {
                continue;
            }
            if let Err(reason) = self.store(&session, state.saved.get(&chat_id)) {
                self.save_failed(&chat_id, &reason);
            }
            state.saved.insert(chat_id, session);
        }
        let wait = state.due.next_in(now, self.timing.save);
        let _ = self
            .changed
            .wait_timeout(state, wait.unwrap_or(Duration::from_secs(1)))
            .unwrap_or_else(PoisonError::into_inner);
        true
    }

    /// Starts a turn the manager asked for: waits for the one it replaced and any fold, asks the window for the
    /// setup, then runs it on its own thread.
    fn prepare(&self, turn: Turn) {
        self.runs
            .wait_released(&turn.chat_id, self.timing.unwind, &turn.signal);
        if turn.signal.is_aborted() || !self.wait_for_fold(&turn) {
            return self.end(&turn, TurnOutcome::Aborted);
        }
        // A file-defined agent narrows the model, tools and permission, which this runtime does not yet carry out.
        if turn.options.agent.is_some() {
            let refused = self.text("agentNeedsWebRuntime");
            return self.end(&turn, TurnOutcome::Failed(refused));
        }
        let request = SetupRequest {
            chat_id: turn.chat_id.clone(),
            model: turn.model.clone(),
            is_retry: turn.options.is_retry,
            is_continuation: turn.options.is_continuation,
            resume_research_run_id: turn.options.resume_research_run_id.clone(),
            over_budget: turn.options.over_budget,
            grow_from: turn.options.grow_from,
            measured_key: measured_for(&turn.model, &turn.context),
        };
        let setup = match self.window.setup(&request, &turn.signal) {
            Ok(setup) => setup,
            Err(WindowError::Stopped) => return self.end(&turn, TurnOutcome::Aborted),
            Err(WindowError::Silent) => {
                let silent = self.text("windowDidNotAnswer");
                return self.end(&turn, TurnOutcome::Failed(silent));
            }
            Err(WindowError::Failed(message)) => {
                return self.end(&turn, TurnOutcome::Failed(message));
            }
        };
        if turn.signal.is_aborted() {
            return self.end(&turn, TurnOutcome::Aborted);
        }
        // The window's budget check stops a send before the model is called, as the reply's failure.
        if let Some(refused) = setup.get("refused").and_then(Value::as_str) {
            return self.end(&turn, TurnOutcome::Failed(refused.to_owned()));
        }
        let run_id = format!("run-{}", crate::ipc::api_server::new_id());
        let start = {
            let state = self.lock();
            let session = state.manager.session(&turn.chat_id);
            TurnStart {
                run_id: run_id.clone(),
                chat_id: turn.chat_id.clone(),
                messages: turn.context.clone(),
                is_continuation: turn.options.is_continuation,
                seed: turn.seed.clone(),
                compaction: session.and_then(|session| session.compaction.clone()),
                plan: session
                    .and_then(|session| session.plan.clone())
                    .and_then(|plan| serde_json::from_value(plan).ok()),
                steering: self.steering(&turn),
            }
        };
        let (request, build) = match self.launch.prepare(setup, start) {
            Ok(prepared) => prepared,
            Err(message) => return self.end(&turn, TurnOutcome::Failed(message)),
        };
        {
            let mut state = self.lock();
            if state.closing || turn.signal.is_aborted() {
                drop(state);
                return self.end(&turn, TurnOutcome::Aborted);
            }
            state.live.insert(
                run_id.clone(),
                Live {
                    turn: turn.clone(),
                    children: Vec::new(),
                    stopping: false,
                },
            );
        }
        let me = self.me.clone();
        let ended_run = run_id.clone();
        let hooks = RunHooks {
            sink: Arc::new(RunSink {
                turns: self.me.clone(),
            }),
            cancel: turn.signal.clone(),
            on_end: Box::new(move |ended| {
                if let Some(turns) = me.upgrade() {
                    turns.ended(&ended_run, ended);
                }
            }),
        };
        if let Err(message) =
            self.runs
                .start_with(&run_id, &turn.chat_id, request, build, Some(hooks))
        {
            self.lock().live.remove(&run_id);
            self.end(&turn, TurnOutcome::Failed(message));
        }
    }

    /// Writes how a turn ended and starts what comes next.
    fn end(&self, turn: &Turn, outcome: TurnOutcome) {
        self.finish(turn, outcome, None);
    }

    fn finish(&self, turn: &Turn, outcome: TurnOutcome, grown: Option<i64>) {
        let mut state = self.lock();
        if state.closing {
            return;
        }
        state
            .finished_reply
            .insert(turn.chat_id.clone(), turn.message_id.clone());
        let mut ids = crate::ipc::api_server::new_id;
        // The window clears a routine's or a compare column's context as its turn ends, before its queue moves on.
        if state.manager.is_latest(turn) && state.manager.is_running(&turn.chat_id) {
            end_context(&mut state, &turn.chat_id);
        }
        state
            .manager
            .finish_turn(turn, outcome, &|_, _| grown, now_ms(), &mut ids);
        self.commit(&mut state);
    }

    /// A run's thread reports its end. A cut reply asks the window how far it can grow before the manager decides.
    fn ended(&self, run_id: &str, ended: Result<AgentResult, String>) {
        let cut = {
            let mut state = self.lock();
            if state.closing {
                return;
            }
            let Some(live) = state.live.remove(run_id) else {
                return;
            };
            let mut ids = crate::ipc::api_server::new_id;
            for (_, child) in live.children {
                state.manager.child_ended(child, now_ms(), &mut ids);
            }
            let info = ended
                .as_ref()
                .ok()
                .and_then(|result| result.out_of_context_info);
            if let Some(info) = info {
                state.manager.patch_turn(
                    &live.turn,
                    TurnPatch::OutOfContext {
                        value: true,
                        info: Some(info),
                    },
                    now_ms(),
                );
            }
            let current = state.manager.is_latest(&live.turn);
            (live.turn, info.filter(|info| info.can_grow && current))
        };
        let (turn, cut) = cut;
        let grown = cut.and_then(|cut| self.window.next_window(&turn.model, &cut));
        let outcome = match ended {
            Ok(result) => TurnOutcome::Finished(Box::new(turn_result(result))),
            Err(_) if turn.signal.is_aborted() => TurnOutcome::Aborted,
            Err(message) => TurnOutcome::Failed(message),
        };
        self.finish(&turn, outcome, grown);
    }

    /// The notes the running turn reads at its next pass.
    fn steering(&self, turn: &Turn) -> Steering {
        let me = self.me.clone();
        let turn = turn.clone();
        Steering(Arc::new(move || {
            let Some(turns) = me.upgrade() else {
                return Vec::new();
            };
            let mut state = turns.lock();
            let notes = state.manager.take_steering(&turn);
            turns.commit(&mut state);
            notes
        }))
    }

    /// The window's text for `key`, as it sent it with its view.
    fn text(&self, key: &str) -> String {
        let state = self.lock();
        state
            .manager
            .view()
            .strings
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_owned())
    }

    /// One event of a running turn: what it writes lands in the chat first, then the window hears it with the
    /// chat's revision. A turn that is no longer the chat's newest writes nothing and is not heard.
    fn run_event(&self, event: &AgentEvent) {
        let mut state = self.lock();
        if state.closing {
            return;
        }
        let Some(live) = state.live.get(&event.run_id) else {
            drop(state);
            return self.outbox.agent(event);
        };
        let turn = live.turn.clone();
        let current = state.manager.is_latest(&turn);
        let patch = match &event.body {
            EventBody::Patch {
                content,
                text_content,
                steps,
            } => Some(TurnPatch::Reply {
                content: content.clone(),
                text_content: text_content.clone(),
                steps: steps.clone(),
            }),
            EventBody::Steps { steps } => Some(TurnPatch::Steps(steps.clone())),
            EventBody::OutOfContext { value } => Some(TurnPatch::OutOfContext {
                value: *value,
                info: None,
            }),
            EventBody::Metrics { metrics } => {
                serde_json::to_value(metrics).ok().map(TurnPatch::Metrics)
            }
            EventBody::Plan { items } => serde_json::to_value(items).ok().map(TurnPatch::Plan),
            EventBody::ChildRun { model, active } => {
                self.child_run(&mut state, &event.run_id, model, *active);
                None
            }
            _ => None,
        };
        let writes = patch.is_some() || matches!(event.body, EventBody::Live { .. });
        if writes && !current {
            return;
        }
        let mut sent = event.clone();
        if let Some(patch) = patch {
            state.manager.patch_turn(&turn, patch, now_ms());
            state.due.mark(&turn.chat_id, Instant::now());
            sent.revision = Some(state.bump(&turn.chat_id));
            sent.message_id = turn.message_id.clone();
            self.changed.notify_all();
        }
        self.outbox.agent(&sent);
    }

    /// A child of a running turn took or gave back its slot, which can hold or free the local engine.
    fn child_run(&self, state: &mut State, run_id: &str, model: &str, active: bool) {
        let mut ids = crate::ipc::api_server::new_id;
        let Some(live) = state.live.get_mut(run_id) else {
            return;
        };
        if active {
            let turn = live.turn.clone();
            let id = state.manager.child_run(&turn, model);
            if let Some(live) = state.live.get_mut(run_id) {
                live.children.push((model.to_owned(), id));
            }
        } else if let Some(at) = live.children.iter().position(|(child, _)| child == model) {
            let (_, id) = live.children.remove(at);
            state.manager.child_ended(id, now_ms(), &mut ids);
        }
        self.commit(state);
    }
}

/// A context set for one turn ends with it.
fn end_context(state: &mut State, chat_id: &str) {
    if state.one_turn.remove(chat_id) {
        state.manager.set_chat_context(chat_id, None);
    }
}

/// The sink of one run's events, which go through the owner of its chat.
struct RunSink {
    turns: Weak<ChatTurns>,
}

impl EventSink for RunSink {
    fn emit(&self, event: &AgentEvent) {
        if let Some(turns) = self.turns.upgrade() {
            turns.run_event(event);
        }
    }
}

/// Saves what turns wrote once it has waited long enough, until the owner is gone or the app quits.
fn save_loop(turns: &Weak<ChatTurns>) {
    while let Some(owner) = turns.upgrade() {
        if !owner.save_due() {
            return;
        }
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
    {
        tracing::error!(target: "agent.chats", %error, name, "chat work did not start");
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_millis() as f64)
}

#[cfg(test)]
mod tests;
