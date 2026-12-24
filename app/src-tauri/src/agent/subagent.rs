//! `run_subagent` in the app: the slots child runs wait for, the children the user can stop or message, and the host
//! that runs each child on its own thread while the parent turn waits and shows its progress.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use draggy_agent::agent_loop::{
    AgentResult, ApprovalAnswer, ApprovalRequest, CommandPlaces, Engine, GenerationMetrics,
    MessageRefs, ModelClient, ModelProfile, PlanItem, Ports, TailNotes, ToolAccess, TurnError,
    TurnEvent, TurnHost, TurnObserver, TurnRequest, run_turn,
};
use draggy_agent::permissions::{Grant, PermissionMode, rules_in_worktree};
use draggy_agent::resume::SearchStep;
use draggy_agent::skills::SkillReader;
use draggy_agent::subagent::{
    CancelOutcome, ChildRunResult, ChildRunSpec, ChildTurn, ChildTurns, SlotScheduler,
    SubagentHost, SubagentStatus, SubagentUpdate, run_child_loop,
};
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::{TextLookup, ToolRegistry};

use super::RunContext;
use super::events::{EventBody, EventEmitter};
use super::host::{AppClock, AppIdSource, AppText, Steering, WindowPlaces};
use super::prompts::PromptBroker;
use super::spend::TurnSpend;
use super::tools::listed;

/// How long a queued child waits before it looks for a stop again; a release or a stop wakes it sooner.
const SLOT_POLL: Duration = Duration::from_millis(50);

/// The slots every chat's children share: read-only children overlap up to their limit, one that may edit runs alone.
#[derive(Default)]
pub struct SlotPool {
    state: Mutex<PoolState>,
    wake: Condvar,
}

#[derive(Default)]
struct PoolState {
    scheduler: SlotScheduler,
    /// Children the scheduler started whose waiters have not yet seen it.
    admitted: HashSet<u64>,
}

impl PoolState {
    /// Notes the children that start now. True when any did, so their waiters need waking.
    fn admit(&mut self, started: Vec<u64>) -> bool {
        let any = !started.is_empty();
        self.admitted.extend(started);
        any
    }
}

impl SlotPool {
    fn state(&self) -> MutexGuard<'_, PoolState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a slot. `None` when `cancel` stops the child first, which then holds no slot.
    pub fn acquire(
        self: &Arc<Self>,
        read_only: bool,
        limit: usize,
        cancel: &CancelSignal,
    ) -> Option<SlotGuard> {
        let mut state = self.state();
        let (id, started) = state.scheduler.enqueue(read_only, limit);
        if state.admit(started) {
            self.wake.notify_all();
        }
        loop {
            if cancel.is_aborted() {
                let (outcome, started) = state.scheduler.cancel(id);
                let mut woke = state.admit(started);
                if outcome == CancelOutcome::Running {
                    state.admitted.remove(&id);
                    let started = state.scheduler.release(id);
                    woke |= state.admit(started);
                }
                if woke {
                    self.wake.notify_all();
                }
                return None;
            }
            if state.admitted.remove(&id) {
                return Some(SlotGuard {
                    pool: Arc::clone(self),
                    id,
                });
            }
            state = self
                .wake
                .wait_timeout(state, SLOT_POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Wakes every waiter to look for its stop at once.
    pub fn wake_waiters(&self) {
        let _state = self.state();
        self.wake.notify_all();
    }

    /// Children running and waiting, for tests.
    pub fn counts(&self) -> (usize, usize) {
        let state = self.state();
        (state.scheduler.running(), state.scheduler.waiting())
    }
}

/// A slot a child holds. Dropping it, even while unwinding, hands the slot on.
pub struct SlotGuard {
    pool: Arc<SlotPool>,
    id: u64,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let mut state = self.pool.state();
        state.admitted.remove(&self.id);
        let started = state.scheduler.release(self.id);
        state.admit(started);
        self.pool.wake.notify_all();
    }
}

struct ActiveChild {
    parent_run_id: String,
    child_run_id: String,
    cancel: CancelSignal,
    /// Messages the user sent that no child turn took yet.
    inbox: Vec<String>,
    /// The parent run's events, where the child's card is.
    events: EventEmitter,
}

impl ActiveChild {
    fn show(&self, step_id: &str, active: bool) {
        self.events.emit(EventBody::SubagentState {
            step_id: step_id.to_owned(),
            active,
            pending: self.inbox.clone(),
        });
    }
}

/// The children queued or running in every run, by the id of the step that shows each one.
#[derive(Default)]
pub struct SubagentRegistry {
    children: Mutex<HashMap<String, ActiveChild>>,
}

impl SubagentRegistry {
    fn children(&self) -> MutexGuard<'_, HashMap<String, ActiveChild>> {
        self.children.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A child queued: from now on the user can stop or message it.
    pub fn register(
        &self,
        parent_run_id: &str,
        step_id: &str,
        child_run_id: &str,
        cancel: CancelSignal,
        events: EventEmitter,
    ) {
        let child = ActiveChild {
            parent_run_id: parent_run_id.to_owned(),
            child_run_id: child_run_id.to_owned(),
            cancel,
            inbox: Vec::new(),
            events,
        };
        let mut children = self.children();
        child.show(step_id, true);
        children.insert(step_id.to_owned(), child);
    }

    /// Stops one child, queued or running, and its open approvals. The parent turn goes on.
    pub fn stop(&self, step_id: &str, slots: &SlotPool, prompts: &PromptBroker) -> bool {
        let Some(child_run_id) = self.children().get(step_id).map(|child| {
            child.cancel.abort();
            child.child_run_id.clone()
        }) else {
            return false;
        };
        slots.wake_waiters();
        prompts.cancel_for(&child_run_id);
        true
    }

    /// Stops every child of a parent run that is stopping or over.
    pub fn stop_for_parent(&self, parent_run_id: &str, slots: &SlotPool, prompts: &PromptBroker) {
        let stopped: Vec<String> = self
            .children()
            .values()
            .filter(|child| child.parent_run_id == parent_run_id)
            .map(|child| {
                child.cancel.abort();
                child.child_run_id.clone()
            })
            .collect();
        if stopped.is_empty() {
            return;
        }
        slots.wake_waiters();
        for child_run_id in stopped {
            prompts.cancel_for(&child_run_id);
        }
    }

    /// Queues a message for the child's next model request. False when it ended, was stopped, or the text is empty.
    pub fn message(&self, step_id: &str, text: &str) -> bool {
        let message = text.trim();
        let mut children = self.children();
        let Some(child) = children
            .get_mut(step_id)
            .filter(|child| !message.is_empty() && !child.cancel.is_aborted())
        else {
            return false;
        };
        child.inbox.push(message.to_owned());
        child.show(step_id, true);
        true
    }

    /// Hands over the child's queued messages once each. `show_inbox` shows the emptied inbox on the parent's thread.
    pub fn take_messages(&self, step_id: &str) -> Vec<String> {
        self.children()
            .get_mut(step_id)
            .map(|child| std::mem::take(&mut child.inbox))
            .unwrap_or_default()
    }

    /// Shows a running child's messages as they are now.
    fn show_inbox(&self, step_id: &str) {
        if let Some(child) = self.children().get(step_id) {
            child.show(step_id, true);
        }
    }

    /// The child ended: it takes no more stops or messages, and its open approvals close.
    pub fn finish(&self, step_id: &str, prompts: &PromptBroker) {
        let Some(mut child) = self.children().remove(step_id) else {
            return;
        };
        // A parent that unwinds leaves its child running, and the run's own stop no longer finds it here.
        child.cancel.abort();
        prompts.cancel_for(&child.child_run_id);
        child.inbox.clear();
        child.show(step_id, false);
    }

    pub fn is_empty(&self) -> bool {
        self.children().is_empty()
    }
}

/// The parts of one child run, built on its own thread. The tools come unfiltered; the host narrows them to the child.
pub struct ChildParts {
    pub model: Box<dyn ModelClient>,
    pub engine: Box<dyn Engine>,
    pub skills: Box<dyn SkillReader>,
    pub tools: ToolRegistry,
    pub refs: Box<dyn MessageRefs>,
}

/// Builds a child's parts from its own run context, whose cancel is the child's, in its own place when it has one.
pub type BuildChild = Arc<dyn Fn(&RunContext, Option<&ChildPlace>) -> ChildParts + Send + Sync>;

/// Where a child that asked for a worktree works: the worktree's workspace and folder, on its own branch.
pub struct ChildPlace {
    pub workspace_id: String,
    pub root: PathBuf,
    pub branch: String,
    /// Gives the worktree's lock back once the child ends.
    pub release: Option<Box<dyn FnOnce() + Send>>,
}

/// Makes a child's worktree from its label, or says why it could not.
pub type PlaceChild = Arc<dyn Fn(&str) -> Result<ChildPlace, String> + Send + Sync>;

/// What a parent turn's children are made from.
#[derive(Clone)]
pub struct Children {
    pub build: BuildChild,
    pub text: AppText,
    /// Nobody is there to answer, as for a scheduled task.
    pub unattended: bool,
    /// The window's probe of each tier model other than the parent's, by name.
    pub profiles: HashMap<String, ModelProfile>,
    /// The parent turn's budget and prices, which its children spend from.
    pub spend: Option<Arc<TurnSpend>>,
    /// Where a child hears of a mode switch, as its parent does.
    pub steering: Option<Steering>,
    /// Makes a worktree for a child that asks for one; without it the child is refused.
    pub place: Option<PlaceChild>,
}

/// Runs a parent turn's children, each on its own thread, for `Ports::subagents`.
pub struct AppSubagentHost<'a> {
    pub run: RunContext,
    pub slots: Arc<SlotPool>,
    pub subagents: Arc<SubagentRegistry>,
    pub children: Children,
    /// The parent's request, which each child's turns start from.
    pub request: &'a TurnRequest,
}

/// What a child's thread sends the parent's, in the order the child did it.
enum ChildMessage {
    Update(SubagentUpdate),
    /// The child took its messages, after the rows sent before.
    Taken,
    Finished(ChildRunResult),
}

/// Takes a child's registration back however its run ends, the parent unwinding included.
struct Registered<'a> {
    subagents: &'a SubagentRegistry,
    prompts: &'a PromptBroker,
    step_id: &'a str,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        self.subagents.finish(self.step_id, self.prompts);
    }
}

impl SubagentHost for AppSubagentHost<'_> {
    fn run(
        &mut self,
        spec: ChildRunSpec,
        on_update: &mut dyn FnMut(SubagentUpdate),
    ) -> ChildRunResult {
        let step_id = spec.step_id.clone();
        let child_run_id = format!("{}:sub:{step_id}", self.run.run_id);
        // Registered before it waits, so a queued child can be stopped or messaged.
        self.subagents.register(
            &self.run.run_id,
            &step_id,
            &child_run_id,
            spec.cancel.clone(),
            self.run.events.clone(),
        );
        let _registered = Registered {
            subagents: &self.subagents,
            prompts: &self.run.prompts,
            step_id: &step_id,
        };
        let Some(_slot) = self.slots.acquire(spec.read_only, spec.slots, &spec.cancel) else {
            return ChildRunResult::stopped_before_start();
        };
        let model = spec.model.clone();
        self.run.events.emit(EventBody::ChildRun {
            model: model.clone(),
            active: true,
        });
        let child = ChildThread {
            id_prefix: format!("{}-sub-{step_id}", self.run.run_id),
            run: RunContext {
                run_id: child_run_id,
                cancel: spec.cancel.clone(),
                ..self.run.clone()
            },
            subagents: Arc::clone(&self.subagents),
            children: self.children.clone(),
            request: self.request.clone(),
        };
        let (sender, messages) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name(format!("agent-subagent-{step_id}"))
            .spawn(move || child.run(&spec, &sender));
        let ended = match spawned {
            Ok(thread) => {
                let mut ended = None;
                for message in messages {
                    match message {
                        ChildMessage::Update(update) => on_update(update),
                        ChildMessage::Taken => self.subagents.show_inbox(&step_id),
                        ChildMessage::Finished(result) => ended = Some(result),
                    }
                }
                let _ = thread.join();
                ended.unwrap_or_else(|| failed("it stopped on an internal error."))
            }
            Err(error) => failed(&format!("it could not start: {error}")),
        };
        self.run.events.emit(EventBody::ChildRun {
            model,
            active: false,
        });
        ended
    }
}

fn failed(why: &str) -> ChildRunResult {
    ChildRunResult {
        status: SubagentStatus::Failed,
        summary: format!("The subagent failed: {why}"),
        ..ChildRunResult::default()
    }
}

/// What a child's thread owns.
struct ChildThread {
    /// Starts every id the child makes, so its approvals and steps never meet the parent's or a sibling's.
    id_prefix: String,
    /// The child's own run: its id, for its approvals and commands, and its cancel. Events go to the parent's run.
    run: RunContext,
    subagents: Arc<SubagentRegistry>,
    children: Children,
    request: TurnRequest,
}

impl ChildThread {
    /// Runs the child to its end. A panic drops `sender` unsent, which the parent reads as a failed child.
    fn run(self, spec: &ChildRunSpec, sender: &mpsc::Sender<ChildMessage>) {
        let mut place = None;
        if spec.worktree {
            let made = match &self.children.place {
                Some(make) => make(&spec.label),
                None => Err("worktrees are not available here.".to_string()),
            };
            match made {
                Ok(made) => place = Some(made),
                Err(reason) => {
                    let _ =
                        sender.send(ChildMessage::Finished(ChildRunResult::no_worktree(&reason)));
                    return;
                }
            }
        }
        let mut turns = self.turns(spec, place.as_ref(), sender.clone());
        let mut result = run_child_loop(spec, &mut turns, &mut |update| {
            let _ = sender.send(ChildMessage::Update(update));
        });
        drop(turns);
        if let Some(mut place) = place {
            result = result.with_worktree_note(&place.branch);
            if let Some(release) = place.release.take() {
                release();
            }
        }
        let _ = sender.send(ChildMessage::Finished(result));
    }

    fn turns(
        &self,
        spec: &ChildRunSpec,
        place: Option<&ChildPlace>,
        sender: mpsc::Sender<ChildMessage>,
    ) -> AppChildTurns {
        let parts = (self.children.build)(&self.run, place);
        let tools = parts
            .tools
            .with_allowed_groups(spec.groups.clone())
            .with_read_only(spec.read_only_tools);
        let mut request = child_request(
            &self.request,
            spec,
            self.children.profiles.get(&spec.model),
            &tools,
        );
        if let Some(place) = place {
            let root = place.root.to_string_lossy().into_owned();
            let project = request.environment.project_root.replace(root.clone());
            if let Some(permission) = &mut request.permission {
                permission.rules = rules_in_worktree(&permission.rules, &root, project.as_deref());
            }
        }
        AppChildTurns {
            model: parts.model,
            engine: parts.engine,
            skills: parts.skills,
            tools,
            refs: parts.refs,
            request,
            notes: TailNotes::default(),
            spend: self.children.spend.clone(),
            host: ChildTurnHost {
                text: self.children.text.clone(),
                unattended: self.children.unattended,
                prompts: Arc::clone(&self.run.prompts),
                events: self.run.events.clone(),
                child_run_id: self.run.run_id.clone(),
                cancel: spec.cancel.clone(),
                subagents: Arc::clone(&self.subagents),
                step_id: spec.step_id.clone(),
                sender,
                places: WindowPlaces::new(&self.run, &self.id_prefix, spec.cancel.clone()),
                spend: self.children.spend.clone(),
                steering: self.children.steering.clone(),
                model: spec.model.clone(),
                parent_spent: None,
            },
            ids: AppIdSource {
                prefix: self.id_prefix.clone(),
                next: 0,
            },
        }
    }
}

/// The request each of a child's turns starts from: the parent's, on the child's model, tools, permission and place.
fn child_request(
    parent: &TurnRequest,
    spec: &ChildRunSpec,
    profile: Option<&ModelProfile>,
    tools: &ToolRegistry,
) -> TurnRequest {
    let mut request = parent.clone();
    if spec.model != spec.parent_model {
        if let Some(profile) = profile {
            request.profile = profile.clone();
        }
        request.profile.model = spec.model.clone();
    }
    // A model in slow mode keeps its own lower cap.
    request.profile.loop_limit = Some(
        request
            .profile
            .loop_limit
            .map_or(spec.loop_limit, |own| own.min(spec.loop_limit)),
    );
    let (definitions, prompt_tools) = listed(tools);
    request.tools = Vec::new();
    request.prompt_tools = Vec::new();
    match request.profile.tool_access {
        ToolAccess::Native => request.tools = definitions,
        ToolAccess::Text => request.prompt_tools = prompt_tools,
        ToolAccess::Unavailable => {}
    }
    request.messages = Vec::new();
    request.is_continuation = false;
    request.seed = None;
    request.compaction = None;
    request.context_base = None;
    // A child never gets browser tools, so it is not told where to set the browser up.
    request.environment.browser_absence = None;
    request.permission = Some(spec.permission.clone());
    request.subagent = spec.child_config();
    request
}

struct AppChildTurns {
    model: Box<dyn ModelClient>,
    engine: Box<dyn Engine>,
    skills: Box<dyn SkillReader>,
    tools: ToolRegistry,
    refs: Box<dyn MessageRefs>,
    request: TurnRequest,
    notes: TailNotes,
    spend: Option<Arc<TurnSpend>>,
    host: ChildTurnHost,
    ids: AppIdSource,
}

impl ChildTurns for AppChildTurns {
    fn run_turn(
        &mut self,
        turn: ChildTurn<'_>,
        on_steps: &mut dyn FnMut(&[SearchStep]),
    ) -> Result<AgentResult, TurnError> {
        let mut request = self.request.clone();
        request.messages = turn.conversation.to_vec();
        self.host.parent_spent = turn.parent_spent.cloned();
        let mut observer = ChildObserver { on_steps };
        let clock = AppClock(Instant::now());
        let ports = Ports {
            model: self.model.as_mut(),
            engine: self.engine.as_mut(),
            skills: self.skills.as_mut(),
            tools: &mut self.tools,
            host: &mut self.host,
            observer: &mut observer,
            refs: self.refs.as_mut(),
            ids: &mut self.ids,
            clock: &clock,
            cancel: &turn.spec.cancel,
            subagents: None,
        };
        let ended = run_turn(&request, &mut self.notes, ports);
        // A child on another model gets its own row as each of its turns ends, so the next check counts it.
        if let (Ok(result), Some(spend)) = (&ended, &self.spend)
            && let Some(metrics) = result.metrics.as_ref()
            && turn.spec.model != turn.spec.parent_model
        {
            spend.child_ended(&GenerationMetrics {
                model: turn.spec.model.clone(),
                ..metrics.clone()
            });
        }
        ended
    }

    fn take_messages(&mut self) -> Vec<String> {
        self.host.take_messages()
    }

    fn check_budget(&mut self, model: &str) -> Option<String> {
        self.spend.as_ref()?.check(model, &[])
    }

    fn pass_budget(&mut self, model: &str, spent: &[GenerationMetrics]) -> Option<String> {
        self.spend.as_ref()?.pass(model, spent)
    }

    fn next_id(&mut self) -> String {
        draggy_agent::agent_loop::IdSource::next_id(&mut self.ids)
    }
}

/// The person a child turn asks, through the parent's card. What they grant the child stays in the child.
struct ChildTurnHost {
    text: AppText,
    unattended: bool,
    prompts: Arc<PromptBroker>,
    /// The parent run's events, so the approval shows on the child's card.
    events: EventEmitter,
    /// The approvals wait under the child's run, so stopping it closes only its own.
    child_run_id: String,
    cancel: CancelSignal,
    subagents: Arc<SubagentRegistry>,
    step_id: String,
    /// The parent's thread, which shows a taken message after the rows the child sent before it.
    sender: mpsc::Sender<ChildMessage>,
    /// The parent's window, so a child's commands go where the parent's do.
    places: WindowPlaces,
    spend: Option<Arc<TurnSpend>>,
    steering: Option<Steering>,
    /// The child's model, which its own passes are priced on.
    model: String,
    /// What the parent had spent when this child turn began, its earlier same-model turns included.
    parent_spent: Option<GenerationMetrics>,
}

impl ChildTurnHost {
    fn take_messages(&self) -> Vec<String> {
        let messages = self.subagents.take_messages(&self.step_id);
        if !messages.is_empty() {
            let _ = self.sender.send(ChildMessage::Taken);
        }
        messages
    }
}

impl TurnHost for ChildTurnHost {
    fn text(&self, key: &str) -> String {
        self.text.text(key)
    }

    fn can_ask(&self) -> bool {
        !self.unattended
    }

    fn request_approval(&mut self, request: &ApprovalRequest) -> Option<ApprovalAnswer> {
        let events = &self.events;
        self.prompts
            .approval(&self.child_run_id, &request.id, &self.cancel, || {
                events.emit(EventBody::approval(request))
            })
    }

    fn on_grant(&mut self, _grant: &Grant) {}

    fn get_plan(&mut self) -> Option<Vec<PlanItem>> {
        None
    }

    fn on_plan(&mut self, _items: &[PlanItem]) {}

    fn take_steering(&mut self) -> Vec<String> {
        self.take_messages()
    }

    fn permission_mode(&mut self) -> Option<PermissionMode> {
        self.steering
            .as_ref()
            .and_then(|steering| (steering.mode)())
    }

    fn command_places(&mut self) -> Option<&mut dyn CommandPlaces> {
        Some(&mut self.places)
    }

    // The child's passes count with the parent's so far, as `loop.ts` builds the child's `passBudget`.
    fn pass_budget(&mut self, sending: &str, spent: &[GenerationMetrics]) -> Option<String> {
        let spend = self.spend.as_ref()?;
        let own = spent.iter().map(|metrics| GenerationMetrics {
            model: self.model.clone(),
            ..metrics.clone()
        });
        let all: Vec<GenerationMetrics> = self.parent_spent.iter().cloned().chain(own).collect();
        spend.pass(sending, &all)
    }
}

/// Hands a child turn's timeline on to the parent's card.
struct ChildObserver<'a> {
    on_steps: &'a mut dyn FnMut(&[SearchStep]),
}

impl TurnObserver for ChildObserver<'_> {
    fn on_events(&mut self, events: &[TurnEvent]) {
        for event in events {
            match event {
                TurnEvent::Steps(steps) => (self.on_steps)(steps),
                TurnEvent::Patch(patch) => (self.on_steps)(&patch.steps),
                _ => {}
            }
        }
    }
}
