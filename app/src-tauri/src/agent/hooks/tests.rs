//! Whole turns with real hook processes against the scripted gateway. The commands read the same in bash and
//! PowerShell, the shells a hook gets on each system.

use std::path::Path;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use draggy_agent::agent_loop::ApprovalAnswer;
use draggy_agent::hook_runner::{HookRunner, HookSet};
use draggy_agent::hooks::{HookEntry, HookEvent};
use draggy_agent::permissions::PermissionMode;
use serde_json::json;

use super::super::events::{EventBody, EventSink, KeptEvents, TurnResult};
use super::super::host::{AppText, AppTurnHost, WindowPlaces};
use super::super::subagent::{BuildChild, ChildPlace};
use super::super::tests::{
    Answer, Gateway, build_with, call_reply, child_parts, text_reply, tool_messages, turn_request,
};
use super::super::{BrowserHooks, BuildParts, RunContext, Runs};
use super::TurnHooks;

/// Waits out the hooks' own 60 s timeout, since a loaded Windows runner has taken over ten seconds to start a shell.
const WAIT: Duration = Duration::from_secs(60);

struct NoBrowser;

impl BrowserHooks for NoBrowser {
    fn stop(&self) {}
    fn release(&self) {}
}

fn hook(event: HookEvent, matcher: &str, command: &str, timeout: u32) -> HookEntry {
    HookEntry {
        event,
        matcher: matcher.to_owned(),
        command: command.to_owned(),
        timeout,
        enabled: true,
    }
}

/// The hooks of `run`, each run in `root`.
fn hooks_of(run: &RunContext, runner: HookRunner, root: &Path) -> TurnHooks {
    let root = root.to_path_buf();
    TurnHooks {
        runner,
        root: Box::new(move || Ok(root.clone())),
        chat_id: run.chat_id.clone(),
        cwd: String::new(),
        permission_mode: "auto".to_owned(),
        cancel: run.cancel.clone(),
        text: AppText::default(),
        events: run.events.clone(),
    }
}

/// The run's real parts, and its children's, with these user hooks, each run in `root`.
fn hooked(gateway: &Gateway, root: &Path, user: Vec<HookEntry>) -> BuildParts {
    let set = HookSet {
        user,
        ..HookSet::default()
    };
    let bare = child_parts(gateway, root);
    let (child_set, child_root) = (set.clone(), root.to_path_buf());
    let children: BuildChild = Arc::new(move |run: &RunContext, place: Option<&ChildPlace>| {
        let mut parts = bare(run, place);
        let runner = HookRunner::for_child(child_set.clone());
        parts.hooks = Some(hooks_of(run, runner, &child_root));
        parts
    });
    let inner = build_with(gateway, root, false, children);
    let root = root.to_path_buf();
    Box::new(move |run| {
        let mut parts = inner(run);
        let hooks = hooks_of(run, HookRunner::new(set), &root);
        parts.host = Box::new(AppTurnHost {
            inbox: None,
            hooks: Some(hooks),
            text: AppText::default(),
            unattended: false,
            prompts: Arc::clone(&run.prompts),
            events: run.events.clone(),
            cancel: run.cancel.clone(),
            plan: None,
            steering: None,
            places: WindowPlaces::new(run, &run.run_id, run.cancel.clone()),
            spend: None,
        });
        parts
    })
}

struct Turn {
    runs: Arc<Runs>,
    sink: Arc<KeptEvents>,
    folder: tempfile::TempDir,
}

impl Turn {
    fn start(gateway: &Gateway, mode: PermissionMode, user: Vec<HookEntry>) -> Self {
        let sink = Arc::new(KeptEvents::default());
        let runs = Arc::new(Runs::new(
            Arc::clone(&sink) as Arc<dyn EventSink>,
            Box::new(NoBrowser),
        ));
        let folder = tempfile::tempdir().expect("temp folder");
        let mut request = turn_request(folder.path(), mode);
        request.messages[0].content = "Parent 1".to_owned();
        request.subagent.open_groups = vec!["files".to_owned()];
        let parts = hooked(gateway, folder.path(), user);
        runs.start("run-1", "chat-1", request, parts)
            .expect("started");
        Self { runs, sink, folder }
    }

    fn events(&self) -> Vec<EventBody> {
        let kept = self.sink.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.iter().map(|event| event.body.clone()).collect()
    }

    fn wait_for(&self, found: impl Fn(&[EventBody]) -> bool) {
        let started = Instant::now();
        while !found(&self.events()) {
            assert!(started.elapsed() < WAIT, "not seen in {:?}", self.events());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn ended(&self) -> TurnResult {
        let ending = |body: &EventBody| match body {
            EventBody::Done { result } => Some(Ok((**result).clone())),
            EventBody::Failed { message } => Some(Err(message.clone())),
            _ => None,
        };
        self.wait_for(|events| events.iter().any(|body| ending(body).is_some()));
        let events = self.events();
        let ended = events.iter().find_map(ending).expect("ended");
        ended.expect("done")
    }

    fn notices(&self) -> Vec<(String, Option<String>)> {
        let events = self.events();
        events
            .into_iter()
            .filter_map(|body| match body {
                EventBody::Notice {
                    content, once_key, ..
                } => Some((content, once_key)),
                _ => None,
            })
            .collect()
    }

    fn file(&self, name: &str) -> std::path::PathBuf {
        self.folder.path().join(name)
    }
}

fn write_call() -> Answer {
    call_reply(
        "c1",
        "write_file",
        &json!({"path": "out.txt", "content": "hi"}),
    )
}

#[test]
fn a_denying_hook_keeps_a_write_from_running() {
    let gateway = Gateway::new(vec![write_call(), text_reply("Done.")]);
    let turn = Turn::start(
        &gateway,
        PermissionMode::Auto,
        vec![hook(HookEvent::PreToolUse, "write_file", "exit 2", 60)],
    );
    assert_eq!(turn.ended().content.trim(), "Done.");
    assert!(!turn.file("out.txt").exists());
    assert_eq!(tool_messages(&gateway.bodies()[1]), ["Blocked by hook."]);
}

#[test]
fn a_hook_that_keeps_a_write_from_running_keeps_a_subagents_write_from_running() {
    let gateway = Gateway::new(vec![
        call_reply(
            "p1",
            "run_subagent",
            &json!({"task": "Write it", "label": "Write it", "tools": "files", "allow_edits": true}),
        ),
        write_call(),
        text_reply("Blocked."),
        text_reply("Done."),
    ]);
    let turn = Turn::start(
        &gateway,
        PermissionMode::Auto,
        vec![
            hook(HookEvent::PreToolUse, "write_file", "exit 2", 60),
            hook(HookEvent::Stop, "", "echo stop >> stop.txt", 60),
        ],
    );
    assert_eq!(turn.ended().content.trim(), "Done.");
    assert!(!turn.file("out.txt").exists());
    assert_eq!(tool_messages(&gateway.bodies()[2]), ["Blocked by hook."]);
    let stops = std::fs::read(turn.file("stop.txt")).expect("the turn's own Stop hook ran");
    let stops = stops.iter().filter(|byte| **byte == b's').count();
    assert_eq!(stops, 1, "a subagent's end ran the Stop hook too");
}

#[test]
fn a_hook_past_its_time_blocks_the_call_once_noticed_and_its_tree_ends() {
    let gateway = Gateway::new(vec![write_call(), text_reply("Done.")]);
    // On Unix the hook also leaves a child behind, which the timeout must end with it. Windows relies on the hook's
    // kill-on-close job; `grandchild_holding_the_pipes_is_ended_with_the_hook` covers it for a hook that exits.
    let command = if cfg!(unix) {
        "(sleep 3; echo late > late.txt) & sleep 30"
    } else {
        "sleep 30"
    };
    let started = Instant::now();
    let turn = Turn::start(
        &gateway,
        PermissionMode::Auto,
        vec![hook(HookEvent::PreToolUse, "", command, 1)],
    );
    turn.ended();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert!(!turn.file("out.txt").exists());
    let results = tool_messages(&gateway.bodies()[1]);
    assert!(
        results[0].starts_with("This call was blocked because the hook")
            && results[0].contains("timed out after 1 s"),
        "{results:?}"
    );
    let notices = turn.notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    // Shown once per chat, under the hook's event, command and cause.
    assert!(
        notices[0]
            .1
            .as_deref()
            .is_some_and(|key| key.contains(command)),
        "{notices:?}"
    );
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !turn.file("late.txt").exists(),
        "the hook's child outlived it"
    );
}

#[test]
fn stopping_during_a_hook_ends_it_and_starts_no_more_hooks() {
    let gateway = Gateway::new(vec![write_call(), text_reply("Never.")]);
    let turn = Turn::start(
        &gateway,
        PermissionMode::Auto,
        vec![
            hook(
                HookEvent::PreToolUse,
                "",
                "echo pre > pre.txt; sleep 300",
                600,
            ),
            hook(HookEvent::PostToolUse, "", "echo post > post.txt", 60),
            hook(HookEvent::Stop, "", "echo stop > stop.txt", 60),
        ],
    );
    let started = Instant::now();
    while !turn.file("pre.txt").exists() {
        assert!(started.elapsed() < WAIT, "the hook never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    let stopped = Instant::now();
    assert!(turn.runs.abort("chat-1"));
    let result = turn.ended();
    // Far below the hook's own five minutes, and wide enough for a loaded runner's slower kill on Windows.
    assert!(
        stopped.elapsed() < Duration::from_secs(30),
        "{:?}",
        stopped.elapsed()
    );
    assert!(result.aborted);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!turn.file("out.txt").exists());
    assert!(!turn.file("post.txt").exists() && !turn.file("stop.txt").exists());
    assert!(
        turn.notices().is_empty(),
        "a stop is not a failed hook: {:?}",
        turn.notices()
    );
}

#[test]
fn a_denying_stop_hook_sends_the_model_back_at_most_three_times() {
    let gateway = Gateway::new(
        (1..=5)
            .map(|number| text_reply(&format!("Answer {number}.")))
            .collect(),
    );
    let turn = Turn::start(
        &gateway,
        PermissionMode::Auto,
        vec![hook(HookEvent::Stop, "", "exit 2", 60)],
    );
    let result = turn.ended();
    assert!(
        result.content.contains("Answer 4.") && !result.content.contains("Answer 5."),
        "{}",
        result.content
    );
    let bodies = gateway.bodies();
    assert_eq!(bodies.len(), 4);
    let last = bodies[3]["messages"].as_array().expect("messages");
    assert_eq!(
        last.last().expect("message")["content"],
        "Stop hook blocked the finish."
    );
}

#[test]
fn a_post_hook_runs_after_an_approved_call() {
    let gateway = Gateway::new(vec![write_call(), text_reply("Done.")]);
    let turn = Turn::start(
        &gateway,
        PermissionMode::Ask,
        vec![hook(
            HookEvent::PostToolUse,
            "write_file",
            "echo formatted; exit 2",
            60,
        )],
    );
    turn.wait_for(|events| {
        events
            .iter()
            .any(|body| matches!(body, EventBody::Approval { .. }))
    });
    let id = turn
        .events()
        .into_iter()
        .find_map(|body| match body {
            EventBody::Approval { id, .. } => Some(id),
            _ => None,
        })
        .expect("asked");
    assert!(
        turn.runs
            .prompts()
            .resolve_approval(&id, ApprovalAnswer::Once)
    );
    turn.ended();
    assert!(turn.file("out.txt").exists());
    let results = tool_messages(&gateway.bodies()[1]);
    assert!(results[0].ends_with("\n\nformatted"), "{results:?}");
}
