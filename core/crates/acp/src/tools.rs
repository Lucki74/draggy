//! The tools a headless run offers: the file tools, `run_command` and read-only git, over `draggy-tools`.
//! Names, descriptions and schemas come from `shared/tools/cli.json`, which a vitest test holds to the app's.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use draggy_agent::agent_loop::{ToolContext, ToolRuntime};
use draggy_agent::permissions::ToolAnnotations;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent::tool_channel::ToolDefinition;
use draggy_tools::files::{
    Checkpoint, CheckpointStore, ContentKind, FileError, FileOps, NewCheckpoint, Recycler,
    StoreError, apply_edit, content_hash,
};
use draggy_tools::fs_guard::{Guard, MAX_READ_BYTES, ResolveOptions};
use draggy_tools::git::{FileChange, Git, Kind, RepoState, Status};
use draggy_tools::shell::{
    CommandOutput, CommandRequest, HostLookup, MAX_COMMAND_CHARS, ShellError, ShellInvocation,
    run_command, shell_invocation, timeout_for,
};
use draggy_tools::spawn::CancelToken;
use serde::Deserialize;
use serde_json::Value;
use tokio::runtime::Handle;

/// The specs the model is sent, shared with the app's TypeScript definitions.
const SPECS: &str = include_str!("../../../../shared/tools/cli.json");

/// The workspace id the file tools file everything under. The CLI has one folder, so one id.
const WORKSPACE: &str = "cli";

/// How often a running command looks for a stop.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// The text for the model, as `Err` when the call failed, so an editor can show it as failed.
type Handler = fn(&Workspace, &Value, &CancelSignal) -> Result<String, String>;

/// What runs a tool: a built-in handler, or a call to an editor's MCP server.
pub type Run =
    Arc<dyn Fn(&Workspace, &Value, &CancelSignal) -> Result<String, String> + Send + Sync>;

/// Every tool the CLI can run. A name here without a spec in the shared file, or the reverse, fails a test.
const HANDLERS: [(&str, Handler); 6] = [
    ("read_file", read_file),
    ("write_file", write_file),
    ("edit_file", edit_file),
    ("run_command", command),
    ("git_status", git_status),
    ("git_diff", git_diff),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Flags {
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    open_world: bool,
    sandboxed: bool,
    executes: bool,
}

#[derive(Deserialize)]
struct SharedSpec {
    #[serde(flatten)]
    definition: ToolDefinition,
    annotations: Flags,
}

/// One tool: what the model is told, what the permission engine reads, and what runs.
#[derive(Clone)]
pub struct Tool {
    pub definition: ToolDefinition,
    pub annotations: ToolAnnotations,
    run: Run,
}

impl Tool {
    pub fn new(definition: ToolDefinition, annotations: ToolAnnotations, run: Run) -> Self {
        Self {
            definition,
            annotations,
            run,
        }
    }

    pub fn name(&self) -> &str {
        &self.definition.function.name
    }
}

/// The shared specs joined to their handlers, in the order of the shared file.
pub fn catalog() -> Vec<Tool> {
    let specs: Vec<SharedSpec> =
        serde_json::from_str(SPECS).expect("shared/tools/cli.json is valid, a test reads it");
    specs
        .into_iter()
        .filter_map(|spec| {
            let (_, run) = HANDLERS
                .iter()
                .find(|(name, _)| *name == spec.definition.function.name)?;
            let flags = spec.annotations;
            Some(Tool {
                annotations: ToolAnnotations {
                    read_only: flags.read_only,
                    destructive: flags.destructive,
                    idempotent: flags.idempotent,
                    open_world: flags.open_world,
                    sandboxed: flags.sandboxed,
                    executes: flags.executes,
                    ..ToolAnnotations::default()
                },
                definition: spec.definition,
                run: Arc::new(*run),
            })
        })
        .collect()
}

/// The tool names `--tools` asks for: `all`, `none`, or names joined by commas.
pub fn choose(list: &str) -> Result<Vec<String>, String> {
    let tools = catalog();
    let offered: Vec<String> = tools.iter().map(|tool| tool.name().to_owned()).collect();
    match list.trim() {
        "all" => return Ok(offered),
        "none" => return Ok(Vec::new()),
        _ => {}
    }
    let mut chosen = Vec::new();
    for name in list
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        if !offered.iter().any(|known| known == name) {
            return Err(format!(
                "Unknown tool `{name}`. The tools are {}.",
                offered.join(", ")
            ));
        }
        if !chosen.iter().any(|kept| kept == name) {
            chosen.push(name.to_owned());
        }
    }
    if chosen.is_empty() {
        return Err("--tools needs `all`, `none` or tool names.".to_owned());
    }
    Ok(chosen)
}

/// The folders a workspace id may reach: always the one project folder.
type Roots = Box<dyn Fn(&str) -> Vec<PathBuf> + Send + Sync>;

/// Text files as an editor holds them, unsaved changes included. Paths are absolute and already checked. Shared by
/// read-only calls that run at once.
pub trait EditorFiles: Send + Sync {
    fn can_read(&self) -> bool;
    fn can_write(&self) -> bool;
    fn read(&self, path: &Path) -> Result<String, String>;
    fn write(&self, path: &Path, text: &str) -> Result<(), String>;
}

/// The editor's own terminal, where the user watches a command that runs on this computer.
pub trait EditorTerminal: Send + Sync {
    /// Runs `invocation` in `cwd` until it ends, `limit` passes or `cancel` fires. The output comes back clipped.
    fn run(
        &self,
        invocation: &ShellInvocation,
        cwd: &Path,
        limit: Duration,
        cancel: &CancelSignal,
    ) -> Result<CommandOutput, String>;
}

/// The project folder, the key variables commands start without, and the services the tools run on.
pub struct Workspace {
    root: PathBuf,
    keys: Vec<String>,
    files: FileOps<NoCheckpoints, NoRecycler, Roots>,
    guard: Guard,
    git: Git,
    runtime: Handle,
    /// The editor's files, when it offers them; the file tools then read and write through it.
    editor: Option<Box<dyn EditorFiles>>,
    /// The sandbox VM commands run in, when it is set up.
    vm: Option<crate::sandbox::Vm>,
    /// The editor's terminal, for commands outside the VM, when the editor offers one.
    terminal: Option<Box<dyn EditorTerminal>>,
}

impl Workspace {
    pub fn new(root: PathBuf, keys: Vec<String>, runtime: Handle) -> Self {
        let folder = root.clone();
        Self {
            files: FileOps::new(
                Guard::new([]),
                NoCheckpoints,
                NoRecycler,
                Box::new(move |_: &str| vec![folder.clone()]),
            ),
            guard: Guard::new([]),
            git: Git::default(),
            root,
            keys,
            runtime,
            editor: None,
            vm: None,
            terminal: None,
        }
    }

    pub fn with_terminal(mut self, terminal: Option<Box<dyn EditorTerminal>>) -> Self {
        self.terminal = terminal;
        self
    }

    pub fn with_vm(mut self, vm: Option<crate::sandbox::Vm>) -> Self {
        self.vm = vm;
        self
    }

    pub fn with_editor(mut self, editor: Option<Box<dyn EditorFiles>>) -> Self {
        self.editor = editor;
        self
    }

    /// The editor, when it can do everything `needs` asks of it.
    fn editor(&self, needs: impl Fn(&dyn EditorFiles) -> bool) -> Option<&dyn EditorFiles> {
        self.editor.as_deref().filter(|editor| needs(*editor))
    }

    /// A path the file tools may touch, checked as the local file tools check it, in the plain form an editor opens.
    fn resolve(
        &self,
        requested: &str,
        must_exist: bool,
        op: &'static str,
    ) -> Result<PathBuf, FileError> {
        let options = ResolveOptions {
            must_exist,
            create_parents: !must_exist,
            op,
        };
        let path =
            self.guard
                .resolve_within(std::slice::from_ref(&self.root), requested, options)?;
        Ok(crate::session::strip_verbatim(path))
    }
}

/// The `ToolRuntime` of a run: the chosen tools over one workspace.
pub struct CliTools {
    offered: Vec<Tool>,
    workspace: Workspace,
    /// Whether each call failed, in the order the calls ran; each result takes the oldest.
    failed: Rc<RefCell<VecDeque<bool>>>,
}

impl CliTools {
    pub fn new(
        offered: Vec<Tool>,
        workspace: Workspace,
        failed: Rc<RefCell<VecDeque<bool>>>,
    ) -> Self {
        Self {
            offered,
            workspace,
            failed,
        }
    }
}

/// Runs one offered tool. A name that is not offered fails with the list of names that are.
fn call(
    offered: &[Tool],
    workspace: &Workspace,
    name: &str,
    args: &Value,
    cancel: &CancelSignal,
) -> Result<String, String> {
    match offered.iter().find(|tool| tool.name() == name) {
        Some(tool) => (tool.run)(workspace, args, cancel),
        None => {
            let names: Vec<&str> = offered.iter().map(Tool::name).collect();
            Err(format!(
                "TOOL ERROR: There is no tool called \"{name}\". Available tools: {}.",
                names.join(", ")
            ))
        }
    }
}

impl ToolRuntime for CliTools {
    /// A tool that is not offered reads as the cautious answer, and is never run anyway.
    fn annotations(&self, name: &str) -> ToolAnnotations {
        self.offered
            .iter()
            .find(|tool| tool.name() == name)
            .map(|tool| tool.annotations)
            .unwrap_or_default()
    }

    fn run(&mut self, name: &str, args: &Value, ctx: &mut ToolContext<'_>) -> String {
        let result = call(&self.offered, &self.workspace, name, args, ctx.cancel);
        self.failed.borrow_mut().push_back(result.is_err());
        result.unwrap_or_else(|failure| failure)
    }

    /// Threads take the next call in order until none is left or the turn is stopped, so the calls that started are
    /// always the first ones.
    fn run_parallel(
        &mut self,
        calls: &[(&str, &Value)],
        limit: usize,
        ctx: &mut ToolContext<'_>,
    ) -> Vec<Option<String>> {
        let (offered, workspace, cancel) = (&self.offered, &self.workspace, ctx.cancel);
        let next = AtomicUsize::new(0);
        let mut slots: Vec<Option<Result<String, String>>> = vec![None; calls.len()];
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..limit.max(1).min(calls.len()))
                .map(|_| {
                    scope.spawn(|| {
                        let mut done = Vec::new();
                        while !cancel.is_aborted() {
                            let index = next.fetch_add(1, Ordering::SeqCst);
                            let Some((name, args)) = calls.get(index) else {
                                break;
                            };
                            done.push((index, call(offered, workspace, name, args, cancel)));
                        }
                        done
                    })
                })
                .collect();
            for worker in workers {
                let done = worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                for (index, result) in done {
                    slots[index] = Some(result);
                }
            }
        });
        let mut failed = self.failed.borrow_mut();
        slots
            .into_iter()
            .map(|slot| {
                slot.map(|result| {
                    failed.push_back(result.is_err());
                    result.unwrap_or_else(|failure| failure)
                })
            })
            .collect()
    }
}

/// The CLI has no undo, so changes are not recorded; the write path gets the hashes it asks for and nothing is kept.
pub struct NoCheckpoints;

impl CheckpointStore for NoCheckpoints {
    fn keep(&self, bytes: &[u8]) -> Result<String, StoreError> {
        Ok(content_hash(bytes))
    }

    fn read(&self, _hash: &str) -> Option<Vec<u8>> {
        None
    }

    fn add(&self, _entry: &NewCheckpoint) -> Result<i64, StoreError> {
        Ok(0)
    }

    fn get(&self, _id: i64) -> Result<Option<Checkpoint>, StoreError> {
        Ok(None)
    }

    fn drop_checkpoint(&self, _id: i64) -> Result<(), StoreError> {
        Ok(())
    }
}

/// No CLI tool deletes, so nothing is ever recycled; a call would be a bug, and it refuses.
pub struct NoRecycler;

impl Recycler for NoRecycler {
    fn recycle(&self, path: &Path) -> io::Result<()> {
        Err(io::Error::other(format!(
            "the CLI does not delete files: {}",
            path.display()
        )))
    }
}

/// A string argument, or empty when the model left it out or sent something else.
fn text<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// A flag the model may send as a boolean or as the string "true", as the app reads it.
fn flag(args: &Value, key: &str) -> bool {
    matches!(args.get(key), Some(Value::Bool(true))) || text(args, key) == "true"
}

/// An editor's copy of a file, held to the size and text checks a read from disk gets.
fn editor_text(editor: &dyn EditorFiles, path: &Path) -> Result<String, String> {
    let text = editor.read(path)?;
    if text.len() as u64 > MAX_READ_BYTES {
        return Err(format!(
            "That file is {} KB, over the {} KB a single read allows. Ask for part of it instead.",
            text.len() / 1024,
            MAX_READ_BYTES / 1024
        ));
    }
    if text.contains('\0') {
        return Err("That file is not text.".to_owned());
    }
    Ok(text)
}

fn read_file(ws: &Workspace, args: &Value, _cancel: &CancelSignal) -> Result<String, String> {
    if let Some(editor) = ws.editor(|editor| editor.can_read()) {
        let read = ws
            .resolve(text(args, "path"), true, "read")
            .map_err(|error| error.to_string())
            .and_then(|path| Ok((editor_text(editor, &path)?, path)));
        return match read {
            Ok((contents, path)) => Ok(format!(
                "TOOL RESULT (read_file) {}:\n{contents}",
                path.display()
            )),
            Err(error) => Err(format!("TOOL RESULT (read_file): {error}")),
        };
    }
    match ws.files.read(WORKSPACE, text(args, "path")) {
        Ok(opened) if opened.kind == ContentKind::Text => Ok(format!(
            "TOOL RESULT (read_file) {}:\n{}",
            opened.path.display(),
            opened.text
        )),
        Ok(opened) => Err(format!(
            "TOOL RESULT (read_file): {} is not a text file.",
            opened.path.display()
        )),
        Err(error) => Err(format!("TOOL RESULT (read_file): {error}")),
    }
}

fn write_file(ws: &Workspace, args: &Value, _cancel: &CancelSignal) -> Result<String, String> {
    let contents = text(args, "content");
    if let Some(editor) = ws.editor(|editor| editor.can_write()) {
        let written = ws
            .resolve(text(args, "path"), false, "write")
            .map_err(|error| error.to_string())
            .and_then(|path| {
                let created = !path.exists();
                editor.write(&path, contents)?;
                Ok((created, path))
            });
        return match written {
            Ok((created, path)) => Ok(format!(
                "TOOL RESULT (write_file): {} {}.",
                if created { "Created" } else { "Replaced" },
                path.display()
            )),
            Err(error) => Err(format!("TOOL RESULT (write_file): {error}")),
        };
    }
    match ws
        .files
        .write(WORKSPACE, text(args, "path"), contents, None)
    {
        Ok(written) => Ok(format!(
            "TOOL RESULT (write_file): {} {}.",
            if written.created {
                "Created"
            } else {
                "Replaced"
            },
            written.path.display()
        )),
        Err(error) => Err(format!("TOOL RESULT (write_file): {error}")),
    }
}

fn edit_file(ws: &Workspace, args: &Value, _cancel: &CancelSignal) -> Result<String, String> {
    let expected = args
        .get("expected")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str()?.trim().parse().ok())
        })
        .filter(|count| *count != 0)
        .unwrap_or(1);
    if let Some(editor) = ws.editor(|editor| editor.can_read() && editor.can_write()) {
        let edited = ws
            .resolve(text(args, "path"), true, "edit")
            .map_err(|error| error.to_string())
            .and_then(|path| {
                let current = editor_text(editor, &path)?;
                let applied = apply_edit(
                    &current,
                    text(args, "find"),
                    text(args, "replace"),
                    expected,
                )
                .map_err(|error| error.to_string())?;
                editor.write(&path, &applied.next)?;
                Ok((applied.replaced, path))
            });
        return match edited {
            Ok((replaced, path)) => Ok(format!(
                "TOOL RESULT (edit_file): Replaced {replaced} occurrence(s) in {}.",
                path.display()
            )),
            Err(error) => Err(format!("TOOL RESULT (edit_file): {error}")),
        };
    }
    let edited = ws.files.edit(
        WORKSPACE,
        text(args, "path"),
        text(args, "find"),
        text(args, "replace"),
        expected,
        None,
    );
    match edited {
        Ok(edited) => Ok(format!(
            "TOOL RESULT (edit_file): Replaced {} occurrence(s) in {}.",
            edited.replaced,
            edited.path.display()
        )),
        Err(error) => Err(format!("TOOL RESULT (edit_file): {error}")),
    }
}

/// Runs one command in the project folder, and stops it with the turn. The VM always wins: a command goes to the
/// editor's terminal only when there is no VM, and then only after the user approved that one command.
fn command(ws: &Workspace, args: &Value, cancel: &CancelSignal) -> Result<String, String> {
    if flag(args, "background") {
        return Err("TOOL RESULT (run_command): Background commands are not available here. Run it in the foreground, with timeout_seconds if it is slow.".to_owned());
    }
    let asked = args
        .get("timeout_seconds")
        .and_then(Value::as_f64)
        .map(|seconds| seconds * 1000.0);
    let shell = Some(text(args, "shell")).filter(|shell| !shell.is_empty());
    let result = if let Some(vm) = &ws.vm {
        in_process(ws, Some(vm.clone()), args, asked, cancel).map_err(|error| error.to_string())
    } else if let Some(terminal) = &ws.terminal {
        in_terminal(
            terminal.as_ref(),
            ws,
            text(args, "command"),
            shell,
            asked,
            cancel,
        )
    } else {
        in_process(ws, None, args, asked, cancel).map_err(|error| error.to_string())
    };
    let output = match result {
        Ok(output) => output,
        Err(error) => {
            return Err(format!(
                "TOOL RESULT (run_command): Could not run the command. {error}"
            ));
        }
    };
    if output.cancelled {
        return Err("TOOL RESULT (run_command): The user stopped the command.".to_owned());
    }
    let status = if output.timed_out {
        format!(
            "The command was still running after {} seconds and was stopped.",
            timeout_for(asked).as_secs()
        )
    } else {
        match (output.exit_code, &output.signal) {
            (Some(code), _) => format!("Exit code {code}."),
            (None, Some(signal)) => format!("Ended by signal {signal}."),
            (None, None) => "Ended without an exit code.".to_owned(),
        }
    };
    let cut = if output.truncated {
        " The middle of the output was cut."
    } else {
        ""
    };
    let printed = if output.output.is_empty() {
        "(no output)"
    } else {
        &output.output
    };
    let shown = format!("TOOL RESULT (run_command): {status}{cut}\n\n{printed}");
    if output.exit_code == Some(0) && !output.timed_out {
        Ok(shown)
    } else {
        Err(shown)
    }
}

/// Runs a command here, in `vm` when there is one, else on this computer.
fn in_process(
    ws: &Workspace,
    vm: Option<crate::sandbox::Vm>,
    args: &Value,
    asked: Option<f64>,
    cancel: &CancelSignal,
) -> Result<CommandOutput, ShellError> {
    let token = CancelToken::new();
    let request = CommandRequest {
        cwd: ws.root.clone(),
        command: text(args, "command").to_owned(),
        shell: Some(text(args, "shell").to_owned()).filter(|shell| !shell.is_empty()),
        timeout_ms: asked,
        // Only the keys this run read are held back: ssh-agent, gh and cloud CLIs still need their own variables.
        base_env: Some(
            std::env::vars_os()
                .filter(|(name, _)| !ws.keys.iter().any(|key| name == key.as_str()))
                .collect(),
        ),
        cancel: token.clone(),
        sandbox: None,
    };
    let stop = cancel.clone();
    let root = ws.root.clone();
    ws.runtime.block_on(async move {
        let watcher = tokio::spawn(async move {
            while !stop.is_aborted() {
                tokio::time::sleep(CANCEL_POLL).await;
            }
            token.cancel();
        });
        let result = match vm {
            Some(vm) => vm.run(&root, request).await,
            None => run_command(request).await,
        };
        watcher.abort();
        result
    })
}

/// Runs a command in the editor's terminal, checked as a local command is checked before it starts.
fn in_terminal(
    terminal: &dyn EditorTerminal,
    ws: &Workspace,
    command: &str,
    shell: Option<&str>,
    asked: Option<f64>,
    cancel: &CancelSignal,
) -> Result<CommandOutput, String> {
    if command.trim().is_empty() {
        return Err(ShellError::NoCommand.to_string());
    }
    if command.chars().count() > MAX_COMMAND_CHARS {
        return Err(ShellError::TooLong.to_string());
    }
    let invocation = shell_invocation(command, shell, &HostLookup::current())
        .map_err(|error| error.to_string())?;
    terminal.run(&invocation, &ws.root, timeout_for(asked), cancel)
}

fn git_status(ws: &Workspace, _args: &Value, _cancel: &CancelSignal) -> Result<String, String> {
    match ws.runtime.block_on(ws.git.status(&ws.root)) {
        Ok(RepoState::NoGit) => {
            Err("TOOL RESULT (git_status): Git is not installed on this computer.".to_owned())
        }
        Ok(RepoState::NotRepo) => {
            Err("TOOL RESULT (git_status): This project folder is not a git repository.".to_owned())
        }
        Ok(RepoState::Repo { status, .. }) => Ok(format!(
            "TOOL RESULT (git_status):\n{}",
            describe_status(&status)
        )),
        Err(error) => Err(format!(
            "TOOL RESULT (git_status): Git could not read the repository: {error}"
        )),
    }
}

/// `describeStatus` in src/tools/git.ts: the branch, its upstream, and one line per changed file.
fn describe_status(status: &Status) -> String {
    let place = if status.detached {
        "Not on a branch (detached HEAD).".to_owned()
    } else {
        format!(
            "On branch {}.",
            status.branch.as_deref().unwrap_or("(unknown)")
        )
    };
    let tracking = match &status.upstream {
        Some(upstream) => format!(
            " Tracking {upstream}: {} ahead, {} behind.",
            status.ahead, status.behind
        ),
        None => " No upstream branch.".to_owned(),
    };
    if status.files.is_empty() {
        return format!("{place}{tracking}\nThe working tree is clean.");
    }
    let listed: Vec<String> = status.files.iter().map(describe_change).collect();
    let more = if status.truncated {
        "\n(More files changed than are listed here.)"
    } else {
        ""
    };
    format!(
        "{place}{tracking}\n{} changed:\n{}{more}",
        status.files.len(),
        listed.join("\n")
    )
}

fn describe_change(change: &FileChange) -> String {
    let (letter, kind) = match change.kind {
        Kind::Modified => ("M", "modified"),
        Kind::Added => ("A", "added"),
        Kind::Deleted => ("D", "deleted"),
        Kind::Renamed => ("R", "renamed"),
        Kind::Untracked => ("?", "untracked"),
        Kind::Conflicted => ("U", "conflicted"),
    };
    let place = match &change.from {
        Some(from) => format!("{from} -> {}", change.path),
        None => change.path.clone(),
    };
    let state = if change.kind == Kind::Untracked {
        "untracked"
    } else if change.staged && change.unstaged {
        "staged, with more changes not staged"
    } else if change.staged {
        "staged"
    } else {
        "not staged"
    };
    format!("{letter} {place} ({kind}, {state})")
}

/// The diff of a path or the whole project. `untracked` is not offered by the core diff, so it is ignored.
fn git_diff(ws: &Workspace, args: &Value, _cancel: &CancelSignal) -> Result<String, String> {
    let target = text(args, "path").trim();
    let staged = flag(args, "staged");
    let allow = |path: &Path| ws.guard.is_readable(path);
    let diff = match ws
        .runtime
        .block_on(ws.git.diff(&ws.root, target, staged, allow))
    {
        Ok(diff) => diff,
        Err(error) => return Err(format!("TOOL RESULT (git_diff): {error}")),
    };
    let mut notes = Vec::new();
    if diff.truncated {
        notes.push(
            "The diff was too long and has been cut short; ask for one file at a time.".to_owned(),
        );
    }
    if diff.skipped > 0 {
        notes.push(format!(
            "{} changed file(s) were left out because they hold credentials. Do not try to read them another way.",
            diff.skipped
        ));
    }
    let notes = notes.join("\n");
    if diff.diff.is_empty() {
        let staged = if staged { "staged " } else { "" };
        let place = if target.is_empty() {
            String::new()
        } else {
            format!(" in {target}")
        };
        let notes = if notes.is_empty() {
            notes
        } else {
            format!("\n{notes}")
        };
        return Ok(format!(
            "TOOL RESULT (git_diff): No {staged}changes{place}.{notes}"
        ));
    }
    let notes = if notes.is_empty() {
        notes
    } else {
        format!("\n\n{notes}")
    };
    Ok(format!("TOOL RESULT (git_diff):\n{}{notes}", diff.diff))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shared_spec_has_a_handler_and_every_handler_a_spec() {
        let specs: Vec<SharedSpec> = serde_json::from_str(SPECS).unwrap();
        let shared: Vec<&str> = specs
            .iter()
            .map(|spec| spec.definition.function.name.as_str())
            .collect();
        let handled: Vec<&str> = HANDLERS.iter().map(|(name, _)| *name).collect();
        assert_eq!(shared.len(), handled.len(), "{shared:?} vs {handled:?}");
        for name in &handled {
            assert!(
                shared.contains(name),
                "{name} has no spec in shared/tools/cli.json"
            );
        }
        assert_eq!(catalog().len(), HANDLERS.len());
    }

    #[test]
    fn the_flags_come_from_the_shared_file() {
        let tools = catalog();
        let find = |name: &str| tools.iter().find(|tool| tool.name() == name).unwrap();
        assert!(find("read_file").annotations.read_only);
        assert!(!find("edit_file").annotations.read_only);
        assert!(find("run_command").annotations.executes);
        assert!(find("git_diff").annotations.read_only);
    }

    static RUNNING: AtomicUsize = AtomicUsize::new(0);
    static MOST_AT_ONCE: AtomicUsize = AtomicUsize::new(0);

    /// Waits long enough for its neighbours to start, and fails when asked to.
    fn slow(_: &Workspace, args: &Value, _: &CancelSignal) -> Result<String, String> {
        let now = RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
        MOST_AT_ONCE.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(30));
        RUNNING.fetch_sub(1, Ordering::SeqCst);
        let number = args["n"].as_u64().unwrap_or_default();
        if args["fail"] == true {
            Err(format!("failed {number}"))
        } else {
            Ok(format!("read {number}"))
        }
    }

    struct Ids(u32);

    impl draggy_agent::agent_loop::IdSource for Ids {
        fn next_id(&mut self) -> String {
            self.0 += 1;
            self.0.to_string()
        }
    }

    #[test]
    fn parallel_calls_come_back_in_order_with_their_own_failures() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let workspace = Workspace::new(std::env::temp_dir(), Vec::new(), runtime.handle().clone());
        let mut definition = catalog().remove(0).definition;
        definition.function.name = "slow".to_owned();
        let tool = Tool {
            definition,
            annotations: ToolAnnotations::default(),
            run: Arc::new(slow),
        };
        let failed = Rc::new(RefCell::new(VecDeque::new()));
        let mut tools = CliTools::new(vec![tool], workspace, Rc::clone(&failed));
        let args: Vec<Value> = (0..6)
            .map(|number| serde_json::json!({"n": number, "fail": number % 3 == 1}))
            .collect();
        let calls: Vec<(&str, &Value)> = args.iter().map(|args| ("slow", args)).collect();
        let (mut steps, mut ids, cancel) = (Vec::new(), Ids(0), CancelSignal::new());
        let mut ctx = ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel: &cancel,
            plan: None,
            images: Vec::new(),
        };

        let results = tools.run_parallel(&calls, 2, &mut ctx);

        assert_eq!(
            results,
            [
                "read 0", "failed 1", "read 2", "read 3", "failed 4", "read 5"
            ]
            .map(|text| Some(text.to_owned()))
        );
        assert_eq!(MOST_AT_ONCE.load(Ordering::SeqCst), 2);
        assert_eq!(
            failed.borrow().iter().copied().collect::<Vec<_>>(),
            [false, true, false, false, true, false]
        );
    }

    #[test]
    fn tools_are_chosen_by_name() {
        assert!(choose("all").unwrap().contains(&"run_command".to_owned()));
        assert!(choose("none").unwrap().is_empty());
        assert_eq!(
            choose("read_file, git_diff,read_file").unwrap(),
            ["read_file", "git_diff"]
        );
        assert!(
            choose("read_file,browser_click")
                .unwrap_err()
                .contains("browser_click")
        );
        assert!(choose(",").is_err());
    }

    #[test]
    fn a_status_reads_like_the_app_writes_it() {
        let status = Status {
            branch: Some("main".to_owned()),
            upstream: Some("origin/main".to_owned()),
            ahead: 2,
            files: vec![FileChange {
                path: "src/a.rs".to_owned(),
                from: None,
                kind: Kind::Modified,
                staged: true,
                unstaged: true,
            }],
            ..Status::default()
        };
        assert_eq!(
            describe_status(&status),
            "On branch main. Tracking origin/main: 2 ahead, 0 behind.\n1 changed:\nM src/a.rs (modified, staged, with more changes not staged)"
        );
    }
}
