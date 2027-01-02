//! `run_command`, the task tools and the user's MCP tools for a turn in the app, over the services the window's
//! `app/src/tools/commands.ts`, `tasks.ts` and `mcp.ts` reach through IPC: the sandbox VM or this computer as
//! `commands:run` runs them, the app's background tasks, and the MCP servers the user connected.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent::tool_channel::{FunctionDefinition, ToolDefinition};
use draggy_agent_tools::commands::{BlockEnd, BlockStatus, CommandsGroup, Live, Ran, RunFuture};
use draggy_agent_tools::mcp::{to_annotations, unique};
use draggy_agent_tools::tasks::TasksGroup;
use draggy_agent_tools::workspace::CANCEL_POLL;
use draggy_agent_tools::{
    CommandBlocks, CommandRunner, ConcurrentGroup, TaskBackend, TextLookup, ToolGroup, ToolOutcome,
    ToolRegistry, ToolSpec, WorkspaceContext,
};
use draggy_mcp::server::{CallOptions, CallOutcome, ToolState};
use draggy_tools::shell::{CommandOutput, CommandRequest, ShellError};
use draggy_tools::spawn::CancelToken;
use draggy_tools::tasks::{OutputQuery, OutputRead, Status, TaskError, TaskInfo, WaitResult};
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager};

use super::RunContext;
use crate::AppState;
use crate::ipc::emit;
use crate::ipc::terminals::tasks_manager;
use crate::mcp::Host;
use crate::terminals::commands::{self as host_commands, Request};
use crate::terminals::elevate;
use crate::terminals::new_files::Look;
use crate::terminals::tasks::{Manager as TaskManager, OutputOptions, StartOptions};
use crate::terminals::vm;

/// OpenAI and Gemini refuse a whole request when one tool name is over 64 characters or starts with a digit.
const MAX_TOOL_NAME: usize = 64;
/// Characters of a failure shown to the reader. The model gets all of it.
const MAX_REASON: usize = 300;
const CANCELLED: &str = "Tool execution cancelled.";

/// Where a turn's `run_command` runs, as `runs_on_host` reads the window's `commandSandbox` and `sandboxNetwork`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CommandPlace {
    /// The project's sandbox VM, without the network.
    #[default]
    Vm,
    /// The sandbox VM, with the network through the app's proxy.
    VmOnline,
    /// This computer, as in YOLO mode or on an Intel Mac.
    Host,
}

/// A turn's command tools: where `run_command` runs and which of the others the model is offered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Commands {
    pub place: CommandPlace,
    /// `request_outside_sandbox`, offered while the sandbox is ready or its state is not read yet.
    pub offer_outside: bool,
    /// `run_as_admin`, offered in YOLO on Windows.
    pub elevate: bool,
}

/// Adds the command tools for `root`, the project's folder or the chat's own, the task tools when `tasks` says the
/// chat has a project, and the tools of the user's running MCP servers, named apart from every tool `registry` has.
pub fn with_command_tools(
    mut registry: ToolRegistry,
    app: &AppHandle,
    run: &RunContext,
    root: Option<&Path>,
    commands: Commands,
    tasks: bool,
    workspace_id: &str,
) -> ToolRegistry {
    if let Some(root) = root {
        let runtime = tauri::async_runtime::handle().inner().clone();
        let workspace = WorkspaceContext::new(root.to_path_buf(), runtime);
        let backend: Arc<dyn TaskBackend> = Arc::new(AppTasks {
            manager: tasks_manager(app),
            chat_id: run.chat_id.clone(),
            workspace: workspace.clone(),
        });
        let runner = |place: CommandPlace, elevated: bool| -> Box<dyn CommandRunner> {
            Box::new(AppRunner {
                app: app.clone(),
                place,
                elevated,
                chat_id: run.chat_id.clone(),
                workspace_id: workspace_id.to_owned(),
            })
        };
        let group = command_group(workspace, commands, Arc::clone(&backend), runner)
            .with_blocks(Arc::new(WindowBlocks(app.clone())));
        registry = registry.with_group(group);
        // A chat without a project has no task tools, as in the window, though a command on this computer still
        // moves to a task at its limit.
        if tasks {
            registry = registry.with_group(TasksGroup::new(backend));
        }
    }
    let taken: HashSet<String> = registry
        .specs()
        .into_iter()
        .map(|spec| spec.name().to_owned())
        .collect();
    let host = Arc::clone(&app.state::<AppState>().mcp);
    registry.with_group(AppMcpGroup::new(host, run.run_id.clone(), taken))
}

/// `run_command` in the VM unless the turn runs on this computer, `request_outside_sandbox` on this computer, and
/// `run_as_admin` elevated. `runner` makes the runner for a place, and whether it runs as administrator.
fn command_group(
    workspace: WorkspaceContext,
    commands: Commands,
    tasks: Arc<dyn TaskBackend>,
    runner: impl Fn(CommandPlace, bool) -> Box<dyn CommandRunner>,
) -> CommandsGroup {
    let vm = (commands.place != CommandPlace::Host).then(|| runner(commands.place, false));
    let group = CommandsGroup::new(workspace)
        .with_vm(vm)
        .with_tasks(Some(tasks))
        .with_outside(runner(CommandPlace::Host, false), commands.offer_outside);
    if commands.elevate {
        group.with_elevated(runner(CommandPlace::Host, true))
    } else {
        group
    }
}

/// The command runners `commands:run` reaches: the project's VM, or this computer with the chat's folder and
/// variables carried from one command to the next, or as administrator. On this computer a command past its time
/// limit, or one the user sends away, moves to a background task.
struct AppRunner {
    app: AppHandle,
    place: CommandPlace,
    elevated: bool,
    chat_id: String,
    workspace_id: String,
}

impl AppRunner {
    async fn start(&self, root: PathBuf, request: CommandRequest, live: Live) -> Value {
        if self.elevated {
            let result = elevate::run_elevated(&request.command, &root, request.timeout_ms).await;
            // The window gets an elevated command's output in one piece, when it ends.
            if let Some(chunk) = result["output"].as_str().filter(|chunk| !chunk.is_empty()) {
                (live.output)(chunk);
            }
            return result;
        }
        let network = match self.place {
            CommandPlace::Vm => false,
            CommandPlace::VmOnline => crate::ipc::commands::network_allowed(&self.app),
            CommandPlace::Host => {
                let request = host_request(&self.chat_id, root, request, live);
                return host_commands::run(tasks_manager(&self.app), request).await;
            }
        };
        let data_dir = self
            .app
            .state::<AppState>()
            .storage
            .data_dir()
            .to_path_buf();
        let resource_dir = self.app.path().resource_dir().ok();
        let run = vm::VmRun {
            run_id: live.run_id,
            root,
            command: request.command,
            shell: request.shell,
            timeout: request.timeout_ms,
            network,
            on_output: live.output,
            record: Some(crate::ipc::files::recorder(
                &self.workspace_id,
                &self.chat_id,
            )),
        };
        vm::run(&data_dir, resource_dir.as_deref(), run).await
    }
}

/// A command for this computer as `commands:run` hands it over, named by its row so the row can send it away.
fn host_request(chat_id: &str, root: PathBuf, request: CommandRequest, live: Live) -> Request {
    Request {
        run_id: Some(live.run_id),
        root,
        command: request.command,
        shell: request.shell,
        default_shell: None,
        timeout: request.timeout_ms,
        chat_id: chat_id.to_owned(),
        on_output: live.output,
    }
}

impl CommandRunner for AppRunner {
    fn run(&self, root: &Path, request: CommandRequest, live: Live) -> RunFuture<'_> {
        let root = root.to_path_buf();
        Box::pin(async move {
            let cancel = request.cancel.clone();
            let run_id = live.run_id.clone();
            let own = self.app.state::<AppState>().storage.chat_dir(&self.chat_id);
            let own_folder_of =
                (own.as_deref() == Some(root.as_path())).then_some(self.chat_id.as_str());
            let look = Look::start(&root, &self.workspace_id, own_folder_of);
            let running = self.start(root, request, live);
            tokio::pin!(running);
            let result = tokio::select! {
                biased;
                result = &mut running => result,
                () = cancel.cancelled() => {
                    if !vm::cancel(&run_id) {
                        host_commands::cancel(&run_id);
                    }
                    running.await
                }
            };
            command_output(&look.end(result).await)
        })
    }

    fn last_folder(&self) -> Option<PathBuf> {
        host_commands::last_folder(&self.chat_id)
    }

    fn start_background(
        &self,
        root: &Path,
        command: &str,
        shell: Option<&str>,
    ) -> Option<Result<TaskInfo, TaskError>> {
        let network = match self.place {
            CommandPlace::Vm => false,
            CommandPlace::VmOnline => crate::ipc::commands::network_allowed(&self.app),
            CommandPlace::Host => return None,
        };
        if self.elevated {
            return None;
        }
        let data_dir = self
            .app
            .state::<AppState>()
            .storage
            .data_dir()
            .to_path_buf();
        let resource_dir = self.app.path().resource_dir().ok();
        let run = vm::VmRun {
            run_id: String::new(),
            root: root.to_path_buf(),
            command: command.to_owned(),
            shell: shell.map(str::to_owned),
            timeout: None,
            network,
            on_output: Arc::new(|_: &str| {}),
            record: Some(crate::ipc::files::recorder(
                &self.workspace_id,
                &self.chat_id,
            )),
        };
        let manager = tasks_manager(&self.app);
        let result = vm::start_background(
            &data_dir,
            resource_dir.as_deref(),
            run,
            manager,
            &self.chat_id,
        );
        Some(background_started(&result))
    }
}

/// A background start in the VM as the core reads it: the task it made, or why none was made.
fn background_started(result: &Value) -> Result<TaskInfo, TaskError> {
    if result["success"] != true {
        let error = result["error"].as_str().unwrap_or_default();
        return Err(TaskError::Start(error.to_owned()));
    }
    if result["task"].is_object() {
        return Ok(task_info(&result["task"]));
    }
    let task = json!({ "id": result["taskId"], "shell": result["shell"], "status": "running" });
    Ok(task_info(&task))
}

/// The terminal pane's blocks and the send-to-background shortcut, fed as commands.ts feeds them in the window.
struct WindowBlocks(AppHandle);

impl CommandBlocks for WindowBlocks {
    fn start(&self, run_id: &str, command: &str, shell: Option<&str>) {
        let block = json!({ "runId": run_id, "command": command, "shell": shell });
        emit(&self.0, "commands:blockStart", block);
    }

    fn output(&self, run_id: &str, chunk: &str) {
        emit(
            &self.0,
            "commands:output",
            json!({ "runId": run_id, "chunk": chunk }),
        );
    }

    fn finish(&self, run_id: &str, end: BlockEnd) {
        let status = match end.status {
            BlockStatus::Done => "done",
            BlockStatus::Failed => "failed",
            BlockStatus::Stopped => "stopped",
        };
        let block = json!({ "runId": run_id, "status": status, "exitCode": end.exit_code, "shell": end.shell });
        emit(&self.0, "commands:blockEnd", block);
    }
}

/// A `commands:run` result as the core reads it: a command moved to a task, or a finished one with the notes about
/// its shell or a folder left outside the project.
fn command_output(result: &Value) -> Result<Ran, ShellError> {
    if result["detached"] == true {
        return Ok(Ran::Moved {
            task_id: result["taskId"].as_str().unwrap_or_default().to_owned(),
            output: result["output"].as_str().unwrap_or_default().to_owned(),
            shell: result["shell"].as_str().unwrap_or_default().to_owned(),
        });
    }
    let cancelled = result["cancelled"] == true;
    let exit_code = result["exitCode"]
        .as_i64()
        .and_then(|code| i32::try_from(code).ok());
    if let Some(error) = result["error"].as_str()
        && exit_code.is_none()
        && !cancelled
    {
        return Err(refusal(error, result));
    }
    let present = |key: &str| result[key].as_str().filter(|text| !text.is_empty());
    let outside = present("outside").map(|folder| {
        format!("It ended in {folder}, outside the project, so the next command starts in the project folder.")
    });
    let notes = [present("notice").map(str::to_owned), outside]
        .into_iter()
        .flatten()
        .collect();
    let output = CommandOutput {
        success: result["success"] == true,
        exit_code,
        signal: result["signal"].as_str().map(str::to_owned),
        timed_out: result["timedOut"] == true,
        cancelled,
        output: result["output"].as_str().unwrap_or_default().to_owned(),
        truncated: result["truncated"] == true,
        shell: result["shell"].as_str().unwrap_or_default().to_owned(),
        duration: Duration::from_millis(result["durationMs"].as_u64().unwrap_or_default()),
    };
    Ok(Ran::Ended {
        output,
        notes,
        files: result.get("files").cloned(),
    })
}

/// The app's refusal in its own words, as the window hands it to the model. A sandbox that stopped answering is
/// marked, so the step names it in the user's language.
fn refusal(error: &str, result: &Value) -> ShellError {
    if result["sandbox"]["state"] == "failed" {
        ShellError::SandboxNotAnswering(error.to_owned())
    } else {
        ShellError::Refused(error.to_owned())
    }
}

/// The chat's background tasks in the app's task manager, the ones its task panel shows and a quit stops.
struct AppTasks {
    manager: &'static TaskManager,
    chat_id: String,
    workspace: WorkspaceContext,
}

impl TaskBackend for AppTasks {
    fn start(&self, command: &str, shell: Option<&str>) -> Result<TaskInfo, TaskError> {
        let options = StartOptions {
            chat_id: &self.chat_id,
            cwd: &self.workspace.root,
            command,
            shell,
            default_shell: None,
            cols: 120,
            rows: 30,
        };
        let started = self.manager.start(&options).map_err(TaskError::Start)?;
        Ok(task_info(&started.task))
    }

    fn list(&self) -> Vec<TaskInfo> {
        self.manager
            .list(&self.chat_id)
            .iter()
            .map(task_info)
            .collect()
    }

    fn output(&self, id: &str, query: &OutputQuery) -> Result<OutputRead, TaskError> {
        let options = OutputOptions {
            since: query.since,
            tail: query.tail,
            grep: query.grep.clone(),
            max_chars: None,
        };
        let read = self
            .manager
            .output(&self.chat_id, id, &options)
            .map_err(|error| task_error(id, error))?;
        Ok(OutputRead {
            text: read["output"].as_str().unwrap_or_default().to_owned(),
            next: read["next"].as_u64().unwrap_or_default() as usize,
            truncated: read["truncated"] == true,
            info: task_info(&read["task"]),
        })
    }

    fn wait(
        &self,
        id: &str,
        pattern: Option<&str>,
        timeout: Duration,
        cancel: &CancelSignal,
    ) -> Result<WaitResult, TaskError> {
        let abort = CancelToken::new();
        let waiting = self
            .manager
            .wait(&self.chat_id, id, timeout.as_secs_f64(), pattern, &abort);
        let waited = self
            .workspace
            .block_until_cancelled(cancel, abort.clone(), waiting)
            .map_err(|error| task_error(id, error))?;
        Ok(WaitResult {
            info: task_info(&waited.task),
            matched: waited.reason == "matched",
            timed_out: waited.reason == "timeout",
            cancelled: waited.reason == "aborted",
            text: String::new(),
            next: 0,
        })
    }

    fn stop(&self, id: &str) -> Result<TaskInfo, TaskError> {
        let stopped = self
            .manager
            .stop(&self.chat_id, id)
            .map_err(|error| task_error(id, error))?;
        if stopped["alreadyEnded"] == true {
            return Err(TaskError::NotRunning(id.to_owned()));
        }
        Ok(task_info(&stopped["task"]))
    }

    fn input(&self, id: &str, data: &str) -> Result<(), TaskError> {
        self.manager
            .write(&self.chat_id, id, data)
            .map(drop)
            .map_err(|error| task_error(id, error))
    }
}

/// A task of the app's manager as the core describes it. The app keeps no log path in a task.
fn task_info(task: &Value) -> TaskInfo {
    let started = task["startedAt"].as_u64().unwrap_or_default();
    let ended = task["endedAt"]
        .as_u64()
        .unwrap_or_else(|| crate::engines::now_ms().max(0) as u64);
    let status = match task["status"].as_str() {
        Some("running") => Status::Running,
        Some("exited") => Status::Exited,
        Some("stopped") => Status::Stopped,
        _ => Status::Failed,
    };
    let text = |key: &str| task[key].as_str().unwrap_or_default().to_owned();
    TaskInfo {
        id: text("id"),
        command: text("command"),
        shell: text("shell"),
        status,
        exit_code: task["exitCode"]
            .as_i64()
            .and_then(|code| i32::try_from(code).ok()),
        running_for: Duration::from_millis(ended.saturating_sub(started)),
        last_line: text("lastLine"),
        log: PathBuf::new(),
    }
}

/// The core's error for what the app said in the core's words. `TaskError` has no plain message, so anything else
/// reads as a failed start.
fn task_error(id: &str, error: String) -> TaskError {
    if error == TaskError::Unknown(id.to_owned()).to_string() {
        TaskError::Unknown(id.to_owned())
    } else if error == TaskError::BadPattern.to_string() {
        TaskError::BadPattern
    } else if error == format!("Task {id} has already ended.") {
        TaskError::NotRunning(id.to_owned())
    } else {
        TaskError::Start(error)
    }
}

/// One MCP tool as the model calls it, and where the call goes.
#[derive(Debug, PartialEq)]
struct McpTool {
    server: String,
    raw: String,
    /// The arguments the model sends as JSON text, with the kind each must parse to.
    json_args: Vec<(String, &'static str)>,
}

/// The tools of the user's running MCP servers, as `app/src/tools/mcp.ts` offers them: scalar parameters, arrays and
/// objects as JSON text, and the server's hints as annotations.
pub struct AppMcpGroup {
    host: Arc<Host>,
    run_id: String,
    specs: Vec<ToolSpec>,
    tools: Vec<McpTool>,
}

impl AppMcpGroup {
    /// The servers that take calls now, their tools named apart from `taken`.
    pub fn new(host: Arc<Host>, run_id: String, mut taken: HashSet<String>) -> Self {
        let servers = tauri::async_runtime::block_on(host.list());
        let (specs, tools) = servers
            .iter()
            .filter(|server| server.takes_calls())
            .flat_map(|server| server.tools.iter().map(move |tool| (&server.id, tool)))
            .filter_map(|(server, tool)| describe(server, tool, &mut taken))
            .unzip();
        Self {
            host,
            run_id,
            specs,
            tools,
        }
    }

    fn call(
        &self,
        shown: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> Result<String, String> {
        if ctx.cancel.is_aborted() {
            return Err(CANCELLED.to_owned());
        }
        let Some(at) = self.specs.iter().position(|spec| spec.name() == shown) else {
            return Err(format!("TOOL ERROR: There is no tool called \"{shown}\"."));
        };
        let tool = &self.tools[at];
        let args = json_arguments(args, &tool.json_args)
            .map_err(|error| format!("TOOL RESULT ({shown}): Failed - {error}"))?;
        let label = format!("**{}** · {}", tool.raw, tool.server);
        let step = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(step.clone()),
            kind: "extension".to_owned(),
            content: Some(format!("{} {label}", text.text("callingTool"))),
            is_complete: Some(false),
            ..SearchStep::default()
        });
        ctx.show_steps();
        let Some(outcome) = self.wait(tool, args, ctx.cancel) else {
            settle(ctx.steps, &step, None);
            return Err(CANCELLED.to_owned());
        };
        if !outcome.success {
            let failed = format!("{} {label}", text.text("toolCallFailed"));
            settle(ctx.steps, &step, Some(("error", failed)));
            let error = outcome.error.as_deref().unwrap_or("unknown error");
            if let Some(failed) = ctx
                .steps
                .iter_mut()
                .find(|one| one.id.as_ref() == Some(&step))
            {
                let reason: String = error.chars().take(MAX_REASON).collect();
                failed.extra.insert("reason".to_owned(), json!(reason));
            }
            return Err(format!("TOOL RESULT ({shown}): Failed - {error}"));
        }
        let called = format!("{} {label}", text.text("calledTool"));
        settle(ctx.steps, &step, Some(("extension", called)));
        // A widget is shown, never described to the model: the markup came from somebody else's server.
        if let Some(widget) = outcome.app.filter(|widget| !widget.html.is_empty()) {
            let mut shown_app = SearchStep {
                id: Some(ctx.new_id()),
                kind: "app".to_owned(),
                content: Some(tool.server.clone()),
                is_complete: Some(true),
                ..SearchStep::default()
            };
            shown_app.extra.insert(
                "app".to_owned(),
                json!({ "serverId": tool.server, "html": widget.html }),
            );
            ctx.steps.push(shown_app);
        }
        Ok(format!(
            "TOOL RESULT ({shown}):\n{}",
            outcome.text.unwrap_or_default()
        ))
    }

    /// The server's answer, or `None` once the turn is stopped.
    fn wait(&self, tool: &McpTool, args: Value, cancel: &CancelSignal) -> Option<CallOutcome> {
        let options = CallOptions {
            cid: Some(self.run_id.clone()),
            widgets: true,
        };
        tauri::async_runtime::block_on(async {
            tokio::select! {
                outcome = self.host.call_tool(&tool.server, &tool.raw, args, &options) => Some(outcome),
                () = async {
                    while !cancel.is_aborted() {
                        tokio::time::sleep(CANCEL_POLL).await;
                    }
                } => None,
            }
        })
    }
}

/// Marks the call's step done, with a new kind and text when given.
fn settle(steps: &mut [SearchStep], id: &str, change: Option<(&str, String)>) {
    if let Some(step) = steps.iter_mut().find(|step| step.id.as_deref() == Some(id)) {
        step.is_complete = Some(true);
        if let Some((kind, content)) = change {
            step.kind = kind.to_owned();
            step.content = Some(content);
        }
    }
}

impl ToolGroup for AppMcpGroup {
    fn group(&self) -> &'static str {
        "external"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        self.run_outcome(name, args, ctx, text).text
    }

    fn run_outcome(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        self.run_concurrent(name, args, ctx, text)
    }

    fn concurrent(&self) -> Option<&dyn ConcurrentGroup> {
        Some(self)
    }
}

impl ConcurrentGroup for AppMcpGroup {
    fn is_concurrent(&self, _name: &str) -> bool {
        true
    }

    fn run_concurrent(
        &self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        self.call(name, args, ctx, text).into()
    }
}

/// `describeMcpTool` in mcp.ts. A tool without a name could never be called, so it is left out.
fn describe(
    server: &str,
    tool: &ToolState,
    taken: &mut HashSet<String>,
) -> Option<(ToolSpec, McpTool)> {
    let raw = tool.name.as_ref()?.as_str()?;
    let name = unique(&provider_name(&tool.qualified_name), taken, MAX_TOOL_NAME);
    taken.insert(name.clone());
    let description = if tool.description.is_empty() {
        format!("The {raw} tool from the {server} server.")
    } else {
        tool.description.clone()
    };
    let (parameters, json_args) = parameters(&tool.input_schema);
    let spec = ToolSpec {
        definition: ToolDefinition {
            kind: "function".to_owned(),
            function: FunctionDefinition {
                name,
                description,
                parameters,
            },
        },
        annotations: to_annotations(tool.annotations.as_ref()),
        may_be_empty: Vec::new(),
    };
    let call = McpTool {
        server: server.to_owned(),
        raw: raw.to_owned(),
        json_args,
    };
    Some((spec.with_any_empty(), call))
}

/// `providerToolName` in mcp.ts: a leading digit gets `_`, and a long name keeps its start and a hash.
fn provider_name(qualified: &str) -> String {
    let name = if qualified.starts_with(|first: char| first.is_ascii_digit()) {
        format!("_{qualified}")
    } else {
        qualified.to_owned()
    };
    if name.len() <= MAX_TOOL_NAME {
        return name;
    }
    format!("{}_{}", &name[..MAX_TOOL_NAME - 9], digest(qualified))
}

/// `digest` in app/src/agent/lintLoop.ts: FNV-1a over UTF-16 units, as eight hex digits.
fn digest(text: &str) -> String {
    let hash = text.encode_utf16().fold(0x811c_9dc5_u32, |hash, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(0x0100_0193)
    });
    format!("{hash:08x}")
}

/// The parameters mcp.ts gives the model, and the ones it sends as JSON text.
fn parameters(schema: &Value) -> (Value, Vec<(String, &'static str)>) {
    let mut properties = Map::new();
    let mut json_args = Vec::new();
    for (key, property) in schema["properties"].as_object().into_iter().flatten() {
        properties.insert(key.clone(), parameter(property));
        let kind = match property["type"].as_str() {
            Some("array") => "array",
            Some("object") => "object",
            _ => continue,
        };
        json_args.push((key.clone(), kind));
    }
    let required: Vec<&Value> = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|key| key.as_str().is_some_and(|key| properties.contains_key(key)))
        .collect();
    let parameters = json!({ "type": "object", "properties": properties, "required": required });
    (parameters, json_args)
}

/// `toParameter` in mcp.ts: a scalar type, or a string of JSON for anything else, with the choices in the words.
fn parameter(schema: &Value) -> Value {
    let kind = schema["type"]
        .as_str()
        .filter(|kind| !kind.is_empty())
        .unwrap_or("string");
    let scalar = if matches!(kind, "integer" | "number" | "boolean") {
        kind
    } else {
        "string"
    };
    let described = schema["description"].as_str().unwrap_or_default();
    let options = schema["enum"].as_array().map_or(String::new(), |values| {
        let values: Vec<String> = values.iter().map(js_string).collect();
        format!(" One of: {}.", values.join(", "))
    });
    let shape = if matches!(kind, "array" | "object") {
        format!(" Given as JSON ({kind}).")
    } else {
        String::new()
    };
    let description = format!("{described}{options}{shape}");
    let description = Some(description.trim()).filter(|text| !text.is_empty());
    json!({ "type": scalar, "description": description.unwrap_or("No description.") })
}

/// `String(value)` for an enum value.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// `withJsonArguments` in mcp.ts: array and object arguments the model wrote as JSON text, parsed back.
fn json_arguments(args: &Value, json_args: &[(String, &'static str)]) -> Result<Value, String> {
    let mut parsed = args.as_object().cloned().unwrap_or_default();
    for (key, kind) in json_args {
        let Some(text) = parsed.get(key).and_then(Value::as_str) else {
            continue;
        };
        match serde_json::from_str::<Value>(text) {
            Ok(read)
                if (*kind == "array" && read.is_array())
                    || (*kind == "object" && read.is_object()) =>
            {
                parsed.insert(key.clone(), read);
            }
            _ => return Err(format!("{key} must be JSON ({kind})")),
        }
    }
    Ok(Value::Object(parsed))
}

#[cfg(test)]
pub(crate) mod tests {
    use draggy_agent::agent_loop::IdSource;
    use draggy_agent::commands::runs_on_host;
    use draggy_agent::permissions::PermissionMode;
    use draggy_agent::prompts::CommandSandbox;

    use super::*;

    /// The window's `commands:run` answer, read back the way `AppRunner` reads it.
    struct Replying(Value);

    impl CommandRunner for Replying {
        fn run(&self, _root: &Path, _request: CommandRequest, _live: Live) -> RunFuture<'_> {
            Box::pin(async move { command_output(&self.0) })
        }
    }

    /// A command that keeps the limit it was given and prints `chunks`, then answers `reply` once its row has shown
    /// them.
    struct Printing {
        chunks: Vec<String>,
        reply: Value,
        shown: Arc<tokio::sync::Notify>,
        asked: Arc<std::sync::Mutex<Option<f64>>>,
    }

    impl CommandRunner for Printing {
        fn run(&self, _root: &Path, request: CommandRequest, live: Live) -> RunFuture<'_> {
            *self.asked.lock().unwrap() = request.timeout_ms;
            Box::pin(async move {
                for chunk in &self.chunks {
                    (live.output)(chunk);
                }
                // A meeting point, not a sleep; far past what a slow machine needs.
                let wait = tokio::time::timeout(Duration::from_secs(60), self.shown.notified());
                if !self.chunks.is_empty() && wait.await.is_err() {
                    return Err(ShellError::Refused(
                        "the row never showed the output".into(),
                    ));
                }
                command_output(&self.reply)
            })
        }

        fn start_background(
            &self,
            _root: &Path,
            _command: &str,
            _shell: Option<&str>,
        ) -> Option<Result<TaskInfo, TaskError>> {
            Some(background_started(&self.reply))
        }
    }

    /// The fields of a row the shared fixture compares.
    fn shape(step: &SearchStep) -> Value {
        let full = serde_json::to_value(step).unwrap();
        let mut shape = json!({
            "type": full["type"],
            "content": full["content"],
            "isComplete": full["isComplete"],
        });
        for field in ["failed", "stdout", "taskId", "commandFiles"] {
            if !full[field].is_null() {
                shape[field] = full[field].clone();
            }
        }
        shape
    }

    /// The task the window's `commands:run` started for a background command.
    struct Started(Value);

    impl TaskBackend for Started {
        fn start(&self, command: &str, _shell: Option<&str>) -> Result<TaskInfo, TaskError> {
            Ok(TaskInfo {
                id: self.0["taskId"].as_str().unwrap_or_default().to_owned(),
                command: command.to_owned(),
                shell: self.0["shell"].as_str().unwrap_or_default().to_owned(),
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

    pub(super) struct Keys;

    impl TextLookup for Keys {
        fn text(&self, key: &str) -> String {
            key.to_owned()
        }
    }

    struct Ids(usize);

    impl IdSource for Ids {
        fn next_id(&mut self) -> String {
            self.0 += 1;
            format!("step-{}", self.0)
        }
    }

    /// The runner a call of `name` reaches in the command tools `commands` makes, and the tools the model is offered:
    /// `here`, `vm`, `vm online` or `admin`.
    pub(crate) fn ran(commands: Commands, name: &str) -> (String, Vec<String>) {
        let runtime = tauri::async_runtime::handle().inner().clone();
        let workspace = WorkspaceContext::new(PathBuf::from("/work"), runtime);
        let mut group = command_group(
            workspace,
            commands,
            Arc::new(Started(json!({}))),
            |place, elevated| {
                let label = match (place, elevated) {
                    (_, true) => "admin",
                    (CommandPlace::Host, _) => "here",
                    (CommandPlace::Vm, _) => "vm",
                    (CommandPlace::VmOnline, _) => "vm online",
                };
                Box::new(Replying(
                    json!({ "success": true, "exitCode": 0, "output": label }),
                ))
            },
        );
        let offered: Vec<String> = group
            .specs()
            .iter()
            .map(|spec| spec.name().to_owned())
            .collect();
        let (mut steps, mut ids, cancel) = (Vec::new(), Ids(0), CancelSignal::new());
        let mut ctx = ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel: &cancel,
            plan: None,
            images: Vec::new(),
            show: None,
        };
        let args = json!({ "command": "ls", "reason": "why" });
        let text = group.run_outcome(name, &args, &mut ctx, &Keys).text;
        (
            text.rsplit("\n\n").next().unwrap_or_default().to_owned(),
            offered,
        )
    }

    /// Where each call is sent: `run_command` to the VM unless the turn runs here, a request to leave to this
    /// computer even when it is not offered, and `run_as_admin` elevated.
    #[test]
    fn each_command_tool_reaches_its_own_runner() {
        let unready = Commands {
            place: CommandPlace::Vm,
            offer_outside: false,
            elevate: false,
        };
        assert_eq!(
            ran(unready, "run_command"),
            ("vm".to_owned(), vec!["run_command".to_owned()])
        );
        assert_eq!(ran(unready, "request_outside_sandbox").0, "here");
        let ready = Commands {
            place: CommandPlace::VmOnline,
            offer_outside: true,
            elevate: false,
        };
        assert_eq!(
            ran(ready, "run_command"),
            (
                "vm online".to_owned(),
                vec![
                    "run_command".to_owned(),
                    "request_outside_sandbox".to_owned()
                ]
            )
        );
        let yolo = Commands {
            place: CommandPlace::Host,
            offer_outside: false,
            elevate: true,
        };
        assert_eq!(ran(yolo, "run_command").0, "here");
        assert_eq!(
            ran(yolo, "run_as_admin"),
            (
                "admin".to_owned(),
                vec!["run_command".to_owned(), "run_as_admin".to_owned()]
            )
        );
    }

    /// A command's step and result as `commandTool.test.ts` reads them from the TypeScript `runInBox`.
    #[test]
    fn command_steps_read_as_the_shared_fixture_says() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/tools/command-steps.json"
        ))
        .unwrap();
        let runtime = tauri::async_runtime::handle().inner().clone();
        for case in fixture["cases"].as_array().unwrap() {
            let input = &case["input"];
            let reply = input["reply"].clone();
            let place: Option<CommandSandbox> = serde_json::from_value(input["place"].clone()).ok();
            let mode: PermissionMode = serde_json::from_value(input["mode"].clone()).unwrap();
            let commands = Commands {
                place: if runs_on_host(mode, place, false) {
                    CommandPlace::Host
                } else {
                    CommandPlace::Vm
                },
                offer_outside: true,
                elevate: false,
            };
            let workspace = WorkspaceContext::new(PathBuf::from("/work"), runtime.clone());
            let chunks: Option<Vec<String>> = serde_json::from_value(input["chunks"].clone()).ok();
            let printed = chunks.as_ref().map(|chunks| chunks.concat());
            let shown = Arc::new(tokio::sync::Notify::new());
            let asked = Arc::new(std::sync::Mutex::new(None));
            let mut group = command_group(
                workspace,
                commands,
                Arc::new(Started(reply.clone())),
                |_, _| {
                    Box::new(Printing {
                        chunks: chunks.clone().unwrap_or_default(),
                        reply: reply.clone(),
                        shown: Arc::clone(&shown),
                        asked: Arc::clone(&asked),
                    })
                },
            );
            let mut running = None;
            let mut show = |steps: &mut Vec<SearchStep>| {
                let row = &steps[0];
                if running.is_none() && row.stdout.is_some() && row.stdout == printed {
                    let mut seen = shape(row);
                    if row.extra.contains_key("runId") {
                        seen["runId"] = json!(true);
                    }
                    running = Some(seen);
                    shown.notify_one();
                }
            };
            let mut steps = Vec::new();
            let mut ids = Ids(0);
            let cancel = CancelSignal::new();
            let mut ctx = ToolContext {
                steps: &mut steps,
                ids: &mut ids,
                cancel: &cancel,
                plan: None,
                images: Vec::new(),
                show: Some(&mut show),
            };
            let name = input["tool"].as_str().unwrap();
            let text = group
                .run_outcome(name, &input["args"], &mut ctx, &Keys)
                .text;
            drop(ctx);
            let mut seen =
                json!({ "steps": steps.iter().map(shape).collect::<Vec<_>>(), "text": text });
            if let Some(running) = running {
                seen["running"] = running;
            }
            if input["args"].get("timeout_seconds").is_some() {
                // Whole milliseconds as JSON prints them in the window.
                let ms = asked.lock().unwrap().expect("a limit");
                seen["timeoutMs"] = if ms.fract() == 0.0 {
                    json!(ms as i64)
                } else {
                    json!(ms)
                };
            }
            assert_eq!(seen, case["expected"], "{}", case["name"]);
        }
    }

    fn tool(qualified: &str, schema: Value) -> ToolState {
        ToolState {
            name: Some(json!("search")),
            qualified_name: qualified.to_owned(),
            description: String::new(),
            annotations: Some(json!({ "readOnlyHint": true })),
            input_schema: schema,
        }
    }

    #[test]
    fn mcp_tools_take_the_window_names_and_never_collide() {
        let mut taken: HashSet<String> = ["docs__search".to_owned()].into();
        let (spec, call) = describe("docs", &tool("docs__search", json!({})), &mut taken).unwrap();
        assert_eq!(spec.name(), "docs__search_2");
        assert_eq!(
            spec.definition.function.description,
            "The search tool from the docs server."
        );
        assert!(spec.annotations.read_only && spec.annotations.server_hints);
        assert_eq!(
            (call.server.as_str(), call.raw.as_str()),
            ("docs", "search")
        );
        assert!(taken.contains("docs__search_2"));

        assert_eq!(provider_name("7up__pour"), "_7up__pour");
        let long = format!("server__{}", "t".repeat(80));
        assert_eq!(
            provider_name(&long),
            format!("{}_{}", &long[..55], digest(&long))
        );
        // `digest("abc")` in app/src/agent/lintLoop.ts.
        assert_eq!(digest("abc"), "1a47e90b");

        let nameless = ToolState {
            name: None,
            ..tool("docs__x", json!({}))
        };
        assert!(describe("docs", &nameless, &mut taken).is_none());
    }

    #[test]
    fn parameters_read_as_the_window_offers_them() {
        let schema = json!({
            "type": "object",
            "properties": {
                "q": { "type": "string", "description": "What to find." },
                "limit": { "type": "integer" },
                "mode": { "enum": ["fast", 2, null] },
                "tags": { "type": "array", "description": "Tags." },
                "filter": { "type": "object" },
            },
            "required": ["q", "gone", 3],
        });
        let (parameters, json_args) = parameters(&schema);
        assert_eq!(
            parameters,
            json!({
                "type": "object",
                "properties": {
                    "q": { "type": "string", "description": "What to find." },
                    "limit": { "type": "integer", "description": "No description." },
                    "mode": { "type": "string", "description": "One of: fast, 2, null." },
                    "tags": { "type": "string", "description": "Tags. Given as JSON (array)." },
                    "filter": { "type": "string", "description": "Given as JSON (object)." },
                },
                "required": ["q"],
            })
        );
        assert_eq!(
            json_args,
            [
                ("tags".to_owned(), "array"),
                ("filter".to_owned(), "object")
            ]
        );
        assert_eq!(
            super::parameters(&Value::Null).0,
            json!({ "type": "object", "properties": {}, "required": [] })
        );
    }

    #[test]
    fn json_text_arguments_parse_back_or_fail_by_name() {
        let json_args = [
            ("tags".to_owned(), "array"),
            ("filter".to_owned(), "object"),
        ];
        let sent = json!({ "q": "x", "tags": "[\"a\"]", "filter": { "already": true } });
        assert_eq!(
            json_arguments(&sent, &json_args),
            Ok(json!({ "q": "x", "tags": ["a"], "filter": { "already": true } }))
        );
        assert_eq!(
            json_arguments(&json!({ "filter": "[1]" }), &json_args),
            Err("filter must be JSON (object)".to_owned())
        );
        assert_eq!(
            json_arguments(&json!({ "tags": "not json" }), &json_args),
            Err("tags must be JSON (array)".to_owned())
        );
    }

    fn ended(result: &Value) -> (CommandOutput, Vec<String>) {
        match command_output(result) {
            Ok(Ran::Ended { output, notes, .. }) => (output, notes),
            other => panic!("not a finished command: {other:?}"),
        }
    }

    /// A command that prints `first` at once and then runs for 30 seconds, in this platform's own shell.
    fn slow(first: &str) -> (String, &'static str) {
        if cfg!(windows) {
            (format!("echo {first}& ping -n 30 127.0.0.1 >nul"), "cmd")
        } else {
            (format!("echo {first}; sleep 30"), "sh")
        }
    }

    /// Runs `command` on this computer as a core turn's host runner starts it, with what it prints sent to `printed`.
    async fn on_host(
        tasks: &'static TaskManager,
        run_id: &str,
        root: &Path,
        command: (String, &str),
        timeout_ms: f64,
        printed: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Ran {
        let request = CommandRequest {
            cwd: root.to_path_buf(),
            command: command.0,
            shell: Some(command.1.to_owned()),
            timeout_ms: Some(timeout_ms),
            base_env: None,
            cancel: CancelToken::new(),
            sandbox: None,
        };
        let live = Live {
            run_id: run_id.to_owned(),
            output: Arc::new(move |chunk: &str| {
                let _ = printed.send(chunk.to_owned());
            }),
        };
        let request = host_request("host-chat", root.to_path_buf(), request, live);
        command_output(&host_commands::run(tasks, request).await).expect("it ran")
    }

    /// Far past anything a slow machine needs: a test that waits this long has failed.
    const NEVER: Duration = Duration::from_secs(60);

    #[tokio::test]
    async fn a_host_command_past_its_limit_moves_to_a_task() {
        let tasks: &'static TaskManager = Box::leak(Box::new(TaskManager::new(None, |_| {})));
        let root = tempfile::tempdir().unwrap();
        let (printed, _) = tokio::sync::mpsc::unbounded_channel();
        let ran = on_host(
            tasks,
            "limit-run",
            root.path(),
            slow("started"),
            1000.0,
            printed,
        );
        let ran = tokio::time::timeout(NEVER, ran)
            .await
            .expect("moved within a minute");
        let Ran::Moved { task_id, .. } = ran else {
            panic!("stopped instead of moved: {ran:?}");
        };
        // The timer starts before the process does, so its first line may come before or after the move: the task
        // holds it either way.
        let everything = OutputOptions {
            since: None,
            tail: None,
            grep: None,
            max_chars: None,
        };
        let printed = async {
            loop {
                let read = tasks
                    .output("host-chat", &task_id, &everything)
                    .expect("the task");
                if read["output"]
                    .as_str()
                    .is_some_and(|out| out.contains("started"))
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::time::timeout(NEVER, printed)
            .await
            .expect("the task kept the command's output");
        tasks.stop("host-chat", &task_id).expect("the task stops");
    }

    #[tokio::test]
    async fn a_host_command_shows_output_while_it_runs_and_can_be_sent_away() {
        let tasks: &'static TaskManager = Box::leak(Box::new(TaskManager::new(None, |_| {})));
        let root = tempfile::tempdir().unwrap();
        let (printed, mut seen) = tokio::sync::mpsc::unbounded_channel();
        let folder = root.path().to_path_buf();
        let running = tokio::spawn(async move {
            on_host(
                tasks,
                "sent-away-run",
                &folder,
                slow("first"),
                120_000.0,
                printed,
            )
            .await
        });
        // The first line arrives while the command still runs; only then is it sent away.
        let arrived = async {
            let mut so_far = String::new();
            while !so_far.contains("first") {
                so_far += &seen.recv().await.expect("the command is still running");
            }
        };
        tokio::time::timeout(NEVER, arrived)
            .await
            .expect("output while running");
        assert_eq!(
            host_commands::detach("sent-away-run")["success"],
            json!(true)
        );
        let ran = tokio::time::timeout(NEVER, running)
            .await
            .expect("answered")
            .unwrap();
        let Ran::Moved {
            task_id, output, ..
        } = ran
        else {
            panic!("not moved: {ran:?}");
        };
        assert!(output.contains("first"), "{output}");
        tasks.stop("host-chat", &task_id).expect("the task stops");
    }

    #[test]
    fn a_run_reads_as_the_core_reads_a_command() {
        let finished = json!({
            "success": false, "exitCode": 2, "signal": null, "timedOut": false, "cancelled": false,
            "output": "boom", "truncated": true, "shell": "bash", "durationMs": 40,
            "notice": "bash was not found, so sh ran it.", "outside": "/tmp",
        });
        let (output, notes) = ended(&finished);
        assert_eq!(output.exit_code, Some(2));
        assert!(!output.success && output.truncated && !output.cancelled);
        assert_eq!(output.output, "boom");
        assert_eq!(
            notes,
            [
                "bash was not found, so sh ran it.",
                "It ended in /tmp, outside the project, so the next command starts in the project folder."
            ]
        );
        assert_eq!(output.duration, Duration::from_millis(40));

        let stopped =
            json!({ "success": false, "cancelled": true, "error": "The command was cancelled." });
        assert!(ended(&stopped).0.cancelled);
        let moved = json!({ "success": true, "detached": true, "taskId": "t5", "output": "half", "truncated": false, "shell": "pwsh" });
        assert!(matches!(
            command_output(&moved),
            Ok(Ran::Moved { task_id, output, shell }) if task_id == "t5" && output == "half" && shell == "pwsh"
        ));
        // The model reads the app's own words, as the window hands them on.
        let not_ready = json!({ "success": false, "error": "The sandbox VM is not set up.", "sandbox": { "state": "missing" } });
        assert_eq!(
            command_output(&not_ready).unwrap_err().to_string(),
            "The sandbox VM is not set up."
        );
        let silent = json!({ "success": false, "error": "The sandbox is not working.", "sandbox": { "state": "failed" } });
        assert!(
            matches!(command_output(&silent), Err(ShellError::SandboxNotAnswering(error)) if error == "The sandbox is not working.")
        );
    }

    #[test]
    fn app_tasks_read_as_core_tasks() {
        let task = json!({
            "id": "t2", "command": "npm run dev", "shell": "pwsh", "status": "failed", "exitCode": 1,
            "startedAt": 1_000, "endedAt": 4_500, "lastLine": "error",
        });
        let info = task_info(&task);
        assert_eq!(
            (info.id.as_str(), info.status, info.exit_code),
            ("t2", Status::Failed, Some(1))
        );
        assert_eq!(info.running_for, Duration::from_millis(3_500));
        assert_eq!(info.last_line, "error");

        let unknown = "There is no task t9 in this chat. Use task_list to see them.".to_owned();
        assert!(matches!(task_error("t9", unknown), TaskError::Unknown(id) if id == "t9"));
        let ended = task_error("t2", "Task t2 has already ended.".to_owned());
        assert!(matches!(ended, TaskError::NotRunning(id) if id == "t2"));
        let pattern = task_error(
            "t2",
            "That pattern is not a valid regular expression.".to_owned(),
        );
        assert!(matches!(pattern, TaskError::BadPattern));
    }
}

/// Real commands on this computer through the core's command tool, as a turn runs them without a window.
#[cfg(all(test, unix))]
mod on_host {
    use std::sync::Mutex;

    use super::tests::Keys;
    use super::*;
    use draggy_agent::agent_loop::IdSource;

    /// This computer as a core turn's runner reaches it, stopped as `AppRunner` stops it.
    struct OnHost(&'static TaskManager);

    impl CommandRunner for OnHost {
        fn run(&self, root: &Path, request: CommandRequest, live: Live) -> RunFuture<'_> {
            let root = root.to_path_buf();
            Box::pin(async move {
                let (cancel, run_id) = (request.cancel.clone(), live.run_id.clone());
                let running =
                    host_commands::run(self.0, host_request("host-chat", root, request, live));
                tokio::pin!(running);
                let result = tokio::select! {
                    biased;
                    result = &mut running => result,
                    () = cancel.cancelled() => {
                        host_commands::cancel(&run_id);
                        running.await
                    }
                };
                command_output(&result)
            })
        }
    }

    /// Step ids, and so run ids, that no other test running at the same time uses.
    struct Named(&'static str, usize);

    impl IdSource for Named {
        fn next_id(&mut self) -> String {
            self.1 += 1;
            format!("{}-{}", self.0, self.1)
        }
    }

    /// What the terminal pane was sent, taking `delay` over each piece of output, as a busy window might.
    #[derive(Default)]
    struct Pane {
        delay: Duration,
        output: Mutex<Vec<String>>,
        ended: Mutex<Option<BlockEnd>>,
    }

    impl CommandBlocks for Pane {
        fn start(&self, _run_id: &str, _command: &str, _shell: Option<&str>) {}
        fn output(&self, _run_id: &str, chunk: &str) {
            std::thread::sleep(self.delay);
            self.output.lock().unwrap().push(chunk.to_owned());
        }
        fn finish(&self, _run_id: &str, end: BlockEnd) {
            *self.ended.lock().unwrap() = Some(end);
        }
    }

    struct Ran {
        text: String,
        tasks: &'static TaskManager,
        pane: Arc<Pane>,
        /// The row's output each time it was shown while the command ran.
        rows: Vec<String>,
        took: Duration,
    }

    /// Runs `command` in `sh` here; `seen` gets each row shown while it runs.
    fn run_here(
        name: &'static str,
        command: &str,
        delay: Duration,
        mut seen: impl FnMut(&SearchStep, &CancelSignal),
    ) -> Ran {
        let tasks: &'static TaskManager = Box::leak(Box::new(TaskManager::new(None, |_| {})));
        let root = tempfile::tempdir().unwrap();
        let runtime = tauri::async_runtime::handle().inner().clone();
        let workspace = WorkspaceContext::new(root.path().to_path_buf(), runtime);
        let pane = Arc::new(Pane {
            delay,
            ..Pane::default()
        });
        let mut group = CommandsGroup::new(workspace)
            .with_outside(Box::new(OnHost(tasks)), false)
            .with_blocks(Arc::clone(&pane) as Arc<dyn CommandBlocks>);
        let (mut steps, mut ids, cancel) = (Vec::new(), Named(name, 0), CancelSignal::new());
        let mut rows = Vec::new();
        let stop = cancel.clone();
        let mut show = |steps: &mut Vec<SearchStep>| {
            if let Some(out) = &steps[0].stdout {
                rows.push(out.clone());
            }
            seen(&steps[0], &stop);
        };
        let mut ctx = ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel: &cancel,
            plan: None,
            images: Vec::new(),
            show: Some(&mut show),
        };
        let args = json!({ "command": command, "shell": "sh" });
        let started = std::time::Instant::now();
        let text = group
            .run_outcome("run_command", &args, &mut ctx, &Keys)
            .text;
        let took = started.elapsed();
        drop(ctx);
        Ran {
            text,
            tasks,
            pane,
            rows,
            took,
        }
    }

    /// Neither the pane nor the row ever showed the shell's state report, or any piece of it.
    fn assert_clean(ran: &Ran) {
        let pane = ran.pane.output.lock().unwrap().concat();
        for shown in ran.rows.iter().chain([&pane]) {
            assert!(
                !shown.contains(":cwd:") && !shown.contains(":env:") && !shown.contains(":end"),
                "{}",
                &shown[shown.len().saturating_sub(300)..]
            );
        }
    }

    #[test]
    fn a_short_command_reaches_the_pane_without_the_state_report() {
        let ran = run_here("short", "echo hello", Duration::ZERO, |_, _| {});
        assert_clean(&ran);
        assert_eq!(ran.pane.output.lock().unwrap().concat(), "hello\n");
        assert_eq!(
            ran.pane.ended.lock().unwrap().as_ref().unwrap().exit_code,
            Some(0)
        );
    }

    #[test]
    fn a_flood_reaches_the_pane_without_the_state_report() {
        let ran = run_here(
            "flood-clean",
            "yes | head -c 2000000",
            Duration::ZERO,
            |_, _| {},
        );
        assert_clean(&ran);
        assert!(ran.pane.output.lock().unwrap().concat().ends_with("y\n"));
    }

    #[test]
    fn a_command_moved_to_a_task_leaves_the_pane_without_the_state_report() {
        let ran = run_here("moved", "echo first; sleep 30", Duration::ZERO, |row, _| {
            if row
                .stdout
                .as_deref()
                .is_some_and(|out| out.contains("first"))
            {
                host_commands::detach("moved-1");
            }
        });
        assert_clean(&ran);
        assert!(ran.text.contains("background task"), "{}", ran.text);
        assert_eq!(ran.pane.output.lock().unwrap().concat(), "first\n");
    }

    #[test]
    fn a_command_moved_to_a_task_reaches_the_inbox_once_when_it_ends() {
        let ran = run_here(
            "inbox",
            "echo first; sleep 1; echo done",
            Duration::ZERO,
            |row, _| {
                if row
                    .stdout
                    .as_deref()
                    .is_some_and(|out| out.contains("first"))
                {
                    host_commands::detach("inbox-1");
                }
            },
        );
        assert!(ran.text.contains("background task"), "{}", ran.text);
        // The task ends on its own a second later; a minute is far past that.
        let started = std::time::Instant::now();
        let ended = loop {
            let ended = ran.tasks.take_inbox("host-chat");
            if !ended.is_empty() {
                break ended;
            }
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "never reported"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(ended.len(), 1, "{ended:?}");
        assert_eq!(ended[0]["status"], json!("exited"));
        let tail = ended[0]["tail"].as_str().unwrap_or_default();
        assert!(
            tail.contains("done") && !tail.contains(":env:") && !tail.contains(":cwd:"),
            "{tail}"
        );
        assert!(
            ran.tasks.take_inbox("host-chat").is_empty(),
            "reported twice"
        );
    }

    #[test]
    fn a_command_stopped_or_moved_gives_the_pane_all_it_printed() {
        let stopped = run_here(
            "ends-stopped",
            "printf 'ok D'; sleep 30",
            Duration::ZERO,
            |row, stop| {
                if row.stdout.as_deref().is_some_and(|out| out.contains("ok")) {
                    stop.abort();
                }
            },
        );
        assert_eq!(stopped.pane.output.lock().unwrap().concat(), "ok D");
        let moved = run_here(
            "ends-moved",
            "printf 'ok D'; sleep 30",
            Duration::ZERO,
            |row, _| {
                if row.stdout.as_deref().is_some_and(|out| out.contains("ok")) {
                    host_commands::detach("ends-moved-1");
                }
            },
        );
        assert!(moved.text.contains("background task"), "{}", moved.text);
        assert_eq!(moved.pane.output.lock().unwrap().concat(), "ok D");
    }

    #[test]
    fn a_command_stopped_mid_run_leaves_the_pane_without_the_state_report() {
        let ran = run_here(
            "stopped",
            "echo first; sleep 30",
            Duration::ZERO,
            |row, stop| {
                if row
                    .stdout
                    .as_deref()
                    .is_some_and(|out| out.contains("first"))
                {
                    stop.abort();
                }
            },
        );
        assert_clean(&ran);
        assert_eq!(
            ran.text,
            "TOOL RESULT (run_command): The user stopped the command."
        );
        assert!(
            ran.took < Duration::from_secs(20),
            "stopped after {:?}",
            ran.took
        );
        assert_eq!(ran.pane.output.lock().unwrap().concat(), "first\n");
    }

    #[test]
    fn a_flood_runs_at_its_own_speed_while_the_pane_is_slow() {
        let ran = run_here(
            "flood-slow",
            "yes | head -c 2000000",
            Duration::from_millis(100),
            |_, _| {},
        );
        // Two megabytes arrive in about 245 reads; a pane called from the reader would hold it 24 s.
        assert!(
            ran.took < Duration::from_secs(5),
            "the command took {:?}",
            ran.took
        );
        assert!(
            ran.text
                .starts_with("TOOL RESULT (run_command): Exit code 0."),
            "{}",
            ran.text
        );
    }
}
