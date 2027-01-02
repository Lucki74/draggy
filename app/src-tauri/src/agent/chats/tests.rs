//! The owner of core-runtime chats end to end: commands, the window's setup, turns on their threads, a temp database.
//! Tests meet the turns at explicit points: a scripted answer waits for a flag, and every wait is for a state.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use draggy_agent::agent_loop::{ToolContext, TurnRequest};
use draggy_agent::auto_continue::OutOfContextInfo;
use draggy_agent::compaction::CompactionState;
use draggy_agent::permissions::PermissionMode;
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::{CancelSignal, ChatContext, FoldStatus, HostView, Message};
use draggy_agent_tools::files::FilesGroup;
use draggy_agent_tools::workspace::strip_verbatim;
use draggy_agent_tools::{TextLookup, ToolGroup, ToolRegistry, ToolSpec, parse_specs};
use draggy_tools::files::FileOps;
use draggy_tools::fs_guard::Guard;

use super::super::hooks::TurnHooks;
use super::super::host::{AppText, AppTurnHost, WindowPlaces};
use super::super::tests::{
    Answer, Gateway, MODEL, build, call_reply, child_parts_over, registry, text_delta, text_reply,
    turn_request,
};
use super::super::tools::{ToolSetup, files_group};
use super::super::{BrowserHooks, BuildParts, RunContext, events::KeptEvents};
use super::*;
use crate::ipc::files::{ChatFiles, Quiet, chat_dir, rooted};
use crate::ipc::research::{LiveSlot, ResumedRun, Sessions};
use crate::storage::checkpoints::{RecycleBin, Store};
use draggy_agent::hook_runner::{HookRunner, HookSet};
use draggy_agent::hooks::{HookEntry, HookEvent};
use draggy_agent_tools::research::ResearchGroup;
use draggy_research::normalize::read_plan;
use draggy_research::ports::SystemClock;
use draggy_research::session::ResearchSession;
use draggy_research::store::SqliteResearchStore;
use draggy_research::types::RunStatus;

const WAIT: Duration = Duration::from_secs(10);
/// Turns that start real hooks wait out the hooks' 60 s timeout, since a loaded Windows runner has taken over ten
/// seconds to start a shell.
const HOOK_WAIT: Duration = Duration::from_secs(60);
/// For a test that makes hundreds of databases: on a busy disk a single write has taken 18 seconds.
const DISK_WAIT: Duration = Duration::from_secs(60);
const CHAT: &str = "chat-1";

struct NoBrowser;

impl BrowserHooks for NoBrowser {
    fn stop(&self) {}
    fn release(&self) {}
}

/// Everything the window would hear.
#[derive(Default)]
struct Kept {
    states: Mutex<Vec<ChatStateEvent>>,
    tasks: Mutex<Vec<TasksEvent>>,
    /// With each delta put back together, as the window does.
    agent: Mutex<Vec<AgentEvent>>,
    windows: Mutex<HashMap<String, delta::tests::Window>>,
}

impl Outbox for Kept {
    fn chat_state(&self, event: &ChatStateEvent) {
        self.states.lock().unwrap().push(event.clone());
    }
    fn tasks(&self, event: &TasksEvent) {
        self.tasks.lock().unwrap().push(event.clone());
    }
    fn agent(&self, event: &AgentEvent) {
        let mut windows = self.windows.lock().unwrap();
        let body = windows
            .entry(event.run_id.clone())
            .or_default()
            .read(&event.body);
        self.agent.lock().unwrap().push(AgentEvent {
            body,
            ..event.clone()
        });
    }
}

/// A window that answers each setup from a script, empty by default, and folds as told.
#[derive(Default)]
struct Scripted {
    setups: Mutex<VecDeque<Result<Value, WindowError>>>,
    asked: Mutex<Vec<SetupRequest>>,
    fold: Mutex<Option<FoldDone>>,
    /// Holds the summary until the test sets it.
    fold_gate: Mutex<Option<Arc<AtomicBool>>>,
    /// Holds each setup until the test sets it, or the turn is stopped.
    setup_gate: Mutex<Option<Arc<AtomicBool>>>,
    /// Holds each fold's answer, in turn, until the test sets its flag, even past a stop.
    fold_ends: Mutex<VecDeque<Arc<AtomicBool>>>,
    folds_asked: AtomicUsize,
}

/// Waits for `gate`, or for `cancel`; false when stopped.
fn wait_for(gate: Option<&AtomicBool>, cancel: &CancelSignal) -> bool {
    let started = Instant::now();
    while gate.is_some_and(|gate| !gate.load(Ordering::SeqCst)) {
        if cancel.is_aborted() {
            return false;
        }
        assert!(started.elapsed() < WAIT, "the gate was never opened");
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

impl TurnWindow for Scripted {
    fn setup(&self, request: &SetupRequest, cancel: &CancelSignal) -> Result<Value, WindowError> {
        self.asked.lock().unwrap().push(request.clone());
        let gate = self.setup_gate.lock().unwrap().clone();
        if !wait_for(gate.as_deref(), cancel) {
            return Err(WindowError::Stopped);
        }
        self.setups
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(json!({})))
    }
    fn next_window(&self, _model: &str, _cut: &OutOfContextInfo) -> Option<i64> {
        None
    }
    fn fold(
        &self,
        _request: &FoldAsk,
        cancel: &CancelSignal,
    ) -> Result<Option<FoldDone>, WindowError> {
        let end = {
            let mut ends = self.fold_ends.lock().unwrap();
            self.folds_asked.fetch_add(1, Ordering::SeqCst);
            ends.pop_front()
        };
        let gate = self.fold_gate.lock().unwrap().clone();
        if !wait_for(gate.as_deref(), cancel) {
            return Err(WindowError::Stopped);
        }
        wait_for(end.as_deref(), &CancelSignal::new());
        if cancel.is_aborted() {
            return Err(WindowError::Stopped);
        }
        Ok(self.fold.lock().unwrap().clone())
    }
}

/// The save timer's clock, moved only by the test, so no test depends on how fast the machine runs.
struct HandClock(Mutex<Instant>);

impl Clock for HandClock {
    fn now(&self) -> Instant {
        *self.0.lock().unwrap()
    }
}

/// Runs each turn over the scripted gateway, with the owner's steering in its host.
struct TestLaunch {
    gateway: Gateway,
    root: PathBuf,
    /// Gives the turn a `run_command` that only counts its runs.
    commands: Option<Arc<AtomicUsize>>,
    money: Arc<budget::TestMoney>,
    /// Gives the turn the app's file tools over this data folder, in the chat's own folder.
    files: Option<PathBuf>,
    research: Option<TurnResearch>,
    /// The user's hooks, run in the chat's own folder.
    hooks: Option<Vec<HookEntry>>,
}

/// A research run the turn holds, as the app's registry gives it one.
#[derive(Clone)]
struct TurnResearch {
    storage: Arc<Storage>,
    slot: LiveSlot,
    /// The run is a resumed one, which a turn that never starts lets go.
    resumed: bool,
    /// Holds the launch until set, as a slow tool listing does, once it has said so in `waiting`.
    hold: Option<(Arc<AtomicBool>, Arc<AtomicBool>)>,
}

/// The app's file tools for a chat without a project, as the window sends it, over the data folder `data`.
fn chat_files(data: &Path, run: &RunContext) -> FilesGroup {
    let runtime = tauri::async_runtime::handle().inner().clone();
    let setup = ToolSetup {
        workspace_id: "ws".to_owned(),
        chat_folder: true,
        ..ToolSetup::default()
    };
    files_group(&setup, &run.chat_id, &runtime, |workspace, chat| {
        ChatFiles::at(data, workspace, chat, Box::new(Quiet))
    })
    .expect("the chat folder's file tools")
}

/// A `run_command` that never runs anything, so a test sees whether a command started.
struct CountedCommands {
    specs: Vec<ToolSpec>,
    ran: Arc<AtomicUsize>,
}

impl ToolGroup for CountedCommands {
    fn group(&self) -> &'static str {
        "shell"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(&mut self, _: &str, _: &Value, _: &mut ToolContext<'_>, _: &dyn TextLookup) -> String {
        self.ran.fetch_add(1, Ordering::SeqCst);
        "TOOL RESULT (run_command): ran".to_owned()
    }
}

impl Launch for TestLaunch {
    fn prepare(
        &self,
        _setup: Value,
        start: TurnStart,
    ) -> Result<(TurnRequest, BuildParts), String> {
        let mut request = turn_request(&self.root, PermissionMode::Auto);
        request.subagent.settings.tier_models.weak = self.money.weak.clone();
        request.messages = start.messages;
        request.is_continuation = start.is_continuation;
        request.seed = start.seed;
        request.subagent.open_groups = vec!["files".to_owned()];
        let inner = build(&self.gateway, &self.root, false);
        // A child works in the same chat's folder, through the same file channels.
        let child_files = self.files.clone().map(|data| {
            child_parts_over(&self.gateway, move |run| {
                ToolRegistry::new().with_group(chat_files(&data, run))
            })
        });
        let steering = start.steering;
        let spend = start.spend;
        let commands = self.commands.clone();
        let research = self.research.clone();
        if let Some((waiting, gate)) = research.as_ref().and_then(|research| research.hold.clone())
        {
            waiting.store(true, Ordering::SeqCst);
            while !gate.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let resumed = research
            .as_ref()
            .filter(|research| research.resumed)
            .map(|research| ResumedRun::new(Arc::clone(&research.slot)));
        let files = self.files.clone();
        let hooks = self.hooks.clone();
        let root = self.root.clone();
        let parts: BuildParts = Box::new(move |run| {
            let mut parts = inner(run);
            if let Some(research) = research {
                let slot = resumed.map_or(research.slot, ResumedRun::claim);
                let group =
                    ResearchGroup::new(SqliteResearchStore::new(research.storage), SystemClock)
                        .with_session(slot);
                parts.tools = Box::new(registry(Some(run), &root).with_group(group));
            }
            if let Some(data) = &files {
                parts.tools = Box::new(ToolRegistry::new().with_group(chat_files(data, run)));
            }
            if let (Some(build), Some(children)) = (child_files, parts.children.as_mut()) {
                children.build = build;
            }
            if let Some(ran) = commands {
                let specs = parse_specs(
                    &json!([{"type": "function", "function": {"name": "run_command", "description": "Runs a command.",
                        "parameters": {"type": "object", "properties": {"command": {"type": "string"}}}},
                        "annotations": {"readOnly": false, "destructive": true, "idempotent": false, "openWorld": true, "sandboxed": false, "executes": true}}])
                    .to_string(),
                );
                parts.tools =
                    Box::new(ToolRegistry::new().with_group(CountedCommands { specs, ran }));
            }
            let hooks = hooks.map(|user| {
                let folder = files.as_ref().map_or_else(
                    || root.clone(),
                    |data| data.join("chats").join(&run.chat_id),
                );
                TurnHooks {
                    runner: HookRunner::new(HookSet {
                        user,
                        ..HookSet::default()
                    }),
                    root: Box::new(move || Ok(folder.clone())),
                    chat_id: run.chat_id.clone(),
                    cwd: String::new(),
                    permission_mode: "auto".to_owned(),
                    cancel: run.cancel.clone(),
                    text: AppText::default(),
                    events: run.events.clone(),
                }
            });
            parts.host = Box::new(AppTurnHost {
                inbox: None,
                hooks,
                text: AppText::default(),
                unattended: false,
                prompts: Arc::clone(&run.prompts),
                events: run.events.clone(),
                cancel: run.cancel.clone(),
                plan: None,
                steering: Some(steering),
                places: WindowPlaces::new(run, &run.run_id, run.cancel.clone()),
                spend: Some(Arc::clone(&spend)),
            });
            if let Some(children) = parts.children.as_mut() {
                children.spend = Some(Arc::clone(&spend));
            }
            parts
        });
        Ok((request, parts))
    }

    fn prices(&self) -> Arc<dyn super::super::spend::Prices> {
        Arc::clone(&self.money) as _
    }
}

struct Harness {
    clock: Arc<HandClock>,
    turns: Arc<ChatTurns>,
    runs: Arc<Runs>,
    storage: Arc<Storage>,
    kept: Arc<Kept>,
    window: Arc<Scripted>,
    gateway: Gateway,
    folder: tempfile::TempDir,
    wait: Duration,
}

fn strings() -> BTreeMap<String, String> {
    [
        ("windowDidNotAnswer", "The window did not answer."),
        (
            "agentNeedsWebRuntime",
            "Agents run in the web runtime for now.",
        ),
        ("errorFallback", "Something went wrong."),
        (
            "budgetReachedDaily",
            "Budget reached: {spent} of {limit} daily limit spent.",
        ),
    ]
    .into_iter()
    .map(|(key, text)| (key.to_owned(), text.to_owned()))
    .collect()
}

/// How long a harness's waits last.
struct Waits {
    /// How long the window that asks through the outbox waits for an answer; None for the scripted window.
    ask: Option<Duration>,
    /// How long a turn waits for the run that holds its chat.
    unwind: Duration,
}

impl Default for Waits {
    /// A replaced run always gets long enough to let go, however slow the machine.
    fn default() -> Self {
        Self {
            ask: None,
            unwind: WAIT,
        }
    }
}

impl Harness {
    fn new(answers: Vec<Answer>) -> Self {
        Self::with_window(answers, None)
    }

    /// `ask` replaces the scripted window with the one that asks through the outbox.
    fn with_window(answers: Vec<Answer>, ask: Option<Duration>) -> Self {
        Self::assemble(answers, ask, None, false, |_| None, None)
    }

    /// A harness whose turns have a `run_command` that counts its runs, and that count.
    fn with_commands(answers: Vec<Answer>) -> (Self, Arc<AtomicUsize>) {
        let ran = Arc::new(AtomicUsize::new(0));
        (
            Self::assemble(answers, None, Some(Arc::clone(&ran)), false, |_| None, None),
            ran,
        )
    }

    /// A harness whose turns hold the research run `research` makes over the harness's own database.
    fn with_research(
        answers: Vec<Answer>,
        research: impl FnOnce(&Arc<Storage>) -> Option<TurnResearch>,
    ) -> Self {
        Self::assemble(answers, None, None, false, research, None)
    }

    /// `with_research`, for a chat whose other run never lets go, so its turn gives up after `unwind`.
    fn with_research_held(
        answers: Vec<Answer>,
        unwind: Duration,
        research: impl FnOnce(&Arc<Storage>) -> Option<TurnResearch>,
    ) -> Self {
        let waits = Waits {
            unwind,
            ..Waits::default()
        };
        Self::assemble_with(answers, waits, None, false, Arc::default(), research, None)
    }

    /// A harness whose turns have the app's own file tools, in the chat's folder under the data folder.
    fn with_files(answers: Vec<Answer>) -> Self {
        Self::assemble(answers, None, None, true, |_| None, None)
    }

    /// `with_files`, with the user's hooks run in the chat's folder.
    fn with_files_and_hooks(answers: Vec<Answer>, hooks: Vec<HookEntry>) -> Self {
        Self::assemble(answers, None, None, true, |_| None, Some(hooks))
    }

    fn assemble(
        answers: Vec<Answer>,
        ask: Option<Duration>,
        commands: Option<Arc<AtomicUsize>>,
        files: bool,
        research: impl FnOnce(&Arc<Storage>) -> Option<TurnResearch>,
        hooks: Option<Vec<HookEntry>>,
    ) -> Self {
        let waits = Waits {
            ask,
            ..Waits::default()
        };
        Self::assemble_with(
            answers,
            waits,
            commands,
            files,
            Arc::default(),
            research,
            hooks,
        )
    }

    fn assemble_with(
        answers: Vec<Answer>,
        waits: Waits,
        commands: Option<Arc<AtomicUsize>>,
        files: bool,
        money: Arc<budget::TestMoney>,
        research: impl FnOnce(&Arc<Storage>) -> Option<TurnResearch>,
        hooks: Option<Vec<HookEntry>>,
    ) -> Self {
        let folder = tempfile::tempdir().expect("temp folder");
        let storage = Arc::new(Storage::open(&folder.path().join("data")).expect("storage"));
        let research = research(&storage);
        let kept = Arc::new(Kept::default());
        let window = Arc::new(Scripted::default());
        let runs = Arc::new(Runs::new(
            Arc::new(KeptEvents::default()),
            Box::new(NoBrowser),
        ));
        let port: Arc<dyn TurnWindow> = match waits.ask {
            Some(within) => Arc::new(AskWindow::new(Arc::clone(&kept) as Arc<dyn Outbox>, within)),
            None => Arc::clone(&window) as Arc<dyn TurnWindow>,
        };
        let gateway = Gateway::new(answers);
        let clock = Arc::new(HandClock(Mutex::new(Instant::now())));
        let wait = if hooks.is_some() { HOOK_WAIT } else { WAIT };
        let launch = TestLaunch {
            gateway: gateway.clone(),
            root: folder.path().to_path_buf(),
            commands,
            money,
            files: files.then(|| folder.path().join("data")),
            research,
            hooks,
        };
        let turns = Self::open_with(&storage, &runs, &kept, port, launch, &clock, waits.unwind);
        let harness = Self {
            clock,
            turns,
            runs,
            storage,
            kept,
            window,
            gateway,
            folder,
            wait,
        };
        harness.configure();
        harness
    }

    fn open(
        storage: &Arc<Storage>,
        runs: &Arc<Runs>,
        kept: &Arc<Kept>,
        port: Arc<dyn TurnWindow>,
        gateway: &Gateway,
        root: &std::path::Path,
    ) -> Arc<ChatTurns> {
        let clock = Arc::new(HandClock(Mutex::new(Instant::now())));
        let launch = TestLaunch {
            gateway: gateway.clone(),
            root: root.to_path_buf(),
            commands: None,
            money: Arc::default(),
            files: None,
            research: None,
            hooks: None,
        };
        Self::open_with(storage, runs, kept, port, launch, &clock, WAIT)
    }

    fn open_with(
        storage: &Arc<Storage>,
        runs: &Arc<Runs>,
        kept: &Arc<Kept>,
        port: Arc<dyn TurnWindow>,
        launch: TestLaunch,
        clock: &Arc<HandClock>,
        unwind: Duration,
    ) -> Arc<ChatTurns> {
        ChatTurns::new(
            Some(Arc::clone(storage)),
            Arc::clone(runs),
            Arc::clone(kept) as Arc<dyn Outbox>,
            port,
            Arc::new(launch),
            Timing {
                unwind,
                save: SAVE_DELAY,
                clock: Arc::clone(clock) as Arc<dyn Clock>,
            },
        )
    }

    /// Moves the save timer's clock on, under the owner's lock, so the timer sees it at its next look.
    fn advance(&self, by: Duration) {
        let _state = self.turns.lock();
        *self.clock.0.lock().unwrap() += by;
        self.turns.changed.notify_all();
    }

    /// How the last fold went, once one has ended.
    fn folded(&self) -> CompactOutcome {
        self.until("a fold ended", |harness| {
            harness
                .tasks()
                .iter()
                .any(|event| matches!(event, TasksEvent::Folded { .. }))
        });
        let tasks = self.tasks();
        let outcome = tasks.iter().rev().find_map(|event| match event {
            TasksEvent::Folded { outcome, .. } => Some(*outcome),
            _ => None,
        });
        outcome.expect("a fold ended")
    }

    fn configure(&self) {
        let view = HostView {
            model: Some(MODEL.to_owned()),
            workspace_id: "ws".to_owned(),
            cloud_models: [MODEL.to_owned()].into(),
            strings: strings(),
            ..HostView::default()
        };
        self.turns
            .command(TaskCommand::Configure { view })
            .expect("configure");
    }

    fn run(&self, command: TaskCommand) -> Value {
        self.turns.command(command).expect("command")
    }

    fn send(&self, content: &str) {
        self.run(TaskCommand::Send {
            chat_id: CHAT.to_owned(),
            content: content.to_owned(),
            attachments: None,
            typed_text: None,
            agent: None,
            title: "First chat".to_owned(),
        });
    }

    fn stored(&self) -> Option<ChatSession> {
        let chat = self.storage.load_chat(CHAT).expect("read")?;
        Some(session_of(&chat).expect("session"))
    }

    fn tasks(&self) -> Vec<TasksEvent> {
        self.kept.tasks.lock().unwrap().clone()
    }

    /// Waits for `holds`, which must come true within the test's limit.
    fn until(&self, what: &str, holds: impl Fn(&Self) -> bool) {
        let started = Instant::now();
        while !holds(self) {
            assert!(
                started.elapsed() < self.wait,
                "never: {what}; tasks {:?}; agent {:?}; running {}",
                self.tasks(),
                self.kept
                    .agent
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|event| format!("{} {:?}", event.run_id, event.body))
                    .collect::<Vec<_>>(),
                self.runs.is_running(CHAT)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn ended(&self, count: usize) {
        self.until("the turn ended", |harness| {
            harness
                .tasks()
                .iter()
                .filter(|event| matches!(event, TasksEvent::Ended { .. }))
                .count()
                >= count
        });
    }

    fn running(&self) {
        self.until("the turn runs", |harness| harness.runs.is_running(CHAT));
    }

    /// The model was asked and the reply shows its first step.
    fn streaming(&self) {
        self.until("the model was asked", |harness| {
            !harness.gateway.bodies().is_empty()
        });
        self.until("the reply shows a step", |harness| {
            harness.kept.agent.lock().unwrap().iter().any(|event| {
                matches!(event.body, EventBody::Steps { .. }) && event.revision.is_some()
            })
        });
    }

    /// The run thread is gone, so nothing it does can land later.
    fn settled(&self) {
        self.until("the run let go", |harness| !harness.runs.is_running(CHAT));
    }

    fn reply(&self) -> Message {
        let stored = self.stored().expect("stored chat");
        stored.messages.last().cloned().expect("a reply")
    }
}

fn steps_of(message: &Message) -> Vec<SearchStep> {
    message.steps.clone().unwrap_or_default()
}

#[test]
fn a_send_runs_its_turn_and_stores_the_reply() {
    let harness = Harness::new(vec![text_reply("Hi there.")]);
    harness.send("Hello");
    harness.ended(1);

    let stored = harness.stored().expect("the new chat is stored");
    assert_eq!(stored.title, "First chat");
    assert_eq!(stored.messages.len(), 2);
    assert_eq!(stored.messages[0].content, "Hello");
    assert_eq!(
        stored.messages[1].text_content.as_deref(),
        Some("Hi there.")
    );
    assert!(!stored.is_generating);

    let asked = harness.window.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        (asked[0].chat_id.as_str(), asked[0].model.as_str()),
        (CHAT, MODEL)
    );

    // Every write raises the chat's revision, and the window hears the patches with the reply they wrote into.
    let reply_id = stored.messages[1].id.clone();
    let patches: Vec<AgentEvent> = harness
        .kept
        .agent
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event.revision.is_some())
        .cloned()
        .collect();
    assert!(!patches.is_empty());
    assert!(
        patches
            .iter()
            .all(|event| event.message_id.as_deref() == Some(&reply_id))
    );
    let states = harness.kept.states.lock().unwrap().clone();
    let last_state = states.last().expect("a chat state").revision;
    let last_patch = patches
        .last()
        .and_then(|event| event.revision)
        .unwrap_or_default();
    assert!(last_state > last_patch, "{last_state} after {last_patch}");
    let mut revisions: Vec<u64> = states.iter().map(|state| state.revision).collect();
    revisions.extend(patches.iter().filter_map(|event| event.revision));
    revisions.sort_unstable();
    revisions.dedup();
    assert_eq!(
        revisions.len(),
        states.len() + patches.len(),
        "no revision is used twice"
    );
}

#[test]
fn a_file_the_model_reads_shows_its_step_as_it_runs_and_keeps_it_in_the_saved_reply() {
    let harness = Harness::new(vec![
        call_reply("c1", "read_file", &json!({"path": "notes.txt"})),
        text_reply("It says hello."),
    ]);
    std::fs::write(harness.folder.path().join("notes.txt"), "hello\n").expect("a file");
    harness.send("What is in notes.txt?");
    harness.ended(1);

    let read = |steps: &[SearchStep]| {
        steps.iter().any(|step| {
            step.kind == "reading"
                && step.filename.as_deref() == Some("notes.txt")
                && step.is_complete == Some(true)
        })
    };
    let heard = harness.kept.agent.lock().unwrap().iter().any(|event| {
        event.revision.is_some()
            && match &event.body {
                EventBody::Steps { steps } | EventBody::Patch { steps, .. } => read(steps),
                _ => false,
            }
    });
    assert!(heard, "the window never heard the read");
    let saved = steps_of(&harness.reply());
    assert!(read(&saved), "{saved:?}");
}

/// A chat without a project reaches its own folder through the app's file channels, and nothing else in Draggy's data
/// folder: not the folder its folder sits in, not another chat's, not the app's own files.
#[test]
fn a_chat_folder_s_file_tools_reach_that_folder_only() {
    let harness = Harness::with_files(vec![
        call_reply(
            "c1",
            "write_file",
            &json!({"path": "docs/notes.txt", "content": "one two"}),
        ),
        call_reply("c2", "read_file", &json!({"path": "docs/notes.txt"})),
        call_reply(
            "c3",
            "edit_file",
            &json!({"path": "docs/notes.txt", "find": "two", "replace": "three"}),
        ),
        call_reply(
            "c4",
            "write_file",
            &json!({"path": "../outside.txt", "content": "x"}),
        ),
        call_reply("c5", "read_file", &json!({"path": "../chat-2/secret.txt"})),
        call_reply(
            "c6",
            "write_file",
            &json!({"path": "../chat-2/secret.txt", "content": "x"}),
        ),
        call_reply("c7", "read_file", &json!({"path": "../../settings.json"})),
        call_reply(
            "c8",
            "edit_file",
            &json!({"path": "../../settings.json", "find": "light", "replace": "dark"}),
        ),
        text_reply("Done."),
    ]);
    let data = harness.folder.path().join("data");
    let other = data.join("chats").join("chat-2").join("secret.txt");
    std::fs::create_dir_all(other.parent().expect("a folder")).expect("the other chat's folder");
    std::fs::write(&other, "secret").expect("the other chat's file");
    std::fs::write(data.join("settings.json"), "light").expect("the app's file");
    // Folder rules come with a project's files only, as in the web loop.
    let docs = data.join("chats").join(CHAT).join("docs");
    std::fs::create_dir_all(&docs).expect("a folder");
    std::fs::write(docs.join("AGENTS.md"), "Use tabs.").expect("rules");
    harness.send("Work on notes.txt");
    harness.ended(1);

    let mine = docs.join("notes.txt");
    assert_eq!(std::fs::read_to_string(mine).expect("mine"), "one three");
    assert!(!data.join("chats").join("outside.txt").exists());
    assert_eq!(std::fs::read_to_string(&other).expect("theirs"), "secret");
    let settings = std::fs::read_to_string(data.join("settings.json")).expect("the app's");
    assert_eq!(settings, "light");

    let bodies = harness.gateway.bodies.lock().unwrap();
    let results: Vec<String> = bodies.last().expect("a request")["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["content"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(results.len(), 8, "{results:?}");
    assert!(results[1].contains("one two"), "{results:?}");
    assert!(
        results.iter().all(|result| !result.contains("Use tabs")),
        "{results:?}"
    );
    for refused in &results[3..] {
        assert!(
            !refused.contains("secret") && !refused.contains("light"),
            "{refused}"
        );
    }
    let kinds: Vec<String> = steps_of(&harness.reply())
        .iter()
        .map(|step| step.kind.clone())
        .collect();
    let mut wanted = vec!["edit_file", "reading", "edit_file"];
    wanted.extend(["error"; 5]);
    assert_eq!(kinds, wanted, "{results:?}");
}

/// The reply as the owner saves it once a subagent wrote a file, which `subagentUndo.test.tsx` opens after the turn.
const SAVED_RECORDING: &str = "../../shared/fixtures/agentevents/subagent-write-saved.json";

#[test]
fn a_subagent_s_write_is_saved_with_its_checkpoint() {
    let harness = Harness::with_files(vec![
        call_reply(
            "p1",
            "run_subagent",
            &json!({"task": "Write the notes", "label": "Write the notes", "allow_edits": true}),
        ),
        call_reply(
            "w1",
            "write_file",
            &json!({"path": "notes.md", "content": "notes\n"}),
        ),
        text_reply("Child: wrote it."),
        text_reply("Parent done."),
    ]);
    harness.send("Get the notes done");
    harness.ended(1);
    harness.settled();
    let reply = harness.reply();
    let folder = harness.folder.path().join("data").join("chats").join(CHAT);
    assert_eq!(
        std::fs::read_to_string(folder.join("notes.md")).expect("written"),
        "notes\n"
    );

    // Ids and times differ from run to run; the recording names them in order of appearance.
    let run = harness.kept.agent.lock().unwrap()[0].run_id.clone();
    let text = serde_json::to_string(&reply)
        .expect("json")
        .replace(&run, "run-1");
    let mut saved: Value = serde_json::from_str(&text).expect("json");
    saved["id"] = json!("r1");
    strip_times(&mut saved);
    let folder = std::fs::canonicalize(&folder).expect("the folder");
    let saved = rooted(&saved, &[folder.clone(), strip_verbatim(folder)]);
    let card = saved["steps"]
        .as_array()
        .and_then(|steps| steps.iter().find(|step| step["type"] == "subagent"))
        .unwrap_or_else(|| panic!("no subagent card in {saved}"));
    assert!(
        card["subagent"]["steps"]
            .as_array()
            .is_some_and(|steps| steps.iter().any(|step| step["checkpointId"].is_i64())),
        "{card}"
    );
    let recording = json!({
        "area": "agentEvents",
        "description": "The reply as the owner saves it after a subagent wrote a file in the chat's folder. Written by `a_subagent_s_write_is_saved_with_its_checkpoint` with DRAGGY_WRITE_FIXTURES=1.",
        "cases": [{"name": "a child's write is saved with its checkpoint", "expected": saved}],
    });
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(SAVED_RECORDING);
    if std::env::var_os("DRAGGY_WRITE_FIXTURES").is_some() {
        let text = serde_json::to_string_pretty(&recording).expect("json") + "\n";
        std::fs::write(&path, text).expect("fixture written");
    }
    let kept: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json");
    assert_eq!(kept, recording);
}

/// Leaves out what the clock decides: when steps started and took, and the reply's own times and speed.
fn strip_times(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for key in ["startedAt", "tookMs", "createdAt", "timestamp", "metrics"] {
                map.remove(key);
            }
            map.values_mut().for_each(strip_times);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_times),
        _ => {}
    }
}

#[test]
fn a_write_the_model_makes_is_undone_by_the_checkpoint_on_its_step() {
    for before in [None, Some("old text")] {
        let harness = Harness::with_files(vec![
            call_reply(
                "c1",
                "write_file",
                &json!({"path": "notes.txt", "content": "new text"}),
            ),
            text_reply("Written."),
        ]);
        let data = harness.folder.path().join("data");
        let file = data.join("chats").join(CHAT).join("notes.txt");
        if let Some(text) = before {
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("the folder");
            std::fs::write(&file, text).expect("the file");
        }
        harness.send("Write notes.txt");
        harness.ended(1);
        assert_eq!(std::fs::read_to_string(&file).expect("written"), "new text");

        let saved = steps_of(&harness.reply());
        let step = saved
            .iter()
            .find(|step| step.kind == "edit_file")
            .unwrap_or_else(|| panic!("no write step in {saved:?}"));
        let id = step.extra["checkpointId"]
            .as_i64()
            .unwrap_or_else(|| panic!("the step names no checkpoint: {step:?}"));
        // The undo as `checkpoint:revert` runs it.
        let chats = data.join("chats");
        let roots = move |workspace: &str| {
            workspace
                .strip_prefix("chat:")
                .and_then(|chat| chat_dir(&chats, chat))
                .into_iter()
                .collect::<Vec<_>>()
        };
        let ops = FileOps::new(
            Guard::new([data.clone()]),
            Store::new(Arc::clone(&harness.storage), &data),
            RecycleBin,
            roots,
        );
        ops.revert(id).expect("undone");
        match before {
            Some(text) => assert_eq!(std::fs::read_to_string(&file).expect("kept"), text),
            None => assert!(!file.exists(), "the new file is still there"),
        }
    }
}

/// What changed a file between its Undo and the Undo pressed again after the app restarts.
#[derive(Clone, Copy, Debug)]
enum Between {
    Nothing,
    ThePerson,
    ALaterTurn,
}

/// The reply as the owner saves it once an edit was undone, which `undoneAfterRestart.test.tsx` opens after a restart.
const UNDONE_RECORDING: &str = "../../shared/fixtures/agentevents/edit-undone-saved.json";

#[test]
fn an_undone_edit_stays_undone_after_a_restart_and_a_second_undo_changes_nothing() {
    for between in [Between::Nothing, Between::ThePerson, Between::ALaterTurn] {
        let edit = |id: &str, replace: &str| {
            call_reply(
                id,
                "edit_file",
                &json!({"path": "a.txt", "find": "one", "replace": replace}),
            )
        };
        let harness = Harness::with_files(vec![
            edit("c1", "two"),
            text_reply("Edited."),
            edit("c2", "three"),
            text_reply("Edited again."),
        ]);
        let data = harness.folder.path().join("data");
        let folder = data.join("chats").join(CHAT);
        let file = folder.join("a.txt");
        std::fs::create_dir_all(&folder).expect("the folder");
        std::fs::write(&file, "one\n").expect("the file");
        harness.send("Change a.txt");
        harness.ended(1);
        assert_eq!(std::fs::read_to_string(&file).expect("edited"), "two\n");
        let reply = harness.reply();
        let id = steps_of(&reply)
            .iter()
            .find_map(|step| step.extra["checkpointId"].as_i64())
            .unwrap_or_else(|| panic!("no checkpoint in {reply:?}"));

        let undo = |storage: &Arc<Storage>| {
            let chats = data.join("chats");
            let roots = move |workspace: &str| {
                workspace
                    .strip_prefix("chat:")
                    .and_then(|chat| chat_dir(&chats, chat))
                    .into_iter()
                    .collect::<Vec<_>>()
            };
            FileOps::new(
                Guard::new([data.clone()]),
                Store::new(Arc::clone(storage), &data),
                RecycleBin,
                roots,
            )
        };
        undo(&harness.storage).revert(id).expect("undone");
        assert_eq!(std::fs::read_to_string(&file).expect("put back"), "one\n");
        let later = match between {
            Between::Nothing => None,
            Between::ThePerson => {
                std::fs::write(&file, "mine\n").expect("the person's edit");
                None
            }
            Between::ALaterTurn => {
                harness.send("Change it again");
                harness.ended(2);
                steps_of(&harness.reply())
                    .iter()
                    .find_map(|step| step.extra["checkpointId"].as_i64())
            }
        };
        let now = std::fs::read_to_string(&file).expect("the file");

        // The restart: the chat and the checkpoints read back from the database file.
        let reopened = Arc::new(Storage::open(&data).expect("reopened"));
        let session = session_of(&reopened.load_chat(CHAT).expect("read").expect("the chat"))
            .expect("session");
        let saved = session
            .messages
            .iter()
            .find(|message| message.id == reply.id)
            .expect("the edit's reply");
        assert_eq!(saved, &reply, "{between:?}");
        let ops = undo(&reopened);
        assert!(ops.status(&[id]).expect("status").is_empty(), "{between:?}");
        let again = ops.revert(id).expect_err("nothing to undo");
        assert_eq!(again.to_string(), "There is no such change to undo.");
        assert_eq!(
            std::fs::read_to_string(&file).expect("the file"),
            now,
            "{between:?}"
        );
        if let Some(later) = later {
            ops.revert(later).expect("the later edit undone");
            assert_eq!(std::fs::read_to_string(&file).expect("put back"), "one\n");
        }
        if !matches!(between, Between::Nothing) {
            continue;
        }

        // Ids and times differ from run to run; the recording names the run as the subagent one does.
        let run = harness.kept.agent.lock().unwrap()[0].run_id.clone();
        let text = serde_json::to_string(&reply)
            .expect("json")
            .replace(&run, "run-1");
        let mut saved: Value = serde_json::from_str(&text).expect("json");
        saved["id"] = json!("r1");
        strip_times(&mut saved);
        let folder = std::fs::canonicalize(&folder).expect("the folder");
        let saved = rooted(&saved, &[folder.clone(), strip_verbatim(folder)]);
        let recording = json!({
            "area": "agentEvents",
            "description": "The reply as the owner saves it after an edit, read back once the edit was undone and the app restarted; the store holds none of its checkpoints. Written by `an_undone_edit_stays_undone_after_a_restart_and_a_second_undo_changes_nothing` with DRAGGY_WRITE_FIXTURES=1.",
            "cases": [{"name": "an undone edit after a restart", "expected": saved}],
        });
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(UNDONE_RECORDING);
        if std::env::var_os("DRAGGY_WRITE_FIXTURES").is_some() {
            let text = serde_json::to_string_pretty(&recording).expect("json") + "\n";
            std::fs::write(&path, text).expect("fixture written");
        }
        let kept: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json");
        assert_eq!(kept, recording);
    }
}

#[test]
fn a_rename_during_a_turn_survives_its_save() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![Answer::After(
        Arc::clone(&go),
        Box::new(text_reply("Done.")),
    )]);
    harness.send("Hello");
    harness.running();
    let patch = ChatMetaPatch {
        title: Some("Renamed".to_owned()),
        pinned: Some(true),
        ..ChatMetaPatch::default()
    };
    assert!(harness.turns.patch_meta(CHAT, &patch).expect("patched"));
    go.store(true, Ordering::SeqCst);
    harness.ended(1);

    let stored = harness.stored().expect("stored");
    assert_eq!(stored.title, "Renamed");
    assert_eq!(stored.extra.get("pinned"), Some(&json!(true)));
    assert_eq!(stored.messages[1].text_content.as_deref(), Some("Done."));
    // The window is sent the chat as Rust holds it, which must not put the old title back.
    let states = harness.kept.states.lock().unwrap().clone();
    let shown = states
        .iter()
        .rev()
        .find_map(|state| state.session.clone())
        .expect("a chat state");
    assert_eq!(
        (shown.title.as_str(), shown.extra.get("pinned")),
        ("Renamed", Some(&json!(true)))
    );
}

#[test]
fn a_queue_survives_a_reopen() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![
        Answer::After(Arc::clone(&go), Box::new(text_reply("Done."))),
        text_reply("Later done."),
    ]);
    harness.send("Hello");
    harness.running();
    harness.run(TaskCommand::Enqueue {
        chat_id: CHAT.to_owned(),
        content: "Later".to_owned(),
        attachments: None,
        typed_text: None,
        agent: None,
        title: String::new(),
    });
    let reopened = Harness::open(
        &harness.storage,
        &harness.runs,
        &harness.kept,
        Arc::clone(&harness.window) as Arc<dyn TurnWindow>,
        &Gateway::default(),
        harness.folder.path(),
    );
    let queued = reopened.snapshot().queues;
    assert_eq!(
        queued[CHAT]
            .iter()
            .map(|item| item.content.as_str())
            .collect::<Vec<_>>(),
        ["Later"]
    );
    go.store(true, Ordering::SeqCst);
    harness.ended(2);
    harness.settled();
}

#[test]
fn a_chat_deleted_during_its_turn_stays_deleted() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![Answer::After(
        Arc::clone(&go),
        Box::new(text_reply("Done.")),
    )]);
    harness.send("Hello");
    harness.running();
    assert!(harness.stored().is_some());
    harness.run(TaskCommand::Forget {
        chat_id: CHAT.to_owned(),
    });
    harness.storage.delete_chat(CHAT).expect("deleted");
    go.store(true, Ordering::SeqCst);
    harness.settled();
    harness.turns.flush();
    assert!(harness.stored().is_none());
}

#[test]
fn a_send_after_a_forget_whose_delete_never_came_reads_the_chat_again() {
    let harness = Harness::new(vec![text_reply("First."), text_reply("Second.")]);
    harness.send("Hello");
    harness.ended(1);
    harness.run(TaskCommand::Forget {
        chat_id: CHAT.to_owned(),
    });
    harness.send("Again");
    harness.ended(2);
    harness.turns.flush();
    assert_eq!(
        harness.gateway.bodies_for("Hello").len(),
        2,
        "the second turn saw the history"
    );
    assert!(
        !harness
            .tasks()
            .iter()
            .any(|event| matches!(event, TasksEvent::SaveFailed { .. }))
    );
    assert_eq!(harness.stored().expect("stored").messages.len(), 4);
}

#[test]
fn a_quit_mid_turn_keeps_the_reply_to_be_read_as_interrupted() {
    let harness = Harness::new(vec![Answer::Hang(vec![text_delta("Half an ans")])]);
    harness.send("Hello");
    harness.streaming();
    harness.turns.flush();
    let saved = harness.reply();
    assert_eq!(saved.role, "assistant");
    assert_eq!(saved.stopped, None, "a quit is not a stop");
    assert!(!steps_of(&saved).is_empty());
    harness.settled();
    // Nothing the stopped run says after the flush is written.
    assert_eq!(harness.reply(), saved);
    let reopened = settle_session(harness.stored().expect("stored"));
    assert_eq!(
        reopened.messages.last().and_then(|reply| reply.interrupted),
        Some(true)
    );
    assert!(
        harness.turns.command(TaskCommand::Attach).is_err(),
        "nothing runs after the flush"
    );
}

#[test]
fn a_window_that_does_not_answer_fails_the_turn_with_a_message() {
    let harness = Harness::with_window(Vec::new(), Some(Duration::ZERO));
    harness.send("Hello");
    harness.ended(1);
    let reply = harness.reply();
    assert_eq!(reply.failed, Some(true));
    assert_eq!(reply.error.as_deref(), Some("The window did not answer."));
    let tasks = harness.tasks();
    let asked = tasks.iter().find_map(|event| match event {
        TasksEvent::SetupRequest { request_id, .. } => Some(request_id.clone()),
        _ => None,
    });
    let asked = asked.expect("the setup was asked for");
    assert!(tasks.contains(&TasksEvent::Cancel { request_id: asked }));
}

#[test]
fn an_agent_send_is_refused_with_a_notice() {
    let harness = Harness::new(Vec::new());
    harness.run(TaskCommand::Send {
        chat_id: CHAT.to_owned(),
        content: "Review this".to_owned(),
        attachments: None,
        typed_text: None,
        agent: Some(json!({ "name": "reviewer" })),
        title: "Review".to_owned(),
    });
    harness.ended(1);
    let stored = harness.stored().expect("stored");
    assert_eq!(stored.messages[0].content, "Review this");
    let reply = harness.reply();
    assert_eq!(reply.failed, Some(true));
    assert_eq!(
        reply.error.as_deref(),
        Some("Agents run in the web runtime for now.")
    );
    assert!(harness.window.asked.lock().unwrap().is_empty());
}

#[test]
fn a_note_sent_mid_turn_is_read_at_the_next_pass() {
    let go = Arc::new(AtomicBool::new(false));
    let plan = json!({"steps": "[>] Check the port"});
    let harness = Harness::new(vec![
        Answer::After(
            Arc::clone(&go),
            Box::new(call_reply("c1", "update_plan", &plan)),
        ),
        text_reply("Using 9090."),
    ]);
    harness.send("Pick a port");
    harness.streaming();
    harness.until("the reply exists", |harness| {
        harness
            .stored()
            .is_some_and(|chat| chat.messages.len() == 2)
    });
    harness.run(TaskCommand::Steer {
        chat_id: CHAT.to_owned(),
        content: "Use 9090".to_owned(),
        title: String::new(),
    });
    assert_eq!(harness.turns.snapshot().steers[CHAT], ["Use 9090"]);
    go.store(true, Ordering::SeqCst);
    harness.ended(1);
    let steps = steps_of(&harness.reply());
    assert!(
        steps
            .iter()
            .any(|step| step.kind == "steer" && step.content.as_deref() == Some("Use 9090")),
        "{steps:?}"
    );
    assert!(harness.turns.snapshot().steers.is_empty());
}

#[test]
fn a_plan_the_user_edits_mid_turn_is_not_written_over() {
    let go = Arc::new(AtomicBool::new(false));
    let steps = |port: &str| json!({ "steps": format!("[>] Change the port to {port}") });
    let harness = Harness::new(vec![
        call_reply("c1", "update_plan", &steps("8080")),
        Answer::After(
            Arc::clone(&go),
            Box::new(call_reply("c2", "update_plan", &steps("8080"))),
        ),
        text_reply("Using 9090."),
    ]);
    harness.send("Pick a port");
    let plan = |harness: &Harness| {
        let state = harness.turns.lock();
        let plan = state.manager.session(CHAT)?.plan.clone()?;
        Some(plan[0]["text"].as_str()?.to_owned())
    };
    // The model is writing its second plan now.
    harness.until("the second request is sent", |harness| {
        harness.gateway.bodies().len() == 2
    });
    assert_eq!(plan(&harness).as_deref(), Some("Change the port to 8080"));
    let edit = json!([{ "id": "step-1", "text": "Change the port to 9090", "status": "todo" }]);
    let patch = ChatMetaPatch {
        plan: Some(Some(edit)),
        ..ChatMetaPatch::default()
    };
    assert!(harness.turns.patch_meta(CHAT, &patch).expect("patched"));
    go.store(true, Ordering::SeqCst);
    harness.ended(1);

    assert_eq!(plan(&harness).as_deref(), Some("Change the port to 9090"));
    let sent = harness.gateway.bodies().pop().expect("the last request");
    let heard = sent["messages"].to_string();
    assert!(heard.contains("The user edited the plan"), "{heard}");
    assert!(heard.contains("[ ] Change the port to 9090"), "{heard}");
}

#[test]
fn send_now_stops_the_turn_and_runs_the_new_message() {
    let harness = Harness::new(vec![
        Answer::Hang(vec![text_delta("Half")]),
        text_reply("Fresh."),
    ]);
    harness.send("First");
    harness.streaming();
    harness.run(TaskCommand::SendNow {
        chat_id: CHAT.to_owned(),
        content: "Second".to_owned(),
        attachments: None,
        typed_text: None,
        agent: None,
        title: String::new(),
    });
    harness.ended(2);
    harness.until("the new reply is stored", |harness| {
        harness.stored().is_some_and(|chat| {
            chat.messages
                .last()
                .and_then(|reply| reply.text_content.clone())
                .as_deref()
                == Some("Fresh.")
        })
    });
    let stored = harness.stored().expect("stored");
    let contents: Vec<&str> = stored
        .messages
        .iter()
        .map(|message| message.content.as_str())
        .collect();
    assert_eq!(contents[0], "First");
    assert_eq!(stored.messages[1].stopped, Some(true));
    assert_eq!(contents[2], "Second");
}

#[test]
fn a_fold_keeps_its_notes_and_its_marker() {
    let harness = Harness::new(Vec::new());
    let messages: Vec<Message> = (0..4)
        .map(|index| Message {
            id: format!("m{index}"),
            role: if index % 2 == 0 { "user" } else { "assistant" }.to_owned(),
            content: format!("Message {index}"),
            ..Message::default()
        })
        .collect();
    harness.run(TaskCommand::Create {
        session: Box::new(ChatSession {
            id: CHAT.to_owned(),
            title: "Long chat".to_owned(),
            workspace_id: Some("ws".to_owned()),
            messages,
            ..ChatSession::default()
        }),
    });
    let notes = CompactionState {
        through_index: 2,
        summary: "Earlier, they said hello.".to_owned(),
        updated_at: 1.0,
    };
    *harness.window.fold.lock().unwrap() = Some(FoldDone {
        compaction: notes.clone(),
        tokens: 40,
    });
    let outcome = harness.run(TaskCommand::Compact {
        chat_id: CHAT.to_owned(),
    });
    assert_eq!(outcome, json!("folding"));
    assert_eq!(harness.folded(), CompactOutcome::Done);
    let stored = harness.stored().expect("stored");
    assert_eq!(stored.compaction, Some(notes));
    let marker = stored.messages[3]
        .fold
        .expect("marker under the last reply");
    assert_eq!((marker.status, marker.tokens), (FoldStatus::Done, 40));
}

#[test]
fn the_window_answer_reaches_the_waiting_setup_and_a_new_window_ends_the_wait() {
    let kept = Arc::new(Kept::default());
    let ask = Arc::new(AskWindow::new(Arc::clone(&kept) as Arc<dyn Outbox>, WAIT));
    let request = SetupRequest {
        chat_id: CHAT.to_owned(),
        model: MODEL.to_owned(),
        is_retry: false,
        is_continuation: false,
        resume_research_run_id: None,
        has_context: false,
        grow_from: None,
        measured_key: String::new(),
    };
    let started = Instant::now();
    let asked_id = |kept: &Kept, nth: usize| loop {
        assert!(started.elapsed() < WAIT, "the setup was never asked for");
        let found = kept
            .tasks
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                TasksEvent::SetupRequest { request_id, .. } => Some(request_id.clone()),
                _ => None,
            })
            .nth(nth);
        if let Some(found) = found {
            return found;
        }
        std::thread::sleep(Duration::from_millis(5));
    };

    let waiting = {
        let (ask, request) = (Arc::clone(&ask), request.clone());
        std::thread::spawn(move || ask.setup(&request, &CancelSignal::new()))
    };
    let first = asked_id(&kept, 0);
    assert!(ask.answer(&first, Ok(json!({ "profile": "probed" }))));
    assert_eq!(
        waiting.join().expect("joined"),
        Ok(json!({ "profile": "probed" }))
    );
    assert!(!ask.answer(&first, Ok(Value::Null)), "an answer lands once");

    let waiting = {
        let (ask, request) = (Arc::clone(&ask), request);
        std::thread::spawn(move || ask.setup(&request, &CancelSignal::new()))
    };
    asked_id(&kept, 1);
    ask.attached();
    assert_eq!(waiting.join().expect("joined"), Err(WindowError::Silent));
}

#[test]
fn a_save_waits_for_its_first_change_and_later_ones_do_not_push_it_back() {
    let mut due = SaveDue::default();
    let start = Instant::now();
    due.mark(CHAT, start + SAVE_DELAY);
    due.mark(CHAT, start + Duration::from_millis(500) + SAVE_DELAY);
    assert!(due.take_due(start + Duration::from_millis(699)).is_empty());
    assert_eq!(
        due.next_in(start + Duration::from_millis(600)),
        Some(Duration::from_millis(100))
    );
    assert_eq!(due.take_due(start + SAVE_DELAY), [CHAT]);
    assert_eq!(due.next_in(start + SAVE_DELAY), None);
}

#[test]
fn a_new_turn_waits_for_the_run_it_replaced_to_let_go() {
    let folder = tempfile::tempdir().expect("folder");
    let gateway = Gateway::new(vec![Answer::Hang(vec![text_delta("Half")])]);
    let runs = Arc::new(Runs::new(
        Arc::new(KeptEvents::default()),
        Box::new(NoBrowser),
    ));
    runs.start(
        "run-1",
        CHAT,
        turn_request(folder.path(), PermissionMode::Auto),
        build(&gateway, folder.path(), false),
    )
    .expect("started");
    let waiting = CancelSignal::new();
    assert!(
        !runs.wait_released(CHAT, Duration::ZERO, &waiting),
        "the run still holds the chat"
    );
    assert!(runs.abort(CHAT));
    assert!(runs.wait_released(CHAT, WAIT, &waiting));
}

#[test]
fn a_column_context_ends_with_its_turn_before_the_queue_moves_on() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![
        Answer::After(Arc::clone(&go), Box::new(text_reply("Column answer."))),
        text_reply("Window answer."),
    ]);
    harness.run(TaskCommand::ChatContext {
        chat_id: CHAT.to_owned(),
        context: Some(ChatContext {
            workspace_id: Some("ws".to_owned()),
            model: Some("@column/model".to_owned()),
            permission_mode: Some(PermissionMode::Plan),
            unattended: true,
            ends_with_turn: true,
            ..ChatContext::default()
        }),
    });
    harness.send("Compare this");
    harness.running();
    harness.run(TaskCommand::Enqueue {
        chat_id: CHAT.to_owned(),
        content: "And this".to_owned(),
        attachments: None,
        typed_text: None,
        agent: None,
        title: String::new(),
    });
    go.store(true, Ordering::SeqCst);
    harness.ended(2);
    let models: Vec<String> = harness
        .window
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|asked| asked.model.clone())
        .collect();
    assert_eq!(
        models,
        ["@column/model", MODEL],
        "the follow-up runs on the window's model"
    );
}

#[test]
fn no_path_runs_a_file_defined_agent_on_this_runtime() {
    let agent = json!({ "id": "reviewer", "permissions": "ask" });
    let harness = Harness::new(vec![text_reply("Plain answer.")]);
    let refused = |harness: &Harness, count: usize| {
        harness.ended(count);
        let reply = harness.reply();
        assert_eq!(reply.failed, Some(true));
        assert_eq!(
            reply.error.as_deref(),
            Some("Agents run in the web runtime for now.")
        );
    };
    harness.run(TaskCommand::Send {
        chat_id: CHAT.to_owned(),
        content: "Review".to_owned(),
        attachments: None,
        typed_text: Some("/reviewer Review".to_owned()),
        agent: Some(agent.clone()),
        title: String::new(),
    });
    refused(&harness, 1);
    // Retry and an edit carry the chat's agent on.
    harness.run(TaskCommand::Regenerate {
        chat_id: CHAT.to_owned(),
        index: None,
    });
    refused(&harness, 2);
    assert_eq!(
        harness.run(TaskCommand::EditMessage {
            chat_id: CHAT.to_owned(),
            index: 0,
            content: "Review again".to_owned(),
        }),
        json!(true)
    );
    refused(&harness, 3);
    harness.run(TaskCommand::SendNow {
        chat_id: CHAT.to_owned(),
        content: "Now".to_owned(),
        attachments: None,
        typed_text: None,
        agent: Some(agent),
        title: String::new(),
    });
    refused(&harness, 4);
    assert!(
        harness.window.asked.lock().unwrap().is_empty(),
        "no agent turn reached its setup"
    );
    // A plain send in the same chat runs as before.
    harness.send("Plain");
    harness.ended(5);
    assert_eq!(
        harness.reply().text_content.as_deref(),
        Some("Plain answer.")
    );
}

#[test]
fn a_parked_agent_message_is_refused_when_its_turn_comes() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![Answer::After(
        Arc::clone(&go),
        Box::new(text_reply("First.")),
    )]);
    let view = HostView {
        model: Some(MODEL.to_owned()),
        workspace_id: "ws".to_owned(),
        one_turn_at_a_time: true,
        strings: strings(),
        ..HostView::default()
    };
    harness.run(TaskCommand::Configure { view });
    harness.send("Local work");
    harness.running();
    harness.run(TaskCommand::Send {
        chat_id: "chat-2".to_owned(),
        content: "Review".to_owned(),
        attachments: None,
        typed_text: None,
        agent: Some(json!({ "id": "reviewer", "permissions": "ask" })),
        title: String::new(),
    });
    assert!(
        !harness
            .turns
            .snapshot()
            .running
            .contains(&"chat-2".to_owned())
            && harness.turns.lock().manager.engine_line_waits(),
        "the second local chat waits in line"
    );
    // A follow-up behind the waiting message is queued with its agent.
    harness.run(TaskCommand::Send {
        chat_id: "chat-2".to_owned(),
        content: "Review again".to_owned(),
        attachments: None,
        typed_text: None,
        agent: Some(json!({ "id": "reviewer", "permissions": "ask" })),
        title: String::new(),
    });
    let queued = harness.turns.snapshot().queues["chat-2"][0].clone();
    assert!(queued.agent.is_some());
    go.store(true, Ordering::SeqCst);
    harness.ended(2);
    let refusal = |harness: &Harness| {
        let chat = harness
            .storage
            .load_chat("chat-2")
            .expect("read")
            .expect("stored");
        let chat = session_of(&chat).expect("session");
        chat.messages.last().and_then(|reply| reply.error.clone())
    };
    assert_eq!(
        refusal(&harness).as_deref(),
        Some("Agents run in the web runtime for now.")
    );
    // The queue waits after a failed reply; sending the item now runs it as queued, agent included.
    harness.run(TaskCommand::SendQueuedNow {
        chat_id: "chat-2".to_owned(),
        id: queued.id,
    });
    harness.ended(3);
    assert_eq!(
        refusal(&harness).as_deref(),
        Some("Agents run in the web runtime for now.")
    );
    let asked: Vec<String> = harness
        .window
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|asked| asked.chat_id.clone())
        .collect();
    assert_eq!(asked, [CHAT]);
}

#[test]
fn a_window_that_missed_a_part_hears_the_whole_reply_while_the_turn_waits() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![Answer::After(
        Arc::clone(&go),
        Box::new(text_reply("Done.")),
    )]);
    harness.send("Hello");
    harness.streaming();
    let run_id = harness.turns.lock().live.keys().next().cloned();
    let run_id = run_id.expect("a run");
    let reply = |content: &str| EventBody::Patch {
        content: content.to_owned(),
        text_content: content.to_owned(),
        steps: Vec::new(),
    };
    for content in ["Half", "Half a reply"] {
        harness.turns.run_event(&AgentEvent {
            run_id: run_id.clone(),
            chat_id: CHAT.to_owned(),
            body: reply(content),
            revision: None,
            message_id: None,
        });
    }
    let heard = || harness.kept.agent.lock().unwrap().clone();
    let before = heard();
    harness.run(TaskCommand::Resend { run_id });
    let after = heard();
    assert_eq!(after.len(), before.len() + 1);
    let (last, resent) = (before.last().unwrap(), after.last().unwrap());
    assert_eq!(resent.body, reply("Half a reply"));
    assert!(
        resent.revision > last.revision,
        "an old revision is dropped"
    );
    assert_eq!(resent.message_id, last.message_id);
    go.store(true, Ordering::SeqCst);
    harness.ended(1);
}

#[test]
fn a_replaced_turn_writes_nothing_and_the_window_does_not_hear_it() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![Answer::After(
        Arc::clone(&go),
        Box::new(text_reply("Done.")),
    )]);
    harness.send("Hello");
    harness.running();
    let replaced = Turn {
        chat_id: CHAT.to_owned(),
        generation: 0,
        model: MODEL.to_owned(),
        context: Vec::new(),
        seed: None,
        started_at: 0.0,
        options: draggy_agent::task_manager::TurnOptions::default(),
        signal: CancelSignal::new(),
        fold_wait: None,
        message_id: None,
    };
    harness.turns.lock().live.insert(
        "run-replaced".to_owned(),
        Live {
            turn: replaced,
            children: Vec::new(),
            stopping: false,
            spend: Arc::new(TurnSpend::new(
                SpendStart {
                    chat_id: CHAT.to_owned(),
                    workspace_id: "ws".to_owned(),
                    model: MODEL.to_owned(),
                    budgets: None,
                    overridden: false,
                    temporary: false,
                },
                None,
                Arc::new(budget::TestMoney::default()),
            )),
            heard: delta::Heard::default(),
        },
    );
    harness.turns.run_event(&AgentEvent {
        run_id: "run-replaced".to_owned(),
        chat_id: CHAT.to_owned(),
        body: EventBody::Patch {
            content: "Stale words".to_owned(),
            text_content: "Stale words".to_owned(),
            steps: Vec::new(),
        },
        revision: None,
        message_id: None,
    });
    let heard = harness
        .kept
        .agent
        .lock()
        .unwrap()
        .iter()
        .any(|event| event.run_id == "run-replaced");
    assert!(!heard, "the window never hears a replaced turn's writes");
    harness.turns.lock().live.remove("run-replaced");
    go.store(true, Ordering::SeqCst);
    harness.ended(1);
    assert_eq!(harness.reply().text_content.as_deref(), Some("Done."));
}

#[test]
fn a_child_on_a_local_model_holds_the_engine_until_it_gives_its_slot_back() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![
        Answer::After(Arc::clone(&go), Box::new(text_reply("Parent done."))),
        text_reply("Waited."),
    ]);
    let view = HostView {
        model: Some(MODEL.to_owned()),
        workspace_id: "ws".to_owned(),
        cloud_models: [MODEL.to_owned()].into(),
        one_turn_at_a_time: true,
        strings: strings(),
        ..HostView::default()
    };
    harness.run(TaskCommand::Configure { view });
    harness.send("Spawn a child");
    harness.running();
    let run_id = harness
        .turns
        .lock()
        .live
        .keys()
        .next()
        .cloned()
        .expect("a live run");
    let child = |active: bool| AgentEvent {
        run_id: run_id.clone(),
        chat_id: CHAT.to_owned(),
        body: EventBody::ChildRun {
            model: "@local/child".to_owned(),
            active,
        },
        revision: None,
        message_id: None,
    };
    harness.turns.run_event(&child(true));
    // The parent runs on a cloud model, so only its child keeps a local send waiting.
    harness.run(TaskCommand::ChatContext {
        chat_id: "chat-2".to_owned(),
        context: Some(ChatContext {
            model: Some("@local/other".to_owned()),
            ..ChatContext::default()
        }),
    });
    harness.run(TaskCommand::Send {
        chat_id: "chat-2".to_owned(),
        content: "Local".to_owned(),
        attachments: None,
        typed_text: None,
        agent: None,
        title: String::new(),
    });
    let started = |harness: &Harness| {
        harness
            .turns
            .snapshot()
            .running
            .contains(&"chat-2".to_owned())
    };
    assert!(!started(&harness), "the child holds the engine");
    harness.turns.run_event(&child(false));
    assert!(
        started(&harness),
        "the waiting chat starts once the child gives its slot back"
    );
    go.store(true, Ordering::SeqCst);
    harness.ended(2);
}

#[test]
fn a_dismissed_notice_leaves_the_chat() {
    let harness = Harness::new(Vec::new());
    let mut notice = Message {
        id: "n1".to_owned(),
        role: "user".to_owned(),
        ..Message::default()
    };
    notice
        .extra
        .insert("notice".to_owned(), json!("skill_draft"));
    let reply = Message {
        id: "r1".to_owned(),
        role: "assistant".to_owned(),
        metrics: Some(json!({ "model": MODEL })),
        ..Message::default()
    };
    harness.run(TaskCommand::Create {
        session: Box::new(ChatSession {
            id: CHAT.to_owned(),
            messages: vec![reply, notice],
            ..ChatSession::default()
        }),
    });
    harness.run(TaskCommand::DismissNotice {
        chat_id: CHAT.to_owned(),
        message_id: "n1".to_owned(),
    });
    let stored = harness.stored().expect("stored");
    assert_eq!(stored.messages.len(), 1);
    assert_eq!(stored.messages[0].metrics, Some(json!({ "model": MODEL })));
}

#[test]
fn a_send_waits_for_the_fold_and_says_so_once_the_summary_runs() {
    let harness = Harness::new(vec![text_reply("After the fold.")]);
    let messages: Vec<Message> = ["user", "assistant"]
        .iter()
        .enumerate()
        .map(|(index, role)| Message {
            id: format!("m{index}"),
            role: (*role).to_owned(),
            content: format!("Message {index}"),
            ..Message::default()
        })
        .collect();
    harness.run(TaskCommand::Create {
        session: Box::new(ChatSession {
            id: CHAT.to_owned(),
            workspace_id: Some("ws".to_owned()),
            messages,
            ..ChatSession::default()
        }),
    });
    let gate = Arc::new(AtomicBool::new(false));
    *harness.window.fold_gate.lock().unwrap() = Some(Arc::clone(&gate));
    *harness.window.fold.lock().unwrap() = Some(FoldDone {
        compaction: CompactionState {
            through_index: 1,
            summary: "They said hello.".to_owned(),
            updated_at: 1.0,
        },
        tokens: 10,
    });
    let folding = harness.run(TaskCommand::Compact {
        chat_id: CHAT.to_owned(),
    });
    assert_eq!(folding, json!("folding"));
    harness.send("Next");
    let loading = |harness: &Harness| {
        let state = harness.turns.lock();
        let reply = state
            .manager
            .session(CHAT)
            .and_then(|chat| chat.messages.last().cloned());
        reply.is_some_and(|reply| {
            steps_of(&reply).iter().any(|step| {
                step.kind == "loading" && step.content.as_deref() == Some("compactingConversation")
            })
        })
    };
    assert!(
        !loading(&harness),
        "nothing says it folds before the summary runs"
    );
    harness.run(TaskCommand::FoldStarted {
        chat_id: CHAT.to_owned(),
        tokens: 10,
    });
    harness.until("the waiting reply says the chat is folding", loading);
    assert!(
        harness.window.asked.lock().unwrap().is_empty(),
        "the turn waits for the fold"
    );
    gate.store(true, Ordering::SeqCst);
    assert_eq!(harness.folded(), CompactOutcome::Done);
    harness.ended(1);
    let stored = harness.stored().expect("stored");
    assert_eq!(stored.compaction.map(|notes| notes.through_index), Some(1));
    assert_eq!(
        stored
            .messages
            .last()
            .and_then(|reply| reply.text_content.clone())
            .as_deref(),
        Some("After the fold.")
    );
    assert!(!loading(&harness));
}

/// A chat as an earlier build stored it, written straight into storage.
fn store_raw(storage: &Storage, chat: Value) {
    let chat: draggy_storage::Chat = serde_json::from_value(chat).expect("a storable chat");
    storage.save_chat(&chat).expect("stored");
}

fn stored_json(storage: &Storage, chat_id: &str) -> Option<Value> {
    let chat = storage.load_chat(chat_id).expect("read")?;
    Some(serde_json::to_value(chat).expect("json"))
}

#[test]
fn a_quit_as_a_turn_ends_keeps_the_queued_message_exactly_once() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![Answer::After(
        Arc::clone(&go),
        Box::new(text_reply("Done.")),
    )]);
    harness.send("Hello");
    harness.running();
    harness.run(TaskCommand::Enqueue {
        chat_id: CHAT.to_owned(),
        content: "Later".to_owned(),
        attachments: None,
        typed_text: None,
        agent: None,
        title: String::new(),
    });
    // The window holds the chat as it was before the queued message was taken in, and its quit flush writes it.
    let window_copy = harness
        .storage
        .load_chat(CHAT)
        .expect("read")
        .expect("stored");
    // The next turn waits for its setup, which the quitting window never sends.
    let hold = Arc::new(AtomicBool::new(false));
    *harness.window.setup_gate.lock().unwrap() = Some(Arc::clone(&hold));
    go.store(true, Ordering::SeqCst);
    harness.until("the queued message's turn asks for its setup", |harness| {
        harness.window.asked.lock().unwrap().len() == 2
    });
    let refused = crate::ipc::agent_tasks::unless_held(Some(&harness.turns), CHAT, || {
        harness.storage.save_chat(&window_copy)?;
        Ok(json!({ "success": true }))
    })
    .expect("answered");
    assert_eq!(refused["success"], json!(false));
    harness.turns.flush();
    hold.store(true, Ordering::SeqCst);
    harness.settled();

    let reopened = Storage::open(&harness.folder.path().join("data")).expect("reopened");
    let chat = session_of(&reopened.load_chat(CHAT).expect("read").expect("stored")).expect("chat");
    let in_transcript = chat
        .messages
        .iter()
        .filter(|message| message.content == "Later")
        .count();
    let in_queue = reopened
        .load_queues()
        .expect("queues")
        .get(CHAT)
        .map_or(0, |queue| {
            queue.iter().filter(|item| item.content == "Later").count()
        });
    assert_eq!(in_transcript + in_queue, 1, "{:?}", chat.messages);
}

#[test]
fn a_chat_that_cannot_be_read_refuses_the_send_and_keeps_its_history() {
    let harness = Harness::new(vec![text_reply("Unused.")]);
    store_raw(
        &harness.storage,
        json!({
            "id": CHAT, "title": "Old", "updatedAt": 1000, "workspaceId": "ws",
            "messages": [
                {"id": "m1", "role": 5, "content": "an odd role"},
                {"id": "m2", "role": "assistant", "content": "the history"}
            ]
        }),
    );
    let before = stored_json(&harness.storage, CHAT);
    let send = TaskCommand::Send {
        chat_id: CHAT.to_owned(),
        content: "Next".to_owned(),
        attachments: None,
        typed_text: None,
        agent: None,
        title: "Next".to_owned(),
    };
    assert!(harness.turns.command(send.clone()).is_err());
    assert!(
        harness.turns.command(send).is_err(),
        "and again, never going on"
    );
    harness.turns.flush();
    assert_eq!(stored_json(&harness.storage, CHAT), before);
    assert!(harness.window.asked.lock().unwrap().is_empty());
}

#[test]
fn a_row_the_owner_did_not_read_is_never_written_over() {
    let harness = Harness::new(Vec::new());
    // The owner looks the chat up and finds nothing; then a row appears behind its back.
    harness.run(TaskCommand::Stop {
        chat_id: CHAT.to_owned(),
    });
    store_raw(
        &harness.storage,
        json!({
            "id": CHAT, "title": "Old", "updatedAt": 1000, "workspaceId": "ws",
            "messages": [{"id": "m1", "role": "user", "content": "the history"}]
        }),
    );
    let before = stored_json(&harness.storage, CHAT);
    harness
        .window
        .setups
        .lock()
        .unwrap()
        .push_back(Err(WindowError::Silent));
    harness.send("Next");
    harness.ended(1);
    harness.turns.flush();
    assert_eq!(stored_json(&harness.storage, CHAT), before);
    assert!(
        harness.tasks().iter().any(
            |event| matches!(event, TasksEvent::SaveFailed { chat_id, .. } if chat_id == CHAT)
        )
    );
}

/// Every chat the storage fixtures hold, as storage reads it back after a save: the shapes earlier builds wrote.
fn fixture_chats() -> Vec<(String, Value)> {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shared/fixtures/storage");
    fn walk(name: &str, value: &Value, out: &mut Vec<(String, Value)>) {
        match value {
            Value::Object(map) => {
                if map.contains_key("messages") && map.get("id").is_some_and(Value::is_string) {
                    out.push((name.to_owned(), value.clone()));
                }
                map.values().for_each(|item| walk(name, item, out));
            }
            Value::Array(items) => items.iter().for_each(|item| walk(name, item, out)),
            _ => {}
        }
    }
    let mut chats = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(&root)
        .expect("fixtures")
        .map(|entry| entry.expect("entry").path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        match path.extension().and_then(|ext| ext.to_str()) {
            Some("json") => {
                let text = std::fs::read_to_string(&path).expect("fixture");
                walk(
                    &name,
                    &serde_json::from_str(&text).expect("json"),
                    &mut chats,
                );
            }
            Some("db") => {
                let dir = tempfile::tempdir().expect("dir");
                std::fs::copy(&path, dir.path().join("draggy.db")).expect("copy");
                let storage = Storage::open(dir.path()).expect("open");
                for chat in storage.load_chats().expect("chats") {
                    chats.push((name.clone(), serde_json::to_value(chat).expect("json")));
                }
            }
            _ => {}
        }
    }
    chats
}

/// The same JSON with every number as a float, since a stored 9 reads back as 9.0 once Rust has written it.
/// A chat as JSON to compare: every number a float, since a stored 9 reads back as 9.0 once Rust has written it,
/// and an empty message id as the position id storage gives it on any save.
fn comparable(chat: &Value) -> Value {
    let mut chat = numbers_as_floats(chat);
    if let Some(Value::Array(messages)) = chat.get_mut("messages") {
        for (index, message) in messages.iter_mut().enumerate() {
            if message.get("id") == Some(&json!("")) {
                message["id"] = json!(format!("message-{index}"));
            }
        }
    }
    chat
}

fn numbers_as_floats(value: &Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64()),
        Value::Array(items) => Value::Array(items.iter().map(numbers_as_floats).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), numbers_as_floats(item)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[test]
fn every_stored_shape_either_keeps_every_field_through_a_send_or_is_refused_untouched() {
    let app_written = [
        "electron-2.0.db",
        "legacy-messages.db",
        "v127-written.db",
        "rust-written.db",
    ];
    let (kept, refused) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let chats = Mutex::new(fixture_chats().into_iter());
    let next_chat = || chats.lock().unwrap().next();
    let check_chats = || {
        while let Some((file, value)) = next_chat() {
            let Ok(chat) = serde_json::from_value::<draggy_storage::Chat>(value) else {
                continue;
            };
            let mut harness = Harness::new(vec![text_reply("Answer.")]);
            harness.wait = DISK_WAIT;
            let Some(id) = chat.id.clone() else {
                continue;
            };
            if harness.storage.save_chat(&chat).is_err() {
                continue;
            }
            let chat = harness
                .storage
                .load_chat(&id)
                .expect("read")
                .expect("stored");
            let before = serde_json::to_value(&chat).expect("json");
            // Reading a chat into the owner's types and back loses nothing.
            if let Ok(session) = session_of(&chat) {
                let back = serde_json::to_value(chat_of(&session).expect("back")).expect("json");
                assert_eq!(comparable(&back), comparable(&before), "{file} {id}");
            }
            let sent = harness.turns.command(TaskCommand::Send {
                chat_id: id.clone(),
                content: "Next".to_owned(),
                attachments: None,
                typed_text: None,
                agent: None,
                title: String::new(),
            });
            if sent.is_err() {
                assert!(
                    !app_written.contains(&file.as_str()),
                    "{file} {id}: {sent:?}"
                );
                harness.turns.flush();
                assert_eq!(stored_json(&harness.storage, &id).as_ref(), Some(&before));
                refused.lock().unwrap().push(format!("{file} {id}"));
                continue;
            }
            harness.ended(1);
            harness.turns.flush();
            let after = stored_json(&harness.storage, &id).expect("stored");
            // What the person sees of the earlier messages is the chat as loaded and settled, as the window settles it.
            let settled = session_of(&chat)
                .map(settle_session)
                .and_then(|session| chat_of(&session));
            let settled =
                comparable(&serde_json::to_value(settled.expect("settled")).expect("json"));
            let earlier = settled["messages"].as_array().cloned().unwrap_or_default();
            let now = comparable(&after)["messages"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(now.len(), earlier.len() + 2, "{file} {id}");
            for (old, new) in earlier.iter().zip(&now) {
                assert_eq!(old, new, "{file} {id}");
            }
            for key in [
                "title",
                "workspaceId",
                "plan",
                "pinned",
                "view",
                "generation",
            ] {
                assert_eq!(before.get(key), after.get(key), "{file} {id} {key}");
            }
            assert_eq!(
                numbers_as_floats(&before["compaction"]),
                numbers_as_floats(&after["compaction"]),
                "{file} {id}"
            );
            kept.fetch_add(1, Ordering::SeqCst);
        }
    };
    // Every chat needs a database of its own, which is slow to make on Windows, so the chats share out the cores.
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, usize::from) {
            scope.spawn(check_chats);
        }
    });
    let (kept, mut refused) = (kept.into_inner(), refused.into_inner().unwrap());
    refused.sort();
    assert!(kept > 100, "only {kept} chats kept");
    println!("{kept} chats kept every field; refused untouched: {refused:?}");
}

#[test]
fn a_whole_chat_write_waits_its_turn_behind_the_owner_and_never_lands_on_a_held_chat() {
    let harness = Harness::new(vec![text_reply("Hi.")]);
    let write = |chat_id: &str| {
        let chat: draggy_storage::Chat = serde_json::from_value(json!({
            "id": chat_id, "title": "From the window", "messages": []
        }))
        .expect("chat");
        crate::ipc::agent_tasks::unless_held(Some(&harness.turns), chat_id, || {
            harness.storage.save_chat(&chat)?;
            Ok(json!({ "success": true }))
        })
        .expect("answered")
    };
    assert_eq!(
        write("chat-2")["success"],
        json!(true),
        "a chat the owner does not hold"
    );
    harness.send("Hello");
    harness.ended(1);
    assert_eq!(write(CHAT)["success"], json!(false));
    assert_eq!(harness.stored().expect("stored").messages.len(), 2);
}

#[test]
fn a_stop_or_a_delete_while_the_turn_waits_to_hear_where_commands_run_ends_the_wait_and_runs_nothing()
 {
    for delete in [false, true] {
        let (harness, ran) = Harness::with_commands(vec![
            call_reply("c1", "run_command", &json!({"command": "make"})),
            text_reply("Done."),
        ]);
        harness.send("Build it");
        // Nobody answers, so the turn would wait out the window's limit without the stop.
        harness.until("the turn asks where commands run", |harness| {
            harness
                .kept
                .agent
                .lock()
                .unwrap()
                .iter()
                .any(|event| matches!(event.body, EventBody::Sandbox { .. }))
        });
        let asked = Instant::now();
        if delete {
            crate::ipc::agent_tasks::deleting(
                Some(&harness.turns),
                |session| session.id == CHAT,
                || harness.storage.delete_chat(CHAT),
            )
            .expect("deleted");
        } else {
            harness.run(TaskCommand::Stop {
                chat_id: CHAT.to_owned(),
            });
        }
        harness.settled();
        assert!(
            asked.elapsed() < Duration::from_secs(5),
            "the wait ran on after the stop"
        );
        assert_eq!(ran.load(Ordering::SeqCst), 0, "delete {delete}");
        assert_eq!(
            harness.gateway.bodies().len(),
            1,
            "the model was asked again"
        );
        assert!(harness.runs.prompts().is_empty());
        assert!(harness.turns.snapshot().running.is_empty());
    }
}

#[test]
fn a_chat_deleted_mid_turn_through_the_owner_stays_deleted() {
    let harness = Harness::new(vec![Answer::Hang(vec![text_delta("Half")])]);
    harness.send("Hello");
    harness.streaming();
    crate::ipc::agent_tasks::deleting(
        Some(&harness.turns),
        |session| session.id == CHAT,
        || harness.storage.delete_chat(CHAT),
    )
    .expect("deleted");
    harness.advance(SAVE_DELAY);
    harness.turns.flush();
    harness.settled();
    assert!(harness.stored().is_none());
    assert!(harness.turns.snapshot().running.is_empty());
}

#[test]
fn a_rename_of_a_chat_the_owner_does_not_hold_does_not_load_it() {
    let harness = Harness::new(Vec::new());
    store_raw(
        &harness.storage,
        json!({"id": CHAT, "title": "Old", "messages": [{"id": "m1", "role": "user", "content": "hi"}]}),
    );
    let patch = ChatMetaPatch {
        title: Some("Renamed".to_owned()),
        ..ChatMetaPatch::default()
    };
    assert!(harness.turns.patch_meta(CHAT, &patch).expect("patched"));
    assert_eq!(harness.stored().expect("stored").title, "Renamed");
    assert!(harness.turns.lock().manager.session(CHAT).is_none());
}

#[test]
fn a_failed_save_stays_due_and_lands_at_the_quit() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![Answer::After(
        Arc::clone(&go),
        Box::new(text_reply("Done.")),
    )]);
    harness.send("Hello");
    harness.running();
    let db = rusqlite::Connection::open(harness.folder.path().join("data").join("draggy.db"))
        .expect("raw open");
    db.execute_batch(
        "CREATE TRIGGER refuse BEFORE UPDATE ON chats BEGIN SELECT RAISE(ABORT, 'disk busy'); END;",
    )
    .expect("trigger");
    go.store(true, Ordering::SeqCst);
    harness.ended(1);
    assert!(
        harness
            .tasks()
            .iter()
            .any(|event| matches!(event, TasksEvent::SaveFailed { .. }))
    );
    assert_eq!(
        harness.stored().expect("stored").messages[1].text_content,
        None
    );
    let unsaved = harness.turns.unsaved_chat(CHAT).expect("held");
    let unsaved = session_of(&unsaved).expect("read");
    assert_eq!(unsaved.messages[1].text_content.as_deref(), Some("Done."));
    db.execute_batch("DROP TRIGGER refuse;").expect("dropped");
    harness.turns.flush();
    assert!(harness.turns.unsaved_chat(CHAT).is_none());
    assert_eq!(
        harness.stored().expect("stored").messages[1]
            .text_content
            .as_deref(),
        Some("Done.")
    );
}

#[test]
fn a_failed_save_is_tried_again_by_the_clock_not_at_every_command() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![Answer::After(
        Arc::clone(&go),
        Box::new(text_reply("Done.")),
    )]);
    harness.send("Hello");
    harness.running();
    let db = rusqlite::Connection::open(harness.folder.path().join("data").join("draggy.db"))
        .expect("raw open");
    db.execute_batch(
        "CREATE TRIGGER refuse BEFORE UPDATE ON chats BEGIN SELECT RAISE(ABORT, 'disk busy'); END;",
    )
    .expect("trigger");
    go.store(true, Ordering::SeqCst);
    harness.ended(1);
    for _ in 0..3 {
        harness.run(TaskCommand::Stop {
            chat_id: CHAT.to_owned(),
        });
    }
    let notices = |harness: &Harness| {
        harness
            .tasks()
            .iter()
            .filter(|event| matches!(event, TasksEvent::SaveFailed { .. }))
            .count()
    };
    assert_eq!(notices(&harness), 1, "said once for the run of failures");
    db.execute_batch("DROP TRIGGER refuse;").expect("dropped");
    harness.run(TaskCommand::Stop {
        chat_id: CHAT.to_owned(),
    });
    let reply = |harness: &Harness| {
        harness.stored().expect("stored").messages[1]
            .text_content
            .clone()
    };
    assert_eq!(
        reply(&harness),
        None,
        "a command does not try again before its time"
    );
    harness.advance(SAVE_RETRY);
    harness.until("the save is tried again", |harness| {
        reply(harness).as_deref() == Some("Done.")
    });
    assert_eq!(notices(&harness), 1);
    harness.turns.flush();
}

#[test]
fn a_streaming_reply_is_saved_once_its_first_change_has_waited() {
    let harness = Harness::new(vec![Answer::Hang(vec![text_delta("Half an ans")])]);
    harness.send("Hello");
    harness.streaming();
    let saved_text = |harness: &Harness| {
        harness
            .stored()
            .and_then(|chat| chat.messages.last().cloned())
            .map(|reply| reply.steps.unwrap_or_default().len())
            .unwrap_or_default()
    };
    assert_eq!(saved_text(&harness), 0, "not before the delay");
    harness.advance(SAVE_DELAY - Duration::from_millis(1));
    // The timer looked at the moved clock and found nothing due; one more look must not save either.
    harness.advance(Duration::ZERO);
    assert_eq!(saved_text(&harness), 0);
    harness.advance(Duration::from_millis(1));
    harness.until("the streaming reply is saved", |harness| {
        saved_text(harness) > 0
    });
    harness.turns.flush();
    harness.settled();
}

#[test]
fn queues_imported_after_the_owner_started_are_held_and_kept() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![Answer::After(
        Arc::clone(&go),
        Box::new(text_reply("Done.")),
    )]);
    store_raw(
        &harness.storage,
        json!({"id": CHAT, "title": "Old", "messages": [{"id": "m1", "role": "user", "content": "hi"}]}),
    );
    // The owner has read the chat, and the stored queues, before the window's import lands.
    harness.run(TaskCommand::Stop {
        chat_id: CHAT.to_owned(),
    });
    let file = json!({"name": "a.txt", "type": "text/plain", "content": "kept"});
    let item = StoredQueueItem {
        id: "q1".to_owned(),
        content: "From the web runtime".to_owned(),
        attachments: Some(vec![file.clone()]),
        typed_text: None,
        agent: None,
    };
    let imported = harness
        .turns
        .import_queues(&[(CHAT.to_owned(), vec![item])].into())
        .expect("imported");
    assert_eq!(imported, 1);
    harness.send("Hello");
    harness.running();
    harness.run(TaskCommand::Enqueue {
        chat_id: CHAT.to_owned(),
        content: "Typed here".to_owned(),
        attachments: None,
        typed_text: None,
        agent: None,
        title: String::new(),
    });
    let queues = harness.storage.load_queues().expect("queues");
    let stored: Vec<&str> = queues[CHAT]
        .iter()
        .map(|item| item.content.as_str())
        .collect();
    assert_eq!(stored, ["From the web runtime", "Typed here"]);
    // The queue was written again with the second message, so its files went through the task manager.
    assert_eq!(queues[CHAT][0].attachments, Some(vec![file]));
    harness.turns.flush();
    go.store(true, Ordering::SeqCst);
    harness.settled();
}

#[test]
fn a_fold_never_holds_up_the_chat_and_stop_ends_it() {
    let harness = Harness::new(Vec::new());
    let messages: Vec<Message> = (0..4)
        .map(|index| Message {
            id: format!("m{index}"),
            role: if index % 2 == 0 { "user" } else { "assistant" }.to_owned(),
            content: format!("Message {index}"),
            ..Message::default()
        })
        .collect();
    harness.run(TaskCommand::Create {
        session: Box::new(ChatSession {
            id: CHAT.to_owned(),
            workspace_id: Some("ws".to_owned()),
            messages,
            ..ChatSession::default()
        }),
    });
    let gate = Arc::new(AtomicBool::new(false));
    *harness.window.fold_gate.lock().unwrap() = Some(gate);
    let (sender, answers) = std::sync::mpsc::channel();
    let turns = Arc::clone(&harness.turns);
    std::thread::spawn(move || {
        let _ = sender.send(turns.command(TaskCommand::Compact {
            chat_id: CHAT.to_owned(),
        }));
    });
    let answer = answers.recv_timeout(WAIT).expect("compact answers at once");
    assert_eq!(answer, Ok(json!("folding")));
    harness.run(TaskCommand::FoldStarted {
        chat_id: CHAT.to_owned(),
        tokens: 30,
    });
    let marker = |harness: &Harness| {
        harness.stored().expect("stored").messages[3]
            .fold
            .map(|fold| fold.status)
    };
    assert_eq!(marker(&harness), Some(FoldStatus::Running));
    harness.run(TaskCommand::Stop {
        chat_id: CHAT.to_owned(),
    });
    assert_eq!(harness.folded(), CompactOutcome::Failed);
    assert_eq!(marker(&harness), None);
    assert!(harness.stored().expect("stored").compaction.is_none());
}

#[test]
fn a_stopped_fold_that_ends_after_the_next_compact_leaves_the_new_one_alone() {
    let harness = Harness::new(Vec::new());
    let messages: Vec<Message> = (0..4)
        .map(|index| Message {
            id: format!("m{index}"),
            role: if index % 2 == 0 { "user" } else { "assistant" }.to_owned(),
            content: format!("Message {index}"),
            ..Message::default()
        })
        .collect();
    harness.run(TaskCommand::Create {
        session: Box::new(ChatSession {
            id: CHAT.to_owned(),
            workspace_id: Some("ws".to_owned()),
            messages,
            ..ChatSession::default()
        }),
    });
    let notes = CompactionState {
        through_index: 2,
        summary: "Earlier, they said hello.".to_owned(),
        updated_at: 1.0,
    };
    *harness.window.fold.lock().unwrap() = Some(FoldDone {
        compaction: notes.clone(),
        tokens: 40,
    });
    let (first, second) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    harness
        .window
        .fold_ends
        .lock()
        .unwrap()
        .extend([Arc::clone(&first), Arc::clone(&second)]);
    let asked = |count: usize| {
        harness.until("the window was asked to fold", |harness| {
            harness.window.folds_asked.load(Ordering::SeqCst) == count
        });
    };
    // Each fold's thread keeps a weak handle on the owner until its end is written; the count says when the first is done.
    // The save thread's strong handle comes and goes, so only the weak count is steady.
    let held = Arc::weak_count(&harness.turns);
    let compact = || {
        harness.run(TaskCommand::Compact {
            chat_id: CHAT.to_owned(),
        })
    };
    let fold_started = |tokens: i64| {
        harness.run(TaskCommand::FoldStarted {
            chat_id: CHAT.to_owned(),
            tokens,
        });
    };
    assert_eq!(compact(), json!("folding"));
    asked(1);
    fold_started(30);
    harness.run(TaskCommand::Stop {
        chat_id: CHAT.to_owned(),
    });
    assert_eq!(compact(), json!("folding"));
    asked(2);
    let marker = |harness: &Harness| {
        harness.stored().expect("stored").messages[3]
            .fold
            .map(|fold| fold.status)
    };
    assert_eq!(
        marker(&harness),
        None,
        "the stopped fold's marker went with it"
    );
    first.store(true, Ordering::SeqCst);
    harness.until("the stopped fold ended", |harness| {
        Arc::weak_count(&harness.turns) == held + 1
    });
    fold_started(40);
    second.store(true, Ordering::SeqCst);
    assert_eq!(harness.folded(), CompactOutcome::Done);
    let folded: Vec<CompactOutcome> = harness
        .tasks()
        .iter()
        .filter_map(|event| match event {
            TasksEvent::Folded { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .collect();
    assert_eq!(
        folded,
        [CompactOutcome::Done],
        "the window heard only the fold it waits on"
    );
    let stored = harness.stored().expect("stored");
    assert_eq!(stored.compaction, Some(notes));
    let marker = stored.messages[3]
        .fold
        .expect("marker under the last reply");
    assert_eq!((marker.status, marker.tokens), (FoldStatus::Done, 40));
}

#[test]
fn a_note_is_taken_back_by_its_words() {
    let go = Arc::new(AtomicBool::new(false));
    let harness = Harness::new(vec![Answer::After(
        Arc::clone(&go),
        Box::new(text_reply("Done.")),
    )]);
    harness.send("Hello");
    harness.streaming();
    for note in ["first", "second"] {
        harness.run(TaskCommand::Steer {
            chat_id: CHAT.to_owned(),
            content: note.to_owned(),
            title: String::new(),
        });
    }
    let unsteer = |note: &str| {
        harness.run(TaskCommand::Unsteer {
            chat_id: CHAT.to_owned(),
            note: note.to_owned(),
        })
    };
    assert_eq!(unsteer("second"), json!(true));
    assert_eq!(unsteer("gone"), json!(false));
    assert_eq!(harness.turns.snapshot().steers[CHAT], ["first"]);
    go.store(true, Ordering::SeqCst);
    harness.ended(1);
}

#[test]
fn a_chat_with_its_own_context_says_so_in_its_setup_request() {
    let harness = Harness::new(vec![text_reply("Column."), text_reply("Plain.")]);
    harness.run(TaskCommand::ChatContext {
        chat_id: CHAT.to_owned(),
        context: Some(ChatContext {
            permission_mode: Some(PermissionMode::Plan),
            ..ChatContext::default()
        }),
    });
    harness.send("Compare");
    harness.ended(1);
    harness.run(TaskCommand::Send {
        chat_id: "chat-2".to_owned(),
        content: "Plain".to_owned(),
        attachments: None,
        typed_text: None,
        agent: None,
        title: String::new(),
    });
    harness.ended(2);
    let asked: Vec<(String, bool)> = harness
        .window
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|asked| (asked.chat_id.clone(), asked.has_context))
        .collect();
    assert_eq!(
        asked,
        [(CHAT.to_owned(), true), ("chat-2".to_owned(), false)]
    );
}

#[test]
fn a_steering_read_after_the_quit_takes_and_writes_nothing() {
    let harness = Harness::new(vec![Answer::Hang(vec![text_delta("Half")])]);
    harness.send("Hello");
    harness.streaming();
    harness.run(TaskCommand::Steer {
        chat_id: CHAT.to_owned(),
        content: "Late note".to_owned(),
        title: String::new(),
    });
    let turn = harness
        .turns
        .lock()
        .live
        .values()
        .next()
        .map(|live| live.turn.clone())
        .expect("a live turn");
    harness.turns.flush();
    let stored = harness.stored();
    let read = harness.turns.steering(&turn);
    assert!((read.notes)().is_empty());
    assert_eq!(harness.turns.snapshot().steers[CHAT], ["Late note"]);
    assert_eq!(harness.stored(), stored);
    harness.settled();
}

#[test]
fn an_end_hook_that_panics_still_lets_the_window_hear_the_end() {
    let folder = tempfile::tempdir().expect("folder");
    let gateway = Gateway::new(vec![text_reply("Done.")]);
    let heard = Arc::new(KeptEvents::default());
    let runs = Arc::new(Runs::new(
        Arc::new(KeptEvents::default()),
        Box::new(NoBrowser),
    ));
    let hooks = RunHooks {
        sink: Arc::clone(&heard) as Arc<dyn EventSink>,
        cancel: CancelSignal::new(),
        on_end: Box::new(|_| panic!("bookkeeping failed")),
    };
    let run = runs
        .start_with(
            "run-1",
            CHAT,
            turn_request(folder.path(), PermissionMode::Auto),
            build(&gateway, folder.path(), false),
            Some(hooks),
        )
        .expect("started");
    assert!(run.join().is_ok(), "the run thread ended normally");
    let ended = heard.taken();
    assert!(
        ended
            .iter()
            .any(|event| matches!(event.body, EventBody::Done { .. }))
    );
}

#[test]
fn every_word_rust_reads_from_the_view_is_in_the_shared_list() {
    let list: Value = serde_json::from_str(include_str!("../../../../../shared/strings/view.json"))
        .expect("list");
    let listed: Vec<&str> = list["keys"]
        .as_array()
        .expect("keys")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = root.join("../../core/crates/agent/src");
    let mut files = vec![core.join("task_manager.rs")];
    for folder in [root.join("src/agent/chats"), core.join("task_manager")] {
        let entries = std::fs::read_dir(folder).expect("folder");
        files.extend(entries.flatten().map(|entry| entry.path()));
    }
    let mut read = BTreeSet::new();
    for file in files.iter().filter(|file| !file.ends_with("tests.rs")) {
        let source = std::fs::read_to_string(file).unwrap_or_default();
        for call in ["self.text(\"", "view.text(\"", "view().strings, \""] {
            for (at, _) in source.match_indices(call) {
                let rest = &source[at + call.len()..];
                read.insert(rest[..rest.find('"').unwrap_or(0)].to_owned());
            }
        }
    }
    read.extend(draggy_agent::budget::BUDGET_WORDS.map(str::to_owned));
    let unlisted: Vec<&String> = read
        .iter()
        .filter(|key| !listed.contains(&key.as_str()))
        .collect();
    assert!(
        read.contains("windowDidNotAnswer") && read.contains("messageQueued"),
        "{read:?}"
    );
    assert!(
        unlisted.is_empty(),
        "read from the view but not in shared/strings/view.json: {unlisted:?}"
    );
}

#[test]
fn a_turns_hook_notices_are_stored_and_a_once_a_chat_line_shows_once() {
    let harness = Harness::new(vec![Answer::Hang(vec![text_delta("Working")])]);
    harness.send("Hello");
    harness.streaming();
    let run_id = harness.kept.agent.lock().unwrap()[0].run_id.clone();
    let notice = |content: &str, once_key: Option<&str>| AgentEvent {
        run_id: run_id.clone(),
        chat_id: CHAT.to_owned(),
        body: EventBody::Notice {
            notice: "hook_note".to_owned(),
            content: content.to_owned(),
            once_key: once_key.map(str::to_owned),
        },
        revision: None,
        message_id: None,
    };
    for _ in 0..2 {
        harness.turns.run_event(&notice(
            "The hook timed out.",
            Some("PreToolUse\n\n./slow.sh\ntimedOut"),
        ));
        harness.turns.run_event(&notice("A hook failed.", None));
    }
    let notes: Vec<(String, Value)> = harness
        .stored()
        .expect("stored")
        .messages
        .iter()
        .filter_map(|message| {
            Some((
                message.content.clone(),
                message.extra.get("notice")?.clone(),
            ))
        })
        .collect();
    assert_eq!(
        notes,
        [
            ("The hook timed out.".to_owned(), json!("hook_note")),
            ("A hook failed.".to_owned(), json!("hook_note")),
            ("A hook failed.".to_owned(), json!("hook_note")),
        ]
    );
    assert!(
        !harness
            .kept
            .agent
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event.body, EventBody::Notice { .. })),
        "the chat's state carries the notice, not a live event"
    );
    harness.run(TaskCommand::Stop {
        chat_id: CHAT.to_owned(),
    });
    harness.settled();
    assert_eq!(harness.turns.lock().shown_once.len(), 1);
    harness.turns.delete(|session| session.id == CHAT, || ());
    assert!(
        harness.turns.lock().shown_once.is_empty(),
        "a deleted chat's lines are forgotten"
    );
}

/// An approved run of this chat, gathering, held in a slot as a turn's research group holds it.
fn gathering_run(storage: &Arc<Storage>, id: &str) -> LiveSlot {
    let plan = read_plan(&json!({ "question": "Q?", "subQuestions": "A | a?", "depth": "quick" }))
        .expect("plan");
    let mut session = ResearchSession::start(
        SqliteResearchStore::new(Arc::clone(storage)),
        SystemClock,
        id,
        plan,
        None,
        Some(CHAT.to_owned()),
    )
    .expect("started");
    session.approve_plan(None).expect("approved");
    Arc::new(Mutex::new(Some(session)))
}

/// How the run stands in its ledger, as the next launch reads it.
fn ledger_status(storage: &Arc<Storage>, id: &str) -> RunStatus {
    ResearchSession::resume(
        SqliteResearchStore::new(Arc::clone(storage)),
        SystemClock,
        id,
    )
    .expect("ledger")
    .run()
    .status
}

fn slot_is_empty(slot: &LiveSlot) -> bool {
    slot.lock().unwrap().is_none()
}

/// A turn holding a gathering run, streaming, with its slot in `sessions` as the registry's listener puts it.
fn researching(sessions: &Sessions) -> (Harness, LiveSlot) {
    let held = Mutex::new(None);
    let harness =
        Harness::with_research(vec![Answer::Hang(vec![text_delta("Reading")])], |storage| {
            let slot = gathering_run(storage, "run-q");
            sessions.adopt("run-q", &slot);
            *held.lock().unwrap() = Some(slot.clone());
            Some(TurnResearch {
                storage: Arc::clone(storage),
                slot,
                resumed: false,
                hold: None,
            })
        });
    harness.send("Research it");
    harness.streaming();
    let slot = held.into_inner().unwrap().expect("slot");
    (harness, slot)
}

#[test]
fn a_quit_mid_run_leaves_the_research_run_to_resume() {
    let sessions = Sessions::default();
    let (harness, _slot) = researching(&sessions);
    // `begin_quit`: once the window has saved, its step for turns runs with the database still open.
    super::super::stop_for_quit(Some(&harness.turns), &harness.runs, &sessions);
    // The stopped turn wakes and settles before the close, so whatever it writes reaches the ledger.
    harness.settled();
    harness.storage.close();
    // `shutdown`, on the exit event that follows, runs the same step again.
    super::super::stop_for_quit(Some(&harness.turns), &harness.runs, &sessions);
    let reopened = Arc::new(Storage::open(&harness.folder.path().join("data")).expect("storage"));
    assert_eq!(
        ledger_status(&reopened, "run-q"),
        RunStatus::Gathering,
        "a quit leaves the run open"
    );
    let (_, prompt) = crate::ipc::research::resumed(&Sessions::default(), &reopened, "run-q")
        .expect("carries on");
    assert!(prompt.contains("Search and read"), "{prompt}");
}

#[test]
fn the_persons_stop_cancels_the_research_run() {
    let sessions = Sessions::default();
    let (harness, slot) = researching(&sessions);
    harness.run(TaskCommand::Stop {
        chat_id: CHAT.to_owned(),
    });
    harness.settled();
    assert_eq!(
        ledger_status(&harness.storage, "run-q"),
        RunStatus::Cancelled
    );
    assert!(!slot_is_empty(&slot));
}

#[test]
fn a_resumed_run_whose_turn_is_stopped_before_it_starts_is_let_go() {
    let waiting = Arc::new(AtomicBool::new(false));
    let gate = Arc::new(AtomicBool::new(false));
    let held = Mutex::new(None);
    let harness = Harness::with_research(vec![text_reply("Never.")], |storage| {
        let slot = gathering_run(storage, "run-r");
        *held.lock().unwrap() = Some(slot.clone());
        Some(TurnResearch {
            storage: Arc::clone(storage),
            slot,
            resumed: true,
            hold: Some((Arc::clone(&waiting), Arc::clone(&gate))),
        })
    });
    harness.send("Resume the research");
    harness.until("the tools are being listed", |_| {
        waiting.load(Ordering::SeqCst)
    });
    harness.run(TaskCommand::Stop {
        chat_id: CHAT.to_owned(),
    });
    gate.store(true, Ordering::SeqCst);
    harness.ended(1);
    // The launch's unused build lets the run go as the launch returns, just after the turn ended.
    harness.until("the run was let go", |_| {
        slot_is_empty(held.lock().unwrap().as_ref().expect("slot"))
    });
    assert_eq!(
        ledger_status(&harness.storage, "run-r"),
        RunStatus::Gathering
    );
    assert!(harness.gateway.bodies().is_empty());
}

#[test]
fn a_resumed_run_whose_turn_fails_to_start_is_let_go() {
    let held = Mutex::new(None);
    let unwind = Duration::from_millis(300);
    let busy = vec![Answer::Hang(vec![text_delta("Busy")])];
    let harness = Harness::with_research_held(busy, unwind, |storage| {
        let slot = gathering_run(storage, "run-f");
        *held.lock().unwrap() = Some(slot.clone());
        Some(TurnResearch {
            storage: Arc::clone(storage),
            slot,
            resumed: true,
            hold: None,
        })
    });
    // Another run holds the chat and never lets go, so the turn cannot start.
    let request = turn_request(harness.folder.path(), PermissionMode::Auto);
    let other = build(&harness.gateway, harness.folder.path(), false);
    harness
        .runs
        .start("other", CHAT, request, other)
        .expect("started");
    harness.send("Resume the research");
    // The turn waits its full unwind time for the chat before it gives up.
    let started = Instant::now();
    while !harness
        .tasks()
        .iter()
        .any(|event| matches!(event, TasksEvent::Ended { failed: true, .. }))
    {
        assert!(
            started.elapsed() < WAIT * 3,
            "the turn never gave up: {:?}",
            harness.tasks()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // The launch's unused build lets the run go as the launch returns, just after the turn ended.
    harness.until("the run was let go", |_| {
        slot_is_empty(held.lock().unwrap().as_ref().expect("slot"))
    });
    assert_eq!(
        ledger_status(&harness.storage, "run-f"),
        RunStatus::Gathering
    );
    harness.runs.abort("other");
}

fn write_hook(event: HookEvent, command: &str) -> HookEntry {
    HookEntry {
        event,
        matcher: "write_file".to_owned(),
        command: command.to_owned(),
        timeout: 60,
        enabled: true,
    }
}

#[test]
fn a_post_hook_that_answers_leaves_the_write_and_its_undo_as_they_are() {
    let harness = Harness::with_files_and_hooks(
        vec![
            call_reply(
                "c1",
                "write_file",
                &json!({"path": "notes.txt", "content": "new text"}),
            ),
            text_reply("Written."),
        ],
        vec![write_hook(HookEvent::PostToolUse, "echo formatted; exit 2")],
    );
    harness.send("Write notes.txt");
    harness.ended(1);
    let file = harness
        .folder
        .path()
        .join("data")
        .join("chats")
        .join(CHAT)
        .join("notes.txt");
    assert_eq!(std::fs::read_to_string(&file).expect("written"), "new text");
    let saved = steps_of(&harness.reply());
    let writes: Vec<&SearchStep> = saved
        .iter()
        .filter(|step| step.kind == "edit_file")
        .collect();
    assert_eq!(writes.len(), 1, "{saved:?}");
    let id = writes[0].extra["checkpointId"]
        .as_i64()
        .expect("the step names its checkpoint");
    let workspace = format!("chat:{CHAT}");
    let kept = harness
        .storage
        .list_checkpoints(&workspace, 0)
        .expect("read");
    assert_eq!(
        kept.iter()
            .map(|checkpoint| checkpoint.id)
            .collect::<Vec<_>>(),
        [id]
    );
    let sent = super::super::tests::tool_messages(&harness.gateway.bodies()[1]);
    assert!(sent[0].ends_with("\n\nformatted"), "{sent:?}");
}

#[test]
fn a_command_a_pre_hook_blocks_never_starts_and_asks_nothing() {
    let ran = Arc::new(AtomicUsize::new(0));
    let hook = HookEntry {
        event: HookEvent::PreToolUse,
        matcher: "run_command".to_owned(),
        command: "exit 2".to_owned(),
        timeout: 60,
        enabled: true,
    };
    let harness = Harness::assemble(
        vec![
            call_reply("c1", "run_command", &json!({"command": "make"})),
            text_reply("Not run."),
        ],
        None,
        Some(Arc::clone(&ran)),
        false,
        |_| None,
        Some(vec![hook]),
    );
    harness.send("Build it");
    harness.ended(1);
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    let asked = harness
        .kept
        .agent
        .lock()
        .unwrap()
        .iter()
        .any(|event| matches!(event.body, EventBody::Sandbox { .. }));
    assert!(!asked, "asked where the blocked command runs");
    let sent = super::super::tests::tool_messages(&harness.gateway.bodies()[1]);
    assert_eq!(sent, ["Blocked by hook."]);
}

#[test]
fn a_write_a_pre_hook_blocks_leaves_no_step_no_checkpoint_and_no_file() {
    let harness = Harness::with_files_and_hooks(
        vec![
            call_reply(
                "c1",
                "write_file",
                &json!({"path": "notes.txt", "content": "new text"}),
            ),
            text_reply("Not written."),
        ],
        vec![write_hook(HookEvent::PreToolUse, "exit 2")],
    );
    harness.send("Write notes.txt");
    harness.ended(1);
    let file = harness
        .folder
        .path()
        .join("data")
        .join("chats")
        .join(CHAT)
        .join("notes.txt");
    assert!(!file.exists());
    let saved = steps_of(&harness.reply());
    assert!(
        saved
            .iter()
            .all(|step| step.kind != "edit_file" && !step.extra.contains_key("checkpointId")),
        "{saved:?}"
    );
    let workspace = format!("chat:{CHAT}");
    assert!(
        harness
            .storage
            .list_checkpoints(&workspace, 0)
            .expect("read")
            .is_empty()
    );
    let sent = super::super::tests::tool_messages(&harness.gateway.bodies()[1]);
    assert_eq!(sent, ["Blocked by hook."]);
}

/// A chat without a project has no folder rules, as `folderRules` in files.ts gives none without a project root.
#[test]
fn a_read_through_the_apps_files_in_a_chat_folder_brings_no_rules() {
    let harness = Harness::with_files(vec![
        call_reply("c1", "read_file", &json!({"path": "sub/x.rs"})),
        call_reply("c2", "read_file", &json!({"path": "sub/y.rs"})),
        text_reply("Read them."),
    ]);
    let sub = harness
        .folder
        .path()
        .join("data")
        .join("chats")
        .join(CHAT)
        .join("sub");
    std::fs::create_dir_all(&sub).expect("folder");
    std::fs::write(sub.join("AGENTS.md"), "Use tabs in this folder.").expect("rules");
    std::fs::write(sub.join("x.rs"), "fn main() {}").expect("file");
    std::fs::write(sub.join("y.rs"), "fn other() {}").expect("file");
    harness.send("Read the two files");
    harness.ended(1);
    let sent = super::super::tests::tool_messages(&harness.gateway.bodies()[2]);
    let told: Vec<bool> = sent
        .iter()
        .map(|result| result.contains("Use tabs in this folder."))
        .collect();
    assert_eq!(told, [false, false], "{sent:?}");
}

mod budget;

#[test]
fn a_resumed_turn_shows_the_research_card_first_and_its_stop_acts_on_the_run() {
    let go = Arc::new(AtomicBool::new(false));
    let held = Mutex::new(None);
    let sessions = Sessions::default();
    let harness = Harness::with_research(
        vec![Answer::After(
            Arc::clone(&go),
            Box::new(text_reply("Carrying on.")),
        )],
        |storage| {
            let slot = gathering_run(storage, "run-c");
            // As `resumed` lists it, so the card's channel finds the turn's own session.
            sessions.adopt("run-c", &slot);
            *held.lock().unwrap() = Some(slot.clone());
            Some(TurnResearch {
                storage: Arc::clone(storage),
                slot,
                resumed: true,
                hold: None,
            })
        },
    );
    harness.send("Resume the research on: Q?");
    harness.until("the turn wrote its steps", |harness| {
        harness.kept.agent.lock().unwrap().iter().any(|event| {
            matches!(&event.body, EventBody::Steps { steps } | EventBody::Patch { steps, .. } if !steps.is_empty())
        })
    });
    let first = harness
        .kept
        .agent
        .lock()
        .unwrap()
        .iter()
        .find_map(|event| match &event.body {
            EventBody::Steps { steps } | EventBody::Patch { steps, .. } if !steps.is_empty() => {
                Some(steps.clone())
            }
            _ => None,
        })
        .expect("steps");
    assert_eq!(first[0].kind, "research_run", "{first:?}");
    assert_eq!(first[0].id.as_deref(), Some("run-c"));

    // The card's Stop, while the model is still answering, reaches the run the turn holds.
    let slot = sessions
        .get_or_resume(&harness.storage, "run-c")
        .expect("live");
    assert!(
        slot.lock()
            .unwrap()
            .as_mut()
            .expect("run")
            .stop_gathering()
            .expect("stopped")
    );
    go.store(true, Ordering::SeqCst);
    harness.ended(1);
    let saved = steps_of(&harness.reply());
    assert_eq!(saved[0].kind, "research_run", "{saved:?}");
    let shown = saved[0].extra["researchRun"]["gathering"].clone();
    assert_eq!(shown, json!(false), "the card shows the Stop took");
}

#[test]
fn temporary_chat_never_writes_to_storage() {
    let harness = Harness::new(vec![]);
    let mut temp = ChatSession {
        id: CHAT.to_owned(),
        title: "Temporary".to_owned(),
        workspace_id: None,
        messages: vec![],
        updated_at: 0.0,
        is_generating: false,
        is_out_of_context: false,
        compaction: None,
        plan: None,
        out_of_context_info: None,
        extra: Default::default(),
    };
    temp.extra.insert("temporary".to_owned(), json!(true));
    assert!(is_temporary(&temp));
    assert!(harness.turns.store(&temp, None, None).is_ok());
    assert!(harness.storage.load_chat(CHAT).expect("read").is_none());
    assert!(harness.storage.load_queues().expect("queues").is_empty());

    let mut normal = temp;
    normal.extra.insert("temporary".to_owned(), json!(false));
    assert!(!is_temporary(&normal));
}
