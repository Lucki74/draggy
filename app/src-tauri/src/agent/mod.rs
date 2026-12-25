//! The agent loop of `draggy-agent`, hosted in the app. Each turn runs on its own named thread, since the loop blocks
//! on the model, the user and the tools; `Runs` starts, tracks and stops them.

pub mod browser;
pub mod chats;
pub mod commands;
pub mod engine;
pub mod events;
pub mod hooks;
pub mod host;
pub mod media;
pub mod model;
pub mod prompts;
pub mod spend;
pub mod subagent;
pub mod tools;

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use draggy_agent::agent_loop::{
    AgentResult, Engine, MessageRefs, ModelClient, ModelProfile, PlanItem, Ports, TailNotes,
    ToolRuntime, TurnError, TurnHost, TurnRequest,
};
use draggy_agent::hook_runner::HookRunner;
use draggy_agent::retry::run_turn_with_quiet_retry;
use draggy_agent::skills::SkillReader;
use draggy_agent::subagent::SubagentHost;
use draggy_agent::task_manager::CancelSignal;
use serde_json::{Map, Value};
use tauri::AppHandle;

use engine::{AppEngine, AppLocalEngine, Windows};
use events::{EventBody, EventEmitter, EventSink};
use hooks::TurnHooks;

use crate::ipc::research::{ResumedRun, Sessions};
use host::{
    AppClock, AppIdSource, AppMessageRefs, AppSkillReader, AppText, AppTurnHost, Steering,
    WindowPlaces,
};
use model::{ErrorText, GatewayModelClient};
use prompts::PromptBroker;
use subagent::{AppSubagentHost, ChildParts, Children, SlotPool, SubagentRegistry};
use tools::ToolSetup;

/// How finely a quiet retry's wait looks for a stop.
const PAUSE_SLICE: Duration = Duration::from_millis(50);

/// What the parts of one run share with the supervisor.
#[derive(Clone)]
pub struct RunContext {
    pub run_id: String,
    pub chat_id: String,
    pub cancel: CancelSignal,
    pub prompts: Arc<PromptBroker>,
    pub events: EventEmitter,
    pub windows: Arc<Mutex<Windows>>,
    /// Set by the browser tools, so stopping the run also stops the browser's action.
    pub browser_used: Arc<AtomicBool>,
}

/// The ports a run is made of. They are built on the run's own thread, so none has to be `Send`.
pub struct TurnParts {
    pub model: Box<dyn ModelClient>,
    pub engine: Box<dyn Engine>,
    pub skills: Box<dyn SkillReader>,
    pub tools: Box<dyn ToolRuntime>,
    pub host: Box<dyn TurnHost>,
    pub refs: Box<dyn MessageRefs>,
    /// What the turn's subagents are made from; without it `run_subagent` says they are not available.
    pub children: Option<Children>,
}

/// Builds a run's parts once its thread has started.
pub type BuildParts = Box<dyn FnOnce(&RunContext) -> TurnParts + Send>;

/// What the window sends beside the turn's request.
#[derive(Default)]
pub struct HostOptions {
    pub tools: ToolSetup,
    /// The words of the user's language, by key.
    pub text: AppText,
    /// The docs' error page in the user's language.
    pub error_page: String,
    /// Sampling settings sent with each request, such as `temperature`.
    pub sampling: Map<String, Value>,
    /// The chat's plan as the window holds it.
    pub plan: Option<Vec<PlanItem>>,
    /// The window's probe of each subagent tier model other than the turn's, by name.
    pub tier_profiles: HashMap<String, ModelProfile>,
    /// Where the notes the user adds while the turn runs are read from.
    pub steering: Option<Steering>,
    /// The turn's hooks. Its subagents' tool calls run them too.
    pub hooks: Option<hooks::HookSetup>,
    /// The research run the turn carries on, shared with the research channels. Without one a run it starts gets a
    /// slot of its own.
    pub research: Option<crate::ipc::research::ResumedRun>,
    /// The turn's budget and prices, shared with its children.
    pub spend: Option<Arc<spend::TurnSpend>>,
}

/// The parts of a turn in the app: the in-process gateway, the app's engine, skills and tools, and the window.
pub fn app_parts(app: &AppHandle, options: HostOptions) -> BuildParts {
    let app = app.clone();
    Box::new(move |run: &RunContext| {
        let serve = crate::chat_gateway::production_serve(app.clone());
        let port = crate::chat_gateway::engine_port(app.clone());
        let project = options.tools.project_root.clone();
        let children = Children {
            build: child_parts(&app, &options),
            text: options.text.clone(),
            unattended: options.tools.unattended,
            profiles: options.tier_profiles.clone(),
            spend: options.spend.clone(),
            steering: options.steering.clone(),
            place: crate::ipc::worktree::child_place(&app, &options.tools),
        };
        TurnParts {
            model: Box::new(GatewayModelClient {
                serve: Arc::clone(&serve),
                port: Arc::clone(&port),
                cancel: run.cancel.clone(),
                sampling: options.sampling,
                errors: ErrorText {
                    text: options.text.clone(),
                    page: options.error_page.clone(),
                },
            }),
            engine: Box::new(AppEngine {
                windows: Arc::clone(&run.windows),
                local: Box::new(AppLocalEngine { app: app.clone() }),
                serve,
                port,
                cancel: run.cancel.clone(),
            }),
            skills: Box::new(AppSkillReader(tools::skill_source(&app, project))),
            tools: Box::new(tools::app_registry(
                &app,
                &options.tools,
                run,
                options.text.clone(),
                Some(options.research.map(ResumedRun::claim).unwrap_or_default()),
            )),
            host: Box::new(AppTurnHost {
                inbox: Some(task_inbox(&app, &run.chat_id)),
                hooks: options.hooks.map(|setup| {
                    let runner = HookRunner::new(setup.set.clone());
                    turn_hooks(&app, setup, runner, run, options.text.clone())
                }),
                text: options.text,
                unattended: options.tools.unattended,
                prompts: Arc::clone(&run.prompts),
                events: run.events.clone(),
                cancel: run.cancel.clone(),
                plan: options.plan,
                steering: options.steering,
                places: WindowPlaces::new(run, &run.run_id, run.cancel.clone()),
                spend: options.spend,
            }),
            refs: Box::new(AppMessageRefs),
            children: Some(children),
        }
    })
}

/// What the chat's background tasks reported since the turn last looked.
fn task_inbox(app: &AppHandle, chat_id: &str) -> host::TaskInbox {
    let app = app.clone();
    let chat_id = chat_id.to_owned();
    Box::new(move || crate::ipc::terminals::tasks_manager(&app).take_inbox(&chat_id))
}

/// The hooks of run `run`, each run in the project's folder or the chat's own.
fn turn_hooks(
    app: &AppHandle,
    setup: hooks::HookSetup,
    runner: HookRunner,
    run: &RunContext,
    text: AppText,
) -> TurnHooks {
    let app = app.clone();
    let workspace_id = setup.workspace_id;
    let chat_id = run.chat_id.clone();
    let root = move || {
        let root =
            crate::ipc::hooks::hook_root(&app, &workspace_id, &chat_id, workspace_id.is_empty());
        tauri::async_runtime::block_on(root)
    };
    TurnHooks {
        runner,
        root: Box::new(root),
        chat_id: run.chat_id.clone(),
        cwd: setup.cwd,
        permission_mode: setup.permission_mode,
        cancel: run.cancel.clone(),
        text,
        events: run.events.clone(),
    }
}

/// A child's parts in the app: its own gateway client, engine and tools, which stop with the child.
fn child_parts(app: &AppHandle, options: &HostOptions) -> subagent::BuildChild {
    let app = app.clone();
    let setup = options.tools.clone();
    let hooks = options.hooks.clone();
    let text = options.text.clone();
    let sampling = options.sampling.clone();
    let errors = ErrorText {
        text: options.text.clone(),
        page: options.error_page.clone(),
    };
    Arc::new(
        move |run: &RunContext, place: Option<&subagent::ChildPlace>| {
            let serve = crate::chat_gateway::production_serve(app.clone());
            let port = crate::chat_gateway::engine_port(app.clone());
            let mut setup = setup.clone();
            if let Some(place) = place {
                setup.workspace_id = place.workspace_id.clone();
                setup.project_root = Some(place.root.clone());
            }
            // They run in the chat's folder, where their scripts are, and are told the worktree the child works in.
            let hooks = hooks.clone().map(|mut hooks| {
                if let Some(place) = place {
                    hooks.cwd = place.root.to_string_lossy().into_owned();
                }
                let runner = HookRunner::for_child(hooks.set.clone());
                turn_hooks(&app, hooks, runner, run, text.clone())
            });
            ChildParts {
                model: Box::new(GatewayModelClient {
                    serve: Arc::clone(&serve),
                    port: Arc::clone(&port),
                    cancel: run.cancel.clone(),
                    sampling: sampling.clone(),
                    errors: errors.clone(),
                }),
                engine: Box::new(AppEngine {
                    windows: Arc::clone(&run.windows),
                    local: Box::new(AppLocalEngine { app: app.clone() }),
                    serve,
                    port,
                    cancel: run.cancel.clone(),
                }),
                skills: Box::new(AppSkillReader(tools::skill_source(
                    &app,
                    setup.project_root.clone(),
                ))),
                tools: tools::app_registry_for_child(&app, &setup, run, text.clone()),
                refs: Box::new(AppMessageRefs),
                hooks,
            }
        },
    )
}

struct Active {
    chat_id: String,
    cancel: CancelSignal,
    browser_used: Arc<AtomicBool>,
}

#[derive(Default)]
struct Tables {
    runs: HashMap<String, Active>,
    /// The run each chat has going.
    chats: HashMap<String, String>,
    /// Each chat's stamped time notes, kept across its turns so a local engine's cached prefix holds.
    tail_notes: HashMap<String, TailNotes>,
}

/// What a run that drove the browser pane does to it as it stops or ends.
pub trait BrowserHooks: Send + Sync {
    /// Stops the action the browser is taking.
    fn stop(&self);
    /// Takes the agent's frame off the pane once the run is over.
    fn release(&self);
}

/// The app's browser pane.
pub struct AppBrowser(pub AppHandle);

impl BrowserHooks for AppBrowser {
    fn stop(&self) {
        crate::ipc::browser::abort_agent_action(&self.0);
    }

    fn release(&self) {
        crate::ipc::browser::release_agent(&self.0);
    }
}

/// Called on the run's thread once the turn is over, before its last event goes out.
pub type OnEnd = Box<dyn FnOnce(Result<AgentResult, String>) + Send>;

/// What a run reports to, besides the app's own event sink: set by the owner of the chat's turns.
pub struct RunHooks {
    pub sink: Arc<dyn EventSink>,
    /// Stops the run along with the turn its owner keeps, so one stop reaches both.
    pub cancel: CancelSignal,
    pub on_end: OnEnd,
}

/// Every turn the app is running.
pub struct Runs {
    prompts: Arc<PromptBroker>,
    slots: Arc<SlotPool>,
    subagents: Arc<SubagentRegistry>,
    sink: Arc<dyn EventSink>,
    windows: Arc<Mutex<Windows>>,
    browser: Box<dyn BrowserHooks>,
    tables: Mutex<Tables>,
    /// Told whenever a run ends, for a turn waiting for its chat's last one to let go.
    released: Condvar,
}

impl Runs {
    pub fn new(sink: Arc<dyn EventSink>, browser: Box<dyn BrowserHooks>) -> Self {
        Self {
            prompts: Arc::default(),
            slots: Arc::default(),
            subagents: Arc::default(),
            sink,
            windows: Arc::default(),
            browser,
            tables: Mutex::default(),
            released: Condvar::new(),
        }
    }

    fn tables(&self) -> MutexGuard<'_, Tables> {
        self.tables.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn prompts(&self) -> &Arc<PromptBroker> {
        &self.prompts
    }

    /// Stops the subagent shown by `step_id`, leaving its parent turn running. False when it already ended.
    pub fn stop_subagent(&self, step_id: &str) -> bool {
        self.subagents.stop(step_id, &self.slots, &self.prompts)
    }

    /// Queues a message for the running subagent shown by `step_id`. False when it ended or the text is empty.
    pub fn message_subagent(&self, step_id: &str, text: &str) -> bool {
        self.subagents.message(step_id, text)
    }

    /// Whether `target`, a run or a chat, has a turn going.
    pub fn is_running(&self, target: &str) -> bool {
        let tables = self.tables();
        tables.runs.contains_key(target) || tables.chats.contains_key(target)
    }

    /// Starts a turn for `chat_id` on its own thread. A chat runs one turn at a time.
    pub fn start(
        self: &Arc<Self>,
        run_id: &str,
        chat_id: &str,
        request: TurnRequest,
        build: BuildParts,
    ) -> Result<JoinHandle<()>, String> {
        self.start_with(run_id, chat_id, request, build, None)
    }

    /// Waits up to `within` for the chat's run to end, as a new turn lets the one it replaced go first. False when
    /// it is still there, or `cancel` stopped the wait.
    pub fn wait_released(&self, chat_id: &str, within: Duration, cancel: &CancelSignal) -> bool {
        let deadline = Instant::now() + within;
        let mut tables = self.tables();
        while tables.chats.contains_key(chat_id) && !cancel.is_aborted() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            // In slices, so a stop of the waiting turn is seen.
            tables = self
                .released
                .wait_timeout(tables, left.min(PAUSE_SLICE))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        !tables.chats.contains_key(chat_id)
    }

    /// `start`, reporting to `hooks`. A chat's run that was stopped and is still unwinding does not hold up the next.
    pub fn start_with(
        self: &Arc<Self>,
        run_id: &str,
        chat_id: &str,
        request: TurnRequest,
        build: BuildParts,
        hooks: Option<RunHooks>,
    ) -> Result<JoinHandle<()>, String> {
        let (sink, cancel, on_end) = match hooks {
            Some(hooks) => (hooks.sink, hooks.cancel, Some(hooks.on_end)),
            None => (Arc::clone(&self.sink), CancelSignal::new(), None),
        };
        let context = RunContext {
            run_id: run_id.to_owned(),
            chat_id: chat_id.to_owned(),
            cancel,
            prompts: Arc::clone(&self.prompts),
            events: EventEmitter {
                run_id: run_id.to_owned(),
                chat_id: chat_id.to_owned(),
                sink,
            },
            windows: Arc::clone(&self.windows),
            browser_used: Arc::default(),
        };
        {
            let mut tables = self.tables();
            let busy = tables
                .chats
                .get(chat_id)
                .and_then(|run| tables.runs.get(run))
                .is_some_and(|active| !active.cancel.is_aborted());
            if tables.runs.contains_key(run_id) || busy {
                return Err(format!("A turn is already running for chat {chat_id}."));
            }
            tables.runs.insert(
                run_id.to_owned(),
                Active {
                    chat_id: chat_id.to_owned(),
                    cancel: context.cancel.clone(),
                    browser_used: Arc::clone(&context.browser_used),
                },
            );
            tables.chats.insert(chat_id.to_owned(), run_id.to_owned());
        }
        let runs = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name(format!("agent-turn-{run_id}"))
            .spawn(move || runs.run(&context, &request, build, on_end));
        spawned.map_err(|error| {
            self.finish(run_id);
            format!("The turn could not start: {error}")
        })
    }

    /// Runs one turn on the calling thread and reports how it ended. A turn that panics still ends, so its chat is
    /// never left looking busy.
    fn run(
        &self,
        context: &RunContext,
        request: &TurnRequest,
        build: BuildParts,
        on_end: Option<OnEnd>,
    ) {
        let outcome =
            std::panic::catch_unwind(AssertUnwindSafe(|| self.turn(context, request, build)));
        if context.browser_used.load(Ordering::SeqCst) {
            self.browser.release();
        }
        self.finish(&context.run_id);
        let ended = match outcome {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("The turn stopped on an internal error.".to_owned()),
        };
        // The owner's bookkeeping must not take the thread down before the window hears the end.
        if let Some(on_end) = on_end
            && std::panic::catch_unwind(AssertUnwindSafe(|| on_end(ended.clone()))).is_err()
        {
            tracing::error!(target: "agent", run_id = %context.run_id, "the end of a turn was not recorded");
        }
        context.events.emit(match ended {
            Ok(result) => EventBody::Done {
                result: Box::new(result.into()),
            },
            Err(message) => EventBody::Failed { message },
        });
    }

    fn turn(
        &self,
        context: &RunContext,
        request: &TurnRequest,
        build: BuildParts,
    ) -> Result<AgentResult, TurnError> {
        let mut parts = build(context);
        let mut guard = TailGuard {
            runs: self,
            chat_id: context.chat_id.clone(),
            notes: self
                .tables()
                .tail_notes
                .remove(&context.chat_id)
                .unwrap_or_default(),
        };
        let mut observer = context.events.clone();
        let mut ids = AppIdSource {
            prefix: context.run_id.clone(),
            next: 0,
        };
        let clock = AppClock(Instant::now());
        // A child cannot start another, so only a top-level turn gets the host.
        let mut children = parts
            .children
            .take()
            .filter(|_| request.subagent.depth == 0)
            .map(|children| AppSubagentHost {
                run: context.clone(),
                slots: Arc::clone(&self.slots),
                subagents: Arc::clone(&self.subagents),
                children,
                request,
            });
        let ports = Ports {
            model: parts.model.as_mut(),
            engine: parts.engine.as_mut(),
            skills: parts.skills.as_mut(),
            tools: parts.tools.as_mut(),
            host: parts.host.as_mut(),
            observer: &mut observer,
            refs: parts.refs.as_mut(),
            ids: &mut ids,
            clock: &clock,
            cancel: &context.cancel,
            subagents: children.as_mut().map(|host| host as &mut dyn SubagentHost),
        };
        let mut pause = |ms: u64| pause(ms, &context.cancel);
        run_turn_with_quiet_retry(request, &mut guard.notes, ports, &mut pause)
    }

    /// Forgets a run that has ended. Its open questions end with it.
    fn finish(&self, run_id: &str) {
        let mut tables = self.tables();
        if let Some(active) = tables.runs.remove(run_id)
            && tables.chats.get(&active.chat_id).map(String::as_str) == Some(run_id)
        {
            tables.chats.remove(&active.chat_id);
        }
        drop(tables);
        self.released.notify_all();
        self.prompts.cancel_for(run_id);
        self.subagents
            .stop_for_parent(run_id, &self.slots, &self.prompts);
    }

    /// Stops the turn of `target`, a run or a chat. False when neither has one going.
    pub fn abort(&self, target: &str) -> bool {
        let stopped = {
            let tables = self.tables();
            let run_id = tables
                .chats
                .get(target)
                .cloned()
                .unwrap_or_else(|| target.to_owned());
            tables.runs.get(&run_id).map(|active| {
                (
                    run_id.clone(),
                    active.cancel.clone(),
                    active.browser_used.load(Ordering::SeqCst),
                )
            })
        };
        let Some((run_id, cancel, browser_used)) = stopped else {
            return false;
        };
        cancel.abort();
        self.prompts.cancel_for(&run_id);
        self.subagents
            .stop_for_parent(&run_id, &self.slots, &self.prompts);
        if browser_used {
            self.browser.stop();
        }
        true
    }

    /// Stops every turn and waits briefly for their threads to unwind before the gateway and engines shut down.
    pub fn abort_all(&self) {
        let running: Vec<String> = self.tables().runs.keys().cloned().collect();
        for run_id in running {
            self.abort(&run_id);
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.tables().runs.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// What every way of stopping the app does to turns, in order: live research runs are let go, then the chats Rust
/// drives are saved and every turn stops. A turn stopped with its run held would cancel it. Safe to run twice.
pub(crate) fn stop_for_quit(chats: Option<&chats::ChatTurns>, runs: &Runs, research: &Sessions) {
    research.detach_all();
    if let Some(chats) = chats {
        chats.flush();
    }
    runs.abort_all();
}

/// Restores a chat's tail notes even if a turn unwinds on a panic, so the local KV prefix is kept.
struct TailGuard<'a> {
    runs: &'a Runs,
    chat_id: String,
    notes: TailNotes,
}

impl Drop for TailGuard<'_> {
    fn drop(&mut self) {
        let notes = std::mem::take(&mut self.notes);
        self.runs
            .tables()
            .tail_notes
            .insert(self.chat_id.clone(), notes);
    }
}

/// Waits `ms`, or less once the run is stopped.
fn pause(ms: u64, cancel: &CancelSignal) {
    let until = Instant::now() + Duration::from_millis(ms);
    while !cancel.is_aborted() {
        let now = Instant::now();
        if now >= until {
            return;
        }
        std::thread::sleep((until - now).min(PAUSE_SLICE));
    }
}

#[cfg(test)]
mod tests;
