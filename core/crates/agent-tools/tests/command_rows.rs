//! A running command's row and terminal block, as `runInBox` in commands.ts keeps them: output shown while it runs,
//! bounded, and a command moved to a background task.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use draggy_agent::agent_loop::{IdSource, ToolContext};
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::commands::{BlockEnd, BlockStatus, CommandsGroup, Live, Ran, RunFuture};
use draggy_agent_tools::{
    CommandBlocks, CommandRunner, TaskBackend, TextLookup, ToolGroup, WorkspaceContext,
};
use draggy_tools::shell::{CommandOutput, CommandRequest, ShellError};
use draggy_tools::tasks::{OutputQuery, OutputRead, Status, TaskError, TaskInfo, WaitResult};
use serde_json::{Value, json};
use tokio::sync::Notify;

/// Far past anything a slow machine needs; a test that waits this long has failed.
const NEVER: Duration = Duration::from_secs(60);

struct Ids(usize);

impl IdSource for Ids {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("id-{}", self.0)
    }
}

struct Keys;

impl TextLookup for Keys {
    fn text(&self, key: &str) -> String {
        key.to_owned()
    }
}

fn ended(output: &str) -> CommandOutput {
    CommandOutput {
        success: true,
        exit_code: Some(0),
        signal: None,
        timed_out: false,
        cancelled: false,
        output: output.to_owned(),
        truncated: false,
        shell: "bash".to_owned(),
        duration: Duration::ZERO,
    }
}

/// A runner that prints `chunks`, waits until the row has shown them, then ends as `end` says.
struct Printing {
    chunks: Vec<String>,
    shown: Arc<Notify>,
    end: fn() -> Ran,
    run_id: Arc<Mutex<Option<String>>>,
}

impl CommandRunner for Printing {
    fn run(&self, _root: &Path, _request: CommandRequest, live: Live) -> RunFuture<'_> {
        *self.run_id.lock().unwrap() = Some(live.run_id.clone());
        Box::pin(async move {
            for chunk in &self.chunks {
                (live.output)(chunk);
            }
            // A meeting point, not a sleep: the row's own redraw lets the command end.
            tokio::time::timeout(NEVER, self.shown.notified())
                .await
                .map_err(|_| ShellError::Refused("the row never showed the output".to_owned()))?;
            Ok((self.end)())
        })
    }
}

/// What the terminal pane was told, in order.
#[derive(Default)]
struct Blocks(Mutex<Vec<Value>>);

impl CommandBlocks for Blocks {
    fn start(&self, run_id: &str, command: &str, shell: Option<&str>) {
        self.0
            .lock()
            .unwrap()
            .push(json!({ "start": run_id, "command": command, "shell": shell }));
    }
    fn output(&self, run_id: &str, chunk: &str) {
        self.0
            .lock()
            .unwrap()
            .push(json!({ "output": run_id, "chunk": chunk }));
    }
    fn finish(&self, run_id: &str, end: BlockEnd) {
        let status = match end.status {
            BlockStatus::Done => "done",
            BlockStatus::Failed => "failed",
            BlockStatus::Stopped => "stopped",
            BlockStatus::Background => "background",
        };
        self.0.lock().unwrap().push(
            json!({ "finish": run_id, "status": status, "exitCode": end.exit_code, "shell": end.shell }),
        );
    }
}

struct Run {
    text: String,
    steps: Vec<SearchStep>,
    /// Every row the screen was shown while the command ran.
    shown: Vec<SearchStep>,
    run_id: Option<String>,
}

fn run(
    chunks: Vec<String>,
    wanted: impl Fn(&SearchStep) -> bool,
    end: fn() -> Ran,
    blocks: Option<Arc<Blocks>>,
) -> Run {
    let dir = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let workspace = WorkspaceContext::new(dir.path().to_path_buf(), runtime.handle().clone());
    let shown_signal = Arc::new(Notify::new());
    let run_id = Arc::new(Mutex::new(None));
    let runner = Printing {
        chunks,
        shown: Arc::clone(&shown_signal),
        end,
        run_id: Arc::clone(&run_id),
    };
    let mut group = CommandsGroup::new(workspace).with_vm(Some(Box::new(runner)));
    if let Some(blocks) = blocks {
        group = group.with_blocks(blocks);
    }
    let (mut steps, mut ids, cancel) = (Vec::new(), Ids(0), CancelSignal::new());
    let mut shown = Vec::new();
    let mut show = |steps: &mut Vec<SearchStep>| {
        let row = steps[0].clone();
        if wanted(&row) {
            shown_signal.notify_one();
        }
        shown.push(row);
    };
    let mut ctx = ToolContext {
        steps: &mut steps,
        ids: &mut ids,
        cancel: &cancel,
        plan: None,
        images: Vec::new(),
        show: Some(&mut show),
    };
    let text = group
        .run_outcome(
            "run_command",
            &json!({ "command": "make" }),
            &mut ctx,
            &Keys,
        )
        .text;
    let run_id = run_id.lock().unwrap().clone();
    Run {
        text,
        steps,
        shown,
        run_id,
    }
}

#[test]
fn output_reaches_the_row_while_the_command_runs() {
    let ran = run(
        vec!["one\n".to_owned(), "two\n".to_owned()],
        |row| row.stdout.as_deref() == Some("one\ntwo\n"),
        || Ran::ended(ended("one\ntwo\nthree\n")),
        None,
    );
    let live = ran
        .shown
        .iter()
        .find(|row| row.stdout.is_some())
        .expect("a row with output shown before the end");
    assert_eq!(live.is_complete, Some(false));
    assert_eq!(live.content.as_deref(), Some("runningCommand `make`"));
    assert_eq!(live.stdout.as_deref(), Some("one\ntwo\n"));
    // The row names the run, so "Send to background" can reach it.
    assert_eq!(ran.steps[0].extra["runId"], json!("id-1"));
    assert_eq!(ran.run_id.as_deref(), Some("id-1"));
    assert_eq!(ran.steps[0].stdout.as_deref(), Some("one\ntwo\nthree\n"));
    assert_eq!(ran.steps[0].is_complete, Some(true));
    assert!(ran.text.ends_with("one\ntwo\nthree\n"), "{}", ran.text);
}

#[test]
fn a_flood_of_output_keeps_only_the_end_on_the_row() {
    let line = format!("{}\n", "x".repeat(999));
    let mut chunks = vec![line; 5_000];
    chunks.push("last line\n".to_owned());
    let ran = run(
        chunks,
        |row| {
            row.stdout
                .as_deref()
                .is_some_and(|out| out.ends_with("last line\n"))
        },
        || Ran::ended(ended("clipped")),
        None,
    );
    let live: Vec<&str> = ran
        .shown
        .iter()
        .filter_map(|row| row.stdout.as_deref())
        .collect();
    assert!(!live.is_empty());
    for out in &live {
        assert!(
            out.chars().count() <= 20_000,
            "{} characters",
            out.chars().count()
        );
    }
    assert!(live.last().unwrap().ends_with("last line\n"));
    assert_eq!(live.last().unwrap().chars().count(), 20_000);
}

#[test]
fn a_command_moved_to_a_task_says_where_it_went() {
    let blocks = Arc::new(Blocks::default());
    let ran = run(
        vec!["building\n".to_owned()],
        |row| row.stdout.is_some(),
        || Ran::Moved {
            task_id: "t4".to_owned(),
            output: "building\n".to_owned(),
            shell: "bash".to_owned(),
            left: false,
        },
        Some(Arc::clone(&blocks)),
    );
    assert_eq!(
        ran.text,
        "TOOL RESULT (run_command): The command is still running: it passed its 120 second limit or the user sent it away. It keeps running as background task t4. Read it with task_output, wait for it with task_wait, end it with task_stop. You are told when it ends. If it should have finished by now, it may be stuck in the sandbox: run it once with request_outside_sandbox rather than trying variants.\n\nOutput so far:\nbuilding\n"
    );
    let row = &ran.steps[0];
    assert_eq!(row.content.as_deref(), Some("commandBackground `make`"));
    assert_eq!(row.is_complete, Some(true));
    assert_eq!(row.extra["taskId"], json!("t4"));
    assert_eq!(row.language.as_deref(), Some("bash"));
    assert_eq!(
        *blocks.0.lock().unwrap(),
        vec![
            json!({ "start": "id-1", "command": "make", "shell": null }),
            json!({ "output": "id-1", "chunk": "building\n" }),
            json!({ "finish": "id-1", "status": "background", "exitCode": null, "shell": "bash" }),
        ]
    );
}

#[test]
fn the_terminal_pane_sees_a_command_start_print_and_end() {
    let blocks = Arc::new(Blocks::default());
    run(
        vec!["ok\n".to_owned()],
        |row| row.stdout.is_some(),
        || Ran::ended(ended("ok\n")),
        Some(Arc::clone(&blocks)),
    );
    assert_eq!(
        *blocks.0.lock().unwrap(),
        vec![
            json!({ "start": "id-1", "command": "make", "shell": null }),
            json!({ "output": "id-1", "chunk": "ok\n" }),
            json!({ "finish": "id-1", "status": "done", "exitCode": 0, "shell": "bash" }),
        ]
    );
}

/// A runner that refuses every command, as the sandbox does when it is not set up.
struct Refusing;

impl CommandRunner for Refusing {
    fn run(&self, _root: &Path, _request: CommandRequest, _live: Live) -> RunFuture<'_> {
        Box::pin(async { Err(ShellError::Refused("The sandbox is not set up.".to_owned())) })
    }
}

/// Background tasks that start every command as task t9 in bash.
struct Starting;

impl TaskBackend for Starting {
    fn start(&self, command: &str, _shell: Option<&str>) -> Result<TaskInfo, TaskError> {
        Ok(TaskInfo {
            id: "t9".to_owned(),
            command: command.to_owned(),
            shell: "bash".to_owned(),
            status: Status::Running,
            exit_code: None,
            running_for: Duration::ZERO,
            last_line: String::new(),
            log: PathBuf::new(),
        })
    }
    fn list(&self) -> Vec<TaskInfo> {
        Vec::new()
    }
    fn output(&self, id: &str, _query: &OutputQuery) -> Result<OutputRead, TaskError> {
        Err(TaskError::Unknown(id.to_owned()))
    }
    fn wait(
        &self,
        id: &str,
        _pattern: Option<&str>,
        _timeout: Duration,
        _cancel: &CancelSignal,
    ) -> Result<WaitResult, TaskError> {
        Err(TaskError::Unknown(id.to_owned()))
    }
    fn stop(&self, id: &str) -> Result<TaskInfo, TaskError> {
        Err(TaskError::Unknown(id.to_owned()))
    }
    fn input(&self, id: &str, _data: &str) -> Result<(), TaskError> {
        Err(TaskError::Unknown(id.to_owned()))
    }
}

/// What the terminal pane is told when `args` run in `group`, with nobody watching the rows.
fn blocks_for(group: CommandsGroup, args: Value) -> Vec<Value> {
    let blocks = Arc::new(Blocks::default());
    let mut group = group.with_blocks(Arc::clone(&blocks) as Arc<dyn CommandBlocks>);
    let (mut steps, mut ids, cancel) = (Vec::new(), Ids(0), CancelSignal::new());
    let mut ctx = ToolContext {
        steps: &mut steps,
        ids: &mut ids,
        cancel: &cancel,
        plan: None,
        images: Vec::new(),
        show: None,
    };
    group.run_outcome("run_command", &args, &mut ctx, &Keys);
    blocks.0.lock().unwrap().clone()
}

#[test]
fn a_refused_command_ends_its_block_as_failed() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let workspace = WorkspaceContext::new(dir.path().to_path_buf(), runtime.handle().clone());
    let group = CommandsGroup::new(workspace).with_vm(Some(Box::new(Refusing)));
    assert_eq!(
        blocks_for(group, json!({ "command": "make", "shell": "sh" })),
        vec![
            json!({ "start": "id-1", "command": "make", "shell": "sh" }),
            json!({ "finish": "id-1", "status": "failed", "exitCode": null, "shell": "sh" }),
        ]
    );
}

#[test]
fn a_command_started_in_the_background_ends_its_block_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let workspace = WorkspaceContext::new(dir.path().to_path_buf(), runtime.handle().clone());
    let group = CommandsGroup::new(workspace)
        .with_outside(Box::new(Refusing), false)
        .with_tasks(Some(Arc::new(Starting)));
    assert_eq!(
        blocks_for(
            group,
            json!({ "command": "npm run dev", "background": true })
        ),
        vec![
            json!({ "start": "id-1", "command": "npm run dev", "shell": null }),
            json!({ "finish": "id-1", "status": "background", "exitCode": null, "shell": "bash" }),
        ]
    );
}

/// A process whose output a thread of its own reads, as the app's pipe readers do: `lines` lines as fast as it can.
struct Flooding {
    lines: usize,
    printed_in: Arc<Mutex<Option<Duration>>>,
}

impl CommandRunner for Flooding {
    fn run(&self, _root: &Path, _request: CommandRequest, live: Live) -> RunFuture<'_> {
        let (lines, printed_in) = (self.lines, Arc::clone(&self.printed_in));
        Box::pin(async move {
            let (done, finished) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                let started = Instant::now();
                for line in 0..lines {
                    (live.output)(&format!("line {line}\n"));
                }
                *printed_in.lock().unwrap() = Some(started.elapsed());
                let _ = done.send(());
            });
            let _ = finished.await;
            Ok(Ran::ended(ended("done")))
        })
    }
}

/// A terminal pane that takes 20 ms over each piece of output, as a busy window might.
#[derive(Default)]
struct SlowPane(Blocks);

impl CommandBlocks for SlowPane {
    fn start(&self, run_id: &str, command: &str, shell: Option<&str>) {
        self.0.start(run_id, command, shell);
    }
    fn output(&self, run_id: &str, chunk: &str) {
        std::thread::sleep(Duration::from_millis(20));
        self.0.output(run_id, chunk);
    }
    fn finish(&self, run_id: &str, end: BlockEnd) {
        self.0.finish(run_id, end);
    }
}

#[test]
fn a_slow_terminal_pane_never_slows_the_command_or_its_result() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let workspace = WorkspaceContext::new(dir.path().to_path_buf(), runtime.handle().clone());
    let printed_in = Arc::new(Mutex::new(None));
    let pane = Arc::new(SlowPane::default());
    let runner = Flooding {
        lines: 500,
        printed_in: Arc::clone(&printed_in),
    };
    let mut group = CommandsGroup::new(workspace)
        .with_vm(Some(Box::new(runner)))
        .with_blocks(Arc::clone(&pane) as Arc<dyn CommandBlocks>);
    let (mut steps, mut ids, cancel) = (Vec::new(), Ids(0), CancelSignal::new());
    let mut show = |_: &mut Vec<SearchStep>| {};
    let mut ctx = ToolContext {
        steps: &mut steps,
        ids: &mut ids,
        cancel: &cancel,
        plan: None,
        images: Vec::new(),
        show: Some(&mut show),
    };
    let started = Instant::now();
    group.run_outcome(
        "run_command",
        &json!({ "command": "make" }),
        &mut ctx,
        &Keys,
    );
    let took = started.elapsed();
    // Calling the pane from the reader would take 500 × 20 ms = 10 s.
    let printed_in = printed_in.lock().unwrap().expect("printed");
    assert!(
        printed_in < Duration::from_secs(2),
        "printing took {printed_in:?}"
    );
    assert!(
        took < Duration::from_secs(4),
        "the tool returned after {took:?}"
    );
    let told = pane.0.0.lock().unwrap().clone();
    let printed: String = (0..500).map(|line| format!("line {line}\n")).collect();
    let shown: String = told
        .iter()
        .filter_map(|event| event["chunk"].as_str())
        .collect();
    assert_eq!(shown, printed, "the pane got every line, in order");
    assert_eq!(told.last().unwrap()["status"], json!("done"));
}

#[test]
fn a_flood_of_wide_characters_is_cut_between_characters() {
    let line = format!("{}\n", "é".repeat(999));
    let mut chunks = vec![line; 1_000];
    chunks.push("last line\n".to_owned());
    let ran = run(
        chunks,
        |row| {
            row.stdout
                .as_deref()
                .is_some_and(|out| out.ends_with("last line\n"))
        },
        || Ran::ended(ended("clipped")),
        None,
    );
    let last = ran
        .shown
        .iter()
        .filter_map(|row| row.stdout.as_deref())
        .next_back()
        .expect("output shown");
    assert_eq!(last.chars().count(), 20_000);
    assert!(last.ends_with("last line\n"));
}

/// Runs `command` on this computer with room for background tasks, and gives back what the model reads.
#[cfg(unix)]
fn with_tasks(manager: &Arc<draggy_tools::tasks::TaskManager>, command: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let workspace = WorkspaceContext::new(dir.path().to_path_buf(), runtime.handle().clone());
    let tasks =
        draggy_agent_tools::CoreTaskBackend::new(Arc::clone(manager), "chat", workspace.clone());
    let mut group = CommandsGroup::new(workspace).with_tasks(Some(Arc::new(tasks)));
    let (mut steps, mut ids, cancel) = (Vec::new(), Ids(0), CancelSignal::new());
    let mut ctx = ToolContext {
        steps: &mut steps,
        ids: &mut ids,
        cancel: &cancel,
        plan: None,
        images: Vec::new(),
        show: None,
    };
    let args = json!({ "command": command, "shell": "sh" });
    let text = group
        .run_outcome("run_command", &args, &mut ctx, &Keys)
        .text;
    // The task lives on the runtime that ran the command.
    std::mem::forget(runtime);
    text
}

/// A dev server started with `&` runs on as a task, which can be stopped, until the chat has no place for one more.
#[cfg(unix)]
#[test]
fn a_program_a_command_left_running_becomes_a_task() {
    let logs = tempfile::tempdir().unwrap();
    let manager = Arc::new(draggy_tools::tasks::TaskManager::new(logs.path()));
    for n in 1..=draggy_tools::tasks::MAX_RUNNING {
        let text = with_tasks(&manager, "sleep 60 & echo ready");
        let start = format!(
            "TOOL RESULT (run_command): The command ended, but a program it started is still running. It keeps running as background task t{n}."
        );
        assert!(text.starts_with(&start), "{text}");
        assert!(text.ends_with("\n\nOutput so far:\nready\n"), "{text}");
    }
    let text = with_tasks(&manager, "sleep 60 & echo ready; exit 4");
    assert!(text.starts_with("TOOL RESULT (run_command): Exit code 4.\nA program it started was still running and was ended, because"), "{text}");
    for task in manager.list("chat") {
        assert_eq!(task.status, Status::Running);
        let stopped = manager.stop("chat", &task.id).expect("stops");
        assert_eq!(stopped.id, task.id);
        let token = draggy_tools::spawn::CancelToken::new();
        let ended = manager.wait("chat", &task.id, None, NEVER, &token).unwrap();
        assert_eq!(ended.info.status, Status::Stopped);
    }
}
