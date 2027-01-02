//! The chats the window drives under the "core" runtime: the task manager decides, this module runs its turns, saves
//! what changed and tells the window, so Rust alone writes those chats' transcripts and queues.

mod convert;
mod delta;
mod fold;
mod protocol;
mod window;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::AgentResult;
use draggy_agent::settle::settle_session;
use draggy_agent::task_manager::{
    CancelSignal, ChatSession, QueuedMessage, TaskManager, Turn, TurnOutcome, TurnPatch,
    measured_for,
};
use draggy_storage::{Chat, ChatMetaPatch, Storage, StoredQueueItem, TurnStateSave};
use serde_json::{Value, json};

use super::events::{AgentEvent, EventBody, EventSink};
use super::host::Steering;
use super::spend::{SpendStart, TurnSpend};
use super::{RunHooks, Runs};
use convert::{
    apply_meta, chat_of, command_chat, event_for, outgoing, plan_of, session_of, stored_item,
    stored_queues, turn_result,
};

pub use delta::{ReplyText, StepDelta};
pub use protocol::{
    ChatStateEvent, CompactOutcome, FoldAsk, FoldDone, FoldStart, Launch, Outbox, SetupRequest,
    TaskCommand, TaskSnapshot, TasksEvent, TurnStart, TurnWindow,
};
pub use window::{AskWindow, REPLY_WAIT, WindowError};

/// How long a new turn lets the one it replaced unwind, as the window's manager waits.
const UNWIND_WAIT: Duration = Duration::from_secs(3);
/// A chat a turn is writing is saved within this long of its first unsaved change, as the window saves.
const SAVE_DELAY: Duration = Duration::from_millis(700);
/// A chat whose save failed is tried again this long after, not at every commit: a locked database waits 5 s a try.
const SAVE_RETRY: Duration = Duration::from_secs(5);
/// How finely a wait looks for a stop.
const SLICE: Duration = Duration::from_millis(50);

/// A running turn and the child runs it counts against the engine.
struct Live {
    turn: Turn,
    children: Vec<(String, draggy_agent::task_manager::ChildRunId)>,
    /// The run was told to stop once its turn was.
    stopping: bool,
    spend: Arc<TurnSpend>,
    /// The reply as the window last heard it.
    heard: delta::Heard,
}

/// A fold under way: the reply its marker sits under and whether the window has started the summary.
struct FoldMark {
    reply_id: Option<String>,
    started: bool,
    signal: CancelSignal,
}

/// The reply a finished turn wrote, the money it spent and its figures as the loop reported them.
#[derive(Clone, Default)]
struct Finished {
    message_id: Option<String>,
    spend: Option<Arc<TurnSpend>>,
    metrics: Option<Value>,
}

/// Chats with a save waiting, by when it is due: a turn's writes, or a save that failed.
#[derive(Debug, Default)]
pub(crate) struct SaveDue(BTreeMap<String, Instant>);

impl SaveDue {
    /// A later change never pushes the save back, or a streaming reply would wait until it ends.
    pub(crate) fn mark(&mut self, chat_id: &str, at: Instant) {
        self.0.entry(chat_id.to_owned()).or_insert(at);
    }

    /// When a failed save is tried again, in place of any earlier time.
    pub(crate) fn retry(&mut self, chat_id: &str, at: Instant) {
        self.0.insert(chat_id.to_owned(), at);
    }

    fn waiting(&self, chat_id: &str, now: Instant) -> bool {
        self.0.get(chat_id).is_some_and(|at| *at > now)
    }

    pub(crate) fn clear(&mut self, chat_id: &str) {
        self.0.remove(chat_id);
    }

    pub(crate) fn take_due(&mut self, now: Instant) -> Vec<String> {
        let due: Vec<String> = self
            .0
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(chat_id, _)| chat_id.clone())
            .collect();
        for chat_id in &due {
            self.0.remove(chat_id);
        }
        due
    }

    pub(crate) fn next_in(&self, now: Instant) -> Option<Duration> {
        self.0
            .values()
            .map(|at| at.saturating_duration_since(now))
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
    /// Chats looked up in storage and not found there.
    missing: BTreeSet<String>,
    /// Chats whose last save failed, with what was stored before it, so the next commit or the quit tries again.
    unsaved: BTreeMap<String, Option<ChatSession>>,
    unsaved_queues: BTreeSet<String>,
    due: SaveDue,
    live: HashMap<String, Live>,
    folds: BTreeMap<String, FoldMark>,
    /// The run and the reply of each chat's last finished turn, for its figures.
    finished: BTreeMap<String, Finished>,
    /// Set by the quit flush: nothing is written or started after it.
    closing: bool,
    /// The notices each chat shows once, by chat and key, for as long as the app runs.
    shown_once: BTreeSet<(String, String)>,
    /// The window has sent its view, budgets included, at least once.
    configured: bool,
}

impl State {
    fn bump(&mut self, chat_id: &str) -> u64 {
        let revision = self.revisions.entry(chat_id.to_owned()).or_default();
        *revision += 1;
        *revision
    }
}

/// Where the save timer reads the time; tests move it by hand.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// How long the waits last and the clock the save timer reads.
#[derive(Clone)]
pub struct Timing {
    pub unwind: Duration,
    pub save: Duration,
    pub clock: Arc<dyn Clock>,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            unwind: UNWIND_WAIT,
            save: SAVE_DELAY,
            clock: Arc::new(SystemClock),
        }
    }
}

/// Why the owner did nothing with a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Quitting,
    /// The chat could not be read from storage, so going on would start it empty.
    NotRead(String),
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
                missing: BTreeSet::new(),
                unsaved: BTreeMap::new(),
                unsaved_queues: BTreeSet::new(),
                due: SaveDue::default(),
                live: HashMap::new(),
                folds: BTreeMap::new(),
                finished: BTreeMap::new(),
                closing: false,
                shown_once: BTreeSet::new(),
                configured: false,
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
    pub fn command(&self, command: TaskCommand) -> Result<Value, Refused> {
        let mut state = self.lock();
        if state.closing {
            return Err(Refused::Quitting);
        }
        if let Some(chat_id) = command_chat(&command) {
            self.ensure_loaded(&mut state, chat_id)
                .map_err(Refused::NotRead)?;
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
            TaskCommand::Resend { run_id } => {
                self.resend(&mut state, &run_id);
                Value::Null
            }
            TaskCommand::Configure { view } => {
                state.configured = true;
                self.changed.notify_all();
                let manager = &mut state.manager;
                manager.configure(view, now, &mut ids);
                Value::Null
            }
            TaskCommand::ChatContext { chat_id, context } => {
                manager.set_chat_context(&chat_id, context);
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
                typed_text,
                agent,
                title,
            } => {
                let send = outgoing(content, attachments, typed_text, agent, title);
                manager.enqueue(&chat_id, send, now, &mut ids);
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
            TaskCommand::Unsteer { chat_id, note } => {
                let at = manager
                    .pending_steers()
                    .get(&chat_id)
                    .and_then(|notes| notes.iter().position(|pending| *pending == note));
                json!(at.is_some_and(|at| manager.unsteer(&chat_id, at)))
            }
            TaskCommand::EditQueued {
                chat_id,
                id,
                content,
                typed_text,
                agent,
            } => {
                manager.edit_queued(&chat_id, &id, &content, typed_text, agent);
                Value::Null
            }
            TaskCommand::RemoveQueued { chat_id, id } => {
                manager.remove_queued(&chat_id, &id);
                Value::Null
            }
            TaskCommand::RestoreQueued { chat_id, items } => {
                manager.restore_queued(&chat_id, items);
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
                Self::let_go(&mut state, &[chat_id]);
                Value::Null
            }
            TaskCommand::StopAll => {
                manager.stop_all(&mut ids);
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
            TaskCommand::Compact { chat_id } => json!(self.start_fold(&mut state, &chat_id, true)),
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
        // The lock is held through the write, so the chat cannot be read in between and miss the change.
        let mut state = self.lock();
        if let Some(session) = state.manager.session_mut(chat_id) {
            let temporary = is_temporary(session);
            apply_meta(session, patch);
            if let Some(saved) = state.saved.get_mut(chat_id) {
                apply_meta(saved, patch);
            }
            // A chat Rust holds but has not stored yet gets these fields with its first save.
            if temporary || !Self::stored(&state, chat_id) {
                return Ok(true);
            }
        }
        match &self.storage {
            Some(storage) => storage.patch_chat_meta(chat_id, patch),
            None => Ok(false),
        }
    }

    /// Runs a write of a whole chat or of its messages only when the owner does not hold that chat: the owner is the
    /// one writer of the chats it holds. The lock is held through the write, so the chat cannot be read in between.
    pub fn unless_held<T>(&self, chat_id: &str, write: impl FnOnce() -> T) -> Option<T> {
        self.with_unheld(|held| (!held(chat_id)).then(write))
    }

    /// `write` with a test for the chats the owner holds, under the owner's lock.
    pub fn with_unheld<T>(&self, write: impl FnOnce(&dyn Fn(&str) -> bool) -> T) -> T {
        let mut state = self.lock();
        let written = write(&|chat_id| state.manager.session(chat_id).is_some());
        // A chat written here that the owner found missing before is read again when a command names it.
        state.missing.clear();
        written
    }

    /// Lets go of the chats that match and runs `delete` under the same lock, so no save of theirs lands after it.
    pub fn delete<T>(
        &self,
        matches: impl Fn(&ChatSession) -> bool,
        delete: impl FnOnce() -> T,
    ) -> T {
        let mut state = self.lock();
        let doomed: Vec<String> = state
            .manager
            .sessions()
            .values()
            .filter(|session| matches(session))
            .map(|session| session.id.clone())
            .collect();
        Self::let_go(&mut state, &doomed);
        state
            .shown_once
            .retain(|(chat_id, _)| !doomed.contains(chat_id));
        let deleted = delete();
        state.missing.clear();
        if !state.closing {
            self.commit(&mut state);
        }
        deleted
    }

    /// Takes in queues the window kept, so they are in the owner's memory whenever the import lands.
    pub fn import_queues(
        &self,
        queues: &BTreeMap<String, Vec<StoredQueueItem>>,
    ) -> Result<usize, draggy_storage::StorageError> {
        let mut state = self.lock();
        let Some(storage) = &self.storage else {
            return Ok(0);
        };
        let imported = storage.import_queues(queues)?;
        let held = state.manager.queues().clone();
        let taken = stored_queues(Some(storage))
            .into_iter()
            .filter(|(chat_id, _)| queues.contains_key(chat_id) && !held.contains_key(chat_id))
            .collect();
        state.manager.restore_queues(taken);
        if !state.closing {
            self.commit(&mut state);
        }
        Ok(imported)
    }

    /// Stops and forgets chats that are being deleted.
    fn let_go(state: &mut State, chat_ids: &[String]) {
        let mut ids = crate::ipc::api_server::new_id;
        for chat_id in chat_ids {
            state.manager.forget(chat_id, now_ms(), &mut ids);
            state.manager.drop_session(chat_id);
            state.due.clear(chat_id);
            state.unsaved.remove(chat_id);
            // A chat whose delete never comes back from the window is read from storage again.
            state.missing.remove(chat_id);
        }
    }

    /// Whether storage holds the chat as the owner last wrote it, so a field write can go straight to its row.
    fn stored(state: &State, chat_id: &str) -> bool {
        state.saved.contains_key(chat_id) && !matches!(state.unsaved.get(chat_id), Some(None))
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

    /// Reads a chat from storage the first time a command names it, settled as the window settles a loaded chat. A
    /// chat that cannot be read refuses the command: going on would start it empty and replace what is stored.
    fn ensure_loaded(&self, state: &mut State, chat_id: &str) -> Result<(), String> {
        if state.manager.session(chat_id).is_some() || state.missing.contains(chat_id) {
            return Ok(());
        }
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        let loaded = storage
            .load_chat(chat_id)
            .map_err(|error| error.to_string())
            .and_then(|chat| chat.map(|chat| session_of(&chat)).transpose())
            .inspect_err(|error| {
                tracing::error!(target: "agent.chats", chat_id, %error, "chat not read");
            })?;
        match loaded {
            Some(session) => {
                let session = settle_session(session);
                state.saved.insert(chat_id.to_owned(), session.clone());
                state.manager.add_session(session);
            }
            None => {
                state.missing.insert(chat_id.to_owned());
            }
        }
        Ok(())
    }

    /// Carries out what the last commands left: stops, saves, the window's news, folds and new turns.
    fn commit(&self, state: &mut State) {
        let effects = state.manager.take_effects();
        // Each row is priced and saved, and its cost put on the reply, before the reply is stored and sent.
        for row in &effects.metrics {
            let finished = state
                .finished
                .get(&row.chat_id)
                .cloned()
                .unwrap_or_default();
            let Some(spend) = finished.spend else {
                continue;
            };
            let shown = spend.finished(row);
            // As on "web": a priced reply gets the turn's figures with the cost, a budget stop's included.
            if let (Some(shown), Some(message_id), Some(Value::Object(mut metrics))) =
                (shown, &finished.message_id, finished.metrics)
                && let Ok(cost) = serde_json::to_value(shown)
            {
                metrics.insert("cost".to_owned(), cost);
                let metrics = Value::Object(metrics);
                state
                    .manager
                    .set_reply_metrics(&row.chat_id, message_id, metrics);
            }
        }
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
            self.outbox.tasks(&TasksEvent::Ended {
                chat_id: ended.chat_id,
                aborted: ended.aborted,
                failed: ended.failed,
                continuing: ended.continuing,
                idle,
            });
        }
        for fold in effects.folds {
            self.start_fold(state, &fold.chat_id, fold.manual);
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

    /// Stores every chat and queue that changed since it was last stored, and retries those whose save failed. A
    /// chat's queue goes in the same write as its transcript. Returns what the window must hear.
    fn write_changes(&self, state: &mut State) -> BTreeMap<String, ChatStateEvent> {
        let mut events = BTreeMap::new();
        let queues = state.manager.queues().clone();
        let mut queue_writes: BTreeMap<String, Vec<QueuedMessage>> = BTreeMap::new();
        let queue_chats: BTreeSet<String> = queues
            .keys()
            .chain(state.saved_queues.keys())
            .chain(&state.unsaved_queues)
            .cloned()
            .collect();
        for chat_id in queue_chats {
            let queue = queues.get(&chat_id).cloned().unwrap_or_default();
            let changed = state
                .saved_queues
                .get(&chat_id)
                .map_or(&[][..], Vec::as_slice)
                != queue;
            if changed {
                event_for(&mut events, &chat_id).queue = Some(queue.clone());
                if queue.is_empty() {
                    state.saved_queues.remove(&chat_id);
                } else {
                    state.saved_queues.insert(chat_id.clone(), queue.clone());
                }
            }
            if changed || state.unsaved_queues.contains(&chat_id) {
                queue_writes.insert(chat_id, queue);
            }
        }

        let changed: Vec<ChatSession> = state
            .manager
            .sessions()
            .values()
            .filter(|session| {
                state.saved.get(&session.id) != Some(*session)
                    || state.unsaved.contains_key(&session.id)
            })
            .cloned()
            .collect();
        let now = self.timing.clock.now();
        for session in changed {
            let queue = queue_writes.remove(&session.id);
            let shown = state.saved.get(&session.id) != Some(&session);
            if Self::retry_waits(state, &session.id, now) {
                if queue.is_some() {
                    state.unsaved_queues.insert(session.id.clone());
                }
            } else if let Some(queue) = self.save_chat(state, &session, queue) {
                queue_writes.insert(session.id.clone(), queue);
            }
            if shown {
                event_for(&mut events, &session.id).session = Some(session.clone());
            }
            state.saved.insert(session.id.clone(), session);
        }
        let sessions = state.manager.sessions();
        state
            .saved
            .retain(|chat_id, _| sessions.contains_key(chat_id));
        state
            .unsaved
            .retain(|chat_id, _| sessions.contains_key(chat_id));

        for (chat_id, queue) in queue_writes {
            if state.manager.session(&chat_id).is_some_and(is_temporary) {
                continue;
            }
            let Some(storage) = &self.storage else {
                continue;
            };
            if Self::retry_waits(state, &chat_id, now) {
                continue;
            }
            let stored: Vec<StoredQueueItem> = queue.iter().map(stored_item).collect();
            match storage.save_queue(&chat_id, &stored) {
                Ok(()) => {
                    state.unsaved_queues.remove(&chat_id);
                }
                Err(error) => {
                    self.save_failed(state, &chat_id, &error.to_string());
                    state.unsaved_queues.insert(chat_id.clone());
                }
            }
        }
        events
    }

    /// Saves one chat against what storage last held of it. A failed save keeps the chat due for the next try. Gives
    /// back the queue when this write could not carry it, for a write of its own.
    fn save_chat(
        &self,
        state: &mut State,
        session: &ChatSession,
        queue: Option<Vec<QueuedMessage>>,
    ) -> Option<Vec<QueuedMessage>> {
        let prior = match state.unsaved.get(&session.id) {
            Some(prior) => prior.as_ref(),
            None => state.saved.get(&session.id),
        };
        let carried = prior.is_some().then_some(queue.as_deref()).flatten();
        match self.store(session, prior, carried) {
            Ok(()) => {
                state.due.clear(&session.id);
                state.unsaved.remove(&session.id);
                if carried.is_some() {
                    state.unsaved_queues.remove(&session.id);
                    return None;
                }
            }
            Err(reason) => {
                let before = prior.cloned();
                self.save_failed(state, &session.id, &reason);
                state.unsaved.entry(session.id.clone()).or_insert(before);
                if carried.is_some() {
                    state.unsaved_queues.insert(session.id.clone());
                    return None;
                }
            }
        }
        queue
    }

    /// Writes one chat: a new one whole, a known one as its transcript and loop state, with its queue when given.
    fn store(
        &self,
        session: &ChatSession,
        prior: Option<&ChatSession>,
        queue: Option<&[QueuedMessage]>,
    ) -> Result<(), String> {
        if is_temporary(session) {
            return Ok(());
        }
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        let chat = chat_of(session)?;
        let Some(prior) = prior else {
            // A row the owner did not read is never written over: a send must not replace a stored history.
            return match storage.create_chat_if_missing(&chat) {
                Ok(true) => Ok(()),
                Ok(false) => Err("A stored chat with this id was not read first.".to_owned()),
                Err(error) => Err(error.to_string()),
            };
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
                queue: queue.map(|queue| queue.iter().map(stored_item).collect()),
            })
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// A chat whose last save failed, as it stands here. Storage still has the version before it.
    pub(crate) fn unsaved_chat(&self, chat_id: &str) -> Option<Chat> {
        let state = self.lock();
        if !state.unsaved.contains_key(chat_id) {
            return None;
        }
        let session = state.manager.session(chat_id)?;
        chat_of(session)
            .inspect_err(|error| {
                tracing::error!(target: "agent.chats", chat_id, %error, "unsaved chat not read");
            })
            .ok()
    }

    /// Whether a chat whose save failed waits for its next try. The quit's flush always tries.
    fn retry_waits(state: &State, chat_id: &str, now: Instant) -> bool {
        let failing = state.unsaved.contains_key(chat_id) || state.unsaved_queues.contains(chat_id);
        failing && !state.closing && state.due.waiting(chat_id, now)
    }

    /// Sets the next try, and says so once for each run of failures.
    fn save_failed(&self, state: &mut State, chat_id: &str, reason: &str) {
        let retry = self.timing.clock.now() + SAVE_RETRY;
        state.due.retry(chat_id, retry);
        if state.unsaved.contains_key(chat_id) || state.unsaved_queues.contains(chat_id) {
            return;
        }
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
        let now = self.timing.clock.now();
        for chat_id in state.due.take_due(now) {
            let Some(session) = state.manager.session(&chat_id).cloned() else {
                continue;
            };
            if state.saved.get(&chat_id) == Some(&session) && !state.unsaved.contains_key(&chat_id)
            {
                continue;
            }
            self.save_chat(&mut state, &session, None);
            state.saved.insert(chat_id, session);
        }
        let wait = state.due.next_in(now);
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
        if !self.wait_for_view(&turn) {
            let outcome = if turn.signal.is_aborted() {
                TurnOutcome::Aborted
            } else {
                TurnOutcome::Failed(self.text("windowDidNotAnswer"))
            };
            return self.end(&turn, outcome);
        }
        let (has_context, spend) = {
            let state = self.lock();
            let view = state.manager.view();
            let workspace_id = state
                .manager
                .session(&turn.chat_id)
                .and_then(|session| session.workspace_id.clone())
                .unwrap_or_else(|| view.workspace_id.clone());
            let temporary = state
                .manager
                .session(&turn.chat_id)
                .is_some_and(is_temporary);
            let start = SpendStart {
                chat_id: turn.chat_id.clone(),
                workspace_id,
                model: turn.model.clone(),
                budgets: view.budgets.clone(),
                overridden: turn.options.over_budget,
                temporary,
            };
            let spend = TurnSpend::new(start, self.storage.clone(), self.launch.prices());
            (
                state.manager.chat_context(&turn.chat_id).is_some(),
                Arc::new(spend),
            )
        };
        // Retry on a reply the budget stopped is the person's "continue anyway", and holds for that one send.
        if turn.options.over_budget {
            tracing::info!(target: "agent.chats", chat_id = %turn.chat_id, model = %turn.model, "budget overridden");
        } else if let Some(stop) = spend.stop(&turn.model) {
            // As on "web", a stop during the check wins over what it found.
            let outcome = if turn.signal.is_aborted() {
                TurnOutcome::Aborted
            } else {
                TurnOutcome::OverBudget(stop.shown(&|key| self.text(key)))
            };
            return self.end(&turn, outcome);
        }
        let request = SetupRequest {
            chat_id: turn.chat_id.clone(),
            model: turn.model.clone(),
            is_retry: turn.options.is_retry,
            is_continuation: turn.options.is_continuation,
            resume_research_run_id: turn.options.resume_research_run_id.clone(),
            has_context,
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
                plan: session.and_then(plan_of),
                steering: self.steering(&turn),
                resume_research_run_id: turn.options.resume_research_run_id.clone(),
                spend: Arc::clone(&spend),
            }
        };
        let (request, build) = match self.launch.prepare(setup, start) {
            Ok(prepared) => prepared,
            Err(message) => return self.end(&turn, TurnOutcome::Failed(message)),
        };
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
        // Started under the lock, so the quit's flush either stops this run or comes first and it never starts.
        let mut state = self.lock();
        if state.closing || turn.signal.is_aborted() {
            drop(state);
            return self.end(&turn, TurnOutcome::Aborted);
        }
        let live = Live {
            turn: turn.clone(),
            children: Vec::new(),
            stopping: false,
            spend,
            heard: delta::Heard::default(),
        };
        state.live.insert(run_id.clone(), live);
        let started = self
            .runs
            .start_with(&run_id, &turn.chat_id, request, build, Some(hooks));
        if let Err(message) = started {
            state.live.remove(&run_id);
            drop(state);
            self.end(&turn, TurnOutcome::Failed(message));
        }
    }

    /// Waits for the window's first view, which holds the budgets; a turn checked without it would run with no limit.
    /// False when the window stays silent for as long as it may take to answer.
    fn wait_for_view(&self, turn: &Turn) -> bool {
        let started = Instant::now();
        let mut state = self.lock();
        while !state.configured {
            if turn.signal.is_aborted() || state.closing || started.elapsed() >= REPLY_WAIT {
                return false;
            }
            state = self
                .changed
                .wait_timeout(state, SLICE)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    /// Writes how a turn ended and starts what comes next.
    fn end(&self, turn: &Turn, outcome: TurnOutcome) {
        self.finish(turn, Finished::default(), outcome, None);
    }

    fn finish(&self, turn: &Turn, finished: Finished, outcome: TurnOutcome, grown: Option<i64>) {
        let mut state = self.lock();
        if state.closing {
            return;
        }
        let finished = Finished {
            message_id: turn.message_id.clone(),
            ..finished
        };
        state.finished.insert(turn.chat_id.clone(), finished);
        let mut ids = crate::ipc::api_server::new_id;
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
            (
                live.turn,
                live.spend,
                info.filter(|info| info.can_grow && current),
            )
        };
        let (turn, spend, cut) = cut;
        let grown = cut.and_then(|cut| self.window.next_window(&turn.model, &cut));
        // The loop ended on a stop in English; the reply shows the person's words for it.
        let ended = ended.map(|mut result| {
            let shown = result
                .budget_stop
                .as_deref()
                .and_then(|english| spend.shown(english, &|key| self.text(key)));
            if let Some(shown) = shown {
                result.budget_stop = Some(shown);
            }
            result
        });
        let finished = Finished {
            message_id: None,
            spend: Some(spend),
            metrics: ended
                .as_ref()
                .ok()
                .and_then(|result| serde_json::to_value(result.metrics.as_ref()?).ok()),
        };
        let outcome = match ended {
            Ok(result) => TurnOutcome::Finished(Box::new(turn_result(result))),
            Err(_) if turn.signal.is_aborted() => TurnOutcome::Aborted,
            Err(message) => TurnOutcome::Failed(message),
        };
        self.finish(&turn, finished, outcome, grown);
    }

    /// The notes the running turn reads at its next pass, the mode its next call runs in and the plan as the user left it.
    fn steering(&self, turn: &Turn) -> Steering {
        let me = self.me.clone();
        let chat_id = turn.chat_id.clone();
        let mode = Arc::new(move || {
            let turns = me.upgrade()?;
            turns.lock().manager.project_mode(&chat_id)
        });
        let plan = {
            let (me, turn) = (self.me.clone(), turn.clone());
            Arc::new(move || {
                let turns = me.upgrade()?;
                let state = turns.lock();
                let current = state.manager.is_latest(&turn);
                let session = state.manager.session(&turn.chat_id).filter(|_| current)?;
                plan_of(session)
            })
        };
        let me = self.me.clone();
        let turn = turn.clone();
        let notes = Arc::new(move || {
            let Some(turns) = me.upgrade() else {
                return Vec::new();
            };
            let mut state = turns.lock();
            if state.closing {
                return Vec::new();
            }
            let notes = state.manager.take_steering(&turn);
            turns.commit(&mut state);
            notes
        });
        Steering { notes, mode, plan }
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
        if let EventBody::Notice {
            notice,
            content,
            once_key,
        } = &event.body
        {
            return self.notice(&mut state, &turn, notice, content, once_key.as_deref());
        }
        if let EventBody::ToolResult { result } = &event.body {
            let patch = TurnPatch::ToolResult(result.clone());
            state.manager.patch_turn(&turn, patch, now_ms());
            return;
        }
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
            EventBody::StartContext { context } => Some(TurnPatch::StartContext(context.clone())),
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
        let body = match state.live.get_mut(&event.run_id) {
            Some(live) => live.heard.next(&event.body),
            None => event.body.clone(),
        };
        let mut sent = AgentEvent {
            run_id: event.run_id.clone(),
            chat_id: event.chat_id.clone(),
            body,
            revision: event.revision,
            message_id: event.message_id.clone(),
        };
        if let Some(patch) = patch {
            state.manager.patch_turn(&turn, patch, now_ms());
            let at = self.timing.clock.now() + self.timing.save;
            state.due.mark(&turn.chat_id, at);
            sent.revision = Some(state.bump(&turn.chat_id));
            sent.message_id = turn.message_id.clone();
            self.changed.notify_all();
        }
        self.outbox.agent(&sent);
    }

    /// Sends the window a run's whole reply at once: a turn that waits on the user may send nothing more.
    fn resend(&self, state: &mut State, run_id: &str) {
        let Some(live) = state.live.get_mut(run_id) else {
            return;
        };
        if !state.manager.is_latest(&live.turn) {
            return;
        }
        let Some(body) = live.heard.whole() else {
            return;
        };
        let turn = live.turn.clone();
        self.outbox.agent(&AgentEvent {
            run_id: run_id.to_owned(),
            revision: Some(state.bump(&turn.chat_id)),
            chat_id: turn.chat_id,
            body,
            message_id: turn.message_id,
        });
    }

    /// Writes a running turn's notice into its chat, which sees it whole. A line shown once per chat is marked only
    /// once it was written, and a turn that is no longer the newest writes nothing.
    fn notice(
        &self,
        state: &mut State,
        turn: &Turn,
        notice: &str,
        content: &str,
        once_key: Option<&str>,
    ) {
        let once = once_key.map(|key| (turn.chat_id.clone(), key.to_owned()));
        if !state.manager.is_latest(turn)
            || once
                .as_ref()
                .is_some_and(|once| state.shown_once.contains(once))
        {
            return;
        }
        let patch = TurnPatch::Notice {
            id: crate::ipc::api_server::new_id(),
            notice: notice.to_owned(),
            content: content.to_owned(),
        };
        state.manager.patch_turn(turn, patch, now_ms());
        state.shown_once.extend(once);
        self.commit(state);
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

/// Runs `work` on a named thread. False when the thread could not start.
fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    let spawned = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work);
    if let Err(error) = &spawned {
        tracing::error!(target: "agent.chats", %error, name, "chat work did not start");
    }
    spawned.is_ok()
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_millis() as f64)
}

/// Whether a chat is temporary (kept in memory only and never written to SQLite).
fn is_temporary(session: &ChatSession) -> bool {
    session.extra.get("temporary").and_then(Value::as_bool) == Some(true)
}

#[cfg(test)]
mod tests;
