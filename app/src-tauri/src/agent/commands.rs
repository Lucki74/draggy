//! `run_command`, the task tools and the user's MCP tools for a turn in the app, over the services the window's
//! `app/src/tools/commands.ts`, `tasks.ts` and `mcp.ts` reach through IPC: the sandbox VM or this computer as
//! `commands:run` runs them, the app's background tasks, and the MCP servers the user connected.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent::tool_channel::{FunctionDefinition, ToolDefinition};
use draggy_agent_tools::commands::{CommandsGroup, RunFuture};
use draggy_agent_tools::mcp::{to_annotations, unique};
use draggy_agent_tools::tasks::TasksGroup;
use draggy_agent_tools::workspace::CANCEL_POLL;
use draggy_agent_tools::{
    CommandRunner, ConcurrentGroup, TaskBackend, TextLookup, ToolGroup, ToolOutcome, ToolRegistry,
    ToolSpec, WorkspaceContext,
};
use draggy_mcp::server::{CallOptions, CallOutcome, ToolState};
use draggy_tools::shell::{CommandOutput, CommandRequest, ShellError};
use draggy_tools::spawn::CancelToken;
use draggy_tools::tasks::{OutputQuery, OutputRead, Status, TaskError, TaskInfo, WaitResult};
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager};

use super::RunContext;
use crate::AppState;
use crate::ipc::terminals::tasks_manager;
use crate::mcp::Host;
use crate::terminals::commands::{self as host_commands, Request};
use crate::terminals::tasks::{Manager as TaskManager, OutputOptions, StartOptions};
use crate::terminals::vm;

/// OpenAI and Gemini refuse a whole request when one tool name is over 64 characters or starts with a digit.
const MAX_TOOL_NAME: usize = 64;
const CANCELLED: &str = "Tool execution cancelled.";

/// Where a turn's commands run, as the window's `commandSandbox` and `sandboxNetwork` decide it.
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

/// Adds `run_command` and the task tools for `project_root`, when there is one, and the tools of the user's running
/// MCP servers, named apart from every tool `registry` already has.
pub fn with_command_tools(
    mut registry: ToolRegistry,
    app: &AppHandle,
    run: &RunContext,
    project_root: Option<&Path>,
    place: CommandPlace,
) -> ToolRegistry {
    if let Some(root) = project_root {
        let runtime = tauri::async_runtime::handle().inner().clone();
        let workspace = WorkspaceContext::new(root.to_path_buf(), runtime);
        let tasks: Arc<dyn TaskBackend> = Arc::new(AppTasks {
            manager: tasks_manager(app),
            chat_id: run.chat_id.clone(),
            workspace: workspace.clone(),
        });
        let runner = AppRunner {
            app: app.clone(),
            place,
            run_id: run.run_id.clone(),
            chat_id: run.chat_id.clone(),
            next: AtomicU64::new(1),
        };
        let foreground = CommandsGroup::new(workspace.clone()).with_vm(Some(Box::new(runner)));
        registry = if place == CommandPlace::Host {
            registry.with_group(HostCommands {
                foreground,
                background: CommandsGroup::new(workspace).with_tasks(Some(Arc::clone(&tasks))),
            })
        } else {
            registry.with_group(foreground)
        };
        registry = registry.with_group(TasksGroup::new(tasks));
    }
    let taken: HashSet<String> = registry
        .specs()
        .into_iter()
        .map(|spec| spec.name().to_owned())
        .collect();
    let host = Arc::clone(&app.state::<AppState>().mcp);
    registry.with_group(AppMcpGroup::new(host, run.run_id.clone(), taken))
}

/// The command runners `commands:run` reaches: the project's VM, or this computer with the chat's folder and
/// variables carried from one command to the next. A command past its time limit is stopped, not moved to a task.
struct AppRunner {
    app: AppHandle,
    place: CommandPlace,
    run_id: String,
    chat_id: String,
    next: AtomicU64,
}

impl AppRunner {
    async fn start(&self, run_id: String, root: PathBuf, request: CommandRequest) -> Value {
        let on_output: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|_: &str| {});
        let network = match self.place {
            CommandPlace::Vm => false,
            CommandPlace::VmOnline => true,
            CommandPlace::Host => {
                let request = Request {
                    run_id: Some(run_id),
                    root,
                    command: request.command,
                    shell: request.shell,
                    default_shell: None,
                    timeout: request.timeout_ms,
                    chat_id: self.chat_id.clone(),
                    auto_detach: false,
                    on_output,
                };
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
            run_id,
            root,
            command: request.command,
            shell: request.shell,
            timeout: request.timeout_ms,
            network,
            on_output,
        };
        vm::run(&data_dir, resource_dir.as_deref(), run).await
    }
}

impl CommandRunner for AppRunner {
    fn run(&self, root: &Path, request: CommandRequest) -> RunFuture<'_> {
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let run_id = format!("{}-command-{number}", self.run_id);
        let root = root.to_path_buf();
        Box::pin(async move {
            let cancel = request.cancel.clone();
            let running = self.start(run_id.clone(), root, request);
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
            command_output(&result)
        })
    }
}

/// A `commands:run` result as the core reads a finished command. Notes about the shell or a folder left outside the
/// project come before the output, where the window's text has them.
fn command_output(result: &Value) -> Result<CommandOutput, ShellError> {
    let cancelled = result["cancelled"] == true;
    let exit_code = result["exitCode"]
        .as_i64()
        .and_then(|code| i32::try_from(code).ok());
    if let Some(error) = result["error"].as_str()
        && exit_code.is_none()
        && !cancelled
    {
        return Err(refusal(error));
    }
    let outside = result["outside"].as_str().map(|folder| {
        format!("It ended in {folder}, outside the project, so the next command starts in the project folder.")
    });
    let output = result["output"].as_str().unwrap_or_default();
    let output = [result["notice"].as_str().map(str::to_owned), outside]
        .into_iter()
        .flatten()
        .chain((!output.is_empty()).then(|| output.to_owned()))
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(CommandOutput {
        success: result["success"] == true,
        exit_code,
        signal: result["signal"].as_str().map(str::to_owned),
        timed_out: result["timedOut"] == true,
        cancelled,
        output,
        truncated: result["truncated"] == true,
        shell: result["shell"].as_str().unwrap_or_default().to_owned(),
        duration: Duration::from_millis(result["durationMs"].as_u64().unwrap_or_default()),
    })
}

/// The core's own error when the app refused in the same words, else the sandbox's.
fn refusal(error: &str) -> ShellError {
    [
        ShellError::NoCommand,
        ShellError::TooLong,
        ShellError::NoFolder,
    ]
    .into_iter()
    .find(|known| known.to_string() == error)
    .unwrap_or_else(|| ShellError::Vm(error.to_owned()))
}

/// `run_command` on this computer: a background command starts as one of the app's tasks, any other runs in the
/// foreground. The core group sends every call to its runner once one is set, so the two are kept apart here.
struct HostCommands {
    foreground: CommandsGroup,
    background: CommandsGroup,
}

impl ToolGroup for HostCommands {
    fn group(&self) -> &'static str {
        self.foreground.group()
    }

    fn specs(&self) -> &[ToolSpec] {
        self.foreground.specs()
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
        let commands = if args["background"] == true || args["background"] == "true" {
            &mut self.background
        } else {
            &mut self.foreground
        };
        commands.run_outcome(name, args, ctx, text)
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
    /// The servers that are ready now, their tools named apart from `taken`.
    pub fn new(host: Arc<Host>, run_id: String, mut taken: HashSet<String>) -> Self {
        let servers = tauri::async_runtime::block_on(host.list());
        let (specs, tools) = servers
            .iter()
            .filter(|server| server.status == "ready")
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
        let Some(outcome) = self.wait(tool, args, ctx.cancel) else {
            settle(ctx.steps, &step, None);
            return Err(CANCELLED.to_owned());
        };
        if !outcome.success {
            let failed = format!("{} {label}", text.text("toolCallFailed"));
            settle(ctx.steps, &step, Some(("error", failed)));
            let error = outcome.error.as_deref().unwrap_or("unknown error");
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
    };
    let call = McpTool {
        server: server.to_owned(),
        raw: raw.to_owned(),
        json_args,
    };
    Some((spec, call))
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
mod tests {
    use super::*;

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

    #[test]
    fn a_run_reads_as_the_core_reads_a_command() {
        let finished = json!({
            "success": false, "exitCode": 2, "signal": null, "timedOut": false, "cancelled": false,
            "output": "boom", "truncated": true, "shell": "bash", "durationMs": 40,
            "notice": "bash was not found, so sh ran it.", "outside": "/tmp",
        });
        let output = command_output(&finished).unwrap();
        assert_eq!(output.exit_code, Some(2));
        assert!(!output.success && output.truncated && !output.cancelled);
        assert_eq!(
            output.output,
            "bash was not found, so sh ran it.\n\nIt ended in /tmp, outside the project, so the next command starts in the project folder.\n\nboom"
        );
        assert_eq!(output.duration, Duration::from_millis(40));

        let stopped =
            json!({ "success": false, "cancelled": true, "error": "The command was cancelled." });
        assert!(command_output(&stopped).unwrap().cancelled);
        let empty = json!({ "success": false, "error": "No command was given." });
        assert!(matches!(command_output(&empty), Err(ShellError::NoCommand)));
        let not_ready = json!({ "success": false, "error": "The sandbox VM is not set up." });
        assert!(
            matches!(command_output(&not_ready), Err(ShellError::Vm(error)) if error == "The sandbox VM is not set up.")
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
