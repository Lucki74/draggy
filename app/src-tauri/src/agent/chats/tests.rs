//! The owner of core-runtime chats end to end: commands, the window's setup, turns on their threads, a temp database.
//! Tests meet the turns at explicit points: a scripted answer waits for a flag, and every wait is for a state.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use draggy_agent::agent_loop::TurnRequest;
use draggy_agent::auto_continue::OutOfContextInfo;
use draggy_agent::compaction::CompactionState;
use draggy_agent::permissions::PermissionMode;
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::{CancelSignal, ChatContext, FoldStatus, HostView, Message};

use super::super::host::{AppText, AppTurnHost};
use super::super::tests::{
    Answer, Gateway, MODEL, build, call_reply, text_delta, text_reply, turn_request,
};
use super::super::{BrowserHooks, BuildParts, events::KeptEvents};
use super::*;

const WAIT: Duration = Duration::from_secs(10);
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
    agent: Mutex<Vec<AgentEvent>>,
}

impl Outbox for Kept {
    fn chat_state(&self, event: &ChatStateEvent) {
        self.states.lock().unwrap().push(event.clone());
    }
    fn tasks(&self, event: &TasksEvent) {
        self.tasks.lock().unwrap().push(event.clone());
    }
    fn agent(&self, event: &AgentEvent) {
        self.agent.lock().unwrap().push(event.clone());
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
}

impl TurnWindow for Scripted {
    fn setup(&self, request: &SetupRequest, _cancel: &CancelSignal) -> Result<Value, WindowError> {
        self.asked.lock().unwrap().push(request.clone());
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
        _cancel: &CancelSignal,
    ) -> Result<Option<FoldDone>, WindowError> {
        let gate = self.fold_gate.lock().unwrap().clone();
        let started = Instant::now();
        while gate
            .as_ref()
            .is_some_and(|gate| !gate.load(Ordering::SeqCst))
        {
            assert!(started.elapsed() < WAIT, "the fold was never let go");
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(self.fold.lock().unwrap().clone())
    }
}

/// Runs each turn over the scripted gateway, with the owner's steering in its host.
struct TestLaunch {
    gateway: Gateway,
    root: PathBuf,
}

impl Launch for TestLaunch {
    fn prepare(
        &self,
        _setup: Value,
        start: TurnStart,
    ) -> Result<(TurnRequest, BuildParts), String> {
        let mut request = turn_request(&self.root, PermissionMode::Auto);
        request.messages = start.messages;
        request.is_continuation = start.is_continuation;
        request.seed = start.seed;
        let inner = build(&self.gateway, &self.root, false);
        let steering = start.steering;
        let parts: BuildParts = Box::new(move |run| {
            let mut parts = inner(run);
            parts.host = Box::new(AppTurnHost {
                text: AppText::default(),
                unattended: false,
                prompts: Arc::clone(&run.prompts),
                events: run.events.clone(),
                cancel: run.cancel.clone(),
                plan: None,
                steering: Some(steering),
            });
            parts
        });
        Ok((request, parts))
    }
}

struct Harness {
    turns: Arc<ChatTurns>,
    runs: Arc<Runs>,
    storage: Arc<Storage>,
    kept: Arc<Kept>,
    window: Arc<Scripted>,
    gateway: Gateway,
    folder: tempfile::TempDir,
}

fn strings() -> BTreeMap<String, String> {
    [
        ("windowDidNotAnswer", "The window did not answer."),
        (
            "agentNeedsWebRuntime",
            "Agents run in the web runtime for now.",
        ),
        ("errorFallback", "Something went wrong."),
    ]
    .into_iter()
    .map(|(key, text)| (key.to_owned(), text.to_owned()))
    .collect()
}

impl Harness {
    fn new(answers: Vec<Answer>) -> Self {
        Self::with_window(answers, None)
    }

    /// `ask` replaces the scripted window with the one that asks through the outbox.
    fn with_window(answers: Vec<Answer>, ask: Option<Duration>) -> Self {
        let folder = tempfile::tempdir().expect("temp folder");
        let storage = Arc::new(Storage::open(&folder.path().join("data")).expect("storage"));
        let kept = Arc::new(Kept::default());
        let window = Arc::new(Scripted::default());
        let runs = Arc::new(Runs::new(
            Arc::new(KeptEvents::default()),
            Box::new(NoBrowser),
        ));
        let port: Arc<dyn TurnWindow> = match ask {
            Some(within) => Arc::new(AskWindow::new(Arc::clone(&kept) as Arc<dyn Outbox>, within)),
            None => Arc::clone(&window) as Arc<dyn TurnWindow>,
        };
        let gateway = Gateway::new(answers);
        let turns = Self::open(&storage, &runs, &kept, port, &gateway, folder.path());
        let harness = Self {
            turns,
            runs,
            storage,
            kept,
            window,
            gateway,
            folder,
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
        ChatTurns::new(
            Some(Arc::clone(storage)),
            Arc::clone(runs),
            Arc::clone(kept) as Arc<dyn Outbox>,
            port,
            Arc::new(TestLaunch {
                gateway: gateway.clone(),
                root: root.to_path_buf(),
            }),
            Timing::default(),
        )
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
                started.elapsed() < WAIT,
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
fn a_refused_setup_fails_the_turn_with_the_budget_words() {
    let harness = Harness::new(Vec::new());
    harness
        .window
        .setups
        .lock()
        .unwrap()
        .push_back(Ok(json!({ "refused": "The monthly budget is spent." })));
    harness.send("Hello");
    harness.ended(1);
    let reply = harness.reply();
    assert_eq!(reply.failed, Some(true));
    assert_eq!(reply.error.as_deref(), Some("The monthly budget is spent."));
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
    harness.running();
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
    assert_eq!(outcome, json!("done"));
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
        over_budget: false,
        grow_from: None,
        measured_key: String::new(),
    };
    let asked_id = |kept: &Kept, nth: usize| loop {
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
    due.mark(CHAT, start);
    due.mark(CHAT, start + Duration::from_millis(500));
    assert!(
        due.take_due(start + Duration::from_millis(699), SAVE_DELAY)
            .is_empty()
    );
    assert_eq!(
        due.next_in(start + Duration::from_millis(600), SAVE_DELAY),
        Some(Duration::from_millis(100))
    );
    assert_eq!(due.take_due(start + SAVE_DELAY, SAVE_DELAY), [CHAT]);
    assert_eq!(due.next_in(start + SAVE_DELAY, SAVE_DELAY), None);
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
        }),
    });
    harness.send("Compare this");
    harness.running();
    harness.run(TaskCommand::Enqueue {
        chat_id: CHAT.to_owned(),
        content: "And this".to_owned(),
        attachments: None,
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
        !harness.runs.is_running("chat-2"),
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
fn a_price_and_a_dismissed_notice_land_on_the_chat() {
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
    harness.run(TaskCommand::ReplyCost {
        chat_id: CHAT.to_owned(),
        message_id: "r1".to_owned(),
        cost: json!({ "costMicros": 12 }),
    });
    harness.run(TaskCommand::DismissNotice {
        chat_id: CHAT.to_owned(),
        message_id: "n1".to_owned(),
    });
    let stored = harness.stored().expect("stored");
    assert_eq!(stored.messages.len(), 1);
    assert_eq!(
        stored.messages[0].metrics,
        Some(json!({ "model": MODEL, "cost": { "costMicros": 12 } }))
    );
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
    let folding = {
        let turns = Arc::clone(&harness.turns);
        std::thread::spawn(move || {
            turns.command(TaskCommand::Compact {
                chat_id: CHAT.to_owned(),
            })
        })
    };
    harness.until("the fold is under way", |harness| {
        harness.turns.lock().folds.contains_key(CHAT)
    });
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
    assert_eq!(folding.join().expect("joined"), Ok(json!("done")));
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
