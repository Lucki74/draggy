//! The tools a headless host mounts over a project folder: files, commands, background tasks and git, and the
//! registry's parallel batches. Commands run for real only on Unix; the VM and the editor are fakes.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use draggy_agent::agent_loop::{IdSource, MAX_TURN_IMAGES, ToolContext, ToolRuntime};
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
#[cfg(unix)]
use draggy_agent_tools::CoreTaskBackend;
use draggy_agent_tools::commands::{CommandsGroup, Live, Ran, RunFuture};
use draggy_agent_tools::files::FilesGroup;
use draggy_agent_tools::git::GitGroup;
use draggy_agent_tools::plan::PlanGroup;
#[cfg(unix)]
use draggy_agent_tools::tasks::TasksGroup;
use draggy_agent_tools::{
    CommandRunner, ConcurrentGroup, EditorFiles, EditorTerminal, TaskBackend, TextLookup,
    ToolGroup, ToolOutcome, ToolRegistry, ToolSpec, WorkspaceContext, parse_specs,
};
use draggy_tools::fs_guard::Guard;
use draggy_tools::shell::{CommandOutput, CommandRequest, ShellError, ShellInvocation};
#[cfg(unix)]
use draggy_tools::tasks::TaskManager;
use serde_json::{Value, json};

#[derive(Default)]
struct Ids(usize);

impl IdSource for Ids {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("id-{}", self.0)
    }
}

/// One turn's steps, pictures and stop signal.
#[derive(Default)]
struct Turn {
    steps: Vec<SearchStep>,
    ids: Ids,
    cancel: CancelSignal,
    images: Vec<String>,
}

impl Turn {
    fn ctx(&mut self) -> ToolContext<'_> {
        ToolContext {
            steps: &mut self.steps,
            ids: &mut self.ids,
            cancel: &self.cancel,
            plan: None,
            images: std::mem::take(&mut self.images),
            show: None,
        }
    }

    fn call(&mut self, registry: &mut ToolRegistry, name: &str, args: Value) -> String {
        let mut ctx = self.ctx();
        let result = registry.run(name, &args, &mut ctx);
        let images = ctx.images;
        self.images = images;
        result
    }

    fn batch(
        &mut self,
        registry: &mut ToolRegistry,
        calls: &[(&str, Value)],
    ) -> Vec<Option<String>> {
        let pairs: Vec<(&str, &Value)> = calls.iter().map(|(name, args)| (*name, args)).collect();
        let mut ctx = self.ctx();
        let results = registry.run_parallel(&pairs, 4, &mut ctx);
        let images = ctx.images;
        self.images = images;
        results
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().expect("a runtime")
}

fn workspace(root: &Path, runtime: &tokio::runtime::Runtime) -> WorkspaceContext {
    let root = draggy_agent_tools::workspace::strip_verbatim(
        std::fs::canonicalize(root).expect("a real folder"),
    );
    WorkspaceContext::new(root, runtime.handle().clone())
}

fn queue() -> Rc<RefCell<VecDeque<bool>>> {
    Rc::new(RefCell::new(VecDeque::new()))
}

fn drained(queue: &Rc<RefCell<VecDeque<bool>>>) -> Vec<bool> {
    queue.borrow_mut().drain(..).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn files_are_read_written_and_edited_inside_the_folder_only() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let failed = queue();
    let mut registry = ToolRegistry::new()
        .with_group(FilesGroup::new(workspace(dir.path(), &runtime)))
        .with_outcome_queue(Rc::clone(&failed));
    let mut turn = Turn::default();

    let wrote = turn.call(
        &mut registry,
        "write_file",
        json!({"path": "notes.txt", "content": "one two"}),
    );
    assert!(wrote.contains("Created"), "{wrote}");
    let edited = turn.call(
        &mut registry,
        "edit_file",
        json!({"path": "notes.txt", "find": "two", "replace": "three"}),
    );
    assert!(edited.contains("Replaced 1 occurrence"), "{edited}");
    let read = turn.call(&mut registry, "read_file", json!({"path": "notes.txt"}));
    assert!(read.ends_with(":\none three"), "{read}");
    let outside = turn.call(
        &mut registry,
        "read_file",
        json!({"path": "../../etc/passwd"}),
    );
    assert!(outside.starts_with("TOOL RESULT (read_file):"), "{outside}");
    let missing = turn.call(
        &mut registry,
        "edit_file",
        json!({"path": "notes.txt", "find": "nope", "replace": "x"}),
    );
    assert!(missing.starts_with("TOOL RESULT (edit_file):"), "{missing}");

    assert_eq!(drained(&failed), [false, false, false, true, true]);
    assert!(registry.last_failed());
}

#[test]
fn text_can_be_deleted_and_a_file_can_be_empty() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("a.ts"), "one\ndebugger;\ntwo\n").expect("a file");
    let runtime = runtime();
    let mut registry =
        ToolRegistry::new().with_group(FilesGroup::new(workspace(dir.path(), &runtime)));
    let mut turn = Turn::default();

    let edited = turn.call(
        &mut registry,
        "edit_file",
        json!({"path": "a.ts", "find": "debugger;\n", "replace": ""}),
    );
    assert!(edited.contains("Replaced 1 occurrence"), "{edited}");
    let text = |name: &str| std::fs::read_to_string(dir.path().join(name)).expect("a file");
    assert_eq!(text("a.ts"), "one\ntwo\n");

    let made = turn.call(
        &mut registry,
        "write_file",
        json!({"path": "pkg/__init__.py", "content": ""}),
    );
    assert!(made.contains("Created"), "{made}");
    assert_eq!(text("pkg/__init__.py"), "");
}

/// Files as an editor holds them, in memory.
#[derive(Clone, Default)]
struct FakeEditor(Arc<Mutex<HashMap<PathBuf, String>>>);

impl EditorFiles for FakeEditor {
    fn can_read(&self) -> bool {
        true
    }

    fn can_write(&self) -> bool {
        true
    }

    fn read(&self, path: &Path) -> Result<String, String> {
        self.0
            .lock()
            .expect("files")
            .get(path)
            .cloned()
            .ok_or_else(|| "The editor has no such file.".to_owned())
    }

    fn write(&self, path: &Path, text: &str) -> Result<(), String> {
        self.0
            .lock()
            .expect("files")
            .insert(path.to_path_buf(), text.to_owned());
        Ok(())
    }
}

#[test]
fn an_editor_that_holds_the_files_is_read_and_written_with_the_disk_checks() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let workspace = workspace(dir.path(), &runtime);
    let root = workspace.root.clone();
    let editor = FakeEditor::default();
    editor
        .0
        .lock()
        .expect("files")
        .insert(root.join("bin.dat"), "a\0b".to_owned());
    let mut registry = ToolRegistry::new()
        .with_group(FilesGroup::new(workspace).with_editor(Some(Box::new(editor.clone()))));
    let mut turn = Turn::default();

    std::fs::write(root.join("notes.txt"), "on disk").expect("a file");
    std::fs::write(root.join("bin.dat"), "on disk").expect("a file");
    let wrote = turn.call(
        &mut registry,
        "write_file",
        json!({"path": "notes.txt", "content": "unsaved"}),
    );
    assert!(wrote.contains("Replaced"), "{wrote}");
    let read = turn.call(&mut registry, "read_file", json!({"path": "notes.txt"}));
    assert!(read.ends_with(":\nunsaved"), "{read}");
    assert_eq!(
        std::fs::read_to_string(root.join("notes.txt")).expect("the file"),
        "on disk"
    );
    let binary = turn.call(&mut registry, "read_file", json!({"path": "bin.dat"}));
    assert!(binary.contains("not text"), "{binary}");
    assert!(registry.last_failed());
}

// ---------------------------------------------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------------------------------------------

fn finished(output: &str, exit_code: i32) -> CommandOutput {
    CommandOutput {
        success: exit_code == 0,
        exit_code: Some(exit_code),
        signal: None,
        timed_out: false,
        cancelled: false,
        output: output.to_owned(),
        truncated: false,
        shell: "bash".to_owned(),
        duration: Duration::ZERO,
    }
}

/// A sandbox VM that answers every command at once and keeps what it was asked.
#[derive(Clone, Default)]
struct FakeVm(Arc<Mutex<Vec<CommandRequest>>>);

impl CommandRunner for FakeVm {
    fn run(&self, root: &Path, request: CommandRequest, _live: Live) -> RunFuture<'_> {
        let answer = format!("vm ran {} in {}", request.command, root.display());
        self.0.lock().expect("calls").push(request);
        Box::pin(async move { Ok::<_, ShellError>(Ran::ended(finished(&answer, 0))) })
    }

    fn start_background(
        &self,
        _root: &Path,
        command: &str,
        _shell: Option<&str>,
    ) -> Option<Result<draggy_tools::tasks::TaskInfo, draggy_tools::tasks::TaskError>> {
        Some(Ok(draggy_tools::tasks::TaskInfo {
            id: "vm1".to_owned(),
            command: command.to_owned(),
            shell: "bash".to_owned(),
            status: draggy_tools::tasks::Status::Running,
            exit_code: None,
            running_for: Duration::ZERO,
            last_line: String::new(),
            log: PathBuf::new(),
        }))
    }
}

/// An editor terminal that answers every command at once and keeps what it was asked.
#[derive(Clone, Default)]
struct FakeTerminal(Arc<Mutex<Vec<ShellInvocation>>>);

impl EditorTerminal for FakeTerminal {
    fn run(
        &self,
        invocation: &ShellInvocation,
        _cwd: &Path,
        _limit: Duration,
        _cancel: &CancelSignal,
    ) -> Result<CommandOutput, String> {
        self.0.lock().expect("calls").push(invocation.clone());
        Ok(finished("terminal ran", 0))
    }
}

/// Background tasks that only count what was started.
#[derive(Default)]
struct FakeTasks(Mutex<Vec<String>>);

impl TaskBackend for FakeTasks {
    fn start(
        &self,
        command: &str,
        _shell: Option<&str>,
    ) -> Result<draggy_tools::tasks::TaskInfo, draggy_tools::tasks::TaskError> {
        self.0.lock().expect("started").push(command.to_owned());
        Ok(draggy_tools::tasks::TaskInfo {
            id: "t7".to_owned(),
            command: command.to_owned(),
            shell: "sh".to_owned(),
            status: draggy_tools::tasks::Status::Running,
            exit_code: None,
            running_for: Duration::ZERO,
            last_line: String::new(),
            log: PathBuf::new(),
        })
    }

    fn list(&self) -> Vec<draggy_tools::tasks::TaskInfo> {
        Vec::new()
    }

    fn output(
        &self,
        id: &str,
        _query: &draggy_tools::tasks::OutputQuery,
    ) -> Result<draggy_tools::tasks::OutputRead, draggy_tools::tasks::TaskError> {
        Err(draggy_tools::tasks::TaskError::Unknown(id.to_owned()))
    }

    fn wait(
        &self,
        id: &str,
        _pattern: Option<&str>,
        _timeout: Duration,
        _cancel: &CancelSignal,
    ) -> Result<draggy_tools::tasks::WaitResult, draggy_tools::tasks::TaskError> {
        Err(draggy_tools::tasks::TaskError::Unknown(id.to_owned()))
    }

    fn stop(
        &self,
        id: &str,
    ) -> Result<draggy_tools::tasks::TaskInfo, draggy_tools::tasks::TaskError> {
        Err(draggy_tools::tasks::TaskError::Unknown(id.to_owned()))
    }

    fn input(&self, id: &str, _data: &str) -> Result<(), draggy_tools::tasks::TaskError> {
        Err(draggy_tools::tasks::TaskError::Unknown(id.to_owned()))
    }
}

#[test]
fn the_vm_always_wins_over_the_editor_terminal_and_background_tasks() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let (vm, terminal, tasks) = (
        FakeVm::default(),
        FakeTerminal::default(),
        Arc::new(FakeTasks::default()),
    );
    let failed = queue();
    let workspace = workspace(dir.path(), &runtime).with_scrub_keys(vec!["HOME".to_owned()]);
    let mut registry = ToolRegistry::new()
        .with_group(
            CommandsGroup::new(workspace)
                .with_vm(Some(Box::new(vm.clone())))
                .with_terminal(Some(Box::new(terminal.clone())))
                .with_tasks(Some(Arc::clone(&tasks) as Arc<dyn TaskBackend>)),
        )
        .with_outcome_queue(Rc::clone(&failed));
    let mut turn = Turn::default();

    let ran = turn.call(&mut registry, "run_command", json!({"command": "ls"}));
    assert!(
        ran.starts_with("TOOL RESULT (run_command): Exit code 0."),
        "{ran}"
    );
    assert!(ran.contains("vm ran ls in"), "{ran}");
    let background = turn.call(
        &mut registry,
        "run_command",
        json!({"command": "npm run dev", "background": true}),
    );
    assert!(
        background.contains("Started in the background as task vm1"),
        "{background}"
    );

    assert!(terminal.0.lock().expect("calls").is_empty());
    assert!(tasks.0.lock().expect("started").is_empty());
    let asked = vm.0.lock().expect("calls");
    assert_eq!(asked.len(), 1);
    let env = asked[0].base_env.as_ref().expect("an environment");
    assert!(
        !env.iter().any(|(name, _)| name == "HOME"),
        "HOME reached the VM"
    );
    assert_eq!(drained(&failed), [false, false]);
}

#[test]
fn without_a_vm_background_goes_to_tasks_and_the_rest_to_the_editor_terminal() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let (terminal, tasks) = (FakeTerminal::default(), Arc::new(FakeTasks::default()));
    let mut registry = ToolRegistry::new().with_group(
        CommandsGroup::new(workspace(dir.path(), &runtime))
            .with_terminal(Some(Box::new(terminal.clone())))
            .with_tasks(Some(Arc::clone(&tasks) as Arc<dyn TaskBackend>)),
    );
    let mut turn = Turn::default();

    let started = turn.call(
        &mut registry,
        "run_command",
        json!({"command": "npm run dev", "background": "true"}),
    );
    assert!(
        started.starts_with("TOOL RESULT (run_command): Started in the background as task t7."),
        "{started}"
    );
    let ran = turn.call(&mut registry, "run_command", json!({"command": "ls -la"}));
    assert!(ran.contains("terminal ran"), "{ran}");
    let too_long = turn.call(
        &mut registry,
        "run_command",
        json!({"command": "x".repeat(draggy_tools::shell::MAX_COMMAND_CHARS + 1)}),
    );
    assert!(too_long.contains("Could not run the command"), "{too_long}");
    assert!(registry.last_failed());

    assert_eq!(*tasks.0.lock().expect("started"), ["npm run dev"]);
    assert_eq!(terminal.0.lock().expect("calls").len(), 1);
}

#[test]
fn background_without_tasks_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let mut registry =
        ToolRegistry::new().with_group(CommandsGroup::new(workspace(dir.path(), &runtime)));
    let refused = Turn::default().call(
        &mut registry,
        "run_command",
        json!({"command": "sleep 100", "background": true}),
    );
    assert!(
        refused.contains("Background commands are not available here"),
        "{refused}"
    );
    assert!(registry.last_failed());
}

#[cfg(unix)]
#[test]
fn a_command_on_this_computer_runs_without_the_scrubbed_keys_and_fails_on_a_nonzero_exit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let workspace = workspace(dir.path(), &runtime).with_scrub_keys(vec!["HOME".to_owned()]);
    let failed = queue();
    let mut registry = ToolRegistry::new()
        .with_group(CommandsGroup::new(workspace))
        .with_outcome_queue(Rc::clone(&failed));
    let mut turn = Turn::default();

    let printed = turn.call(
        &mut registry,
        "run_command",
        json!({"command": "echo \"[${HOME:-}]\"", "shell": "sh"}),
    );
    assert!(
        printed.starts_with("TOOL RESULT (run_command): Exit code 0."),
        "{printed}"
    );
    assert!(printed.contains("[]"), "{printed}");
    let failing = turn.call(
        &mut registry,
        "run_command",
        json!({"command": "exit 3", "shell": "sh"}),
    );
    assert!(failing.contains("Exit code 3."), "{failing}");
    assert_eq!(drained(&failed), [false, true]);
}

#[cfg(unix)]
#[test]
fn stopping_the_turn_stops_the_command() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let mut registry =
        ToolRegistry::new().with_group(CommandsGroup::new(workspace(dir.path(), &runtime)));
    let mut turn = Turn::default();
    let stop = turn.cancel.clone();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        stop.abort();
    });
    let started = Instant::now();
    let stopped = turn.call(
        &mut registry,
        "run_command",
        json!({"command": "sleep 30", "shell": "sh"}),
    );
    stopper.join().expect("the stopper");
    assert_eq!(
        stopped,
        "TOOL RESULT (run_command): The user stopped the command."
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(registry.last_failed());
}

/// `waitingForTask` in tasks.ts is on screen while the wait runs, which can be minutes, not only once it ends.
#[test]
fn a_task_wait_shows_its_row_before_it_waits() {
    let mut registry = ToolRegistry::new().with_group(draggy_agent_tools::tasks::TasksGroup::new(
        Arc::new(FakeTasks::default()),
    ));
    let mut shown: Vec<Vec<SearchStep>> = Vec::new();
    let mut show = |steps: &mut Vec<SearchStep>| shown.push(steps.clone());
    let mut turn = Turn::default();
    let mut ctx = ToolContext {
        steps: &mut turn.steps,
        ids: &mut turn.ids,
        cancel: &turn.cancel,
        plan: None,
        images: Vec::new(),
        show: Some(&mut show),
    };
    registry.run("task_wait", &json!({"task_id": "t9"}), &mut ctx);
    let waiting = shown.iter().flatten().any(|step| {
        step.kind == "command"
            && step.is_complete == Some(false)
            && step
                .content
                .as_deref()
                .is_some_and(|text| text.ends_with("t9"))
    });
    assert!(waiting, "{shown:?}");
}

// ---------------------------------------------------------------------------------------------------------------
// Background tasks
// ---------------------------------------------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn a_background_command_is_read_waited_for_listed_and_stopped() {
    let dir = tempfile::tempdir().expect("temp dir");
    let logs = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let workspace = workspace(dir.path(), &runtime).with_scrub_keys(vec!["HOME".to_owned()]);
    let manager = Arc::new(TaskManager::new(logs.path()));
    let tasks: Arc<dyn TaskBackend> = Arc::new(CoreTaskBackend::new(
        Arc::clone(&manager),
        "chat",
        workspace.clone(),
    ));
    let failed = queue();
    let mut registry = ToolRegistry::new()
        .with_group(CommandsGroup::new(workspace).with_tasks(Some(Arc::clone(&tasks))))
        .with_group(TasksGroup::new(tasks))
        .with_outcome_queue(Rc::clone(&failed));
    let mut turn = Turn::default();

    let started = turn.call(
        &mut registry,
        "run_command",
        json!({"command": "echo \"ready [${HOME:-}]\"; sleep 30", "shell": "sh", "background": true}),
    );
    assert!(started.contains("as task t1."), "{started}");
    let waited = turn.call(
        &mut registry,
        "task_wait",
        json!({"task_id": "t1", "until": "ready", "seconds": 10}),
    );
    assert!(
        waited.starts_with("TOOL RESULT (task_wait): The output matched."),
        "{waited}"
    );
    let read = turn.call(&mut registry, "task_output", json!({"task_id": "t1"}));
    assert!(
        read.contains("ready []"),
        "the scrubbed key reached the task: {read}"
    );
    assert!(read.contains("Next offset"), "{read}");
    let listed = turn.call(&mut registry, "task_list", json!({}));
    assert!(
        listed.starts_with("TOOL RESULT (task_list): 1 task."),
        "{listed}"
    );
    let stopped = turn.call(&mut registry, "task_stop", json!({"task_id": "t1"}));
    assert_eq!(
        stopped,
        "TOOL RESULT (task_stop): Task t1 is being stopped."
    );
    let again = turn.call(&mut registry, "task_stop", json!({"task_id": "t1"}));
    assert!(again.contains("had already ended"), "{again}");
    let unknown = turn.call(&mut registry, "task_output", json!({"task_id": "t9"}));
    assert!(unknown.contains("There is no task t9"), "{unknown}");
    let typed = turn.call(&mut registry, "task_input", json!({"task_id": "t1"}));
    assert!(typed.contains("Give text or a key"), "{typed}");

    assert_eq!(turn.steps.len(), 3, "{:?}", turn.steps);
    assert!(
        turn.steps
            .iter()
            .all(|step| step.kind == "command" && step.is_complete == Some(true))
    );
    let about: Vec<Option<&Value>> = turn
        .steps
        .iter()
        .map(|step| step.extra.get("taskId"))
        .collect();
    assert_eq!(about, [Some(&json!("t1")), None, Some(&json!("t1"))]);
    assert_eq!(
        drained(&failed),
        [false, false, false, false, false, false, true, true]
    );
    manager.shutdown();
}

#[cfg(unix)]
#[test]
fn a_wait_ends_when_the_turn_is_stopped() {
    let dir = tempfile::tempdir().expect("temp dir");
    let logs = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let manager = Arc::new(TaskManager::new(logs.path()));
    let tasks: Arc<dyn TaskBackend> = Arc::new(CoreTaskBackend::new(
        Arc::clone(&manager),
        "chat",
        workspace(dir.path(), &runtime),
    ));
    let info = tasks.start("sleep 30", Some("sh")).expect("started");
    let mut registry = ToolRegistry::new().with_group(TasksGroup::new(tasks));
    let mut turn = Turn::default();
    let stop = turn.cancel.clone();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        stop.abort();
    });
    let started = Instant::now();
    let waited = turn.call(
        &mut registry,
        "task_wait",
        json!({"task_id": info.id, "seconds": 60}),
    );
    stopper.join().expect("the stopper");
    assert!(waited.contains("The wait was cancelled."), "{waited}");
    assert!(started.elapsed() < Duration::from_secs(10));
    manager.shutdown();
}

// ---------------------------------------------------------------------------------------------------------------
// Git
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn git_reads_a_repository_and_says_when_there_is_none() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let mut registry =
        ToolRegistry::new().with_group(GitGroup::new(workspace(dir.path(), &runtime)));
    let mut turn = Turn::default();
    let status = turn.call(&mut registry, "git_status", json!({}));
    let initialized = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .is_ok_and(|status| status.success());
    if !initialized {
        assert!(status.contains("Git is not installed"), "{status}");
        return;
    }
    assert_eq!(
        status,
        "TOOL RESULT (git_status): This project folder is not a git repository."
    );
    assert!(registry.last_failed());
    std::fs::write(dir.path().join("new.txt"), "hello\n").expect("a file");
    let status = turn.call(&mut registry, "git_status", json!({}));
    assert!(
        status.contains("? new.txt (untracked, untracked)"),
        "{status}"
    );
    let diff = turn.call(&mut registry, "git_diff", json!({"staged": true}));
    assert_eq!(diff, "TOOL RESULT (git_diff): No staged changes.");
    assert!(!registry.last_failed());
}

/// The host's own folder may be reached through a link to the project, so the project is opened both ways.
#[test]
fn git_diff_leaves_out_the_folder_the_guard_protects() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("home");
    std::fs::create_dir_all(root.join("Draggy")).expect("folders");
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .status()
            .is_ok_and(|status| status.success())
    };
    if !git(&["init", "-q"]) {
        return;
    }
    for file in ["note.txt", "Draggy/chat.txt"] {
        std::fs::write(root.join(file), "first\n").expect("a file");
        assert!(git(&["add", file]));
        std::fs::write(root.join(file), format!("changed {file}\n")).expect("a file");
    }
    #[cfg(unix)]
    let link = dir.path().join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&root, &link).expect("a link");
    let roots = [
        root.clone(),
        #[cfg(unix)]
        link,
    ];
    let runtime = runtime();
    for opened in roots {
        let context = WorkspaceContext::new(opened.clone(), runtime.handle().clone())
            .with_guard(Guard::new([root.join("Draggy")]));
        let mut registry = ToolRegistry::new().with_group(GitGroup::new(context));
        let mut turn = Turn::default();
        for args in [json!({}), json!({"path": "Draggy/chat.txt"})] {
            let diff = turn.call(&mut registry, "git_diff", args.clone());
            assert!(
                !diff.contains("changed Draggy"),
                "{opened:?} {args}: {diff}"
            );
            assert_eq!(
                diff.contains("changed note.txt"),
                args == json!({}),
                "{diff}"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Parallel batches
// ---------------------------------------------------------------------------------------------------------------

/// `slow` runs beside others and shows a step and a picture; `alone` and `fails` run one at a time.
struct Slow {
    specs: Vec<ToolSpec>,
    running: Arc<AtomicUsize>,
    most: Arc<AtomicUsize>,
}

impl Slow {
    fn new() -> Self {
        let spec = |name: &str| {
            json!({
                "type": "function",
                "function": {"name": name, "description": name, "parameters": {"type": "object", "properties": {"n": {"type": "integer"}}, "required": []}},
                "annotations": {"readOnly": true, "destructive": false, "idempotent": true, "openWorld": false, "sandboxed": false, "executes": false}
            })
        };
        Self {
            specs: parse_specs(&json!([spec("slow"), spec("alone")]).to_string()),
            running: Arc::new(AtomicUsize::new(0)),
            most: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl ToolGroup for Slow {
    fn group(&self) -> &'static str {
        "slow"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        _ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> String {
        format!("{name} {}", args["n"])
    }

    fn concurrent(&self) -> Option<&dyn ConcurrentGroup> {
        Some(self)
    }
}

impl ConcurrentGroup for Slow {
    fn is_concurrent(&self, name: &str) -> bool {
        name == "slow"
    }

    fn run_concurrent(
        &self,
        _name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> ToolOutcome {
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        let number = args["n"].as_u64().unwrap_or_default();
        // Later calls finish first, so the order the turn sees cannot come from the clock.
        std::thread::sleep(Duration::from_millis(80 - number * 10));
        self.running.fetch_sub(1, Ordering::SeqCst);
        let id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(id),
            kind: "slow".to_owned(),
            content: Some(number.to_string()),
            ..SearchStep::default()
        });
        ctx.attach_image(format!("picture {number}"));
        if number % 3 == 1 {
            ToolOutcome::failed(format!("failed {number}"))
        } else {
            ToolOutcome::ok(format!("read {number}"))
        }
    }
}

#[test]
fn a_parallel_batch_comes_back_in_call_order_with_its_steps_pictures_and_failures() {
    let slow = Slow::new();
    let most = Arc::clone(&slow.most);
    let failed = queue();
    let mut registry = ToolRegistry::new()
        .with_group(slow)
        .with_group(PlanGroup::new())
        .with_outcome_queue(Rc::clone(&failed));
    let mut turn = Turn::default();
    let calls: Vec<(&str, Value)> = vec![
        ("slow", json!({"n": 0})),
        ("slow", json!({"n": 1})),
        ("slow", json!({"n": 2})),
        ("alone", json!({"n": 3})),
        ("slow", json!({"n": 4})),
        ("slow", json!({"n": 5})),
        ("missing_tool", json!({})),
    ];

    let results = turn.batch(&mut registry, &calls);

    let texts: Vec<String> = results.into_iter().map(Option::unwrap_or_default).collect();
    assert_eq!(
        &texts[..6],
        [
            "read 0", "failed 1", "read 2", "alone 3", "failed 4", "read 5"
        ]
    );
    assert!(texts[6].starts_with("TOOL ERROR: There is no tool called \"missing_tool\""));
    assert!(most.load(Ordering::SeqCst) >= 2, "nothing overlapped");
    assert_eq!(
        drained(&failed),
        [false, true, false, false, true, false, true]
    );
    let order: Vec<&str> = turn
        .steps
        .iter()
        .filter_map(|step| step.content.as_deref())
        .collect();
    assert_eq!(order, ["0", "1", "2", "4", "5"]);
    let ids: Vec<&str> = turn
        .steps
        .iter()
        .filter_map(|step| step.id.as_deref())
        .collect();
    assert_eq!(ids, ["id-1", "id-2", "id-3", "id-4", "id-5"]);
    assert_eq!(
        turn.images,
        [
            "picture 0",
            "picture 1",
            "picture 2",
            "picture 4",
            "picture 5"
        ]
    );
}

#[test]
fn a_stopped_batch_starts_nothing_and_counts_nothing() {
    let failed = queue();
    let mut registry = ToolRegistry::new()
        .with_group(Slow::new())
        .with_outcome_queue(Rc::clone(&failed));
    let mut turn = Turn::default();
    turn.cancel.abort();
    let results = turn.batch(
        &mut registry,
        &[("slow", json!({"n": 0})), ("alone", json!({"n": 1}))],
    );
    assert_eq!(results, [None, None]);
    assert!(drained(&failed).is_empty());
    assert!(turn.steps.is_empty());
}

#[test]
fn pictures_past_the_turn_budget_are_dropped() {
    let mut registry = ToolRegistry::new().with_group(Slow::new());
    let mut turn = Turn {
        images: vec!["old".to_owned(); MAX_TURN_IMAGES - 1],
        ..Turn::default()
    };
    turn.batch(
        &mut registry,
        &[("slow", json!({"n": 0})), ("slow", json!({"n": 2}))],
    );
    assert_eq!(turn.images.len(), MAX_TURN_IMAGES);
    assert_eq!(turn.images.last().map(String::as_str), Some("picture 0"));
}

#[test]
fn the_group_of_a_tool_is_named_only_when_the_turn_offers_it() {
    let registry = ToolRegistry::new()
        .with_group(Slow::new())
        .with_group(PlanGroup::new())
        .with_allowed_tools(["slow", "update_plan"]);
    assert_eq!(registry.group("slow"), Some("slow"));
    assert_eq!(registry.group("update_plan"), Some("plan"));
    assert_eq!(registry.group("alone"), None);
    assert_eq!(registry.group("nothing"), None);
}

/// A turn held to read-only tools, a child's included, keeps the command tools in its registry but never runs one: a
/// request to leave the sandbox it names anyway reads as an unknown kind of call and is refused before any runner.
#[test]
fn a_read_only_turn_never_runs_a_request_to_leave_the_sandbox() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime();
    let (vm, outside) = (FakeVm::default(), FakeVm::default());
    let mut registry = ToolRegistry::new()
        .with_group(
            CommandsGroup::new(workspace(dir.path(), &runtime))
                .with_vm(Some(Box::new(vm.clone())))
                .with_outside(Box::new(outside.clone()), false),
        )
        .with_read_only(true);
    assert!(!registry.annotations("request_outside_sandbox").executes);
    let answer = Turn::default().call(
        &mut registry,
        "request_outside_sandbox",
        json!({"command": "npm install", "reason": "needs the network"}),
    );
    assert_eq!(
        answer,
        "TOOL RESULT (request_outside_sandbox): This tool is not available here."
    );
    assert!(outside.0.lock().expect("calls").is_empty());
    assert!(vm.0.lock().expect("calls").is_empty());
}
